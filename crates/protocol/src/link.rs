//! The private channel's rules, the same over every kind of connection: who
//! may say what and when, how many may connect, and that nobody ever waits
//! for a program that does not read. How the bytes travel is up to `Stream`.

use std::io;
use std::time::Duration;

mod client;
mod server;

pub use client::{Client, ClientError, PUSH_QUEUE, PushReceiver};
pub use server::{Admitted, Hub, Incoming, Responder};

/// Most connections that have said hello, at one time.
pub const MAX_CONNECTIONS: usize = 4;
/// Most connections that have not said hello yet. Each is closed after three
/// seconds if it still has not.
pub const MAX_PENDING: usize = 8;
/// Connections there can be at all.
pub const MAX_OPEN: usize = MAX_CONNECTIONS + MAX_PENDING;

/// How long one line may take to write.
const WRITE_WITHIN: Duration = Duration::from_secs(2);

/// One connection. At most one thread reads and one writes at a time.
pub trait Stream: Send + Sync {
    /// 0 means the other end is gone. Without `within` it waits for ever.
    /// `TimedOut` leaves the connection usable.
    fn read(&self, buf: &mut [u8], within: Option<Duration>) -> io::Result<usize>;

    fn write_all(&self, bytes: &[u8], within: Duration) -> io::Result<()>;

    /// Ends every `read` and `write_all`, now and later. Safe to call again.
    fn stop(&self);

    /// Whether this error means that the other end has closed.
    fn gone(&self, e: &io::Error) -> bool;
}
