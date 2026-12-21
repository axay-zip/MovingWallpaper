//! Tests of the pipe, including the hostile ones.

use super::client::*;
use super::server::*;
use super::win::*;
use super::*;
use engine::Limits;
use engine::Settings;
use protocol::{
    ErrorCode, Line, LineSplitter, MAX_LINE, State, Usage, VERSION, decode_message, encode_request,
};
use protocol::{Push, Reply, Request};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::core::HSTRING;

const SECOND: Duration = Duration::from_secs(1);

/// This program, which plays the core in these tests.
fn me() -> std::path::PathBuf {
    std::env::current_exe().unwrap()
}

fn test_name() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    pipe_name(&format!("mw-test-{}-{n}", std::process::id())).unwrap()
}

fn state_with(problems: usize) -> State {
    State {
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
            shared_memory: false,
            max_size: None,
        },
        paused: BTreeMap::new(),
        problems: (0..problems as u64).map(|i| (i, "x".repeat(300))).collect(),
        thumbnails: BTreeMap::new(),
        still_note: None,
        updated_from: None,
        taskbar: protocol::TaskbarState::default(),
    }
}

/// Answers like a small core: state for `GetState`, `Done` for the rest.
struct Core {
    server: Option<Server>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    seen: Arc<Mutex<Vec<(u64, Request)>>>,
}

impl Core {
    fn start(name: &str) -> Core {
        let (server, rx) = Server::start(name).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (s, log) = (stop.clone(), seen.clone());
        let thread = std::thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                let Ok(item) = rx.recv_timeout(Duration::from_millis(20)) else {
                    continue;
                };
                log.lock().unwrap().push((item.conn, item.request.clone()));
                let reply = match item.request {
                    Request::GetState => Reply::State(Box::new(state_with(0))),
                    _ => Reply::Done,
                };
                item.responder.reply(reply);
            }
        });
        Core {
            server: Some(server),
            stop,
            thread: Some(thread),
            seen,
        }
    }
    fn server(&self) -> &Server {
        self.server.as_ref().unwrap()
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.server = None;
    }
}

/// Talks to the server without `Client`, to send what `Client` never would.
struct Raw {
    pipe: Handle,
    stop: Handle,
    read: Io,
    write: Io,
    splitter: LineSplitter,
    lines: VecDeque<Vec<u8>>,
}

impl Raw {
    fn open(name: &str) -> Raw {
        Raw {
            pipe: open_client(name, Duration::from_secs(5), &me()).unwrap(),
            stop: new_event().unwrap(),
            read: Io::new().unwrap(),
            write: Io::new().unwrap(),
            splitter: LineSplitter::new(),
            lines: VecDeque::new(),
        }
    }
    fn send(&self, bytes: &[u8]) {
        self.write
            .write_all(self.pipe.0, bytes, self.stop.0, 5000)
            .unwrap();
    }
    fn send_request(&self, id: u64, request: &Request) {
        self.send(&encode_request(id, request));
    }
    /// None at the end of the stream or when nothing comes in time.
    fn next(&mut self, ms: u32) -> Option<Vec<u8>> {
        loop {
            if let Some(line) = self.lines.pop_front() {
                return Some(line);
            }
            let mut buf = [0u8; 8192];
            let n = self
                .read
                .read(self.pipe.0, &mut buf, self.stop.0, ms)
                .ok()?;
            if n == 0 {
                return None;
            }
            let mut out = Vec::new();
            self.splitter.feed(&buf[..n], &mut out);
            for line in out {
                if let Line::Complete(l) = line {
                    self.lines.push_back(l);
                }
            }
        }
    }
    fn reply(&mut self) -> (u64, Reply) {
        let line = self.next(5000).expect("a reply");
        match decode_message(&line).unwrap() {
            protocol::Message::Reply { id, reply } => (id, reply),
            other => panic!("expected a reply, got {other:?}"),
        }
    }
    fn error_code(&mut self) -> (u64, ErrorCode) {
        match self.reply() {
            (id, Reply::Error { code, .. }) => (id, code),
            other => panic!("expected an error, got {other:?}"),
        }
    }
    fn hello(&mut self) {
        self.send_request(1, &Request::Hello { version: VERSION });
        assert_eq!(self.reply(), (1, Reply::Done));
    }
    fn ends_within(&mut self, ms: u64) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            let mut buf = [0u8; 8192];
            match self.read.read(self.pipe.0, &mut buf, self.stop.0, 100) {
                Ok(0) => return true,
                Err(e) if e.kind() != io::ErrorKind::TimedOut => return true,
                _ => {}
            }
        }
        false
    }
}

fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("did not happen: {what}");
}

#[test]
fn the_name_holds_the_users_sid() {
    let sid = current_user_sid().unwrap();
    let text = sid_to_string(&sid).unwrap();
    assert!(text.starts_with("S-1-5-"), "{text}");
    let name = pipe_name("mw-x").unwrap();
    assert_eq!(name, format!(r"\\.\pipe\mw-x-{text}"));
}

#[test]
fn request_and_reply_find_each_other() {
    let name = test_name();
    let core = Core::start(&name);
    let (client, _pushes) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let reply = client.request(Request::GetState, 5 * SECOND).unwrap();
    assert_eq!(reply, Reply::State(Box::new(state_with(0))));
    assert_eq!(
        client.request(Request::Pause(true), 5 * SECOND).unwrap(),
        Reply::Done
    );
    let seen = core.seen.lock().unwrap().clone();
    let kinds: Vec<_> = seen.into_iter().map(|(_, r)| r).collect();
    // Hello is answered by the server itself and never reaches the core.
    assert_eq!(kinds, vec![Request::GetState, Request::Pause(true)]);
}

#[test]
fn requests_from_many_threads_get_their_own_replies() {
    let name = test_name();
    let _core = Core::start(&name);
    let (client, _pushes) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let client = Arc::new(client);
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let c = client.clone();
            std::thread::spawn(move || {
                for _ in 0..20 {
                    let (req, want) = if i % 2 == 0 {
                        (Request::GetState, Reply::State(Box::new(state_with(0))))
                    } else {
                        (Request::Remove(i), Reply::Done)
                    };
                    assert_eq!(c.request(req, 5 * SECOND).unwrap(), want);
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
}

#[test]
fn wrong_version_is_refused() {
    let name = test_name();
    let _core = Core::start(&name);
    let mut raw = Raw::open(&name);
    raw.send_request(
        4,
        &Request::Hello {
            version: VERSION + 1,
        },
    );
    assert_eq!(raw.error_code(), (4, ErrorCode::Version));
    // The connection is still there, and still needs a proper Hello.
    raw.send_request(5, &Request::GetState);
    assert_eq!(raw.error_code(), (5, ErrorCode::HelloFirst));
    raw.hello();
}

#[test]
fn nothing_works_before_hello() {
    let name = test_name();
    let core = Core::start(&name);
    let mut raw = Raw::open(&name);
    raw.send_request(1, &Request::Quit);
    assert_eq!(raw.error_code(), (1, ErrorCode::HelloFirst));
    raw.hello();
    raw.send_request(2, &Request::GetState);
    assert!(matches!(raw.reply(), (2, Reply::State(_))));
    // The early Quit never reached the core.
    assert!(
        core.seen
            .lock()
            .unwrap()
            .iter()
            .all(|(_, r)| *r != Request::Quit)
    );
}

#[test]
fn no_server_is_a_timeout_not_a_hang() {
    // The client side of the version check: a server that is not there at
    // all is a timeout, not a hang.
    let name = test_name();
    let start = Instant::now();
    let err = Client::connect(&name, Duration::from_millis(300), &me())
        .err()
        .unwrap();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() < 3 * SECOND);
}

#[test]
fn unknown_request_is_an_error_not_a_crash() {
    let name = test_name();
    let _core = Core::start(&name);
    let mut raw = Raw::open(&name);
    raw.hello();
    raw.send(b"{\"id\":9,\"type\":\"format_disk\"}\n");
    assert_eq!(raw.error_code(), (9, ErrorCode::UnknownRequest));
    raw.send_request(10, &Request::GetState);
    assert_eq!(raw.reply().0, 10);
}

#[test]
fn rubbish_then_valid_still_works() {
    let name = test_name();
    let core = Core::start(&name);
    let mut raw = Raw::open(&name);
    raw.hello();
    raw.send(b"{not json\n");
    assert_eq!(raw.error_code(), (0, ErrorCode::BadJson));
    raw.send(b"\xff\xfe\n");
    assert_eq!(raw.error_code(), (0, ErrorCode::BadJson));
    raw.send(b"[1]\n");
    assert_eq!(raw.error_code(), (0, ErrorCode::BadRequest));
    raw.send(b"{\"id\":3,\"type\":\"set_settings\",\"data\":{\"theem\":1}}\n");
    assert_eq!(raw.error_code(), (3, ErrorCode::BadRequest));
    // A line over 1 MiB, sent in pieces, then a good request behind it.
    let junk = vec![b'z'; 64 * 1024];
    for _ in 0..(MAX_LINE / junk.len() + 2) {
        raw.send(&junk);
    }
    raw.send(b"\n");
    assert_eq!(raw.error_code(), (0, ErrorCode::TooLong));
    raw.send_request(11, &Request::GetState);
    assert!(matches!(raw.reply(), (11, Reply::State(_))));
    assert_eq!(core.seen.lock().unwrap().len(), 1);
    // Playback-side state is untouched: a second connection is fine too.
    let (client, _p) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    assert_eq!(
        client.request(Request::Pause(false), 5 * SECOND).unwrap(),
        Reply::Done
    );
}

#[test]
fn pushes_reach_every_connection_that_said_hello() {
    let name = test_name();
    let core = Core::start(&name);
    let (_a, pa) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let (_b, pb) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let mut silent = Raw::open(&name);
    let push = Push::OptimizeProgress { id: 3, percent: 50 };
    eventually("two connections", || core.server().connections() == 2);
    core.server().push(&push);
    assert_eq!(pa.recv_timeout(5 * SECOND).unwrap(), push);
    assert_eq!(pb.recv_timeout(5 * SECOND).unwrap(), push);
    assert!(silent.next(300).is_none());
}

#[test]
fn a_client_that_does_not_read_is_disconnected_and_nothing_waits() {
    let name = test_name();
    let core = Core::start(&name);
    let mut stuck = Raw::open(&name);
    stuck.hello();
    let (good, pushes) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    eventually("two connections", || core.server().connections() == 2);
    let push = Push::State(Box::new(state_with(60)));
    // Each push is timed alone: a push that waits for the stuck client takes
    // up to the write timeout (2 s) in one call, while a busy test run only
    // makes all of them a little slower.
    let mut slowest = Duration::ZERO;
    for _ in 0..400 {
        let start = Instant::now();
        core.server().push(&push);
        slowest = slowest.max(start.elapsed());
    }
    assert!(slowest < SECOND / 2, "a push waited: {slowest:?}");
    eventually("the stuck client is dropped", || {
        core.server().connections() == 1
    });
    // The reader of the pipe sees the end of the stream.
    assert!(stuck.ends_within(3000));
    // The healthy client carries on.
    assert_eq!(
        good.request(Request::Pause(true), 5 * SECOND).unwrap(),
        Reply::Done
    );
    assert!(pushes.try_recv().is_ok() || pushes.recv_timeout(SECOND).is_ok());
}

#[test]
fn a_fifth_connection_is_refused() {
    let name = test_name();
    let core = Core::start(&name);
    let mut clients = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        clients.push(Client::connect(&name, 5 * SECOND, &me()).unwrap());
    }
    eventually("four connections", || {
        core.server().connections() == MAX_CONNECTIONS
    });
    let err = Client::connect(&name, 3 * SECOND, &me())
        .err()
        .expect("refused");
    assert!(
        err.to_string()
            .contains(ErrorCode::TooManyConnections.as_str()),
        "{err}"
    );
    assert_eq!(core.server().connections(), MAX_CONNECTIONS);
    // A place frees up when one leaves.
    clients.pop();
    eventually("three connections", || core.server().connections() == 3);
    let again = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    assert_eq!(
        again.0.request(Request::Pause(true), 5 * SECOND).unwrap(),
        Reply::Done
    );
}

#[test]
fn dropping_the_server_closes_everything_within_a_second() {
    let name = test_name();
    let core = Core::start(&name);
    let (client, _p) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let mut raw = Raw::open(&name);
    raw.hello();
    let (_c, _p2) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    eventually("three connections", || core.server().connections() == 3);
    let start = Instant::now();
    drop(core);
    assert!(start.elapsed() < SECOND, "took {:?}", start.elapsed());
    assert!(raw.ends_within(1000));
    assert!(client.request(Request::GetState, SECOND).is_err());
    // The name is free again.
    let (server, _rx) = Server::start(&name).unwrap();
    drop(server);
}

#[test]
fn a_late_answer_is_ignored_and_the_connection_stays_usable() {
    let name = test_name();
    let (server, rx) = Server::start(&name).unwrap();
    let (client, _p) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let err = client
        .request(Request::GetState, Duration::from_millis(200))
        .unwrap_err();
    assert!(matches!(err, ClientError::Timeout), "{err:?}");
    let late = rx.recv_timeout(SECOND).unwrap();
    assert!(late.responder.reply(Reply::Done));
    let answerer = std::thread::spawn(move || {
        let item = rx.recv_timeout(5 * SECOND).unwrap();
        item.responder.reply(Reply::Done);
        rx
    });
    assert_eq!(
        client.request(Request::Pause(true), 5 * SECOND).unwrap(),
        Reply::Done
    );
    let _rx = answerer.join().unwrap();
    drop(server);
}

#[test]
fn a_second_server_cannot_take_the_name() {
    let name = test_name();
    let first = Server::start(&name).unwrap();
    assert!(Server::start(&name).is_err());
    drop(first);
}

#[test]
fn a_program_that_got_the_name_first_is_noticed() {
    let name = test_name();
    let squatter = unsafe {
        windows::Win32::System::Pipes::CreateNamedPipeW(
            &HSTRING::from(name.as_str()),
            FILE_FLAGS_AND_ATTRIBUTES(3), // duplex
            windows::Win32::System::Pipes::PIPE_TYPE_BYTE,
            255,
            4096,
            4096,
            0,
            None,
        )
    };
    assert!(!squatter.is_invalid());
    let squatter = Handle(squatter);
    assert!(Server::start(&name).is_err());
    drop(squatter);
    assert!(Server::start(&name).is_ok());
}

/// Access entries of the pipe's access list, seen through a client handle.
fn access_list(pipe: HANDLE) -> Vec<(u8, Vec<u8>, u32)> {
    let mut dacl = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    }
    .ok()
    .unwrap();
    assert!(!dacl.is_null(), "a missing list would allow everyone");
    let mut info = ACL_SIZE_INFORMATION::default();
    unsafe {
        GetAclInformation(
            dacl,
            &mut info as *mut _ as *mut _,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .unwrap();
    let mut entries = Vec::new();
    for i in 0..info.AceCount {
        let mut ace = std::ptr::null_mut();
        unsafe { GetAce(dacl, i, &mut ace) }.unwrap();
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        let sid = PSID(&allowed.SidStart as *const u32 as *mut _);
        let len = unsafe { GetLengthSid(sid) } as usize;
        let bytes = unsafe { std::slice::from_raw_parts(sid.0 as *const u8, len) }.to_vec();
        entries.push((header.AceType, bytes, allowed.Mask));
    }
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    entries
}

#[test]
fn the_access_list_names_only_this_user_and_the_system() {
    let name = test_name();
    let _core = Core::start(&name);
    let raw = Raw::open(&name);
    let entries = access_list(raw.pipe.0);
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(
        entries.iter().all(|(kind, _, _)| *kind == 0),
        "only allow entries"
    );
    let user = current_user_sid().unwrap();
    let system = system_sid().unwrap();
    assert!(entries.iter().any(|(_, s, _)| sid_equal(s, &user)));
    assert!(entries.iter().any(|(_, s, _)| sid_equal(s, &system)));
    // Only what a client needs: no right to make instances, none to change the list.
    for (_, _, mask) in &entries {
        assert_eq!(mask & FILE_APPEND_DATA.0, 0, "{mask:#x}");
        assert_eq!(
            mask & (WRITE_DAC.0 | WRITE_OWNER.0 | DELETE.0),
            0,
            "{mask:#x}"
        );
        assert_eq!(*mask, CLIENT_RIGHTS);
    }
}

#[test]
fn someone_who_is_not_this_user_cannot_open_the_pipe() {
    // No second account is made. A copy of our token that treats our own
    // user as "deny only" is what the system sees for anybody else with our
    // groups: only the access list can let it in.
    let name = test_name();
    let _core = Core::start(&name);
    let user = current_user_sid().unwrap();
    let shown = name.clone();
    let outcome = std::thread::spawn(move || unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token).unwrap();
        let token = Handle(token);
        let disable = [SID_AND_ATTRIBUTES {
            Sid: PSID(user.as_ptr() as *mut _),
            Attributes: 0,
        }];
        let mut restricted = HANDLE::default();
        CreateRestrictedToken(
            token.0,
            CREATE_RESTRICTED_TOKEN_FLAGS(0),
            Some(&disable),
            None,
            None,
            &mut restricted,
        )
        .unwrap();
        let restricted = Handle(restricted);
        ImpersonateLoggedOnUser(restricted.0).unwrap();
        let opened = CreateFileW(
            &HSTRING::from(shown.as_str()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        );
        let _ = RevertToSelf();
        match opened {
            Ok(h) => {
                drop(Handle(h));
                None
            }
            Err(e) => Some(e.code()),
        }
    })
    .join()
    .unwrap();
    assert_eq!(outcome, Some(ERROR_ACCESS_DENIED.to_hresult()));
    // The same user still gets in.
    assert!(open_client(&name, Duration::from_secs(5), &me()).is_ok());
}

#[test]
fn the_user_check_tells_other_accounts_apart() {
    let user = current_user_sid().unwrap();
    let system = system_sid().unwrap();
    assert!(sid_equal(&user, &user.clone()));
    assert!(!sid_equal(&user, &system));
    assert!(process_runs_as_current_user(std::process::id()));
    // The system process cannot be opened, which counts as "not us".
    assert!(!process_runs_as_current_user(4));
    assert!(!process_runs_as_current_user(0));
}

/// Run by the tests below in a second program.
#[test]
#[ignore = "started by another test"]
fn child_client() {
    let name = std::env::var("MW_PIPE_TEST_NAME").unwrap();
    let mode = std::env::var("MW_PIPE_TEST_MODE").unwrap();
    let (client, pushes) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    if mode == "vanish" {
        // Leave in the middle of a request, without saying goodbye.
        let _ = client.request(Request::GetState, Duration::from_millis(1));
        std::process::exit(0);
    }
    let reply = client.request(Request::GetState, 5 * SECOND).unwrap();
    assert!(matches!(reply, Reply::State(_)));
    let push = pushes.recv_timeout(5 * SECOND).unwrap();
    println!("CHILD-GOT {push:?}");
}

fn run_child(name: &str, mode: &str) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "pipe::tests::child_client",
        ])
        .env("MW_PIPE_TEST_NAME", name)
        .env("MW_PIPE_TEST_MODE", mode)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn another_program_can_talk_to_it() {
    let name = test_name();
    let core = Core::start(&name);
    let child = run_child(&name, "talk");
    eventually("the child is connected", || {
        core.seen
            .lock()
            .unwrap()
            .iter()
            .any(|(_, r)| *r == Request::GetState)
    });
    core.server().push(&Push::ShowPage("welcome".into()));
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("CHILD-GOT ShowPage(\"welcome\")"), "{text}");
}

