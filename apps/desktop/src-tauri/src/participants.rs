//! Forwards "who is in the channel" (ADR-0011) and how the connection is (ADR-0030) to
//! the UI.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::audio::engine::{Engine, Participants};
use crate::voice::room::{Ended, Link, LinkQuality};

/// Must match `PARTICIPANTS_EVENT` in `src/engine/tauri-engine.ts`.
pub const PARTICIPANTS_EVENT: &str = "voice://participants";
/// Must match `DISCONNECTED_EVENT` in `src/engine/tauri-engine.ts`. Payload: [`EndedDto`].
pub const DISCONNECTED_EVENT: &str = "voice://disconnected";
/// Must match `LINK_EVENT` in `src/engine/tauri-engine.ts` (ADR-0030).
pub const LINK_EVENT: &str = "voice://link";
/// Must match `STREAM_EVENT` in `src/engine/tauri-engine.ts` (ADR-0054).
pub const STREAM_EVENT: &str = "voice://stream";

/// `{ message, retry }`: why the room ended and whether the app comes back (ADR-0087).
#[derive(Serialize, Clone)]
struct EndedDto {
    message: &'static str,
    retry: bool,
}

impl From<Ended> for EndedDto {
    fn from(ended: Ended) -> Self {
        Self {
            message: ended.message,
            retry: ended.retry,
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct LinkDto {
    /// `excellent` / `good` / `poor` / `lost`.
    quality: &'static str,
    rtt_ms: Option<u32>,
    reconnecting: bool,
}

impl From<Link> for LinkDto {
    fn from(link: Link) -> Self {
        Self {
            quality: match link.quality {
                LinkQuality::Excellent => "excellent",
                LinkQuality::Good => "good",
                LinkQuality::Poor => "poor",
                LinkQuality::Lost => "lost",
            },
            rtt_ms: link.rtt_ms,
            reconnecting: link.reconnecting,
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct MemberDto {
    user_id: String,
    name: String,
    mic_muted: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ParticipantsDto {
    self_id: String,
    members: Vec<MemberDto>,
}

impl From<Participants> for ParticipantsDto {
    fn from(p: Participants) -> Self {
        Self {
            self_id: p.self_id,
            members: p
                .members
                .into_iter()
                .map(|m| MemberDto {
                    user_id: m.user_id,
                    name: m.name,
                    mic_muted: m.mic_muted,
                })
                .collect(),
        }
    }
}

/// Sends participant updates and server-side disconnects from `engine` to the webview.
pub fn forward(app: AppHandle, engine: &Engine) {
    let for_disconnects = app.clone();
    let for_link = app.clone();
    engine.set_link_listener(Arc::new(move |link| {
        if let Err(e) = for_link.emit(LINK_EVENT, LinkDto::from(link)) {
            eprintln!("[ourcamp] link event: {e}");
        }
    }));
    let for_stream = app.clone();
    engine.set_stream_listener(Arc::new(move |own| {
        if let Err(e) = for_stream.emit(STREAM_EVENT, own) {
            eprintln!("[ourcamp] stream event: {e}");
        }
    }));
    engine.set_participants_listener(Arc::new(move |participants| {
        if let Err(e) = app.emit(PARTICIPANTS_EVENT, ParticipantsDto::from(participants)) {
            eprintln!("[ourcamp] participants event: {e}");
        }
    }));
    engine.set_disconnect_listener(Arc::new(move |ended| {
        if let Err(e) = for_disconnects.emit(DISCONNECTED_EVENT, EndedDto::from(ended)) {
            eprintln!("[ourcamp] disconnected event: {e}");
        }
    }));
}
