//! Windows pieces of the pipe: handles, overlapped reads and writes, who is
//! who, and the access list.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use protocol::link::Stream;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, SE_KERNEL_OBJECT, SetSecurityInfo,
};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PWSTR};

pub(super) const BUFFER: u32 = 64 * 1024;
pub(super) const WAIT_OBJECT_1: WAIT_EVENT = WAIT_EVENT(WAIT_OBJECT_0.0 + 1);

/// What a client needs, and no more. Creating more instances of the pipe
/// (`FILE_APPEND_DATA`) is not part of it.
pub(super) const CLIENT_RIGHTS: u32 =
    FILE_READ_DATA.0 | FILE_WRITE_DATA.0 | FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0 | SYNCHRONIZE.0;

/// A handle that is closed when dropped.
pub struct Handle(pub HANDLE);
// Kernel handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

pub(super) fn os_err(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32;
    if code >> 16 == 0x8007 {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::other(e)
    }
}

pub(super) fn is(e: &windows::core::Error, code: WIN32_ERROR) -> bool {
    e.code() == code.to_hresult()
}

/// Manual-reset event that starts unset.
pub(super) fn new_event() -> io::Result<Handle> {
    unsafe { CreateEventW(None, true, false, None) }
        .map(Handle)
        .map_err(os_err)
}

pub(super) fn set(event: &Handle) {
    let _ = unsafe { SetEvent(event.0) };
}

/// Waits for one overlapped operation, or for `stop`, or for the timeout.
fn finish(pipe: HANDLE, ov: &mut OVERLAPPED, stop: HANDLE, ms: u32) -> io::Result<u32> {
    let event = ov.hEvent;
    let woke = unsafe { WaitForMultipleObjects(&[event, stop], false, ms) };
    let mut n = 0u32;
    if woke == WAIT_OBJECT_0 {
        return unsafe { GetOverlappedResult(pipe, ov, &mut n, false) }
            .map(|()| n)
            .map_err(os_err);
    }
    // The operation must be over before `ov` and the buffer go away.
    let _ = unsafe { CancelIoEx(pipe, Some(ov)) };
    if unsafe { GetOverlappedResult(pipe, ov, &mut n, true) }.is_ok() {
        return Ok(n); // it finished just before the cancel
    }
    Err(if woke == WAIT_OBJECT_1 {
        io::ErrorKind::Interrupted.into()
    } else {
        io::ErrorKind::TimedOut.into()
    })
}

/// Reads and writes on an overlapped pipe handle, so that a thread waiting
/// on a pipe can always be woken. One `Io` per direction and thread.
pub struct Io {
    event: Handle,
}

impl Io {
    pub fn new() -> io::Result<Io> {
        Ok(Io {
            event: new_event()?,
        })
    }

    fn overlapped(&self) -> OVERLAPPED {
        let _ = unsafe { ResetEvent(self.event.0) };
        OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        }
    }

    /// 0 means the other end is gone. `TimedOut` and `Interrupted` (by `stop`)
    /// leave the pipe usable.
    pub fn read(&self, pipe: HANDLE, buf: &mut [u8], stop: HANDLE, ms: u32) -> io::Result<usize> {
        let mut ov = self.overlapped();
        let mut n = 0u32;
        let started = unsafe { ReadFile(pipe, Some(buf), Some(&mut n), Some(&mut ov)) };
        let got = match started {
            Ok(()) => Ok(n),
            Err(e) if is(&e, ERROR_IO_PENDING) => finish(pipe, &mut ov, stop, ms),
            Err(e) => Err(os_err(e)),
        };
        match got {
            Ok(n) => Ok(n as usize),
            Err(e) if gone(&e) => Ok(0),
            Err(e) => Err(e),
        }
    }

    pub fn write_all(
        &self,
        pipe: HANDLE,
        mut data: &[u8],
        stop: HANDLE,
        ms: u32,
    ) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(ms));
        while !data.is_empty() {
            let left = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            let mut ov = self.overlapped();
            let mut n = 0u32;
            let started = unsafe { WriteFile(pipe, Some(data), Some(&mut n), Some(&mut ov)) };
            let done = match started {
                Ok(()) => n,
                Err(e) if is(&e, ERROR_IO_PENDING) => finish(pipe, &mut ov, stop, left)?,
                Err(e) => return Err(os_err(e)),
            };
            data = &data[done as usize..];
        }
        Ok(())
    }
}

/// One end of a connected pipe.
pub struct PipeStream {
    pipe: Arc<Handle>,
    stop: Handle,
    reading: Io,
    writing: Io,
}