#[test]
fn a_program_that_vanishes_does_not_disturb_the_server() {
    let name = test_name();
    let core = Core::start(&name);
    let mut child = run_child(&name, "vanish");
    assert!(child.wait().unwrap().success());
    eventually("its connection is gone", || {
        core.server().connections() == 0
    });
    let (client, _p) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    assert!(matches!(
        client.request(Request::GetState, 5 * SECOND).unwrap(),
        Reply::State(_)
    ));
}

// ---- hostile tests (fix round 1) ----------------------------------------

use windows::Win32::Security::CreateWellKnownSid;
use windows::Win32::Security::{
    DuplicateTokenEx, SID_AND_ATTRIBUTES, SecurityImpersonation, SetTokenInformation,
    TOKEN_ALL_ACCESS, TOKEN_MANDATORY_LABEL, TokenIntegrityLevel, TokenPrimary, WinLowLabelSid,
};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

/// This test program run again with low integrity, as a sandboxed program
/// would be. Made from a copy of our own token; no account is involved.
struct Low {
    process: Handle,
}

impl Low {
    fn start(mode: &str, name: &str) -> Low {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token).unwrap();
            let token = Handle(token);
            let mut dup = HANDLE::default();
            DuplicateTokenEx(
                token.0,
                TOKEN_ALL_ACCESS,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut dup,
            )
            .unwrap();
            let dup = Handle(dup);
            let mut len = 0u32;
            let _ = CreateWellKnownSid(WinLowLabelSid, None, None, &mut len);
            let mut sid = vec![0u8; len as usize];
            CreateWellKnownSid(
                WinLowLabelSid,
                None,
                Some(PSID(sid.as_mut_ptr().cast())),
                &mut len,
            )
            .unwrap();
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES {
                    Sid: PSID(sid.as_mut_ptr().cast()),
                    Attributes: 0x20,
                },
            };
            SetTokenInformation(
                dup.0,
                TokenIntegrityLevel,
                &label as *const _ as *const _,
                (size_of::<TOKEN_MANDATORY_LABEL>() + len as usize) as u32,
            )
            .unwrap();
            let exe = std::env::current_exe().unwrap();
            // Extra words after the test name match no test and are ignored
            // by the test runner; the child reads them itself.
            let line = format!(
                "\"{}\" --ignored --exact --nocapture pipe::tests::low_child mode={mode} name={name}",
                exe.display()
            );
            let mut command: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                dwFlags: STARTF_USESHOWWINDOW,
                wShowWindow: 0, // SW_HIDE
                ..Default::default()
            };
            let mut info = PROCESS_INFORMATION::default();
            CreateProcessAsUserW(
                Some(dup.0),
                PCWSTR::null(),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_NO_WINDOW,
                None,
                PCWSTR::null(),
                &startup,
                &mut info,
            )
            .unwrap();
            drop(Handle(info.hThread));
            Low {
                process: Handle(info.hProcess),
            }
        }
    }
}

