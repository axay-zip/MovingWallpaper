//! The core's end of the pipe.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;

use protocol::Push;
use protocol::link::{Hub, Incoming, MAX_OPEN};
use windows::Win32::Foundation::*;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::*;
use windows::core::HSTRING;

use super::win::*;

/// Instances of the pipe, made once and used again after each connection. No
/// more can ever exist, so no other program can add one.
const SLOTS: usize = MAX_OPEN;
struct ServerShared {
    shutdown: Handle,
    /// Set when a connection ends, so its instance is used again at once.
    wake: Handle,
    hub: Hub,
}

/// The core's end. Runs on its own thread and never waits for a client.
pub struct Server {
    shared: Arc<ServerShared>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Takes the name `name` (see `pipe_name`) or fails if it is already taken.
    pub fn start(name: &str) -> io::Result<(Server, Receiver<Incoming>)> {
        let wide = HSTRING::from(name);
        // Full rights while the instances are made: making one needs the
        // right to create instances on the first. They are narrowed after.
        let mut open = Access::new(SETUP_RIGHTS)?;
        let mut slots = Vec::with_capacity(SLOTS);
        for i in 0..SLOTS {
            let pipe = create_instance(&wide, &mut open, i == 0, SLOTS as u32).map_err(|e| {
                if i == 0 && taken(&e) {
                    io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!(
                            "Another program already owns the app's pipe name ({e}). \
                             The settings window cannot be served until it is gone."
                        ),
                    )
                } else {
                    e
                }
            })?;
            slots.push(pipe);
        }
        let mut narrow = Access::new(CLIENT_RIGHTS)?;
        for pipe in &slots {
            narrow.apply_to(pipe.0)?;
        }
        let slots = slots
            .into_iter()
            .map(Slot::new)
            .collect::<io::Result<Vec<_>>>()?;
        let (hub, rx) = Hub::new();
        let shared = Arc::new(ServerShared {
            shutdown: new_event()?,
            wake: new_event()?,
            hub,
        });
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("pipe-server".into())
            .spawn(move || accept_loop(worker, slots))?;
        Ok((
            Server {
                shared,
                thread: Some(thread),
            },
            rx,
        ))
    }

    /// Sends to every client that has said hello. A client that does not keep
    /// up is disconnected instead of waited for.
    pub fn push(&self, push: &Push) {
        self.shared.hub.push(push);
    }

    /// False once the server has stopped for a reason of its own. The core
    /// should then start a new one.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Clients that have said hello.
    pub fn connections(&self) -> usize {
        self.shared.hub.connections()
    }

    /// Settings windows: clients that have asked for the state.
    pub fn windows(&self) -> usize {
        self.shared.hub.windows()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        set(&self.shared.shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The first instance could not be made because the name is in use.
fn taken(e: &io::Error) -> bool {
    [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_ALREADY_EXISTS]
        .iter()
        .any(|c| e.raw_os_error() == Some(c.0 as i32))
}

// What the server needs while it makes its instances: each new one is checked
// against the access list of the first, and asks for these rights.
const SETUP_RIGHTS: u32 = windows::Win32::Storage::FileSystem::FILE_GENERIC_READ.0
    | windows::Win32::Storage::FileSystem::FILE_GENERIC_WRITE.0
    | windows::Win32::Storage::FileSystem::WRITE_DAC.0;

#[derive(PartialEq, Eq)]
enum State {
    /// Waiting for a client.
    Listening,
    /// A client has arrived.
    Ready,
    /// A client came and went before the instance listened; listen again.
    Retry,
    /// A client is being served.
    Busy,
    /// Cannot be used any more.
    Broken,
}

/// One instance of the pipe and what happens on it.
struct Slot {
    pipe: Arc<Handle>,
    event: Handle,
    ov: Box<OVERLAPPED>,
    state: State,
    worker: Option<JoinHandle<()>>,
}

// The overlapped structure holds raw handles; only the accept thread uses it.
unsafe impl Send for Slot {}

impl Slot {
    fn new(pipe: Handle) -> io::Result<Slot> {
        Ok(Slot {
            pipe: Arc::new(pipe),
            event: new_event()?,
            ov: Box::default(),
            state: State::Broken,
            worker: None,
        })
    }

    /// Makes the instance wait for the next client. A client that came and
    /// went again in the meantime only means trying once more.
    fn listen(&mut self, mut reuse: bool) {
        for _ in 0..5 {
            // A new instance may already have a client; only a used one is reset.
            if reuse {
                let _ = unsafe { DisconnectNamedPipe(self.pipe.0) };
            }
            let _ = unsafe { ResetEvent(self.event.0) };
            *self.ov = OVERLAPPED {
                hEvent: self.event.0,
                ..Default::default()
            };
            match unsafe { ConnectNamedPipe(self.pipe.0, Some(&mut *self.ov)) } {
                Err(e) if is(&e, ERROR_IO_PENDING) => {
                    self.state = State::Listening;
                    return;
                }
                Ok(()) => {
                    self.state = State::Ready;
                    return;
                }
                Err(e) if is(&e, ERROR_PIPE_CONNECTED) => {
                    self.state = State::Ready;
                    return;
                }
                // A client opened and closed again before we listened. That is
                // no fault of the instance and must never wear it out: the
                // accept loop tries again on its next pass, where it also sees
                // a shutdown.
                Err(e) if is(&e, ERROR_NO_DATA) => {
                    self.state = State::Retry;
                    return;
                }
                Err(e) => {
                    tracing::warn!("pipe instance cannot listen ({e}); trying again");
                    reuse = true;
                }
            }
        }
        tracing::error!("a pipe instance cannot be used any more");
        self.state = State::Broken;
    }

    /// Waits until the operation that is under way is over.
    fn cancel(&mut self) {
        if self.state == State::Listening {
            let _ = unsafe { CancelIoEx(self.pipe.0, Some(&*self.ov)) };
            let mut n = 0;
            let _ = unsafe { GetOverlappedResult(self.pipe.0, &*self.ov, &mut n, true) };
            self.state = State::Broken;
        }
    }
}

fn accept_loop(shared: Arc<ServerShared>, mut slots: Vec<Slot>) {
    slots.iter_mut().for_each(|s| s.listen(false));
    loop {
        for slot in slots.iter_mut() {
            if slot.state == State::Busy && slot.worker.as_ref().is_some_and(|w| w.is_finished()) {
                if let Some(w) = slot.worker.take() {
                    let _ = w.join();
                }
                slot.listen(true);
            }
        }
        for slot in slots.iter_mut().filter(|s| s.state == State::Retry) {
            slot.listen(true);
        }
        for slot in slots.iter_mut() {
            if slot.state == State::Ready {
                admit(&shared, slot);
            }
        }
        if slots.iter().all(|s| s.state == State::Broken) {
            tracing::error!("the pipe has no instance left; the server stops");
            break;
        }
        let waiting: Vec<usize> = (0..slots.len())
            .filter(|i| slots[*i].state == State::Listening)
            .collect();
        let mut handles = vec![shared.shutdown.0, shared.wake.0];
        handles.extend(waiting.iter().map(|i| slots[*i].event.0));
        // Connections set `wake` when they end; the timeout covers a thread
        // that is still on its way out then.
        let retry = slots.iter().any(|s| s.state == State::Retry);
        let woke = unsafe { WaitForMultipleObjects(&handles, false, if retry { 5 } else { 100 }) };
        if woke == WAIT_OBJECT_0 {
            break;
        }
        if woke == WAIT_OBJECT_1 {
            let _ = unsafe { ResetEvent(shared.wake.0) };
            continue;
        }
        let index = (woke.0 - WAIT_OBJECT_0.0) as usize;
        if index >= 2 && index < handles.len() {
            let slot = &mut slots[waiting[index - 2]];
            let mut n = 0;
            match unsafe { GetOverlappedResult(slot.pipe.0, &*slot.ov, &mut n, false) } {
                Ok(()) => slot.state = State::Ready,
                // A client that opened the pipe and closed it at once.
                Err(_) => slot.listen(true),
            }
        }
    }
    // Shutting down: end every connection and wait for its threads.
    shared.hub.close();
    for slot in slots.iter_mut() {
        slot.cancel();
        if let Some(w) = slot.worker.take() {
            let _ = w.join();
        }
    }
}

/// Checks a new client and starts its thread, or turns it away and makes the
/// instance ready for the next.
fn admit(shared: &Arc<ServerShared>, slot: &mut Slot) {
    let mut pid = 0u32;
    let known = unsafe { GetNamedPipeClientProcessId(slot.pipe.0, &mut pid) }.is_ok();
    // A first look from the process id; the connection itself is checked
    // after its first read.
    if !known || !process_runs_as_current_user(pid) {
        tracing::warn!("a pipe client of another user, or of lower integrity, was refused");
        return slot.listen(true);
    }
    let Ok(stream) = PipeStream::new(slot.pipe.clone()) else {
        return slot.listen(true);
    };
    let Some(admitted) = shared.hub.admit(Box::new(stream)) else {
        return slot.listen(true);
    };
    let (pipe, owner) = (slot.pipe.clone(), shared.clone());
    let spawned = std::thread::Builder::new()
        .name("pipe-connection".into())
        .spawn(move || {
            let trusted = || match (client_who(pipe.0), current_who()) {
                (Ok(who), Ok(ours)) => who.is_at_least_us(&ours),
                _ => false,
            };
            owner.hub.serve(admitted, trusted);
            set(&owner.wake);
        });
    match spawned {
        Ok(worker) => {
            slot.worker = Some(worker);
            slot.state = State::Busy;
        }
        Err(e) => {
            tracing::error!("pipe connection thread failed: {e}");
            slot.listen(true);
        }
    }
}
