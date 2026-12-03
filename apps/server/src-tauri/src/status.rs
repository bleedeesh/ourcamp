//! What the server window shows (ADR-0023): one full snapshot, rebuilt on every change
//! and sent as `server://status`. A missed event loses nothing — the next one is whole.

use oc_proto::{CampState, Channel, Role};
use oc_server::Traffic;
use serde::Serialize;

use crate::address::Reach;

/// Where the camp is in its life.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Phase {
    /// Opening the database, starting LiveKit.
    Starting,
    /// Serving.
    Running,
    /// Did not start; `message` says why, in the server's words.
    Failed { message: String },
}

/// A member as the host sees them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub user_id: String,
    pub name: String,
    pub role: Role,
    /// Name of the campfire they sit at; `None` when not in voice.
    pub campfire: Option<String>,
    /// Its id, to move them elsewhere (ADR-0028).
    pub campfire_id: Option<String>,
    pub mic_muted: bool,
    /// Forbidden to speak until lifted (ADR-0028).
    pub silenced: bool,
    /// Hash of their avatar (ADR-0035); `None` without one.
    pub avatar: Option<String>,
}

/// How busy the camp is (ADR-0090): streams going on and what its LiveKit sends and receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Load {
    pub streams: u32,
    /// kbit/s to the members: what fills the owner's upload. `None` until measured, and always
    /// with a LiveKit not of the camp's own (`external`).
    pub sent_kbps: Option<u32>,
    pub received_kbps: Option<u32>,
    /// Upload the owner gives the server, Mbit/s (ADR-0091); `None` until they say.
    pub upload_mbps: Option<u32>,
    /// Streams at once it allows ([`oc_proto::stream_limit`]).
    pub stream_limit: u32,
    /// Too little upload for a stream beside voice: the window warns.
    pub upload_tight: bool,
    /// The ceilings of stream bitrate, a row a quality (ADR-0122).
    pub ceilings: Vec<CeilingRow>,
    /// What one stream costs the server under them, Mbit/s.
    pub stream_mbps: u32,
}

/// One quality's ceiling of stream bitrate, with what the owner may pick (ADR-0122): the
/// table lives in `oc_proto`, the window only shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CeilingRow {
    pub height: u32,
    pub fps: u32,
    pub mbps: u32,
    pub default_mbps: u32,
    pub choices: Vec<u32>,
}

/// Every quality's row, in order.
fn ceiling_rows(ceilings: &oc_proto::Ceilings) -> Vec<CeilingRow> {
    oc_proto::STREAM_QUALITIES
        .iter()
        .map(|&(height, fps)| CeilingRow {
            height,
            fps,
            mbps: ceilings.mbps(height, fps),
            default_mbps: oc_proto::default_ceiling(height, fps),
            choices: oc_proto::ceiling_choices(height, fps).to_vec(),
        })
        .collect()
}

impl Load {
    fn of(state: &CampState, traffic: Option<Traffic>) -> Self {
        let streams = state
            .presence
            .iter()
            .flat_map(|channel| &channel.members)
            .filter(|m| m.streaming)
            .count();
        let kbps = |bps: u64| u32::try_from(bps.div_ceil(1000)).unwrap_or(u32::MAX);
        let ceilings = state.ceilings();
        Self {
            streams: u32::try_from(streams).unwrap_or(u32::MAX),
            sent_kbps: traffic.map(|t| kbps(t.sent_bps)),
            received_kbps: traffic.map(|t| kbps(t.received_bps)),
            upload_mbps: state.upload_mbps,
            stream_limit: state.stream_limit(),
            upload_tight: oc_proto::upload_is_tight(state.upload_mbps, &ceilings),
            ceilings: ceiling_rows(&ceilings),
            stream_mbps: ceilings.stream_mbps(),
        }
    }
}

