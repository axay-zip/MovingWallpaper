//! The core's end.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{MAX_CONNECTIONS, MAX_OPEN, MAX_PENDING, Stream, WRITE_WITHIN};
use crate::{
    ErrorCode, Line, LineSplitter, Push, Reply, Request, RequestError, VERSION, decode_request,
    encode_push, encode_reply,
};

/// Lines waiting to be written to one client. A client that lets this fill up
/// is not reading and is disconnected.
const OUTBOX_LINES: usize = 32;
/// A connection that has not said a valid hello by then is closed.
const HELLO_WITHIN: Duration = Duration::from_secs(3);

/// One connected client, as the server sees it.
struct Conn {
    id: u64,
    stream: Box<dyn Stream>,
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
        self.stream.stop();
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
                tracing::warn!("client {} does not read; disconnecting it", self.id);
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

/// All connections of the core. Never waits for a client.
pub struct Hub {
    conns: Mutex<Vec<Arc<Conn>>>,
    next_id: AtomicU64,
    inbox: Mutex<Option<SyncSender<Incoming>>>,
}

/// Ends the connection when dropped, also if it was never served.
struct Open(Arc<Conn>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// A connection that was let in, for `Hub::serve`.
pub struct Admitted {
    conn: Open,
    outbox: Receiver<Vec<u8>>,
}

impl Hub {
    /// Requests arrive on the returned receiver.
    pub fn new() -> (Hub, Receiver<Incoming>) {
        let (tx, rx) = mpsc::sync_channel(MAX_OPEN);
        let hub = Hub {
            conns: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(0),
            inbox: Mutex::new(Some(tx)),
        };
        (hub, rx)
    }

    /// Lets a connection in, unless too many wait to say hello.
    pub fn admit(&self, stream: Box<dyn Stream>) -> Option<Admitted> {
        let mut conns = self.conns.lock().unwrap();
        conns.retain(|c| c.alive());
        let waiting = conns.iter().filter(|c| !c.said_hello()).count();
        if waiting >= MAX_PENDING {
            tracing::warn!("too many clients are waiting to say hello");
            return None;
        }
        let (tx, outbox) = mpsc::sync_channel(OUTBOX_LINES);
        let conn = Arc::new(Conn {
            id: self.next_id.fetch_add(1, Ordering::SeqCst) + 1,
            stream,
            started: Instant::now(),
            outbox: Mutex::new(Some(tx)),
            dead: AtomicBool::new(false),
            hello: AtomicBool::new(false),
            follows: AtomicBool::new(false),
            in_progress: AtomicBool::new(false),
        });
        conns.push(conn.clone());
        Some(Admitted {
            conn: Open(conn),
            outbox,
        })
    }

    /// Works for one connection until it ends. `trusted` is asked once, when
    /// something was read: who is really on the other end.
    pub fn serve(&self, admitted: Admitted, trusted: impl FnOnce() -> bool) {
        let conn = admitted.conn.0.clone();
        let inbox = self.inbox.lock().unwrap().clone();
        if let Some(inbox) = inbox {
            serve_connection(self, admitted, &inbox, trusted);
        }
        conn.kill();
        self.conns
            .lock()
            .unwrap()
            .retain(|c| !Arc::ptr_eq(c, &conn));
    }

    /// Ends every connection. Nothing more arrives afterwards.
    pub fn close(&self) {
        self.inbox.lock().unwrap().take();
        for conn in self.conns.lock().unwrap().iter() {
            conn.kill();
        }
    }

    /// Sends to every client that has said hello. A client that does not keep
    /// up is disconnected instead of waited for.
    pub fn push(&self, push: &Push) {
        let line = encode_push(push);
        for conn in self.conns.lock().unwrap().iter() {
            if conn.said_hello() {
                conn.send(line.clone());
            }
        }
    }

    /// Clients that have said hello.
    pub fn connections(&self) -> usize {
        let conns = self.conns.lock().unwrap();
        conns.iter().filter(|c| c.alive() && c.said_hello()).count()
    }

    /// Settings windows: clients that have asked for the state. A second
    /// copy of the app asking to open a window is not one.
    pub fn windows(&self) -> usize {
        let conns = self.conns.lock().unwrap();
        let follows = |c: &&Arc<Conn>| c.follows.load(Ordering::SeqCst);
        conns
            .iter()
            .filter(|c| c.alive() && c.said_hello())
            .filter(follows)
            .count()
    }
}

fn serve_connection(
    hub: &Hub,
    admitted: Admitted,
    inbox: &SyncSender<Incoming>,
    trusted: impl FnOnce() -> bool,
) {
    let Admitted { conn: open, outbox } = admitted;
    let conn = open.0.clone();
    let writer = {
        let conn = conn.clone();
        std::thread::Builder::new()
            .name("channel-writer".into())
            .spawn(move || {
                while let Ok(line) = outbox.recv() {
                    if !conn.alive() {
                        break;
                    }
                    if conn.stream.write_all(&line, WRITE_WITHIN).is_err() {
                        conn.kill();
                        break;
                    }
                }
            })
    };
    let Ok(writer) = writer else {
        tracing::error!("channel writer thread failed");
        return;
    };
    if read_requests(hub, &conn, inbox, trusted) == Flow::Close {
        // The refusal that was queued is written first.
        conn.close_after_queue();
    } else {
        conn.kill();
    }
    let _ = writer.join();
}

/// `Close` when the client was refused with an answer.
fn read_requests(
    hub: &Hub,
    conn: &Arc<Conn>,
    inbox: &SyncSender<Incoming>,
    trusted: impl FnOnce() -> bool,
) -> Flow {
    let mut splitter = LineSplitter::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut lines = Vec::new();
    let mut trusted = Some(trusted);
    loop {
        // Until it has said hello, a client has a fixed time in all, however
        // slowly it sends.
        let within = if conn.said_hello() {
            None
        } else {
            let left = HELLO_WITHIN.saturating_sub(conn.started.elapsed());
            if left.is_zero() {
                tracing::warn!("a client did not say hello in time");
                return Flow::Go;
            }
            Some(left)
        };
        match conn.stream.read(&mut buf, within) {
            Ok(0) | Err(_) => return Flow::Go,
            Ok(n) => splitter.feed(&buf[..n], &mut lines),
        }
        if trusted.take().is_some_and(|trusted| !trusted()) {
            tracing::warn!("a client that may not use the channel was refused");
            return Flow::Go;
        }
        for line in lines.drain(..) {
            if !conn.alive() {
                return Flow::Go;
            }
            if handle_line(hub, conn, inbox, line) == Flow::Close {
                return Flow::Close;
            }
        }
    }
}

#[derive(PartialEq, Eq)]
enum Flow {
    Go,
    Close,
}

/// Counts the connection among those that have said hello, unless that is
/// too many already.
fn accept_hello(shared: &Hub, conn: &Arc<Conn>) -> bool {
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

fn handle_line(shared: &Hub, conn: &Arc<Conn>, inbox: &SyncSender<Incoming>, line: Line) -> Flow {
    let decoded = match line {
        Line::TooLong => Err(RequestError {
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