impl Low {
    /// None while it runs.
    fn exit_code(&self) -> Option<u32> {
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process.0, &mut code) }.ok()?;
        (code != 259).then_some(code)
    }
}

impl Drop for Low {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process.0, 0);
            WaitForSingleObject(self.process.0, 3000);
        }
    }
}

/// Run by `Low::start`, with low integrity.
#[test]
#[ignore = "started by another test"]
fn low_child() {
    let arg = |key: &str| {
        std::env::args()
            .find_map(|a| a.strip_prefix(key).map(str::to_string))
            .unwrap()
    };
    let (mode, name) = (arg("mode="), arg("name="));
    let wide = HSTRING::from(name.as_str());
    let open = |access: u32| unsafe {
        CreateFileW(
            &wide,
            access,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let until = Instant::now() + Duration::from_secs(20);
    match mode.as_str() {
        "hold" => {
            // Read-only opens are all a low program can make.
            let mut held = Vec::new();
            while held.len() < 6 && Instant::now() < until {
                match open(GENERIC_READ.0) {
                    Ok(h) => held.push(Handle(h)),
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
            std::thread::sleep(Duration::from_secs(20));
        }
        "burst" => {
            while Instant::now() < until {
                if let Ok(h) = open(GENERIC_READ.0) {
                    drop(Handle(h));
                }
            }
        }
        "squat" => {
            let pipe = unsafe {
                CreateNamedPipeW(
                    &wide,
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_WAIT,
                    255,
                    4096,
                    4096,
                    0,
                    None,
                )
            };
            if pipe.is_invalid() {
                std::process::exit(io::Error::last_os_error().raw_os_error().unwrap_or(1));
            }
            let pipe = Handle(pipe);
            // Answers any first request with "done", like a core would.
            while Instant::now() < until {
                let _ = unsafe { ConnectNamedPipe(pipe.0, None) };
                let mut buf = [0u8; 4096];
                let mut n = 0u32;
                let _ = unsafe { ReadFile(pipe.0, Some(&mut buf), Some(&mut n), None) };
                let line = b"{\"id\":1,\"type\":\"done\"}\n";
                let _ = unsafe { WriteFile(pipe.0, Some(line), Some(&mut n), None) };
                let _ = unsafe { FlushFileBuffers(pipe.0) };
                let _ = unsafe { DisconnectNamedPipe(pipe.0) };
            }
        }
        other => panic!("unknown mode {other}"),
    }
}

fn wait_until_listed(name: &str) {
    let wide = HSTRING::from(name);
    for _ in 0..100 {
        if unsafe { WaitNamedPipeW(&wide, 50) }.as_bool() {
            return;
        }
    }
    panic!(
        "the other program never made the pipe: {}",
        io::Error::last_os_error()
    );
}

/// A stand-in core that answers the first connection with `line`, as if it
/// were another version.
fn fake_server(name: &str, line: &'static [u8]) -> JoinHandle<()> {
    let pipe = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_WAIT,
            1,
            4096,
            4096,
            0,
            None,
        )
    };
    let pipe = Handle(pipe);
    std::thread::spawn(move || {
        let pipe = pipe;
        let _ = unsafe { ConnectNamedPipe(pipe.0, None) };
        let mut buf = [0u8; 4096];
        let mut n = 0u32;
        let _ = unsafe { ReadFile(pipe.0, Some(&mut buf), Some(&mut n), None) };
        let _ = unsafe { WriteFile(pipe.0, Some(line), Some(&mut n), None) };
        std::thread::sleep(Duration::from_secs(3));
    })
}

#[test]
fn open_and_close_bursts_do_not_stop_the_server() {
    let name = test_name();
    let core = Core::start(&name);
    let low = Low::start("burst", &name);
    let stop = Arc::new(AtomicBool::new(false));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let (name, stop) = (name.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    if let Ok(h) = open_client(&name, Duration::from_millis(50), &me()) {
                        drop(h);
                    }
                }
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(1500));
    stop.store(true, Ordering::SeqCst);
    threads.into_iter().for_each(|t| t.join().unwrap());
    drop(low);
    std::thread::sleep(Duration::from_millis(300));
    let (client, _p) = Client::connect(&name, 3 * SECOND, &me()).expect("the server still serves");
    assert_eq!(
        client.request(Request::Pause(true), 3 * SECOND).unwrap(),
        Reply::Done
    );
    assert!(core.server().is_running());
}

#[test]
fn a_low_integrity_program_cannot_hold_slots() {
    let name = test_name();
    let core = Core::start(&name);
    let _low = Low::start("hold", &name);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(core.server().connections(), 0);
    let mut clients = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        clients.push(Client::connect(&name, 3 * SECOND, &me()).expect("a place is free"));
    }
}

