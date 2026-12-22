//! The settings window's end.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Stream, WRITE_WITHIN};
use crate::{
    ErrorCode, Line, LineSplitter, MAX_LINE, Message, Push, Reply, Request, VERSION,
    decode_message, encode_request,
};

/// Pushes kept for a window that does not collect them.
pub const PUSH_QUEUE: usize = 64;

#[derive(Debug)]
pub enum ClientError {
    /// No answer in time. The connection is still usable.
    Timeout,
    /// The core closed the connection.
    Disconnected,
    Io(io::Error),
}

/// Pushes received and not yet taken. When it is full the oldest state goes
/// first, because a newer one replaces it.
struct PushQueue {
    state: Mutex<PushState>,
    ready: Condvar,
}

struct PushState {
    items: VecDeque<Push>,
    closed: bool,
}

impl PushQueue {
    fn put(&self, push: Push) {
        let mut state = self.state.lock().unwrap();
        if state.items.len() >= PUSH_QUEUE {
            let old = state.items.iter().position(|p| matches!(p, Push::State(_)));
            match old {
                Some(i) => state.items.remove(i),
                None => state.items.pop_front(),
            };
        }
        state.items.push_back(push);
        self.ready.notify_one();
    }

    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.ready.notify_all();
    }
}

/// Where pushes of the core arrive.
pub struct PushReceiver(Arc<PushQueue>);

impl PushReceiver {
    /// `Disconnected` once the connection has ended and everything is taken.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Push, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut state = self.0.state.lock().unwrap();
        loop {
            if let Some(push) = state.items.pop_front() {
                return Ok(push);
            }
            if state.closed {
                return Err(RecvTimeoutError::Disconnected);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            state = self.0.ready.wait_timeout(state, left).unwrap().0;
        }
    }

    pub fn try_recv(&self) -> Result<Push, TryRecvError> {
        let mut state = self.0.state.lock().unwrap();
        match state.items.pop_front() {
            Some(push) => Ok(push),
            None if state.closed => Err(TryRecvError::Disconnected),
            None => Err(TryRecvError::Empty),
        }
    }
}

struct Shared {
    stream: Box<dyn Stream>,
    waiting: Mutex<Waiting>,
    /// What the core said when it turned us away.
    refusal: Mutex<Option<String>>,
}

#[derive(Default)]
struct Waiting {
    replies: HashMap<u64, Sender<Reply>>,
    closed: bool,
}

/// The window's end.
pub struct Client {
    shared: Arc<Shared>,
    /// One request at a time: the core takes one per connection.
    one_at_a_time: Mutex<()>,
    next_id: AtomicU64,
    reader: Option<JoinHandle<()>>,
}

impl Client {
    /// Says hello over a connection that was checked. Pushes arrive on the
    /// returned receiver, which ends when the connection does.
    pub fn hello(stream: Box<dyn Stream>, within: Duration) -> io::Result<(Client, PushReceiver)> {
        let (client, pushes) = Client::over(stream)?;
        let failure = match client.request(Request::Hello { version: VERSION }, within) {
            Ok(Reply::Done) => return Ok((client, pushes)),
            Ok(Reply::Error { code, message }) => format!("{}: {message}", code.as_str()),
            Ok(_) => "The core answered something unexpected.".to_string(),
            Err(ClientError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
            Err(ClientError::Io(e)) => e.to_string(),
            Err(ClientError::Disconnected) => "The core closed the connection.".to_string(),
        };
        // Dropping the client ends its reader, so a refusal that arrived just
        // before the end of the stream has been read by now.
        let shared = client.shared.clone();
        drop(client);
        let refusal = shared.refusal.lock().unwrap().clone();
        Err(io::Error::other(refusal.unwrap_or(failure)))
    }

    fn over(stream: Box<dyn Stream>) -> io::Result<(Client, PushReceiver)> {
        let shared = Arc::new(Shared {
            stream,
            waiting: Mutex::new(Waiting::default()),
            refusal: Mutex::new(None),
        });
        let queue = Arc::new(PushQueue {
            state: Mutex::new(PushState {
                items: VecDeque::new(),
                closed: false,
            }),
            ready: Condvar::new(),
        });
        let (reading, filling) = (shared.clone(), queue.clone());
        let reader = std::thread::Builder::new()
            .name("channel-client".into())
            .spawn(move || client_reader(reading, filling))?;
        Ok((
            Client {
                shared,
                one_at_a_time: Mutex::new(()),
                next_id: AtomicU64::new(0),
                reader: Some(reader),
            },
            PushReceiver(queue),
        ))
    }

    pub fn request(&self, request: Request, timeout: Duration) -> Result<Reply, ClientError> {
        let _turn = self.one_at_a_time.lock().unwrap();
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let line = encode_request(id, &request);
        if line.len() > MAX_LINE + 1 {
            return Err(ClientError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The request is too long.",
            )));
        }
        let (tx, rx) = mpsc::channel();
        {
            let mut waiting = self.shared.waiting.lock().unwrap();
            if waiting.closed {
                return Err(ClientError::Disconnected);
            }
            waiting.replies.insert(id, tx);
        }
        let sent = self.shared.stream.write_all(&line, WRITE_WITHIN);
        if let Err(e) = sent {
            self.shared.waiting.lock().unwrap().replies.remove(&id);
            // A half-written line would break the stream for good.
            self.shared.stream.stop();
            return Err(if self.shared.stream.gone(&e) {
                ClientError::Disconnected
            } else {
                ClientError::Io(e)
            });
        }
        match rx.recv_timeout(timeout) {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => {
                self.shared.waiting.lock().unwrap().replies.remove(&id);
                Err(ClientError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(ClientError::Disconnected),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shared.stream.stop();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn client_reader(shared: Arc<Shared>, pushes: Arc<PushQueue>) {
    let mut splitter = LineSplitter::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut lines = Vec::new();
    loop {
        match shared.stream.read(&mut buf, None) {
            Ok(0) | Err(_) => break,
            Ok(n) => splitter.feed(&buf[..n], &mut lines),
        }
        for line in lines.drain(..) {
            let Line::Complete(bytes) = line else {
                tracing::warn!("a line from the core was too long and was skipped");
                continue;
            };
            deliver(&shared, &pushes, &bytes);
        }
    }
    let mut waiting = shared.waiting.lock().unwrap();
    waiting.closed = true;
    waiting.replies.clear();
    pushes.close();
}

fn deliver(shared: &Shared, pushes: &PushQueue, bytes: &[u8]) {
    let waiter = |id: u64| shared.waiting.lock().unwrap().replies.remove(&id);
    match decode_message(bytes) {
        Ok(Message::Push(push)) => pushes.put(push),
        Ok(Message::Reply { id: 0, reply }) => {
            if let Reply::Error { code, message } = reply {
                *shared.refusal.lock().unwrap() = Some(format!("{}: {message}", code.as_str()));
            }
        }
        Ok(Message::Reply { id, reply }) => {
            if let Some(waiter) = waiter(id) {
                let _ = waiter.send(reply);
            }
        }
        Err(e) => {
            tracing::warn!("unreadable line from the core: {}", e.message);
            // The caller need not wait for its timeout.
            if let Some(waiter) = e.id.and_then(waiter) {
                let reply =
                    Reply::error(ErrorCode::Internal, "The core's reply could not be read.");
                let _ = waiter.send(reply);
            }
        }
    }
}
