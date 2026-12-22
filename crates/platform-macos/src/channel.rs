//! The private channel between the core and the settings window: a socket in a
//! folder that only this user can open.
//!
//! The folder is checked, the socket has mode 0600, and both ends ask the
//! system which user is on the other. A lock file held by the core keeps a
//! second one from taking the name, and tells a socket that was left behind
//! from one in use. The rules of the talk itself are in `protocol::link`.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protocol::Push;
pub use protocol::link::{Client, ClientError, Incoming, PushReceiver, Responder};
use protocol::link::{Hub, MAX_OPEN, Stream};

/// The socket of the app named `app`, in this user's own temporary folder.
pub fn channel_path(app: &str) -> io::Result<PathBuf> {
    Ok(private_folder()?.join(format!("{app}.sock")))
}

#[cfg(target_os = "macos")]
fn private_folder() -> io::Result<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let mut name = [0u8; 1024];
    // SAFETY: writes at most the given length, with a zero at the end.
    let length = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            name.as_mut_ptr().cast(),
            name.len(),
        )
    };
    if length <= 1 || length > name.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsStr::from_bytes(&name[..length - 1])))
}

#[cfg(not(target_os = "macos"))]
fn private_folder() -> io::Result<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR");
    folder.map(PathBuf::from).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "There is no folder for the channel.",
        )
    })
}

fn me() -> u32 {
    // SAFETY: always succeeds.
    unsafe { libc::geteuid() }
}

fn refuse<T>(why: &str) -> io::Result<T> {
    Err(io::Error::new(io::ErrorKind::PermissionDenied, why))
}

/// Nobody else may put a file there, or a socket of their own could take the
/// place of ours.
fn check_folder(socket: &Path) -> io::Result<()> {
    let folder = socket.parent().unwrap_or(Path::new("/"));
    let facts = fs::metadata(folder)?;
    if !facts.is_dir() || facts.uid() != me() || facts.mode() & 0o077 != 0 {
        return refuse("The folder for the channel is open to other users.");
    }
    Ok(())
}