#[test]
fn a_low_integrity_impostor_cannot_take_the_name_or_fool_the_client() {
    let name = test_name();
    let low = Low::start("squat", &name);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(low.exit_code(), None, "the other program stopped");
    wait_until_listed(&name);
    let e = Server::start(&name).err().expect("the name is taken");
    assert_eq!(e.kind(), io::ErrorKind::AddrInUse, "{e}");
    assert!(e.to_string().contains("pipe"), "{e}");
    let e = Client::connect(&name, 2 * SECOND, &me())
        .err()
        .expect("the client refuses it");
    assert!(e.to_string().contains("integrity"), "{e}");
}

#[test]
fn silent_clients_are_closed_after_three_seconds() {
    let name = test_name();
    let core = Core::start(&name);
    let started = Instant::now();
    let mut silent: Vec<Raw> = (0..6).map(|_| Raw::open(&name)).collect();
    // They do not keep a real client out.
    let (client, _p) = Client::connect(&name, 3 * SECOND, &me()).unwrap();
    assert_eq!(
        client.request(Request::Pause(true), 3 * SECOND).unwrap(),
        Reply::Done
    );
    for raw in &mut silent {
        assert!(raw.ends_within(5000), "a silent client was kept");
    }
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(2500) && took < Duration::from_millis(5000),
        "{took:?}"
    );
    eventually("only the real client is left", || {
        core.server().connections() == 1
    });
}

