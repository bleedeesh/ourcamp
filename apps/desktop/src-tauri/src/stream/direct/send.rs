//! The streamer's side (ADR-0081): a connection of its own to each viewer in the room, the
//! full encoder's pictures going into all of them as they are, at the rate the weakest line
//! carries. Every viewer gets the full layer, as the streamer chose it, and only directly:
//! there is no way round through the camp; a connection that does not come up is tried again
//! (ADR-0109, 0110).
//!
//! ```text
//!                  ┌─► connection to Аня   (full)
//! full encoder ────┼─► connection to Боб   (full)        the encoder's rate: the weakest of
//!                  └─► connection to Вика  (full)        these, never below half the ceiling
//! ```

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use livekit::prelude::*;
use livekit::webrtc::prelude::{
    BitrateSettings, DegradationPreference, MediaStreamTrack, OfferOptions, PeerConnectionState,
    RtpEncodingParameters, RtpTransceiver, RtpTransceiverDirection, RtpTransceiverInit, SdpType,
    SessionDescription, VideoEncoderBackend,
};
use livekit::webrtc::video_track::RtcVideoTrack;
use livekit::webrtc::MediaType;
use tokio::sync::{mpsc, oneshot};

use super::peer::{candidate_signal, received, send, Peer, PeerEvent};
use super::rate::full_target;
use super::signal::Signal;
use super::WATCHING;

/// A direct connection that is not up by then will not be: the viewer hears so, and a new one
/// is tried.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// From a connection that failed to the next try.
const RETRY_WAIT: Duration = Duration::from_secs(5);
/// The least the connection's estimate falls to; below it the picture is mush anyway.
const MIN_BITRATE: u32 = 300_000;

/// What the encoders take from the connections. Shared with the stream's threads.
#[derive(Debug, Default)]
pub struct Steering {
    /// Bits per second the full layer is encoded at; 0 until the first look.
    pub full_target: AtomicU32,
    /// A viewer has just come: its next picture must be a key frame.
    pub full_key: AtomicBool,
    /// For the tests: the most every line may carry, bits per second, as if it were that
    /// short; 0 for no such limit.
    #[cfg(test)]
    pub line_cap: AtomicU32,
}

/// The full layer as a track a connection can carry.
#[derive(Clone)]
pub struct Layers {
    pub full: RtcVideoTrack,
    /// The full layer's ceiling (ADR-0080).
    pub ceiling: u32,
    pub fps: u32,
}

/// One viewer's connection.
struct Viewer {
    session: u64,
    /// `None` once the connection failed; a new one comes after [`RETRY_WAIT`].
    peer: Option<Peer>,
    /// When the connection was opened, or when it failed.
    opened: Instant,
    connected: bool,
    /// The connection's last estimate, for the full layer's rate.
    available: Option<u32>,
}

/// Runs until `stop`: the streamer's half of every direct connection.
pub async fn broadcast(
    room: Arc<Room>,
    layers: Layers,
    steering: Arc<Steering>,
    stun: Option<String>,
    mut stop: oneshot::Receiver<()>,
) {
    let mut events = room.subscribe();
    let (peer_tx, mut peer_events) =
        mpsc::unbounded_channel::<((ParticipantIdentity, u64), PeerEvent)>();
    let mut viewers: HashMap<ParticipantIdentity, Viewer> = HashMap::new();
    let me = room.local_participant().identity();
    let mut next_session = u64::from(rand_seed());
    let mut second = tokio::time::interval(Duration::from_secs(1));

    let context = Context {
        room: &room,
        layers: &layers,
        steering: &steering,
        stun: stun.as_deref(),
        peer_tx: &peer_tx,
    };
    context.look(&me, &mut viewers, &mut next_session).await;
    loop {
        tokio::select! {
            _ = &mut stop => break,
            _ = second.tick() => context.tick(&mut viewers, &mut next_session).await,
            event = events.recv() => match event {
                Some(event) => {
                    if let Some((from, signal)) = received(&event) {
                        context.signal(&mut viewers, &from, signal).await;
                    } else if matches!(
                        event,
                        RoomEvent::ParticipantAttributesChanged { .. }
                            | RoomEvent::ParticipantConnected(_)
                            | RoomEvent::ParticipantDisconnected(_)
                    ) {
                        context.look(&me, &mut viewers, &mut next_session).await;
                    }
                }
                None => break,
            },
            Some(((who, session), event)) = peer_events.recv() => {
                context.peer_event(&mut viewers, &who, session, event).await;
            }
        }
    }
    for (who, viewer) in viewers {
        send(
            &room,
            &who,
            &Signal::Bye {
                session: viewer.session,
            },
        )
        .await;
    }
}

/// A number different in each run, so a viewer never takes a new session for an old one.
fn rand_seed() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.subsec_nanos() ^ (t.as_secs() as u32))
}

