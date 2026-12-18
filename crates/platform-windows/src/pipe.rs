//! The private channel between the core and the settings window.
//!
//! Only the current user may use it. The access list names this user and the
//! system, remote clients are refused, the first instance is made with the
//! "first instance" flag so no other program can own the name first, every
//! instance that will ever exist is made at the start so none can be added,
//! and the name holds the user's SID. Both ends check who the other end is:
//! the account, the integrity level (a sandboxed program must not pass for the
//! core or use it), and for the client also the core's program file. Messages
//! are in the `protocol` crate.

mod client;
mod server;
#[cfg(test)]
mod tests;
mod win;

pub use client::{Client, ClientError, PUSH_QUEUE, PushReceiver};
pub use server::{Incoming, Responder, Server};
pub use win::{Handle, Io, current_user_sid, pipe_name};

/// Most connections that have said hello, at one time.
pub const MAX_CONNECTIONS: usize = 4;
/// Most connections that have not said hello yet. Each is closed after three
/// seconds if it still has not.
pub const MAX_PENDING: usize = 8;