#[test]
fn a_client_that_sends_a_byte_a_second_is_closed_too() {
    let name = test_name();
    let _core = Core::start(&name);
    let mut raw = Raw::open(&name);
    let started = Instant::now();
    for _ in 0..3 {
        raw.send(b" ");
        std::thread::sleep(SECOND);
    }
    assert!(raw.ends_within(2500), "kept alive by a byte a second");
    assert!(started.elapsed() < Duration::from_millis(5500));
}

#[test]
fn a_program_of_the_same_user_cannot_add_an_instance() {
    let name = test_name();
    let _core = Core::start(&name);
    let extra = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name.as_str()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            None,
        )
    };
    let error = io::Error::last_os_error();
    let made = !extra.is_invalid();
    drop(Handle(extra));
    assert!(!made, "an extra instance was made");
    assert!(error.raw_os_error().is_some());
}

#[test]
fn a_server_of_another_version_is_reported_as_that() {
    let name = test_name();
    let line = b"{\"id\":1,\"type\":\"error\",\"data\":{\"code\":\"version\",\"message\":\"This program speaks version 7.\"}}\n";
    let thread = fake_server(&name, line);
    let e = Client::connect(&name, 3 * SECOND, &me()).err().unwrap();
    assert!(e.to_string().contains("version"), "{e}");
    thread.join().unwrap();
}