impl PipeStream {
    pub fn new(pipe: Arc<Handle>) -> io::Result<PipeStream> {
        Ok(PipeStream {
            pipe,
            stop: new_event()?,
            reading: Io::new()?,
            writing: Io::new()?,
        })
    }
}

fn milliseconds(within: Duration) -> u32 {
    u32::try_from(within.as_millis()).unwrap_or(INFINITE - 1)
}

impl Stream for PipeStream {
    fn read(&self, buf: &mut [u8], within: Option<Duration>) -> io::Result<usize> {
        let ms = within.map_or(INFINITE, milliseconds);
        self.reading.read(self.pipe.0, buf, self.stop.0, ms)
    }

    fn write_all(&self, bytes: &[u8], within: Duration) -> io::Result<()> {
        let ms = milliseconds(within);
        self.writing.write_all(self.pipe.0, bytes, self.stop.0, ms)
    }

    fn stop(&self) {
        set(&self.stop);
    }

    fn gone(&self, e: &io::Error) -> bool {
        gone(e)
    }
}

/// The other end has closed the pipe.
pub(super) fn gone(e: &io::Error) -> bool {
    [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA]
        .iter()
        .any(|c| e.raw_os_error() == Some(c.0 as i32))
}

// ---- who is who -----------------------------------------------------------

/// The account and the integrity level of a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Who {
    pub user: Vec<u8>,
    /// The last number of the integrity SID: 0x1000 low, 0x2000 medium,
    /// 0x3000 high.
    pub integrity: u32,
}

impl Who {
    /// The same account, at the same integrity or above.
    pub fn is_at_least_us(&self, ours: &Who) -> bool {
        sid_equal(&self.user, &ours.user) && self.integrity >= ours.integrity
    }
}

fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u8>> {
    let mut len = 0u32;
    let _ = unsafe { GetTokenInformation(token, class, None, 0, &mut len) };
    let mut buf = vec![0u8; len as usize];
    unsafe { GetTokenInformation(token, class, Some(buf.as_mut_ptr().cast()), len, &mut len) }
        .map_err(os_err)?;
    Ok(buf)
}

fn token_who(token: HANDLE) -> io::Result<Who> {
    let buf = token_info(token, TokenUser)?;
    let user = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<TOKEN_USER>()) };
    let user = copy_sid(user.User.Sid)?;
    let buf = token_info(token, TokenIntegrityLevel)?;
    let label = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()) };
    let sid = label.Label.Sid;
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    if count == 0 {
        return Err(io::Error::other("The integrity level is empty."));
    }
    let integrity = unsafe { *GetSidSubAuthority(sid, u32::from(count) - 1) };
    Ok(Who { user, integrity })
}

fn copy_sid(sid: PSID) -> io::Result<Vec<u8>> {
    let len = unsafe { GetLengthSid(sid) } as usize;
    let mut bytes = vec![0u8; len];
    unsafe { CopySid(len as u32, PSID(bytes.as_mut_ptr().cast()), sid) }.map_err(os_err)?;
    Ok(bytes)
}

pub(super) fn current_who() -> io::Result<Who> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(os_err)?;
    let token = Handle(token);
    token_who(token.0)
}

pub fn current_user_sid() -> io::Result<Vec<u8>> {
    current_who().map(|w| w.user)
}

pub(super) fn system_sid() -> io::Result<Vec<u8>> {
    let mut len = 0u32;
    let _ = unsafe { CreateWellKnownSid(WinLocalSystemSid, None, None, &mut len) };
    let mut bytes = vec![0u8; len as usize];
    unsafe {
        CreateWellKnownSid(
            WinLocalSystemSid,
            None,
            Some(PSID(bytes.as_mut_ptr().cast())),
            &mut len,
        )
    }
    .map_err(os_err)?;
    Ok(bytes)
}

pub(super) fn sid_equal(a: &[u8], b: &[u8]) -> bool {
    let valid =
        |s: &[u8]| !s.is_empty() && unsafe { IsValidSid(PSID(s.as_ptr() as *mut _)) }.as_bool();
    valid(a)
        && valid(b)
        && unsafe { EqualSid(PSID(a.as_ptr() as *mut _), PSID(b.as_ptr() as *mut _)) }.is_ok()
}

pub(super) fn sid_to_string(sid: &[u8]) -> io::Result<String> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(PSID(sid.as_ptr() as *mut _), &mut text) }.map_err(os_err)?;
    let result = unsafe { text.to_string() }.map_err(io::Error::other);
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    result
}