/// The user on the other end, as the system knows it.
#[cfg(target_vendor = "apple")]
fn user_of(socket: &UnixStream) -> io::Result<u32> {
    let (mut user, mut group) = (0, 0);
    // SAFETY: fills two numbers.
    match unsafe { libc::getpeereid(socket.as_raw_fd(), &mut user, &mut group) } {
        0 => Ok(user),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(target_os = "linux")]
fn user_of(socket: &UnixStream) -> io::Result<u32> {
    let mut who = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: fills a structure of the size it is told.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut who).cast(),
            &mut size,
        )
    };
    match result {
        0 => Ok(who.uid),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Waits until one of these can be used, or the time is over. Tells which.
fn wait<const N: usize>(
    watched: [(RawFd, i16); N],
    within: Option<Duration>,
) -> io::Result<[bool; N]> {
    let deadline = within.map(|w| Instant::now() + w);
    loop {
        let mut list = watched.map(|(fd, events)| libc::pollfd {
            fd,
            events,
            revents: 0,
        });
        // Rounded up, so that it does not look again too early.
        let ms = deadline.map_or(-1, |d| {
            let left = d.saturating_duration_since(Instant::now());
            i32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(i32::MAX)
        });
        // SAFETY: a list of `N` entries.
        let ready = unsafe { libc::poll(list.as_mut_ptr(), N as libc::nfds_t, ms) };
        if ready > 0 {
            return Ok(list.map(|entry| entry.revents != 0));
        }
        if ready == 0 {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// One end of a connected socket.
struct SocketStream {
    socket: UnixStream,
    stopped: AtomicBool,
}

impl SocketStream {
    fn new(socket: UnixStream) -> io::Result<SocketStream> {
        // So that nothing ever waits outside `wait`.
        socket.set_nonblocking(true)?;
        Ok(SocketStream {
            socket,
            stopped: AtomicBool::new(false),
        })
    }

    fn check(&self) -> io::Result<()> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(())
    }
}

fn again(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

impl Stream for SocketStream {
    fn read(&self, buf: &mut [u8], within: Option<Duration>) -> io::Result<usize> {
        let deadline = within.map(|w| Instant::now() + w);
        loop {
            self.check()?;
            match (&self.socket).read(buf) {
                Err(e) if again(&e) => {}
                Err(e) if self.gone(&e) => return Ok(0),
                result => return result,
            }
            let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            wait([(self.socket.as_raw_fd(), libc::POLLIN)], left)?;
        }
    }

    fn write_all(&self, mut bytes: &[u8], within: Duration) -> io::Result<()> {
        let deadline = Instant::now() + within;
        while !bytes.is_empty() {
            self.check()?;
            match (&self.socket).write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if again(&e) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    wait([(self.socket.as_raw_fd(), libc::POLLOUT)], Some(left))?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// What was written before can still be read by the other end.
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        // Wakes a thread that waits for this socket.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }

    fn gone(&self, e: &io::Error) -> bool {
        matches!(
            e.kind(),
            io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::NotConnected
        )
    }
}

/// Opens the socket, waiting up to `timeout` for the core to be there.
/// Refuses one that another user runs.
fn open(path: &Path, timeout: Duration) -> io::Result<SocketStream> {
    let deadline = Instant::now() + timeout;
    loop {
        let missing = match check_folder(path).and_then(|()| UnixStream::connect(path)) {
            Ok(socket) => {
                if user_of(&socket)? != me() {
                    return refuse("The channel belongs to another user.");
                }
                return SocketStream::new(socket);
            }
            Err(e) => e,
        };
        // Not there, left behind, or with too many waiting.
        let later = [
            io::ErrorKind::NotFound,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::WouldBlock,
        ];
        if !later.contains(&missing.kind()) {
            return Err(missing);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(25).min(left));
    }
}

/// Connects and says hello. Pushes arrive on the returned receiver, which
/// ends when the connection does.
pub fn connect(path: &Path, timeout: Duration) -> io::Result<(Client, PushReceiver)> {
    let started = Instant::now();
    let stream = open(path, timeout)?;
    let left = timeout
        .saturating_sub(started.elapsed())
        .max(Duration::from_millis(200));
    Client::hello(Box::new(stream), left)
}

/// Holds the name for as long as it exists, also if the core is killed.
fn lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("lock"))?;
    // SAFETY: an open file.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(file);
    }
    let e = io::Error::last_os_error();
    if e.kind() == io::ErrorKind::WouldBlock {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "Another copy of the app already runs.",
        ));
    }
    Err(e)
}

/// The core's end. Runs on its own thread and never waits for a client.
pub struct Server {
    hub: Arc<Hub>,
    path: PathBuf,
    /// Closing it ends the thread.
    wake: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
    /// Given up last.
    _lock: File,
}

impl Server {
    /// Takes the name `path` (see `channel_path`) or fails with `AddrInUse`
    /// if another copy of the app has it.
    pub fn start(path: &Path) -> io::Result<(Server, Receiver<Incoming>)> {
        check_folder(path)?;
        let lock = lock(path)?;
        // Left behind by a core that was killed: nobody else can hold it.
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let (wake, woken) = UnixStream::pair()?;
        let (hub, rx) = Hub::new();
        let hub = Arc::new(hub);
        let worker = hub.clone();
        let thread = std::thread::Builder::new()
            .name("channel-server".into())
            .spawn(move || accept_loop(&worker, &listener, &woken))?;
        let server = Server {
            hub,
            path: path.to_owned(),
            wake: Some(wake),
            thread: Some(thread),
            _lock: lock,
        };
        Ok((server, rx))
    }

    /// Sends to every client that has said hello. A client that does not keep
    /// up is disconnected instead of waited for.
    pub fn push(&self, push: &Push) {
        self.hub.push(push);
    }

    /// False once the server has stopped for a reason of its own. The core
    /// should then start a new one.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Clients that have said hello.
    pub fn connections(&self) -> usize {
        self.hub.connections()
    }

    /// Settings windows: clients that have asked for the state.
    pub fn windows(&self) -> usize {
        self.hub.windows()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // While the lock is still held, so it is certainly ours.
        let _ = fs::remove_file(&self.path);
        self.wake.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn accept_loop(hub: &Arc<Hub>, listener: &UnixListener, woken: &UnixStream) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    loop {
        let watched = [
            (woken.as_raw_fd(), libc::POLLIN),
            (listener.as_raw_fd(), libc::POLLIN),
        ];
        match wait(watched, None) {
            Ok([false, _]) => {}
            Ok([true, _]) => break,
            Err(e) => {
                tracing::error!("the channel cannot wait for clients: {e}");
                break;
            }
        }
        workers.retain(|w| !w.is_finished());
        match listener.accept() {
            Ok((socket, _)) => workers.extend(admit(hub, socket, workers.len())),
            // It came and went.
            Err(e) if again(&e) || e.kind() == io::ErrorKind::ConnectionAborted => {}
            Err(e) => {
                // Such as too many open files: no reason to spin.
                tracing::warn!("a client could not be let in: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    hub.close();
    for worker in workers {
        let _ = worker.join();
    }
}

/// Checks a new client and starts its thread, or turns it away.
fn admit(hub: &Arc<Hub>, socket: UnixStream, open: usize) -> Option<JoinHandle<()>> {
    if user_of(&socket).ok() != Some(me()) {
        tracing::warn!("a client of another user was refused");
        return None;
    }
    if open >= MAX_OPEN {
        tracing::warn!("too many clients are connected");
        return None;
    }
    let stream = SocketStream::new(socket).ok()?;
    let admitted = hub.admit(Box::new(stream))?;
    let hub = hub.clone();
    std::thread::Builder::new()
        .name("channel-connection".into())
        // Who it is was asked above, and cannot change.
        .spawn(move || hub.serve(admitted, || true))
        .inspect_err(|e| tracing::error!("channel connection thread failed: {e}"))
        .ok()
}

#[cfg(test)]
mod tests;