#[test]
fn an_unreadable_reply_fails_the_request_at_once() {
    let name = test_name();
    let line = b"{\"id\":1,\"type\":\"state\",\"data\":{\"nonsense\":1}}\n";
    let thread = fake_server(&name, line);
    let started = Instant::now();
    let e = Client::connect(&name, 5 * SECOND, &me()).err().unwrap();
    assert!(
        started.elapsed() < 2 * SECOND,
        "waited {:?}: {e}",
        started.elapsed()
    );
    thread.join().unwrap();
}

#[test]
fn only_one_request_per_connection_is_in_progress() {
    let name = test_name();
    let (server, rx) = Server::start(&name).unwrap();
    let mut raw = Raw::open(&name);
    raw.hello();
    raw.send_request(2, &Request::GetState);
    raw.send_request(3, &Request::GetState);
    assert_eq!(raw.error_code(), (3, ErrorCode::Busy));
    let first = rx.recv_timeout(5 * SECOND).unwrap();
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "the second one was queued"
    );
    assert!(first.responder.reply(Reply::Done));
    assert_eq!(raw.reply(), (2, Reply::Done));
    raw.send_request(4, &Request::GetState);
    let again = rx.recv_timeout(5 * SECOND).unwrap();
    assert_eq!(again.request, Request::GetState);
    drop(server);
}

