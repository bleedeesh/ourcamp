//! What the streamer and a viewer tell each other to set up their own connection (ADR-0081).
//! It goes through the voice room both are in, as data addressed to one participant: the camp
//! carries a few kilobytes per viewer and learns nothing new.
//!
//! ```text
//! viewer:   oc.watching = <streamer>          (an attribute, as before: ADR-0053)
//! streamer ──Offer──►  viewer
//! streamer ◄─Answer──  viewer
//! streamer ◄─Ice────►  viewer                 (both ways, as candidates come)
//! streamer ──Relay──►  viewer                 (no way through this time: another Offer follows)
//! streamer ──Bye────►  viewer                 (this connection is over)
//! ```
//!
//! Every message names its `session`: the streamer starts a new one for each connection, and a
//! message of an old one is ignored.

use serde::{Deserialize, Serialize};

/// The topic of these messages in the room's data.
pub const TOPIC: &str = "oc.direct";

/// One message between the streamer and a viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Signal {
    /// Streamer → viewer: the connection as the streamer sees it (SDP).
    Offer { session: u64, sdp: String },
    /// Viewer → streamer: the viewer's side of it (SDP).
    Answer { session: u64, sdp: String },
    /// Either way: one more address to try.
    Ice {
        session: u64,
        mid: String,
        line: i32,
        candidate: String,
    },
    /// Streamer → viewer: the light picture comes now (`true`) or the full one again. Only
    /// streamers older than ADR-0109 say it; it is read and let be.
    Layer { session: u64, light: bool },
    /// Streamer → viewer: no direct way between you this time; another offer follows
    /// (ADR-0110). Until ADR-0110 it sent the viewer for the light layer in the room, hence the
    /// name.
    Relay { session: u64 },
    /// Streamer → viewer: this connection is over.
    Bye { session: u64 },
}

impl Signal {
    /// The connection this message is about.
    #[must_use]
    pub const fn session(&self) -> u64 {
        match self {
            Self::Offer { session, .. }
            | Self::Answer { session, .. }
            | Self::Ice { session, .. }
            | Self::Layer { session, .. }
            | Self::Relay { session }
            | Self::Bye { session } => *session,
        }
    }

    /// The bytes that go into the room.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a signal always serializes")
    }

    /// A message from the room; `None` for anything not ours (another version, garbage).
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_signal_comes_back_as_it_went() {
        let all = [
            Signal::Offer {
                session: 1,
                sdp: "v=0\r\n".into(),
            },
            Signal::Answer {
                session: 2,
                sdp: "v=0\r\n".into(),
            },
            Signal::Ice {
                session: 3,
                mid: "0".into(),
                line: 0,
                candidate: "candidate:1 1 udp 2122260223 192.168.1.5 50000 typ host".into(),
            },
            Signal::Layer {
                session: 4,
                light: true,
            },
            Signal::Relay { session: 5 },
            Signal::Bye { session: 6 },
        ];
        for (i, signal) in all.into_iter().enumerate() {
            assert_eq!(signal.session(), i as u64 + 1);
            assert_eq!(Signal::decode(&signal.encode()), Some(signal));
        }
    }

    #[test]
    fn the_wire_form_is_small_and_tagged() {
        let text = String::from_utf8(Signal::Relay { session: 7 }.encode()).unwrap();
        assert_eq!(text, r#"{"t":"relay","session":7}"#);
    }

    #[test]
    fn what_is_not_a_signal_is_ignored() {
        assert_eq!(Signal::decode(b"hello"), None);
        assert_eq!(Signal::decode(br#"{"t":"dance","session":1}"#), None);
        assert_eq!(Signal::decode(br#"{"t":"bye"}"#), None, "no session");
    }
}
