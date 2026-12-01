//! What both ends of a direct connection share: its configuration, its events as a channel,
//! and the room as the way to send signals (ADR-0081).

use std::sync::Arc;

use livekit::prelude::*;
use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::ice_candidate::IceCandidate;
use livekit::webrtc::peer_connection::{PeerConnection, PeerConnectionState, TrackEvent};
use livekit::webrtc::peer_connection_factory::{IceServer, RtcConfiguration};
use livekit::webrtc::stats::RtcStats;
use livekit::DataPacket;
use tokio::sync::mpsc;

use super::signal::{Signal, TOPIC};

/// What a connection says, carried off `WebRTC`'s thread.
pub enum PeerEvent {
    /// One more of our addresses for the other end.
    Candidate(IceCandidate),
    State(PeerConnectionState),
    /// The other end's picture (viewer only).
    Track(TrackEvent),
}

/// A connection made by the same `WebRTC` runtime the room uses: one audio device, one set of
/// threads, and its zero playout delay for the picture (`livekit::webrtc::set_zero_playout_delay`).
pub struct Peer {
    pub connection: PeerConnection,
    /// Kept for as long as the connection: the runtime goes when nobody holds it.
    _runtime: Arc<LkRuntime>,
}

impl Peer {
    /// A new connection whose events go to `events`, tagged with `tag`.
    ///
    /// # Errors
    /// `WebRTC` refused to make one; as text for the log.
    pub fn new<T: Clone + Send + Sync + 'static>(
        stun: Option<&str>,
        tag: T,
        events: &mpsc::UnboundedSender<(T, PeerEvent)>,
    ) -> Result<Self, String> {
        let runtime = LkRuntime::instance();
        let connection = runtime
            .pc_factory()
            .create_peer_connection(configuration(stun))
            .map_err(|e| format!("direct connection: {e}"))?;
        {
            let (tag, events) = (tag.clone(), events.clone());
            connection.on_ice_candidate(Some(Box::new(move |candidate| {
                let _ = events.send((tag.clone(), PeerEvent::Candidate(candidate)));
            })));
        }
        {
            let (tag, events) = (tag.clone(), events.clone());
            connection.on_connection_state_change(Some(Box::new(move |state| {
                let _ = events.send((tag.clone(), PeerEvent::State(state)));
            })));
        }
        {
            let (tag, events) = (tag, events.clone());
            connection.on_track(Some(Box::new(move |track| {
                let _ = events.send((tag.clone(), PeerEvent::Track(track)));
            })));
        }
        Ok(Self {
            connection,
            _runtime: runtime,
        })
    }

    /// The other end's address, as it came in a signal.
    pub async fn add_candidate(&self, mid: &str, line: i32, candidate: &str) {
        match IceCandidate::parse(mid, line, candidate) {
            Ok(candidate) => {
                if let Err(e) = self.connection.add_ice_candidate(candidate).await {
                    eprintln!("[oc-direct] candidate: {e}");
                }
            }
            Err(e) => eprintln!("[oc-direct] candidate: {e:?}"),
        }
    }

    /// How many bits per second the line carries towards the other end, by the connection's own
    /// estimate; `None` before it has one.
    pub async fn available(&self) -> Option<u32> {
        let stats = self.connection.get_stats().await.ok()?;
        stats.into_iter().find_map(|s| match s {
            RtcStats::CandidatePair(pair)
                if pair.candidate_pair.nominated
                    && pair.candidate_pair.available_outgoing_bitrate > 0.0 =>
            {
                Some(pair.candidate_pair.available_outgoing_bitrate as u32)
            }
            _ => None,
        })
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        // The callbacks hold the channel; without them it closes with its last sender.
        self.connection.on_ice_candidate(None);
        self.connection.on_connection_state_change(None);
        self.connection.on_track(None);
        self.connection.close();
    }
}

/// The candidate as it goes in a signal.
pub fn candidate_signal(session: u64, candidate: &IceCandidate) -> Signal {
    Signal::Ice {
        session,
        mid: candidate.sdp_mid(),
        line: candidate.sdp_mline_index(),
        candidate: candidate.candidate(),
    }
}

/// Where a connection looks for a way through: the camp's own STUN (ADR-0081) and nothing
/// else. Without it, only addresses of this PC: enough in one network or VPN.
fn configuration(stun: Option<&str>) -> RtcConfiguration {
    let mut config = RtcConfiguration::default();
    config.ice_servers = stun
        .map(|url| IceServer {
            urls: vec![url.to_owned()],
            username: String::new(),
            password: String::new(),
        })
        .into_iter()
        .collect();
    config
}

/// Sends `signal` to one participant of the room, reliably and in order.
pub async fn send(room: &Room, to: &ParticipantIdentity, signal: &Signal) {
    let packet = DataPacket {
        payload: signal.encode(),
        topic: Some(TOPIC.to_owned()),
        reliable: true,
        destination_identities: vec![to.clone()],
    };
    if let Err(e) = room.local_participant().publish_data(packet).await {
        eprintln!("[oc-direct] signal: {e}");
    }
}

/// A signal in a room event, and who sent it.
pub fn received(event: &RoomEvent) -> Option<(ParticipantIdentity, Signal)> {
    let RoomEvent::DataReceived {
        payload,
        topic,
        participant: Some(participant),
        ..
    } = event
    else {
        return None;
    };
    if topic.as_deref() != Some(TOPIC) {
        return None;
    }
    Some((participant.identity(), Signal::decode(payload)?))
}
