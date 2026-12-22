//! Lets other threads wake the main one, which waits for files to be readable.

use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct Inner {
    reader: PipeReader,
    writer: PipeWriter,
    rung: AtomicBool,
}

#[derive(Clone)]
pub struct Waker(Arc<Inner>);

impl Waker {
    pub fn new() -> std::io::Result<Waker> {
        let (reader, writer) = pipe()?;
        let rung = AtomicBool::new(false);
        Ok(Waker(Arc::new(Inner {
            reader,
            writer,
            rung,
        })))
    }

    /// Any number of calls before the next [`Waker::clear`] count as one, so
    /// this never waits.
    pub fn wake(&self) {
        if !self.0.rung.swap(true, Ordering::AcqRel) {
            let _ = (&self.0.writer).write_all(&[1]);
        }
    }

    /// Readable once woken.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.reader.as_fd()
    }

    /// Call when [`Waker::fd`] is readable, before looking for the news.
    pub fn clear(&self) {
        // In this order: a wake in between rings again.
        let _ = (&self.0.reader).read(&mut [0]);
        self.0.rung.store(false, Ordering::Release);
    }
}
