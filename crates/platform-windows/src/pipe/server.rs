//! The core's end of the pipe.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protocol::{
    ErrorCode, Line, LineSplitter, Push, Reply, Request, VERSION, decode_request, encode_push,
    encode_reply,
};
use windows::Win32::Foundation::*;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::*;
use windows::core::HSTRING;

use super::win::*;
use super::{MAX_CONNECTIONS, MAX_PENDING};

/// Instances of the pipe, made once and used again after each connection. No
/// more can ever exist, so no other program can add one.
const SLOTS: usize = MAX_CONNECTIONS + MAX_PENDING;
/// Lines waiting to be written to one client. A client that lets this fill up
/// is not reading and is disconnected.
const OUTBOX_LINES: usize = 32;
/// How long one line may take to write to a client.
const WRITE_TIMEOUT_MS: u32 = 2000;
/// A connection that has not said a valid hello by then is closed.
const HELLO_WITHIN: Duration = Duration::from_secs(3);

/// One connected client, as the server sees it.
struct Conn {
    id: u64,
    stop: Handle,
    started: Instant,
    outbox: Mutex<Option<SyncSender<Vec<u8>>>>,
    dead: AtomicBool,
    hello: AtomicBool,
    /// It has asked for the state, as a settings window does when it starts.
    /// A second copy of the app that only asks for something never does.
    follows: AtomicBool,
    /// A request of this connection is with the core.
    in_progress: AtomicBool,
}

impl Conn {
    /// Ends the connection. Safe to call again.
    fn kill(&self) {
        self.dead.store(true, Ordering::SeqCst);
        set(&self.stop);
        // The writer thread ends when its queue has no sender left.
        self.outbox.lock().unwrap().take();
    }

    /// Queues a line. Never waits: a full queue means the client is not
    /// reading, and it is disconnected.
    fn send(&self, line: Vec<u8>) -> bool {
        if self.dead.load(Ordering::SeqCst) {
            return false;
        }
        let queued = match self.outbox.lock().unwrap().as_ref() {
            Some(outbox) => outbox.try_send(line),
            None => return false,
        };
        match queued {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("pipe client {} does not read; disconnecting it", self.id);
                self.kill();
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Lets the writer finish what is queued, then ends it. The connection
    /// closes after the last line.
    fn close_after_queue(&self) {
        self.outbox.lock().unwrap().take();
    }

    fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst)
    }

    fn said_hello(&self) -> bool {
        self.hello.load(Ordering::SeqCst)
    }
}

/// A way to answer one request. Dropping it unanswered frees the connection
/// for its next request.
pub struct Responder {
    conn: Arc<Conn>,
    id: u64,
}

impl Responder {
    /// False when the client has gone or is not reading.
    pub fn reply(self, reply: Reply) -> bool {
        self.conn.in_progress.store(false, Ordering::SeqCst);
        self.conn.send(encode_reply(self.id, &reply))
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.conn.in_progress.store(false, Ordering::SeqCst);
    }
}

/// A request that passed the checks, for the core to handle.
pub struct Incoming {
    pub conn: u64,
    pub request: Request,
    pub responder: Responder,
}