#[test]
fn a_huge_list_is_refused_before_it_is_built() {
    let name = test_name();
    let core = Core::start(&name);
    let mut raw = Raw::open(&name);
    raw.hello();
    let paths: Vec<String> = (0..5000).map(|i| format!("a{i}.mp4")).collect();
    let line = format!(
        "{{\"id\":2,\"type\":\"add_files\",\"data\":{}}}\n",
        serde_json::to_string(&paths).unwrap()
    );
    raw.send(line.as_bytes());
    assert_eq!(raw.error_code(), (2, ErrorCode::BadRequest));
    assert!(core.seen.lock().unwrap().is_empty());
}

#[test]
fn a_client_that_ignores_pushes_does_not_grow_without_limit() {
    let name = test_name();
    let core = Core::start(&name);
    let (_client, pushes) = Client::connect(&name, 3 * SECOND, &me()).unwrap();
    eventually("connected", || core.server().connections() == 1);
    for i in 0..300 {
        core.server().push(&Push::State(Box::new(state_with(0))));
        if i % 8 == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let last = Push::ShowPage("last".into());
    core.server().push(&last);
    std::thread::sleep(Duration::from_millis(500));
    let mut got = Vec::new();
    while let Ok(p) = pushes.try_recv() {
        got.push(p);
    }
    assert!(
        !got.is_empty() && got.len() <= 64,
        "{} pushes were kept",
        got.len()
    );
    assert_eq!(got.last(), Some(&last));
}

#[test]
fn a_server_that_is_not_the_core_program_is_refused() {
    let name = test_name();
    let _core = Core::start(&name);
    let other = std::path::Path::new(r"C:\Windows\System32\cmd.exe");
    let e = Client::connect(&name, 2 * SECOND, other)
        .err()
        .expect("refused");
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
    assert!(e.to_string().contains("core program"), "{e}");
    // The right file, written another way, is the same file.
    let shouting = me().to_string_lossy().to_uppercase();
    assert!(Client::connect(&name, 2 * SECOND, std::path::Path::new(&shouting)).is_ok());
}

#[test]
fn the_server_reads_who_is_on_the_connection_itself() {
    let name = test_name();
    let wide = HSTRING::from(name.as_str());
    let mut access = Access::new(CLIENT_RIGHTS | FILE_GENERIC_WRITE.0 | WRITE_DAC.0).unwrap();
    let pipe = create_instance(&wide, &mut access, true, 1).unwrap();
    let event = new_event().unwrap();
    let mut ov = windows::Win32::System::IO::OVERLAPPED {
        hEvent: event.0,
        ..Default::default()
    };
    let _ = unsafe { ConnectNamedPipe(pipe.0, Some(&mut ov)) };
    let n2 = name.clone();
    let client = std::thread::spawn(move || {
        let io = Io::new().unwrap();
        let pipe = open_client(&n2, 5 * SECOND, &me()).unwrap();
        let stop = new_event().unwrap();
        io.write_all(pipe.0, b"x", stop.0, 5000).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    });
    unsafe { WaitForSingleObject(event.0, 5000) };
    let io = Io::new().unwrap();
    let stop = new_event().unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(io.read(pipe.0, &mut buf, stop.0, 5000).unwrap(), 1);
    let who = client_who(pipe.0).unwrap();
    let ours = current_who().unwrap();
    assert!(who.is_at_least_us(&ours));
    assert_eq!(who.integrity, ours.integrity);
    // Impersonation is over again on this thread.
    assert!(current_who().unwrap().is_at_least_us(&ours));
    client.join().unwrap();
}

#[test]
fn integrity_is_compared_by_level() {
    let ours = current_who().unwrap();
    let lower = Who {
        integrity: ours.integrity - 0x1000,
        ..ours.clone()
    };
    let higher = Who {
        integrity: ours.integrity + 0x1000,
        ..ours.clone()
    };
    assert!(!lower.is_at_least_us(&ours));
    assert!(higher.is_at_least_us(&ours));
    let system = Who {
        user: system_sid().unwrap(),
        ..ours.clone()
    };
    assert!(!system.is_at_least_us(&ours));
}

#[test]
fn only_connections_that_follow_the_state_count_as_windows() {
    let name = test_name();
    let core = Core::start(&name);
    // A second copy of the app connects only to ask for something.
    let (asker, _a) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    eventually("connected", || core.server().connections() == 1);
    let _ = asker.request(Request::OpenWindow, 5 * SECOND);
    assert_eq!(core.server().windows(), 0);
    // A window asks for the state when it starts.
    let (window, _w) = Client::connect(&name, 5 * SECOND, &me()).unwrap();
    let _ = window.request(Request::GetState, 5 * SECOND);
    eventually("one window", || core.server().windows() == 1);
    drop(window);
    eventually("no window", || core.server().windows() == 0);
}
