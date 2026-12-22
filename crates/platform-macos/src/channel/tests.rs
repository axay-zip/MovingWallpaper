//! Run on any Unix. The rules of the talk have more tests over the pipe.

use std::collections::BTreeMap;
use std::sync::Mutex;

use engine::{Limits, Settings};
use protocol::link::{MAX_CONNECTIONS, MAX_PENDING};
use protocol::{ErrorCode, Reply, Request, State, Usage, VERSION, encode_request};

use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// A folder of its own, as short as a socket's name has to be.
struct Place(tempfile::TempDir);

impl Place {
    fn new() -> Place {
        let folder = tempfile::Builder::new()
            .prefix("mw")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        Place(folder)
    }

    fn socket(&self) -> PathBuf {
        self.0.path().join("a.sock")
    }
}

fn state(problems: u64) -> State {
    State {
        system: Default::default(),
        settings: Settings::default(),
        displays: vec![],
        usage: Usage {
            ram: 1,
            graphics: 2,
            cpu: 0.0,
        },
        limits: Limits {
            ram_total: 1,
            ram_free: 1,
            graphics_total: None,
            graphics_free: None,
            shared_memory: true,
            max_size: None,
        },
        paused: BTreeMap::new(),
        problems: (0..problems).map(|i| (i, "x".repeat(300))).collect(),
        thumbnails: BTreeMap::new(),
        still_note: None,
        updated_from: None,
        taskbar: protocol::TaskbarState::default(),
    }
}

/// Answers like a small core until its server is dropped.
struct Core {
    server: Option<Server>,
    seen: Arc<Mutex<Vec<Request>>>,
    thread: Option<JoinHandle<()>>,
}

impl Core {
    fn start(path: &Path) -> Core {
        let (server, rx) = Server::start(path).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let thread = std::thread::spawn(move || {
            while let Ok(item) = rx.recv() {
                log.lock().unwrap().push(item.request.clone());
                item.responder.reply(match item.request {
                    Request::GetState => Reply::State(Box::new(state(0))),
                    _ => Reply::Done,
                });
            }
        });
        Core {
            server: Some(server),
            seen,
            thread: Some(thread),
        }
    }

    fn server(&self) -> &Server {
        self.server.as_ref().unwrap()
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.server = None;
        // Ends because nothing can arrive any more.
        self.thread.take().unwrap().join().unwrap();
    }
}

fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < 5 * SECOND {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("did not happen: {what}");
}

/// Until the end of the stream. False if that does not come in time.
fn ends(stream: &SocketStream, within: Duration) -> bool {
    let start = Instant::now();
    let mut buf = [0; 8192];
    while start.elapsed() < within {
        match stream.read(&mut buf, Some(SECOND / 10)) {
            Ok(0) => return true,
            Err(e) if e.kind() != io::ErrorKind::TimedOut => return true,
            _ => {}
        }
    }
    false
}

#[test]
fn requests_replies_and_pushes_arrive() {
    let place = Place::new();
    let core = Core::start(&place.socket());
    let (client, pushes) = connect(&place.socket(), 5 * SECOND).unwrap();
    let reply = client.request(Request::GetState, 5 * SECOND).unwrap();
    assert_eq!(reply, Reply::State(Box::new(state(0))));
    let done = client.request(Request::Pause(true), 5 * SECOND).unwrap();
    assert_eq!(done, Reply::Done);
    let seen = core.seen.lock().unwrap().clone();
    assert_eq!(seen, [Request::GetState, Request::Pause(true)]);
    assert_eq!(
        (core.server().connections(), core.server().windows()),
        (1, 1)
    );
    // Longer than a socket takes at once.
    let push = Push::State(Box::new(state(2000)));
    core.server().push(&push);
    assert_eq!(pushes.recv_timeout(5 * SECOND).unwrap(), push);
}

#[test]
fn only_this_user_can_reach_it() {
    let place = Place::new();
    let _core = Core::start(&place.socket());
    let mode = fs::metadata(place.socket()).unwrap().mode();
    assert_eq!(mode & 0o777, 0o600);
    let stream = open(&place.socket(), SECOND).unwrap();
    assert_eq!(user_of(&stream.socket).unwrap(), me());
}