struct ServerShared {
    shutdown: Handle,
    /// Set when a connection ends, so its instance is used again at once.
    wake: Handle,
    conns: Mutex<Vec<Arc<Conn>>>,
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
        let shared = Arc::new(ServerShared {
            shutdown: new_event()?,
            wake: new_event()?,
            conns: Mutex::new(Vec::new()),
        });
        let (tx, rx) = mpsc::sync_channel(SLOTS);
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("pipe-server".into())
            .spawn(move || accept_loop(worker, slots, tx))?;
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
        let line = encode_push(push);
        for conn in self.shared.conns.lock().unwrap().iter() {
            if conn.said_hello() {
                conn.send(line.clone());
            }
        }
    }

    /// False once the server has stopped for a reason of its own. The core
    /// should then start a new one.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Clients that have said hello.
    pub fn connections(&self) -> usize {
        let conns = self.shared.conns.lock().unwrap();
        conns.iter().filter(|c| c.alive() && c.said_hello()).count()
    }

    /// Settings windows: clients that have asked for the state. A second
    /// copy of the app asking to open a window is not one.
    pub fn windows(&self) -> usize {
        let conns = self.shared.conns.lock().unwrap();
        let follows = |c: &&Arc<Conn>| c.follows.load(Ordering::SeqCst);
        conns
            .iter()
            .filter(|c| c.alive() && c.said_hello())
            .filter(follows)
            .count()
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

fn accept_loop(shared: Arc<ServerShared>, mut slots: Vec<Slot>, inbox: SyncSender<Incoming>) {
    let mut next_id = 0u64;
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
        shared.conns.lock().unwrap().retain(|c| c.alive());
        for slot in slots.iter_mut() {
            if slot.state == State::Ready {
                next_id += 1;
                admit(&shared, &inbox, slot, next_id);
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
    for conn in shared.conns.lock().unwrap().iter() {
        conn.kill();
    }
    for slot in slots.iter_mut() {
        slot.cancel();
        if let Some(w) = slot.worker.take() {
            let _ = w.join();
        }
    }
}

/// Checks a new client and starts its threads, or turns it away and makes the
/// instance ready for the next.
fn admit(shared: &Arc<ServerShared>, inbox: &SyncSender<Incoming>, slot: &mut Slot, id: u64) {
    let mut pid = 0u32;
    let known = unsafe { GetNamedPipeClientProcessId(slot.pipe.0, &mut pid) }.is_ok();
    // A first look from the process id; the connection itself is checked
    // after its first read.
    if !known || !process_runs_as_current_user(pid) {
        tracing::warn!("a pipe client of another user, or of lower integrity, was refused");
        return slot.listen(true);
    }
    let waiting = shared
        .conns
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.alive() && !c.said_hello())
        .count();
    if waiting >= MAX_PENDING {
        tracing::warn!("too many pipe clients are waiting to say hello");
        return slot.listen(true);
    }
    let Ok(stop) = new_event() else {
        return slot.listen(true);
    };
    let (out_tx, out_rx) = mpsc::sync_channel(OUTBOX_LINES);
    let conn = Arc::new(Conn {
        id,
        stop,
        started: Instant::now(),
        outbox: Mutex::new(Some(out_tx)),
        dead: AtomicBool::new(false),
        hello: AtomicBool::new(false),
        follows: AtomicBool::new(false),
        in_progress: AtomicBool::new(false),
    });
    shared.conns.lock().unwrap().push(conn.clone());
    let (inbox, pipe, owner) = (inbox.clone(), slot.pipe.clone(), shared.clone());
    let spawned = std::thread::Builder::new()
        .name("pipe-connection".into())
        .spawn(move || {
            serve_connection(&owner, &conn, &pipe, out_rx, &inbox);
            conn.kill();
            set(&owner.wake);
        });
    match spawned {
        Ok(worker) => {
            slot.worker = Some(worker);
            slot.state = State::Busy;
        }
        Err(e) => {
            tracing::error!("pipe connection thread failed: {e}");
            shared.conns.lock().unwrap().retain(|c| c.id != id);
            slot.listen(true);
        }
    }
}

fn serve_connection(
    shared: &ServerShared,
    conn: &Arc<Conn>,
    pipe: &Arc<Handle>,
    outbox: Receiver<Vec<u8>>,
    inbox: &SyncSender<Incoming>,
) {
    let writer = {
        let (conn, pipe) = (conn.clone(), pipe.clone());
        std::thread::Builder::new()
            .name("pipe-writer".into())
            .spawn(move || {
                let Ok(io) = Io::new() else {
                    conn.kill();
                    return;
                };
                while let Ok(line) = outbox.recv() {
                    if !conn.alive() {
                        break;
                    }
                    if io
                        .write_all(pipe.0, &line, conn.stop.0, WRITE_TIMEOUT_MS)
                        .is_err()
                    {
                        conn.kill();
                        break;
                    }
                }
            })
    };
    let Ok(writer) = writer else {
        tracing::error!("pipe writer thread failed");
        conn.kill();
        return;
    };
    let (Ok(io), Ok(ours)) = (Io::new(), current_who()) else {
        conn.kill();
        let _ = writer.join();
        return;
    };
    let mut splitter = LineSplitter::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut lines = Vec::new();
    let mut checked = false;
    let mut closing = false;
    'read: loop {
        // Until it has said hello, a client has a fixed time in all, however
        // slowly it sends.
        let wait = if conn.said_hello() {
            INFINITE
        } else {
            let left = HELLO_WITHIN.saturating_sub(conn.started.elapsed());
            if left.is_zero() {
                tracing::warn!("a pipe client did not say hello in time");
                break;
            }
            left.as_millis() as u32
        };
        match io.read(pipe.0, &mut buf, conn.stop.0, wait) {
            Ok(0) | Err(_) => break,
            Ok(n) => splitter.feed(&buf[..n], &mut lines),
        }
        if !checked {
            // Who is really on the other end of this connection.
            match client_who(pipe.0) {
                Ok(who) if who.is_at_least_us(&ours) => checked = true,
                _ => {
                    tracing::warn!(
                        "a pipe client of another user, or of lower integrity was refused"
                    );
                    break;
                }
            }
        }
        for line in lines.drain(..) {
            if !conn.alive() {
                break 'read;
            }
            if handle_line(shared, conn, inbox, line) == Flow::Close {
                closing = true;
                break 'read;
            }
        }
    }
    if closing {
        // The refusal that was queued is written first.
        conn.close_after_queue();
    } else {
        conn.kill();
    }
    let _ = writer.join();
    conn.kill();
}

#[derive(PartialEq, Eq)]
enum Flow {
    Go,
    Close,
}

/// Counts the connection among those that have said hello, unless that is
/// too many already.
fn accept_hello(shared: &ServerShared, conn: &Arc<Conn>) -> bool {
    let conns = shared.conns.lock().unwrap();
    let said = conns
        .iter()
        .filter(|c| c.alive() && c.said_hello() && !Arc::ptr_eq(c, conn))
        .count();
    if said >= MAX_CONNECTIONS {
        return false;
    }
    conn.hello.store(true, Ordering::SeqCst);
    true
}

fn handle_line(
    shared: &ServerShared,
    conn: &Arc<Conn>,
    inbox: &SyncSender<Incoming>,
    line: Line,
) -> Flow {
    let decoded = match line {
        Line::TooLong => Err(protocol::RequestError {
            id: 0,
            code: ErrorCode::TooLong,
            message: "That message is too long.".into(),
        }),
        Line::Complete(bytes) => decode_request(&bytes),
    };
    let answer = |id: u64, reply: Reply| {
        conn.send(encode_reply(id, &reply));
        Flow::Go
    };
    let (id, request) = match decoded {
        Ok(pair) => pair,
        Err(e) => {
            let (id, reply) = e.into_reply();
            return answer(id, reply);
        }
    };
    if let Request::Hello { version } = request {
        if version != VERSION {
            let message = format!("This program speaks version {VERSION}, not {version}.");
            return answer(id, Reply::error(ErrorCode::Version, &message));
        }
        if conn.said_hello() || accept_hello(shared, conn) {
            return answer(id, Reply::Done);
        }
        let refusal = Reply::error(
            ErrorCode::TooManyConnections,
            "Too many windows are connected.",
        );
        conn.send(encode_reply(id, &refusal));
        return Flow::Close;
    }
    if !conn.said_hello() {
        return answer(
            id,
            Reply::error(ErrorCode::HelloFirst, "Say hello before anything else."),
        );
    }
    // One request at a time per connection, so a slow core holds at most one
    // decoded request for each window.
    if conn.in_progress.swap(true, Ordering::SeqCst) {
        return answer(
            id,
            Reply::error(
                ErrorCode::Busy,
                "The app is still working on your last request.",
            ),
        );
    }
    if request == Request::GetState {
        conn.follows.store(true, Ordering::SeqCst);
    }
    let incoming = Incoming {
        conn: conn.id,
        request,
        responder: Responder {
            conn: conn.clone(),
            id,
        },
    };
    match inbox.try_send(incoming) {
        Ok(()) => Flow::Go,
        // The returned request drops here, which frees the connection again.
        Err(TrySendError::Full(_)) => answer(
            id,
            Reply::error(ErrorCode::Busy, "The app is busy. Try again."),
        ),
        Err(TrySendError::Disconnected(_)) => answer(
            id,
            Reply::error(ErrorCode::Internal, "The app is shutting down."),
        ),
    }
}