/// The whole window, as data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub phase: Phase,
    pub camp_name: String,
    /// Campfires and chats, in display order (ADR-0026).
    pub channels: Vec<Channel>,
    /// `host:port` friends connect to.
    pub address: Option<String>,
    pub fingerprint: Option<String>,
    pub join_link: Option<String>,
    /// The camp's address alone (ADR-0040): the link to give while the camp is open.
    pub open_link: Option<String>,
    /// Anyone with the address may come in (ADR-0040).
    pub open: bool,
    /// Admins first, then moderators, then by name.
    pub members: Vec<Member>,
    /// The camp's own LiveKit; `None` while it restarts.
    pub livekit_pid: Option<u32>,
    /// `None` until the camp runs.
    pub load: Option<Load>,
    /// «Адрес для друзей» (ADR-0037): the choice, what is detected, a note. Filled by the
    /// window's host on every publish, whatever the phase.
    pub reach: Reach,
}

impl ServerStatus {
    pub fn starting() -> Self {
        Self {
            phase: Phase::Starting,
            camp_name: String::new(),
            channels: Vec::new(),
            address: None,
            fingerprint: None,
            join_link: None,
            open_link: None,
            open: false,
            members: Vec::new(),
            livekit_pid: None,
            load: None,
            reach: Reach::default(),
        }
    }

    pub fn failed(message: String) -> Self {
        Self {
            phase: Phase::Failed { message },
            ..Self::starting()
        }
    }
}

/// What does not change while the camp runs. The camp's name and channels do — they
/// come with every [`CampState`].
#[derive(Debug, Clone)]
pub struct Base {
    pub address: String,
    pub fingerprint: String,
    pub join_link: String,
    pub open_link: String,
}

impl Base {
    pub fn of(running: &oc_server::Running) -> Self {
        let join = &running.links.join;
        Self {
            address: format!("{}:{}", join.host, join.port),
            fingerprint: running.fingerprint.to_string(),
            join_link: join.to_string(),
            open_link: running.links.open.to_string(),
        }
    }
}