/// Account, integrity and program file of a process. `None` when the process
/// cannot be looked at: a process of another account usually cannot, and that
/// counts as "not us".
pub(super) fn process_who(pid: u32) -> Option<(Who, String)> {
    if pid == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let process = Handle(process);
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.ok()?;
    let token = Handle(token);
    let who = token_who(token.0).ok()?;
    let mut buffer = [0u16; 2048];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    Some((who, String::from_utf16_lossy(&buffer[..length as usize])))
}

pub(super) fn process_runs_as_current_user(pid: u32) -> bool {
    match (process_who(pid), current_who()) {
        (Some((theirs, _)), Ok(ours)) => theirs.is_at_least_us(&ours),
        _ => false,
    }
}

/// Whether `found` (as Windows writes a process's path) is the file `expected`.
pub(super) fn is_program(found: &str, expected: &Path) -> bool {
    let plain = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        p.to_string_lossy().to_lowercase()
    };
    plain(Path::new(found)) == plain(expected)
}

/// Undoes impersonation on every way out.
struct Revert;
impl Drop for Revert {
    fn drop(&mut self) {
        let _ = unsafe { RevertToSelf() };
    }
}

/// The account and integrity of the program at the other end of a connected
/// pipe, taken from the connection itself. Needs one read to have happened.
pub(super) fn client_who(pipe: HANDLE) -> io::Result<Who> {
    unsafe { ImpersonateNamedPipeClient(pipe) }.map_err(os_err)?;
    let _revert = Revert;
    let mut token = HANDLE::default();
    unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) }
        .map_err(os_err)?;
    let token = Handle(token);
    token_who(token.0)
}

/// The pipe's name holds the user's SID, so each user has a pipe of their own.
pub fn pipe_name(app: &str) -> io::Result<String> {
    Ok(format!(
        r"\\.\pipe\{app}-{}",
        sid_to_string(&current_user_sid()?)?
    ))
}

/// An access list built from the user's SID and the system's, with the same
/// rights for both and nothing for anyone else. The attributes point into
/// this, so it must stay alive while pipes are created.
pub(super) struct Access {
    sd: Box<SECURITY_DESCRIPTOR>,
    acl: Vec<u64>,
}

// The pointers lead into the boxed values it owns.
unsafe impl Send for Access {}

impl Access {
    pub fn new(rights: u32) -> io::Result<Access> {
        let user = current_user_sid()?;
        let system = system_sid()?;
        let mut acl = vec![0u64; 128];
        let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
        let mut sd: Box<SECURITY_DESCRIPTOR> = Box::new(unsafe { std::mem::zeroed() });
        unsafe {
            InitializeAcl(acl_ptr, (acl.len() * 8) as u32, ACL_REVISION).map_err(os_err)?;
            for sid in [&user, &system] {
                AddAccessAllowedAce(acl_ptr, ACL_REVISION, rights, PSID(sid.as_ptr() as *mut _))
                    .map_err(os_err)?;
            }
            let psd = PSECURITY_DESCRIPTOR((&mut *sd as *mut SECURITY_DESCRIPTOR).cast());
            InitializeSecurityDescriptor(psd, 1).map_err(os_err)?;
            SetSecurityDescriptorDacl(psd, true, Some(acl_ptr), false).map_err(os_err)?;
        }
        Ok(Access { sd, acl })
    }

    pub fn attributes(&mut self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: (&mut *self.sd as *mut SECURITY_DESCRIPTOR).cast(),
            bInheritHandle: false.into(),
        }
    }

    /// Makes this the access list of an open pipe instance.
    pub fn apply_to(&mut self, pipe: HANDLE) -> io::Result<()> {
        unsafe {
            SetSecurityInfo(
                pipe,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(self.acl.as_mut_ptr().cast::<ACL>()),
                None,
            )
        }
        .ok()
        .map_err(os_err)
    }
}

/// One instance of the pipe. `max` instances are made in all, and never more:
/// no other program can add one.
pub(super) fn create_instance(
    name: &HSTRING,
    access: &mut Access,
    first: bool,
    max: u32,
) -> io::Result<Handle> {
    // WRITE_DAC lets the server narrow the access list once all instances exist.
    let mut open =
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAGS_AND_ATTRIBUTES(WRITE_DAC.0);
    if first {
        // Fails when any program already owns the name.
        open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let attributes = access.attributes();
    let handle = unsafe {
        CreateNamedPipeW(
            name,
            open,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            max,
            BUFFER,
            BUFFER,
            0,
            Some(&attributes),
        )
    };
    if handle.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(handle))
}
