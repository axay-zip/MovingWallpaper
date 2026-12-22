//! Notices when the system asks the program to end, at logout for example.

use std::io::{self, PipeReader, Read, pipe};
use std::os::fd::{AsFd, BorrowedFd, IntoRawFd};
use std::sync::atomic::{AtomicI32, Ordering};

/// Where the handler writes. Stays open for as long as the program runs.
static TO: AtomicI32 = AtomicI32::new(-1);

pub struct Ending(PipeReader);

extern "C" fn asked(_: libc::c_int) {
    // SAFETY: `write` is one of the few calls allowed here.
    unsafe { libc::write(TO.load(Ordering::Relaxed), [1u8].as_ptr().cast(), 1) };
}

impl Ending {
    /// To be called once.
    pub fn watch() -> io::Result<Ending> {
        let (from, to) = pipe()?;
        TO.store(to.into_raw_fd(), Ordering::Relaxed);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            // SAFETY: zero is valid for the rest of the structure. Programs
            // started from here do not inherit the handler.
            let done = unsafe {
                let mut how: libc::sigaction = std::mem::zeroed();
                how.sa_sigaction = asked as extern "C" fn(libc::c_int) as usize;
                how.sa_flags = libc::SA_RESTART;
                libc::sigaction(signal, &how, std::ptr::null_mut())
            };
            if done != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Ending(from))
    }

    /// Readable once asked to end.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }

    /// Call when [`Ending::fd`] is readable.
    pub fn clear(&mut self) {
        let _ = self.0.read(&mut [0; 16]);
    }
}
