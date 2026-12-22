//! The settings window's end of the pipe.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use protocol::link::{Client, PushReceiver};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::core::HSTRING;

use super::win::*;

/// Connects and says hello. `program` is the core's file, which the other end
/// must be running. Pushes arrive on the returned receiver, which ends when
/// the connection does.
pub fn connect(
    name: &str,
    timeout: Duration,
    program: &Path,
) -> io::Result<(Client, PushReceiver)> {
    let started = Instant::now();
    let pipe = open_client(name, timeout, program)?;
    let left = timeout
        .saturating_sub(started.elapsed())
        .max(Duration::from_millis(200));
    Client::hello(Box::new(PipeStream::new(pipe.into())?), left)
}

/// Opens the pipe, waiting up to `timeout` for the server to exist and to have
/// room. Refuses a server that is not this user's core program running at
/// this program's integrity level or above: `program` is the core's file.
pub(super) fn open_client(name: &str, timeout: Duration, program: &Path) -> io::Result<Handle> {
    let wide = HSTRING::from(name);
    let deadline = Instant::now() + timeout;
    loop {
        // The server may only identify us, never act as us.
        let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        let opened = unsafe {
            CreateFileW(
                &wide,
                CLIENT_RIGHTS,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
        };
        let left = deadline.saturating_duration_since(Instant::now());
        match opened {
            Ok(h) => {
                let pipe = Handle(h);
                check_server(&pipe, program)?;
                return Ok(pipe);
            }
            Err(e) if is(&e, ERROR_PIPE_BUSY) && !left.is_zero() => {
                let ms = left.as_millis().min(1000) as u32;
                let _ = unsafe { WaitNamedPipeW(&wide, ms.max(1)) };
            }
            Err(e) if is(&e, ERROR_FILE_NOT_FOUND) && !left.is_zero() => {
                std::thread::sleep(Duration::from_millis(25).min(left));
            }
            Err(e) if is(&e, ERROR_FILE_NOT_FOUND) || is(&e, ERROR_PIPE_BUSY) => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(e) => return Err(os_err(e)),
        }
    }
}

/// Windows only says which process made the instance we got; that is checked
/// for account, integrity and program.
fn check_server(pipe: &Handle, program: &Path) -> io::Result<()> {
    let refuse = |why: &str| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            why.to_string(),
        ))
    };
    let mut pid = 0u32;
    if unsafe { GetNamedPipeServerProcessId(pipe.0, &mut pid) }.is_err() {
        return refuse("The pipe's server could not be identified.");
    }
    let (Some((theirs, path)), Ok(ours)) = (process_who(pid), current_who()) else {
        return refuse("The pipe's server could not be looked at, so it is not trusted.");
    };
    if !sid_equal(&theirs.user, &ours.user) {
        return refuse("The pipe belongs to another user.");
    }
    if theirs.integrity < ours.integrity {
        return refuse("The pipe's server runs at a lower integrity level than this program.");
    }
    if !is_program(&path, program) {
        return refuse("The pipe's server is not the app's core program.");
    }
    Ok(())
}