struct Context<'a> {
    room: &'a Room,
    layers: &'a Layers,
    steering: &'a Steering,
    stun: Option<&'a str>,
    peer_tx: &'a mpsc::UnboundedSender<((ParticipantIdentity, u64), PeerEvent)>,
}

impl Context<'_> {
    /// Opens a connection to everyone who now watches us, says goodbye to who stopped.
    async fn look(
        &self,
        me: &ParticipantIdentity,
        viewers: &mut HashMap<ParticipantIdentity, Viewer>,
        next_session: &mut u64,
    ) {
        let watching: Vec<ParticipantIdentity> = self
            .room
            .remote_participants()
            .into_values()
            .filter(|p| {
                p.attributes()
                    .get(WATCHING)
                    .is_some_and(|w| w == me.as_str())
            })
            .map(|p| p.identity())
            .collect();
        let gone: Vec<ParticipantIdentity> = viewers
            .keys()
            .filter(|who| !watching.contains(who))
            .cloned()
            .collect();
        for who in gone {
            if let Some(viewer) = viewers.remove(&who) {
                send(
                    self.room,
                    &who,
                    &Signal::Bye {
                        session: viewer.session,
                    },
                )
                .await;
            }
        }
        for who in watching {
            if viewers.contains_key(&who) {
                continue;
            }
            *next_session = next_session.wrapping_add(1);
            match self.open(&who, *next_session).await {
                Ok(viewer) => {
                    viewers.insert(who, viewer);
                }
                Err(e) => {
                    eprintln!("[oc-direct] to {who}: {e}");
                    if let Some(viewer) = viewers.get_mut(&who) {
                        viewer.opened = Instant::now();
                    }
                }
            }
        }
        self.share(viewers);
    }

    /// A connection to `who` with the full layer in it, and the offer on its way.
    async fn open(&self, who: &ParticipantIdentity, session: u64) -> Result<Viewer, String> {
        let peer = Peer::new(self.stun, (who.clone(), session), self.peer_tx)?;
        let init = RtpTransceiverInit {
            direction: RtpTransceiverDirection::SendOnly,
            stream_ids: vec!["oc-stream".to_owned()],
            send_encodings: vec![RtpEncodingParameters {
                max_bitrate: Some(u64::from(self.layers.ceiling)),
                max_framerate: Some(f64::from(self.layers.fps)),
                ..RtpEncodingParameters::default()
            }],
        };
        let transceiver = peer
            .connection
            .add_transceiver(MediaStreamTrack::Video(self.layers.full.clone()), init)
            .map_err(|e| e.to_string())?;
        let sender = transceiver.sender();
        // `WebRTC` only packetizes what the encoders give it (as in the room, ADR-0049).
        sender.set_video_encoder_backend(VideoEncoderBackend::PreEncoded);
        prefer_h264(&transceiver)?;
        let mut parameters = sender.parameters();
        // Not a camera: a sharp picture matters more than a smooth one.
        parameters.set_degradation_preference(DegradationPreference::MaintainResolution);
        sender
            .set_parameters(parameters)
            .map_err(|e| e.to_string())?;
        // Start at the ceiling: a stream must not climb from a megabit for half a minute
        // (ADR-0062). A line that cannot carry it says so within seconds.
        let ceiling = u64::from(self.layers.ceiling);
        peer.connection
            .set_bitrate(BitrateSettings {
                min_bitrate_bps: Some(u64::from(MIN_BITRATE)),
                start_bitrate_bps: Some(ceiling),
                max_bitrate_bps: Some(ceiling + ceiling / 4),
            })
            .map_err(|e| e.to_string())?;
        let offer = peer
            .connection
            .create_offer(OfferOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let sdp = offer.to_string();
        peer.connection
            .set_local_description(offer)
            .await
            .map_err(|e| e.to_string())?;
        send(self.room, who, &Signal::Offer { session, sdp }).await;
        self.steering.full_key.store(true, Ordering::Relaxed);
        Ok(Viewer {
            session,
            peer: Some(peer),
            opened: Instant::now(),
            connected: false,
            available: None,
        })
    }

    async fn signal(
        &self,
        viewers: &mut HashMap<ParticipantIdentity, Viewer>,
        from: &ParticipantIdentity,
        signal: Signal,
    ) {
        let Some(viewer) = viewers.get_mut(from) else {
            return;
        };
        if signal.session() != viewer.session {
            return;
        }
        let Some(peer) = &viewer.peer else { return };
        match signal {
            Signal::Answer { sdp, .. } => {
                let answer = match SessionDescription::parse(&sdp, SdpType::Answer) {
                    Ok(answer) => answer,
                    Err(e) => {
                        eprintln!("[oc-direct] answer of {from}: {e:?}");
                        return;
                    }
                };
                if let Err(e) = peer.connection.set_remote_description(answer).await {
                    eprintln!("[oc-direct] answer of {from}: {e}");
                }
            }
            Signal::Ice {
                mid,
                line,
                candidate,
                ..
            } => peer.add_candidate(&mid, line, &candidate).await,
            // Only the streamer says these.
            Signal::Offer { .. }
            | Signal::Layer { .. }
            | Signal::Relay { .. }
            | Signal::Bye { .. } => {}
        }
    }

    async fn peer_event(
        &self,
        viewers: &mut HashMap<ParticipantIdentity, Viewer>,
        who: &ParticipantIdentity,
        session: u64,
        event: PeerEvent,
    ) {
        let Some(viewer) = viewers.get_mut(who).filter(|v| v.session == session) else {
            return;
        };
        match event {
            PeerEvent::Candidate(candidate) => {
                send(self.room, who, &candidate_signal(session, &candidate)).await;
            }
            PeerEvent::State(PeerConnectionState::Connected) => {
                eprintln!("[oc-direct] {who}: connected directly");
                viewer.connected = true;
            }
            PeerEvent::State(PeerConnectionState::Failed) => self.failed(who, viewer).await,
            PeerEvent::State(_) | PeerEvent::Track(_) => {}
        }
    }

    /// No direct way to this viewer this time: they hear so, and a new connection is tried
    /// after [`RETRY_WAIT`].
    async fn failed(&self, who: &ParticipantIdentity, viewer: &mut Viewer) {
        if viewer.peer.take().is_none() {
            return;
        }
        eprintln!("[oc-direct] {who}: no direct way, trying again");
        viewer.opened = Instant::now();
        viewer.connected = false;
        viewer.available = None;
        send(
            self.room,
            who,
            &Signal::Relay {
                session: viewer.session,
            },
        )
        .await;
    }

    /// Once a second: who waited too long for a connection, whose turn it is for another
    /// try, and what each line carries now for the full layer's rate. Nobody is moved to
    /// another layer for a slow line: the picture keeps what the streamer chose and gives up
    /// bitrate instead (ADR-0109).
    async fn tick(
        &self,
        viewers: &mut HashMap<ParticipantIdentity, Viewer>,
        next_session: &mut u64,
    ) {
        let mut again = Vec::new();
        for (who, viewer) in viewers.iter_mut() {
            match &viewer.peer {
                Some(peer) if viewer.connected => {
                    #[cfg(test)]
                    self.cap_line(peer);
                    viewer.available = peer.available().await;
                }
                Some(_) if viewer.opened.elapsed() > CONNECT_WAIT => {
                    self.failed(who, viewer).await;
                }
                None if viewer.opened.elapsed() > RETRY_WAIT => again.push(who.clone()),
                _ => {}
            }
        }
        for who in again {
            *next_session = next_session.wrapping_add(1);
            match self.open(&who, *next_session).await {
                Ok(viewer) => {
                    viewers.insert(who, viewer);
                }
                Err(e) => eprintln!("[oc-direct] to {who}: {e}"),
            }
        }
        self.share(viewers);
    }

    /// Holds the line to what a test says it carries.
    #[cfg(test)]
    fn cap_line(&self, peer: &Peer) {
        let cap = match self.steering.line_cap.load(Ordering::Relaxed) {
            0 => u64::from(self.layers.ceiling) * 5 / 4,
            cap => u64::from(cap),
        };
        let _ = peer.connection.set_bitrate(BitrateSettings {
            min_bitrate_bps: Some(u64::from(MIN_BITRATE).min(cap)),
            start_bitrate_bps: None,
            max_bitrate_bps: Some(cap),
        });
    }

    /// What the full encoder should do now.
    fn share(&self, viewers: &HashMap<ParticipantIdentity, Viewer>) {
        let target = full_target(
            self.layers.ceiling,
            viewers
                .values()
                .filter(|v| v.connected && v.peer.is_some())
                .filter_map(|v| v.available),
        );
        self.steering.full_target.store(target, Ordering::Relaxed);
    }
}

/// H.264 only, the baseline profile first as `LiveKit` does: every `WebRTC` decodes it.
fn prefer_h264(transceiver: &RtpTransceiver) -> Result<(), String> {
    let capabilities = livekit::rtc_engine::lk_runtime::LkRuntime::instance()
        .pc_factory()
        .get_rtp_sender_capabilities(MediaType::Video);
    let (mut first, mut rest): (Vec<_>, Vec<_>) = capabilities
        .codecs
        .into_iter()
        .filter(|c| c.mime_type.eq_ignore_ascii_case("video/h264"))
        .partition(|c| {
            c.sdp_fmtp_line
                .as_deref()
                .is_some_and(|f| f.contains("profile-level-id=42e01f"))
        });
    first.append(&mut rest);
    if first.is_empty() {
        return Err("this WebRTC has no H.264".to_owned());
    }
    transceiver
        .set_codec_preferences(first)
        .map_err(|e| e.to_string())
}
