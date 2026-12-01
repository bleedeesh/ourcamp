//! The viewer's side (ADR-0081): the streamer offers, the viewer answers, and the picture
//! comes in on the connection's track. Which picture it is, the streamer decides.

use livekit::prelude::*;
use livekit::webrtc::prelude::{AnswerOptions, SdpType, SessionDescription};
use tokio::sync::mpsc;

use super::peer::{send, Peer, PeerEvent};
use super::signal::Signal;

/// What a viewer's connection says, with the session it belongs to.
pub type PeerEvents = mpsc::UnboundedSender<(u64, PeerEvent)>;

/// The viewer's end of the streamer's connection.
pub struct Incoming {
    pub session: u64,
    pub peer: Peer,
}

/// Takes the streamer's offer and sends the answer.
///
/// # Errors
/// The offer or `WebRTC` did not work out; as text for the log.
pub async fn answer(
    room: &Room,
    streamer: &ParticipantIdentity,
    session: u64,
    offer: &str,
    stun: Option<&str>,
    events: &PeerEvents,
) -> Result<Incoming, String> {
    let peer = Peer::new(stun, session, events)?;
    let offer = SessionDescription::parse(offer, SdpType::Offer).map_err(|e| format!("{e:?}"))?;
    peer.connection
        .set_remote_description(offer)
        .await
        .map_err(|e| e.to_string())?;
    let answer = peer
        .connection
        .create_answer(AnswerOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    let sdp = answer.to_string();
    peer.connection
        .set_local_description(answer)
        .await
        .map_err(|e| e.to_string())?;
    send(room, streamer, &Signal::Answer { session, sdp }).await;
    Ok(Incoming { session, peer })
}
