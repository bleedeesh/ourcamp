//! Streams straight from the streamer to each viewer (ADR-0081). The camp only carries the
//! few messages that set a connection up, answers STUN, and stays the way round for a viewer
//! no connection reaches: the light layer goes to them through the room, as before.
//!
//! The stream's sound stays in the room (ADR-0055): it costs the camp about as much as one
//! more voice, and one path less to keep in sync.

pub mod choice;
pub mod peer;
pub mod receive;
pub mod send;
pub mod signal;

/// A member's attribute saying whose stream they watch (ADR-0053). The streamer connects to
/// whoever names them; everyone reads it to count viewers.
pub const WATCHING: &str = "oc.watching";