#[test]
fn a_folder_that_others_can_open_is_refused() {
    let place = Place::new();
    fs::set_permissions(place.0.path(), Permissions::from_mode(0o755)).unwrap();
    let e = Server::start(&place.socket()).err().unwrap();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    let e = connect(&place.socket(), SECOND).err().unwrap();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn a_second_core_cannot_take_the_name() {
    let place = Place::new();
    let core = Core::start(&place.socket());
    let e = Server::start(&place.socket()).err().unwrap();
    assert_eq!(e.kind(), io::ErrorKind::AddrInUse);
    // The first one is not disturbed.
    assert!(connect(&place.socket(), 5 * SECOND).is_ok());
    drop(core);
    assert!(!place.socket().exists());
    Core::start(&place.socket());
}

#[test]
fn a_socket_left_behind_does_not_matter() {
    let place = Place::new();
    drop(UnixListener::bind(place.socket()).unwrap());
    assert!(place.socket().exists());
    let e = connect(&place.socket(), SECOND / 5).err().unwrap();
    assert_eq!(e.kind(), io::ErrorKind::TimedOut);
    let _core = Core::start(&place.socket());
    assert!(connect(&place.socket(), 5 * SECOND).is_ok());
}

#[test]
fn no_core_is_a_timeout_not_a_hang() {
    let place = Place::new();
    let start = Instant::now();
    let e = connect(&place.socket(), SECOND / 4).err().unwrap();
    assert_eq!(e.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() < 2 * SECOND);
}

#[test]
fn a_fifth_window_is_refused_with_a_reason() {
    let place = Place::new();
    let core = Core::start(&place.socket());
    let mut windows: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| connect(&place.socket(), 5 * SECOND).unwrap())
        .collect();
    let e = connect(&place.socket(), 3 * SECOND).err().unwrap();
    let code = ErrorCode::TooManyConnections.as_str();
    assert!(e.to_string().contains(code), "{e}");
    windows.pop();
    eventually("a place is free", || {
        core.server().connections() < MAX_CONNECTIONS
    });
    assert!(connect(&place.socket(), 5 * SECOND).is_ok());
}

#[test]
fn silent_clients_are_closed_and_do_not_block_others() {
    let place = Place::new();
    let _core = Core::start(&place.socket());
    let start = Instant::now();
    let silent: Vec<_> = (0..MAX_PENDING)
        .map(|_| open(&place.socket(), SECOND).unwrap())
        .collect();
    for stream in &silent {
        assert!(ends(stream, 6 * SECOND));
    }
    assert!(start.elapsed() > 2 * SECOND);
    assert!(connect(&place.socket(), 5 * SECOND).is_ok());
}

#[test]
fn a_client_that_does_not_read_is_dropped_and_nothing_waits() {
    let place = Place::new();
    let core = Core::start(&place.socket());
    let stuck = open(&place.socket(), SECOND).unwrap();
    let hello = encode_request(1, &Request::Hello { version: VERSION });
    stuck.write_all(&hello, SECOND).unwrap();
    let (good, _pushes) = connect(&place.socket(), 5 * SECOND).unwrap();
    eventually("both are there", || core.server().connections() == 2);
    let push = Push::State(Box::new(state(60)));
    let mut slowest = Duration::ZERO;
    for _ in 0..400 {
        let start = Instant::now();
        core.server().push(&push);
        slowest = slowest.max(start.elapsed());
        // The good one needs a moment to read each.
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(slowest < SECOND / 2, "a push waited: {slowest:?}");
    eventually("the stuck one is dropped", || {
        core.server().connections() == 1
    });
    let done = good.request(Request::Pause(true), 5 * SECOND).unwrap();
    assert_eq!(done, Reply::Done);
}

#[test]
fn stopping_the_core_ends_everything_quickly() {
    let place = Place::new();
    let core = Core::start(&place.socket());
    let (client, pushes) = connect(&place.socket(), 5 * SECOND).unwrap();
    let silent = open(&place.socket(), SECOND).unwrap();
    let start = Instant::now();
    drop(core);
    assert!(start.elapsed() < SECOND, "took {:?}", start.elapsed());
    assert!(ends(&silent, SECOND));
    assert!(client.request(Request::GetState, SECOND).is_err());
    assert!(pushes.recv_timeout(SECOND).is_err());
}

#[test]
fn clients_that_come_and_go_do_no_harm() {
    let place = Place::new();
    let core = Core::start(&place.socket());
    for _ in 0..200 {
        let _ = UnixStream::connect(place.socket());
    }
    eventually("there is room again", || {
        connect(&place.socket(), SECOND).is_ok()
    });
    assert!(core.server().is_running());
}