/// The running camp's snapshot.
pub fn snapshot(
    base: &Base,
    state: &CampState,
    livekit_pid: Option<u32>,
    traffic: Option<Traffic>,
) -> ServerStatus {
    let seat = |user_id: &str| {
        state.presence.iter().find_map(|channel| {
            let present = channel.members.iter().find(|m| m.user_id == user_id)?;
            let name = state
                .channels
                .iter()
                .find(|c| c.id == channel.channel_id)
                .map_or_else(|| channel.channel_id.clone(), |c| c.name.clone());
            Some((channel.channel_id.clone(), name, present.mic_muted))
        })
    };
    let mut members: Vec<Member> = state
        .members
        .iter()
        .map(|m| {
            let seat = seat(&m.user_id);
            Member {
                user_id: m.user_id.clone(),
                name: m.name.clone(),
                role: m.role,
                mic_muted: seat.as_ref().is_some_and(|(_, _, muted)| *muted),
                silenced: m.silenced,
                avatar: m.avatar.clone(),
                campfire_id: seat.as_ref().map(|(id, _, _)| id.clone()),
                campfire: seat.map(|(_, name, _)| name),
            }
        })
        .collect();
    members.sort_by(|a, b| {
        b.role
            .cmp(&a.role)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    ServerStatus {
        phase: Phase::Running,
        camp_name: state.name.clone(),
        channels: state.channels.clone(),
        address: Some(base.address.clone()),
        fingerprint: Some(base.fingerprint.clone()),
        join_link: Some(base.join_link.clone()),
        open_link: Some(base.open_link.clone()),
        open: state.open,
        members,
        livekit_pid,
        load: Some(Load::of(state, traffic)),
        reach: Reach::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oc_proto::{ChannelKind, ChannelPresence, MemberInfo, PresentMember};

    fn base() -> Base {
        Base {
            address: "192.168.1.2:7780".into(),
            fingerprint: "fp".into(),
            join_link: "ourcamp://join".into(),
            open_link: "ourcamp://open".into(),
        }
    }

    fn channel(id: &str, name: &str, kind: ChannelKind) -> Channel {
        Channel {
            id: id.into(),
            name: name.into(),
            kind,
            afk: false,
            closed: false,
        }
    }

    fn member(id: &str, name: &str, role: Role) -> MemberInfo {
        MemberInfo {
            user_id: id.into(),
            name: name.into(),
            role,
            silenced: false,
            avatar: None,
        }
    }

    #[test]
    fn a_fresh_camp_shows_its_name_channels_and_link() {
        let state = CampState {
            name: "Мой сервер".into(),
            channels: vec![
                channel("c0", "Voice", ChannelKind::Voice),
                channel("c1", "Chat", ChannelKind::Text),
            ],
            ..CampState::default()
        };
        let status = snapshot(&base(), &state, Some(42), None);
        assert_eq!(status.phase, Phase::Running);
        assert_eq!(status.camp_name, "Мой сервер");
        assert_eq!(status.channels.len(), 2);
        assert_eq!(status.join_link.as_deref(), Some("ourcamp://join"));
        assert_eq!(status.members, []);
        assert_eq!(status.livekit_pid, Some(42));
        assert_eq!(
            status.load,
            Some(Load {
                streams: 0,
                sent_kbps: None,
                received_kbps: None,
                upload_mbps: None,
                stream_limit: 2,
                upload_tight: false,
                ceilings: ceiling_rows(&oc_proto::Ceilings::default()),
                stream_mbps: 65,
            }),
            "not measured yet"
        );
    }

    #[test]
    fn members_show_their_campfire_by_name_by_role_then_name() {
        let state = CampState {
            name: "x".into(),
            channels: vec![
                channel("c0", "Лобби", ChannelKind::Voice),
                channel("c1", "Катка", ChannelKind::Voice),
            ],
            members: vec![
                member("u2", "лена", Role::Member),
                member("u4", "Боб", Role::Moderator),
                member("u3", "Артём", Role::Member),
                member("u1", "Дима", Role::Admin),
            ],
            presence: vec![ChannelPresence {
                channel_id: "c1".into(),
                members: vec![PresentMember {
                    user_id: "u2".into(),
                    mic_muted: true,
                    streaming: false,
                }],
            }],
            open: false,
            chats: std::collections::BTreeMap::new(),
            upload_mbps: None,
            stream_ceilings: Vec::new(),
        };
        let status = snapshot(&base(), &state, None, None);
        let names: Vec<_> = status.members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            ["Дима", "Боб", "Артём", "лена"],
            "admin, moderator, then by name in any case"
        );
        let lena = &status.members[3];
        assert_eq!(lena.campfire.as_deref(), Some("Катка"));
        assert_eq!(lena.campfire_id.as_deref(), Some("c1"));
        assert!(lena.mic_muted);
        assert_eq!(status.members[2].campfire, None, "not in voice");
    }

    #[test]
    fn the_load_counts_streams_and_rounds_traffic_up_to_kbit() {
        let present = |id: &str, streaming| PresentMember {
            user_id: id.into(),
            mic_muted: false,
            streaming,
        };
        let state = CampState {
            presence: vec![
                ChannelPresence {
                    channel_id: "c0".into(),
                    members: vec![present("u1", true), present("u2", false)],
                },
                ChannelPresence {
                    channel_id: "c1".into(),
                    members: vec![present("u3", true)],
                },
            ],
            upload_mbps: Some(10),
            ..CampState::default()
        };
        let traffic = Traffic {
            sent_bps: 1_234_001,
            received_bps: 999,
        };
        assert_eq!(
            snapshot(&base(), &state, None, Some(traffic)).load,
            Some(Load {
                streams: 2,
                sent_kbps: Some(1235),
                received_kbps: Some(1),
                upload_mbps: Some(10),
                stream_limit: 1,
                upload_tight: true,
                ceilings: ceiling_rows(&oc_proto::Ceilings::default()),
                stream_mbps: 65,
            })
        );
    }

    #[test]
    fn the_window_gets_every_quality_with_its_choices() {
        let state = CampState {
            upload_mbps: Some(300),
            stream_ceilings: vec![oc_proto::StreamCeiling {
                height: 1080,
                fps: 60,
                mbps: 35,
            }],
            ..CampState::default()
        };
        let load = snapshot(&base(), &state, None, None).load.unwrap();
        let row = &load.ceilings[3];
        assert_eq!(
            (row.height, row.fps, row.mbps, row.default_mbps),
            (1080, 60, 35, 25)
        );
        assert_eq!(row.choices, [12, 18, 25, 35, 50]);
        assert_eq!(load.ceilings.len(), 6);
        assert_eq!(
            (load.stream_mbps, load.stream_limit),
            (65, 3),
            "1440p60 stays the heaviest"
        );
    }
}
