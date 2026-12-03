//! # oc-proto
//!
//! The camp API as both sides see it (ADR-0018): JSON shapes, error codes, and the
//! exact bytes a device signs to log in. Server and client depend on this crate, so
//! they cannot drift apart.

use std::collections::BTreeMap;

use oc_invite::{base32, base64url, Fingerprint};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};

/// Bumped on breaking changes; clients refuse servers they do not understand.
pub const API_VERSION: u32 = 1;

/// Domain separation for login signatures: a signature made for anything else
/// (including a future protocol version) can never be replayed as a login.
const LOGIN_CONTEXT: &str = "ourcamp-login-v1";

/// Length of an Ed25519 public key.
pub const PUBLIC_KEY_LEN: usize = 32;

/// Which camp a login is for: what the client checked the camp's certificate against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CampKey<'a> {
    /// The pinned self-signed certificate (a link with `fp`).
    Pinned(&'a Fingerprint),
    /// A domain whose certificate an authority issued (ADR-0042), and the port.
    Named {
        /// The domain, as in the link (any case).
        host: &'a str,
        /// The camp's port.
        port: u16,
    },
}

/// The bytes a device signs to log into `camp`.
///
/// Binding to what the client verified means a signature collected by one camp is
/// worthless at any other (ADR-0018): an impostor has neither the pinned certificate's
/// key nor an authority's certificate for the domain. A fingerprint is base64url and
/// never contains `:`, so the two kinds cannot be mistaken for each other.
#[must_use]
pub fn login_message(camp: CampKey<'_>, nonce: &str) -> Vec<u8> {
    match camp {
        CampKey::Pinned(fp) => format!("{LOGIN_CONTEXT}\n{fp}\n{nonce}"),
        CampKey::Named { host, port } => format!(
            "{LOGIN_CONTEXT}\nname:{}:{port}\n{nonce}",
            host.to_ascii_lowercase()
        ),
    }
    .into_bytes()
}

/// Stable user id derived from a device public key: Crockford base32 of the first 10
/// bytes of its SHA-256 (16 characters, like invite tokens).
#[must_use]
pub fn user_id(public_key: &[u8; PUBLIC_KEY_LEN]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, public_key);
    base32::encode(&digest.as_ref()[..10])
}

/// Whether `signature` is `public_key`'s Ed25519 signature of `message`.
#[must_use]
pub fn verify(public_key: &[u8; PUBLIC_KEY_LEN], message: &[u8], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(message, signature)
        .is_ok()
}

/// Encodes binary fields (keys, signatures, nonces) for JSON.
#[must_use]
pub fn encode_bytes(bytes: &[u8]) -> String {
    base64url::encode(bytes)
}

/// Decodes a binary JSON field.
#[must_use]
pub fn decode_bytes(s: &str) -> Option<Vec<u8>> {
    base64url::decode(s)
}

// ---- avatars (ADR-0035) ----

/// The largest avatar a camp keeps. The app sends a 128×128 picture of a few kilobytes.
pub const MAX_AVATAR_BYTES: usize = 96 * 1024;

/// Picture formats an avatar may be in: what webviews encode from a canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarFormat {
    /// `image/webp`: what webviews that can encode it make.
    Webp,
    /// `image/png`: the fallback where a webview cannot encode WebP.
    Png,
}

impl AvatarFormat {
    /// The format by the file's own signature, never by what the sender claims.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else {
            None
        }
    }

    /// Its media type.
    #[must_use]
    pub fn mime(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Png => "image/png",
        }
    }
}

/// Names one version of an avatar: base64url of the first 12 bytes of its SHA-256 (16
/// characters). Snapshots carry it; apps fetch the picture only when it changes.
#[must_use]
pub fn avatar_hash(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    encode_bytes(&digest.as_ref()[..12])
}

// ---- chats (M5, ADR-0044) ----

/// The longest message, in characters.
pub const MAX_MESSAGE_CHARS: usize = 2000;
/// The largest photo a camp keeps. The app sends one at most 1600 px on its long side.
pub const MAX_PHOTO_BYTES: usize = 2 * 1024 * 1024;
/// The largest GIF a camp keeps: it goes as it is, re-encoding would stop it moving (ADR-0076).
pub const MAX_GIF_BYTES: usize = 8 * 1024 * 1024;
/// The largest side a photo may claim, in pixels.
pub const MAX_PHOTO_SIDE: u32 = 4096;
/// The longest address of a link card, in bytes.
pub const MAX_LINK_URL_BYTES: usize = 2048;
/// The longest title of a link card, in characters.
pub const MAX_LINK_TITLE_CHARS: usize = 200;
/// The longest description of a link card, in characters.
pub const MAX_LINK_DESCRIPTION_CHARS: usize = 300;
/// The most messages one history request returns.
pub const MAX_HISTORY: u32 = 100;

/// Picture formats a photo may be in: what webviews encode, and what cameras save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoFormat {
    /// `image/webp`.
    Webp,
    /// `image/png`.
    Png,
    /// `image/jpeg`.
    Jpeg,
    /// `image/gif`.
    Gif,
}

impl PhotoFormat {
    /// The format by the file's own signature, never by what the sender claims.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        match AvatarFormat::sniff(bytes) {
            Some(AvatarFormat::Webp) => Some(Self::Webp),
            Some(AvatarFormat::Png) => Some(Self::Png),
            None if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) => Some(Self::Jpeg),
            None if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") => Some(Self::Gif),
            None => None,
        }
    }

    /// Its media type.
    #[must_use]
    pub fn mime(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
        }
    }

    /// The most bytes a camp keeps of a photo in this format.
    #[must_use]
    pub fn max_bytes(self) -> usize {
        match self {
            Self::Webp | Self::Png | Self::Jpeg => MAX_PHOTO_BYTES,
            Self::Gif => MAX_GIF_BYTES,
        }
    }
}

/// A photo in a message: which one, and its size for laying it out before it loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Photo {
    /// [`avatar_hash`] of its bytes, as `POST /api/v1/photos` answered.
    pub hash: String,
    /// Pixels, 1–[`MAX_PHOTO_SIDE`].
    pub width: u32,
    /// Pixels, 1–[`MAX_PHOTO_SIDE`].
    pub height: u32,
}

/// A preview of a link in a message (ADR-0077). Its sender's app made it; apps show the
/// site's name from `url`, never from what a page said about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCard {
    /// `http` or `https`, standing in the message's text ([`LinkCard::stands_in`]).
    pub url: String,
    /// Up to [`MAX_LINK_TITLE_CHARS`]; empty only with a picture.
    pub title: String,
    /// Up to [`MAX_LINK_DESCRIPTION_CHARS`]; may be empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// A picture uploaded with `POST /api/v1/photos` just before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Photo>,
}

impl LinkCard {
    /// Whether the address is one the card may name: of the web, within the limit.
    #[must_use]
    pub fn has_web_url(&self) -> bool {
        self.url.len() <= MAX_LINK_URL_BYTES && Self::after_scheme(&self.url).is_some()
    }

    /// Whether the message's text shows this address, so a card cannot lead elsewhere than
    /// what it is attached to. A link written as `www.…` has its scheme only in the card.
    #[must_use]
    pub fn stands_in(&self, text: &str) -> bool {
        Self::after_scheme(&self.url).is_some_and(|rest| !rest.is_empty() && text.contains(rest))
    }

    fn after_scheme(url: &str) -> Option<&str> {
        url.strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
    }
}

/// One message in a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// The chat (a text channel).
    pub channel_id: String,
    /// 1, 2, 3… within the chat: unread = the chat's last `seq` − the last one read.
    pub seq: u64,
    /// See [`user_id`]. The author may have left since.
    pub author_id: String,
    /// The author's name when they wrote it: for authors no longer in the camp.
    pub author_name: String,
    /// Unix time, milliseconds.
    pub sent_at: i64,
    /// Up to [`MAX_MESSAGE_CHARS`]; empty only with a photo.
    pub text: String,
    /// At most one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Photo>,
    /// A preview of a link in the text, at most one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkCard>,
    /// Removed (ADR-0048): the text and the photo are gone, the number stays taken.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// `POST /api/v1/channels/{id}/messages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMessage {
    /// What to say; may be empty with a photo.
    pub text: String,
    /// A photo uploaded with `POST /api/v1/photos` just before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<Photo>,
    /// A preview of a link in `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkCard>,
}

/// `GET /api/v1/channels/{id}/messages`: oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    /// Up to the asked `limit`, all with `seq` below the asked `before`.
    pub messages: Vec<ChatMessage>,
}

/// `POST /api/v1/photos`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoUploaded {
    /// What a message names it by.
    pub hash: String,
}

// ---- camp ----

/// What a channel is for (ADR-0026).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    /// A campfire: a LiveKit room.
    #[default]
    Voice,
    /// A chat (M5).
    Text,
}

/// A channel: a campfire ("костёр") or a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// Stable id; for a campfire also the LiveKit room name.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Absent in older camps' answers = voice.
    #[serde(default)]
    pub kind: ChannelKind,
    /// The system AFK campfire: always there, cannot be removed; whoever sits there has
    /// mic and sound off (ADR-0025). Absent in older camps' answers = `false`.
    #[serde(default)]
    pub afk: bool,
    /// A closed campfire (ADR-0098): moderators and admins come in by themselves, anyone
    /// else only when one of them moves them in. Absent in older camps' answers = `false`.
    #[serde(default)]
    pub closed: bool,
}

/// `GET /api/v1/camp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CampInfo {
    /// [`API_VERSION`] of the server.
    pub api_version: u32,
    /// Display name.
    pub name: String,
    /// Channels in display order.
    pub channels: Vec<Channel>,
    /// Anyone with the address may come in, no invite (ADR-0040). Absent in older
    /// answers = `false`.
    #[serde(default)]
    pub open: bool,
}

/// `GET /api/v1/invites/{token}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteInfo {
    /// Join or admin claim.
    pub kind: InviteKindDto,
    /// Whether redeeming it would work now.
    pub usable: bool,
}

/// Invite kind on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InviteKindDto {
    /// Friends invite.
    Join,
    /// One-time admin key.
    Claim,
    /// No invite: an open camp's address (ADR-0040). Never on the wire from a server;
    /// the app uses it for what a link leads to.
    Open,
}

// ---- login ----

/// `POST /api/v1/auth/challenge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    /// Random, single-use, short-lived; goes into [`login_message`].
    pub nonce: String,
}

/// `POST /api/v1/auth/login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    /// Ed25519 public key (base64url).
    pub public_key: String,
    /// Display name the user chose.
    pub name: String,
    /// From [`Challenge`].
    pub nonce: String,
    /// Signature of [`login_message`] (base64url).
    pub signature: String,
    /// Invite token: required on first login, ignored later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
}

/// Camp role of a member (ADR-0026). The owner — whoever runs the server — is not a
/// member and has no role here. Ordered: a role can do everything the ones below can.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Joined with the friends link.
    Member,
    /// Kicks, moves, mutes.
    Moderator,
    /// Plus the camp's name, channels and moderators.
    Admin,
}

impl Role {
    /// Whether this role may move someone of `target`'s role (ADR-0029): moderators and
    /// admins, over their own rank and below. The owner (the server window) moves anyone.
    #[must_use]
    pub fn moves(self, target: Role) -> bool {
        self >= Role::Moderator && target <= self
    }

    /// Whether this role may kick or silence someone of `target`'s role (ADR-0033):
    /// moderators and admins, over lower ranks only — a moderator does not kick a
    /// moderator, nor an admin an admin; that is the owner's call.
    #[must_use]
    pub fn governs(self, target: Role) -> bool {
        self >= Role::Moderator && target < self
    }

    /// Whether this role may add channels, rename them, close and open them (ADR-0098).
    #[must_use]
    pub fn edits_channels(self) -> bool {
        self >= Role::Moderator
    }

    /// Whether this role may remove channels (ADR-0098): admins only — a removed chat takes
    /// its messages with it.
    #[must_use]
    pub fn removes_channels(self) -> bool {
        self >= Role::Admin
    }

    /// Whether this role comes into a closed campfire by itself (ADR-0098).
    #[must_use]
    pub fn enters_closed(self) -> bool {
        self >= Role::Moderator
    }
}

/// `PUT /api/v1/members/{userId}/silenced` (ADR-0033).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSilenced {
    /// Forbidden to speak until lifted.
    pub silenced: bool,
}

/// The longest name a member can have, in characters.
pub const MAX_NAME_CHARS: usize = 32;

/// A member's name as a camp keeps it, or `None` for one it refuses: empty after trimming,
/// too long, or with control characters.
#[must_use]
pub fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    let fits = !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control);
    fits.then(|| name.to_owned())
}

/// `PUT /api/v1/members/me/name` (ADR-0057).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetName {
    /// The new name; see [`clean_name`].
    pub name: String,
}

/// `POST /api/v1/members/{userId}/move` (ADR-0029).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveMember {
    /// The voice channel to move them to.
    pub channel_id: String,
}

/// `POST /api/v1/channels` (ADR-0098): a moderator or admin adds a channel; the answer is
/// the [`Channel`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewChannel {
    /// Display name, 1 to 32 characters.
    pub name: String,
    /// Campfire or chat.
    #[serde(default)]
    pub kind: ChannelKind,
    /// Closed from the start; campfires only.
    #[serde(default)]
    pub closed: bool,
}

/// `PUT /api/v1/channels/{id}` (ADR-0098): what changes; what is absent stays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelChange {
    /// New display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Closed or open; campfires only, never the AFK one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
}

/// Successful login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    /// Bearer token for further requests.
    pub session: String,
    /// See [`user_id`].
    pub user_id: String,
    /// Role in this camp.
    pub role: Role,
}

/// `GET /api/v1/invites/current` (members only): the friends invite token, so the app
/// can offer "copy invite" — the link is built from the camp address it already knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentInvite {
    /// Friends invite token.
    pub token: String,
}

// ---- voice ----

/// `POST /api/v1/channels/{id}/token`. The voice server is the camp itself:
/// `wss://<the address the API was reached at>`, path `/rtc` (ADR-0019).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomToken {
    /// LiveKit access token (JWT).
    pub token: String,
}

// ---- live camp state ----

/// A message on `GET /api/v1/events` (WebSocket, `Authorization: Bearer`): JSON text
/// frames tagged by `type`. The server sends `state` on connect and on every change;
/// `moved` and `kicked` go only to the member they are about (ADR-0028).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CampEvent {
    /// Full snapshot: a missed message can never leave a client out of sync.
    State(CampState),
    /// A moderator moved you: join this campfire.
    #[serde(rename_all = "camelCase")]
    Moved {
        /// The campfire to join.
        channel_id: String,
    },
    /// You were removed from the camp; the stream ends after this.
    Kicked,
    /// Someone wrote in a chat (ADR-0044); everyone gets it.
    Message(ChatMessage),
    /// A message was removed (ADR-0048); everyone gets it.
    #[serde(rename_all = "camelCase")]
    MessageDeleted {
        /// The chat.
        channel_id: String,
        /// The message's number there.
        seq: u64,
    },
}

/// The camp as it is now: its name and channels, who is in it and who sits at which
/// campfire. Renames and channel changes travel here too (ADR-0026).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CampState {
    /// Display name of the camp.
    pub name: String,
    /// Channels in display order.
    pub channels: Vec<Channel>,
    /// Every member of the camp, sorted by id.
    pub members: Vec<MemberInfo>,
    /// Campfires with people in them, in channel order.
    pub presence: Vec<ChannelPresence>,
    /// Anyone with the address may come in (ADR-0040).
    #[serde(default)]
    pub open: bool,
    /// Chat id → the `seq` of its last message, for chats with any (ADR-0044): what an
    /// app compares with what it has read, and how it notices messages it missed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chats: BTreeMap<String, u64>,
    /// How much of their upload the owner gives the server, Mbit/s (ADR-0091); `None` until
    /// they say. The limit of streams follows from it: [`stream_limit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_mbps: Option<u32>,
    /// The ceilings of stream bitrate the owner changed (ADR-0122); the others are
    /// [`Ceilings::default`]. Apps stream by them, and the limit of streams follows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stream_ceilings: Vec<StreamCeiling>,
}

impl CampState {
    /// The ceilings of stream bitrate in force here (ADR-0122).
    #[must_use]
    pub fn ceilings(&self) -> Ceilings {
        Ceilings::with(&self.stream_ceilings)
    }

    /// How many streams this camp carries at once: [`stream_limit`].
    #[must_use]
    pub fn stream_limit(&self) -> u32 {
        stream_limit(self.upload_mbps, &self.ceilings())
    }
}

/// One quality's ceiling of stream bitrate, as the owner set it (ADR-0122).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamCeiling {
    /// 720, 1080 or 1440.
    pub height: u32,
    /// 30 or 60.
    pub fps: u32,
    /// Mbit/s.
    pub mbps: u32,
}

/// The qualities a stream may have, in the order of the tables below: height and frames a second.
pub const STREAM_QUALITIES: [(u32, u32); 6] = [
    (720, 30),
    (720, 60),
    (1080, 30),
    (1080, 60),
    (1440, 30),
    (1440, 60),
];

/// The ceilings when the owner changed nothing, Mbit/s (ADR-0119): what game streaming with a
/// low-latency hardware encoder takes.
const DEFAULT_CEILINGS: [u32; 6] = [6, 10, 12, 25, 20, 35];

/// What the owner may pick for each quality, Mbit/s (ADR-0122): from about half the default to
/// twice it, the default among them.
const CEILING_CHOICES: [[u32; 5]; 6] = [
    [3, 4, 6, 9, 12],
    [5, 8, 10, 15, 20],
    [6, 9, 12, 18, 25],
    [12, 18, 25, 35, 50],
    [10, 15, 20, 30, 40],
    [20, 25, 35, 50, 70],
];

/// The row of a quality in the tables: a height between rows goes by the row below it, as does
/// a rate under 60.
#[must_use]
pub const fn quality_row(height: u32, fps: u32) -> usize {
    let row = match height {
        ..=1079 => 0,
        1080..=1439 => 2,
        _ => 4,
    };
    if fps >= 60 {
        row + 1
    } else {
        row
    }
}

/// What the owner may pick for a quality, Mbit/s.
#[must_use]
pub const fn ceiling_choices(height: u32, fps: u32) -> [u32; 5] {
    CEILING_CHOICES[quality_row(height, fps)]
}

/// The ceiling of a quality when the owner changed nothing, Mbit/s.
#[must_use]
pub const fn default_ceiling(height: u32, fps: u32) -> u32 {
    DEFAULT_CEILINGS[quality_row(height, fps)]
}

/// Whether `mbps` is among [`ceiling_choices`] for the quality: what the camp accepts.
#[must_use]
pub fn is_ceiling_choice(height: u32, fps: u32, mbps: u32) -> bool {
    STREAM_QUALITIES.contains(&(height, fps)) && ceiling_choices(height, fps).contains(&mbps)
}

/// The ceilings of stream bitrate in force, Mbit/s, for every quality (ADR-0122).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ceilings([u32; 6]);

impl Default for Ceilings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Ceilings {
    /// The ceilings when the owner changed nothing (ADR-0119).
    pub const DEFAULT: Self = Self(DEFAULT_CEILINGS);

    /// The defaults with the owner's changes over them; a row that is no choice is left out,
    /// as from a newer camp.
    #[must_use]
    pub fn with(changed: &[StreamCeiling]) -> Self {
        let mut rows = DEFAULT_CEILINGS;
        for c in changed {
            if is_ceiling_choice(c.height, c.fps, c.mbps) {
                rows[quality_row(c.height, c.fps)] = c.mbps;
            }
        }
        Self(rows)
    }

    /// The ceiling of a quality, Mbit/s.
    #[must_use]
    pub const fn mbps(&self, height: u32, fps: u32) -> u32 {
        self.0[quality_row(height, fps)]
    }

    /// The ceiling of a quality, bit/s: what the encoder is given.
    #[must_use]
    pub const fn bits(&self, height: u32, fps: u32) -> u32 {
        self.mbps(height, fps).saturating_mul(1_000_000)
    }

    /// The highest ceiling: the most a stream can cost.
    #[must_use]
    pub fn heaviest(&self) -> u32 {
        self.0.into_iter().max().unwrap_or_default()
    }

    /// What one stream takes from the server, Mbit/s: the heaviest picture at 90 % of its
    /// ceiling (the rate the encoder keeps to, ADR-0109), to two viewers, and its sound to
    /// ten (~1.3, ADR-0114, 0119). Each viewer gets the whole picture: a stream with more
    /// viewers costs more. 65 with the defaults.
    #[must_use]
    pub fn stream_mbps(&self) -> u32 {
        (self.heaviest() * 18).div_ceil(10) + 2
    }
}

/// Upload speeds the server window offers, Mbit/s (ADR-0091).
pub const UPLOAD_CHOICES: [u32; 8] = [10, 20, 50, 100, 200, 300, 500, 1000];

/// Streams at once when the owner has not given the upload (ADR-0091).
pub const STREAMS_UNSET: u32 = 2;
/// Never more streams than this, whatever the upload.
pub const MAX_STREAMS: u32 = 10;
/// What voice takes, Mbit/s: a channel of 10 without DTX is about 7 (ADR-0008).
const VOICE_MBPS: u32 = 8;

/// How many streams a server may carry at once with `upload_mbps` of upload (ADR-0091):
/// 80 % of it, less voice, by the cost of a stream under `ceilings` ([`Ceilings::stream_mbps`],
/// ADR-0122); at least one, at most [`MAX_STREAMS`].
#[must_use]
pub fn stream_limit(upload_mbps: Option<u32>, ceilings: &Ceilings) -> u32 {
    let Some(upload) = upload_mbps else {
        return STREAMS_UNSET;
    };
    let budget = (upload / 5).saturating_mul(4);
    let streams = budget.saturating_sub(VOICE_MBPS) / ceilings.stream_mbps();
    streams.clamp(1, MAX_STREAMS)
}

/// Whether `upload_mbps` is too little for even one stream beside voice: the window warns.
#[must_use]
pub fn upload_is_tight(upload_mbps: Option<u32>, ceilings: &Ceilings) -> bool {
    match upload_mbps {
        Some(upload) => (upload / 5).saturating_mul(4) < VOICE_MBPS + ceilings.stream_mbps(),
        None => false,
    }
}

/// A camp member's profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberInfo {
    /// See [`user_id`].
    pub user_id: String,
    /// Display name.
    pub name: String,
    /// Role in the camp.
    pub role: Role,
    /// Not allowed to speak until a moderator lifts it (ADR-0028). Absent in older
    /// answers = `false`.
    #[serde(default)]
    pub silenced: bool,
    /// Hash of their avatar ([`avatar_hash`]), `None` without one (ADR-0035).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

/// People at one campfire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelPresence {
    /// Channel id.
    pub channel_id: String,
    /// Sorted by user id.
    pub members: Vec<PresentMember>,
}

/// Someone at a campfire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentMember {
    /// See [`user_id`].
    pub user_id: String,
    /// No microphone published, or it is muted.
    pub mic_muted: bool,
    /// Showing their screen (ADR-0049). Absent from servers older than streams.
    #[serde(default)]
    pub streaming: bool,
}

// ---- link reports (ADR-0113) ----

/// How LiveKit rates a member's connection: the scale its clients show (ADR-0030).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkGrade {
    /// Nothing to notice.
    Excellent,
    /// Some loss or delay, voice still clean.
    Good,
    /// Voice breaks up.
    Poor,
    /// Nothing gets through.
    Lost,
}

/// A member's connection to the camp as their app measures it, sent while they are in voice
/// (ADR-0113): what lets the owner's log tell one member's bad internet from the server's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkReport {
    /// LiveKit's rating.
    pub grade: LinkGrade,
    /// Round trip to the camp, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u32>,
    /// Share of the voice packets from the camp lost on the way since the last report, %.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_in_pct: Option<f32>,
    /// Share of our packets the camp says it did not get, %.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_out_pct: Option<f32>,
    /// Jitter of the voices arriving, ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jitter_ms: Option<u32>,
    /// How our own stream went since the last report, while we stream (ADR-0115).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<StreamStats>,
    /// How the stream we watch reached us since the last report (ADR-0115).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<WatchStats>,
}

/// The streamer's side of a stream over some seconds, for the camp's log (ADR-0115): whether
/// the source gave the pictures, and how many of them were new.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamStats {
    /// Over how long, s.
    pub seconds: u32,
    /// The chosen height.
    pub height: u32,
    /// The chosen frames a second.
    pub fps: u32,
    /// Frames the source made.
    pub made: u32,
    /// Of them, those the capture was too busy for.
    pub missed: u32,
    /// Of them, those the pace thinned out: a source faster than the stream.
    pub thinned: u32,
    /// Of those sent, the ones showing the same picture as the one before.
    pub same: u32,
    /// Frames sent.
    pub sent: u32,
    /// Of them, repeats of the last picture while the source gave none.
    pub repeated: u32,
    /// New pictures sent: what a viewer can see change.
    pub new: u32,
    /// The longest wait between two frames from the source, ms.
    pub longest_ms: u32,
    /// The rate the encoder was last given, kbit/s.
    pub kbps: u32,
}

/// A viewer's side of a stream over some seconds, for the camp's log (ADR-0115).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WatchStats {
    /// Whose stream: their `userId`.
    pub streamer: String,
    /// Over how long, s.
    pub seconds: u32,
    /// The picture's height.
    pub height: u32,
    /// Frames that arrived.
    pub arrived: u32,
    /// Of them, those with a new picture.
    pub new: u32,
    /// New pictures put on the screen.
    pub shown: u32,
    /// Of the new pictures, those that came after their moment to be shown.
    pub late: u32,
    /// The usual step between two new pictures shown, ms.
    pub usual_ms: f32,
    /// The longest such step, ms.
    pub longest_ms: u32,
    /// Steps over one and a half of the usual: what the eye sees as a jerk.
    pub jerks: u32,
    /// How long pictures waited to be shown evenly, ms.
    pub delay_ms: u32,
    /// What the stream's picture brought, kbit/s, with its packets' headers; 0 from an app
    /// that does not count it (before ADR-0120).
    pub kbps: u32,
}

/// How often an app in voice sends its [`LinkReport`].
pub const LINK_REPORT_SECS: u64 = 10;

// ---- errors ----

/// Machine-readable error code; the client maps it to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Malformed request.
    BadRequest,
    /// First login without an invite.
    InviteRequired,
    /// Invite unknown, or an admin key (retired by ADR-0026).
    InviteInvalid,
    /// The member's role does not allow the action (ADR-0026).
    Forbidden,
    /// Signature does not verify.
    BadSignature,
    /// Nonce unknown, expired or reused.
    NonceInvalid,
    /// Missing or expired session.
    Unauthorized,
    /// No such resource.
    NotFound,
    /// Moving someone who is not in voice right now (ADR-0029).
    NotInVoice,
    /// Writing while forbidden to speak (ADR-0044): it covers the chats too.
    Silenced,
    /// Writing faster than a person does (ADR-0048); a moment later it goes through.
    TooFast,
    /// The server carries as many streams as its owner allows (ADR-0091).
    TooManyStreams,
    /// The campfire is closed: only moderators and admins come in by themselves, others
    /// when moved in (ADR-0098).
    ChannelClosed,
    /// Server-side failure.
    Internal,
}

/// Body of every error response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// What went wrong.
    pub error: ErrorCode,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn key() -> Ed25519KeyPair {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    fn public(key: &Ed25519KeyPair) -> [u8; PUBLIC_KEY_LEN] {
        key.public_key().as_ref().try_into().unwrap()
    }

    #[test]
    fn moderators_and_admins_move_their_rank_and_below() {
        use Role::{Admin, Member, Moderator};
        assert!(
            !Member.moves(Member),
            "members only move themselves, by joining"
        );
        assert!(Moderator.moves(Member) && Moderator.moves(Moderator));
        assert!(!Moderator.moves(Admin));
        assert!(Admin.moves(Admin) && Admin.moves(Member));
    }

    #[test]
    fn avatars_are_known_by_their_signature_not_their_claim() {
        let webp = b"RIFF\x10\0\0\0WEBPVP8 ";
        assert_eq!(AvatarFormat::sniff(webp), Some(AvatarFormat::Webp));
        assert_eq!(
            AvatarFormat::sniff(b"\x89PNG\r\n\x1a\n\0\0"),
            Some(AvatarFormat::Png)
        );
        assert_eq!(AvatarFormat::sniff(b"GIF89a"), None);
        assert_eq!(
            AvatarFormat::sniff(b"<svg onload=alert(1)>"),
            None,
            "no SVG: it runs code"
        );
        assert_eq!(AvatarFormat::sniff(b"RIFF"), None, "too short");
        let hash = avatar_hash(webp);
        assert_eq!(hash.len(), 16);
        assert_eq!(hash, avatar_hash(webp), "stable");
        assert_ne!(hash, avatar_hash(b"other"));
    }

    #[test]
    fn kicking_and_silencing_reach_lower_ranks_only() {
        use Role::{Admin, Member, Moderator};
        assert!(!Member.governs(Member));
        assert!(Moderator.governs(Member));
        assert!(
            !Moderator.governs(Moderator),
            "moderators do not kick each other"
        );
        assert!(Admin.governs(Moderator) && Admin.governs(Member));
        assert!(!Admin.governs(Admin), "only the owner kicks an admin");
    }

    #[test]
    fn login_message_is_domain_separated_and_bound_to_the_camp() {
        let a = login_message(CampKey::Pinned(&Fingerprint([1; 32])), "n");
        let b = login_message(CampKey::Pinned(&Fingerprint([2; 32])), "n");
        assert!(a.starts_with(b"ourcamp-login-v1\n"));
        assert_ne!(a, b);
        let named = |host, port| login_message(CampKey::Named { host, port }, "n");
        assert_eq!(
            named("OurCamp.kz", 7780),
            b"ourcamp-login-v1\nname:ourcamp.kz:7780\nn"
        );
        assert_ne!(
            named("ourcamp.kz", 7780),
            named("ourcamp.kz", 7781),
            "another port, another camp"
        );
        assert_ne!(named("ourcamp.kz", 7780), named("evil.kz", 7780));
    }

    #[test]
    fn signature_verifies_only_for_its_message_and_key() {
        let k = key();
        let msg = login_message(CampKey::Pinned(&Fingerprint([1; 32])), "nonce");
        let sig = k.sign(&msg);
        assert!(verify(&public(&k), &msg, sig.as_ref()));
        let other_camp = login_message(CampKey::Pinned(&Fingerprint([2; 32])), "nonce");
        assert!(
            !verify(&public(&k), &other_camp, sig.as_ref()),
            "replay at another camp"
        );
        assert!(
            !verify(&public(&key()), &msg, sig.as_ref()),
            "someone else's key"
        );
        assert!(!verify(&public(&k), &msg, &[0; 64]));
    }

    #[test]
    fn user_id_is_stable_short_and_key_specific() {
        let k = key();
        let id = user_id(&public(&k));
        assert_eq!(id.len(), 16);
        assert_eq!(id, user_id(&public(&k)));
        assert_ne!(id, user_id(&public(&key())));
    }

    #[test]
    fn camp_events_are_tagged_by_type() {
        let event = CampEvent::State(CampState {
            name: "Вечерний кооп".into(),
            channels: vec![Channel {
                id: "c1".into(),
                name: "Chat".into(),
                kind: ChannelKind::Text,
                afk: false,
                closed: false,
            }],
            members: vec![MemberInfo {
                user_id: "u".into(),
                name: "Лена".into(),
                role: Role::Moderator,
                silenced: true,
                avatar: Some("AAAAAAAAAAAAAAAA".into()),
            }],
            presence: vec![ChannelPresence {
                channel_id: "c0".into(),
                members: vec![PresentMember {
                    user_id: "u".into(),
                    mic_muted: true,
                    streaming: true,
                }],
            }],
            open: true,
            chats: BTreeMap::from([("c1".into(), 7)]),
            upload_mbps: Some(100),
            stream_ceilings: vec![StreamCeiling {
                height: 1440,
                fps: 60,
                mbps: 50,
            }],
        });
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "state");
        assert_eq!(json["members"][0]["role"], "moderator");
        assert_eq!(json["members"][0]["silenced"], true);
        assert_eq!(json["members"][0]["avatar"], "AAAAAAAAAAAAAAAA");
        assert_eq!(json["open"], true);
        let moved = serde_json::to_value(CampEvent::Moved {
            channel_id: "c0".into(),
        })
        .unwrap();
        assert_eq!(
            moved,
            serde_json::json!({ "type": "moved", "channelId": "c0" })
        );
        assert_eq!(
            serde_json::to_value(CampEvent::Kicked).unwrap(),
            serde_json::json!({ "type": "kicked" })
        );
        assert_eq!(json["channels"][0]["kind"], "text");
        assert!(Role::Admin > Role::Moderator && Role::Moderator > Role::Member);
        let old: Channel = serde_json::from_str(r#"{"id":"c0","name":"Лобби"}"#).unwrap();
        assert_eq!(
            (old.kind, old.afk),
            (ChannelKind::Voice, false),
            "older camps"
        );
        assert_eq!(json["presence"][0]["channelId"], "c0");
        assert_eq!(json["presence"][0]["members"][0]["micMuted"], true);
        assert_eq!(json["presence"][0]["members"][0]["streaming"], true);
        assert_eq!(json["chats"]["c1"], 7);
        assert_eq!(json["uploadMbps"], 100);
        assert_eq!(
            json["streamCeilings"],
            serde_json::json!([{ "height": 1440, "fps": 60, "mbps": 50 }])
        );
        assert_eq!(serde_json::from_value::<CampEvent>(json).unwrap(), event);
    }

    #[test]
    fn the_stream_limit_follows_the_upload() {
        let defaults = Ceilings::default();
        let limits: Vec<u32> = UPLOAD_CHOICES
            .iter()
            .map(|&mbps| stream_limit(Some(mbps), &defaults))
            .collect();
        assert_eq!(limits, [1, 1, 1, 1, 2, 3, 6, 10]);
        assert_eq!(stream_limit(None, &defaults), STREAMS_UNSET);
        assert_eq!(
            stream_limit(Some(0), &defaults),
            1,
            "one stream is always allowed"
        );
        assert_eq!(stream_limit(Some(u32::MAX), &defaults), MAX_STREAMS);
        assert!(upload_is_tight(Some(50), &defaults));
        assert!(!upload_is_tight(Some(100), &defaults));
        assert!(!upload_is_tight(None, &defaults));
    }

    #[test]
    fn the_owners_ceilings_set_the_bitrate_and_the_cost_of_a_stream() {
        let defaults = Ceilings::default();
        assert_eq!(
            defaults.stream_mbps(),
            65,
            "as before the ceilings could change"
        );
        assert_eq!(defaults.bits(1440, 60), 35_000_000);
        assert_eq!(defaults.mbps(1080, 30), 12);
        assert_eq!(defaults.mbps(900, 60), 10, "between rows: the row below");
        for (height, fps) in STREAM_QUALITIES {
            assert!(
                ceiling_choices(height, fps).contains(&default_ceiling(height, fps)),
                "{height}p{fps}: the default is a choice"
            );
        }
        let state = CampState {
            upload_mbps: Some(300),
            stream_ceilings: vec![
                StreamCeiling {
                    height: 1440,
                    fps: 60,
                    mbps: 70,
                },
                // Not a choice: from a newer camp, or a broken one.
                StreamCeiling {
                    height: 1080,
                    fps: 60,
                    mbps: 1000,
                },
            ],
            ..CampState::default()
        };
        let ceilings = state.ceilings();
        assert_eq!(ceilings.mbps(1440, 60), 70);
        assert_eq!(ceilings.mbps(1080, 60), 25);
        // 70 at 90 % to two viewers and sound: 128; 300 Mbit/s carries one.
        assert_eq!(ceilings.stream_mbps(), 128);
        assert_eq!(state.stream_limit(), 1);
        let light = Ceilings::with(&[StreamCeiling {
            height: 1440,
            fps: 60,
            mbps: 20,
        }]);
        // Now 1080p60 is the heaviest: 25 → 47 a stream, 4 on 300 Mbit/s.
        assert_eq!(light.stream_mbps(), 47);
        assert_eq!(stream_limit(Some(300), &light), 4);
        assert!(!is_ceiling_choice(1440, 60, 36));
        assert!(!is_ceiling_choice(900, 60, 10), "only the six qualities");
    }

    #[test]
    fn a_chat_message_travels_flat_and_without_an_absent_photo() {
        let message = ChatMessage {
            channel_id: "c1".into(),
            seq: 3,
            author_id: "u".into(),
            author_name: "Лена".into(),
            sent_at: 1_790_000_000_000,
            text: "Привет".into(),
            photo: None,
            link: None,
            deleted: false,
        };
        let json = serde_json::to_value(CampEvent::Message(message.clone())).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "message", "channelId": "c1", "seq": 3, "authorId": "u",
                "authorName": "Лена", "sentAt": 1_790_000_000_000_i64, "text": "Привет",
            })
        );
        assert_eq!(
            serde_json::from_value::<CampEvent>(json).unwrap(),
            CampEvent::Message(message)
        );
        assert_eq!(
            serde_json::to_value(CampEvent::MessageDeleted {
                channel_id: "c1".into(),
                seq: 3,
            })
            .unwrap(),
            serde_json::json!({ "type": "message_deleted", "channelId": "c1", "seq": 3 })
        );
        let old: CampState =
            serde_json::from_str(r#"{"name":"x","channels":[],"members":[],"presence":[]}"#)
                .unwrap();
        assert!(old.chats.is_empty(), "a camp from before chats");
    }

    #[test]
    fn photos_are_known_by_their_signature() {
        assert_eq!(
            PhotoFormat::sniff(b"\xFF\xD8\xFF\xE0rest"),
            Some(PhotoFormat::Jpeg)
        );
        assert_eq!(
            PhotoFormat::sniff(b"\x89PNG\r\n\x1a\nrest"),
            Some(PhotoFormat::Png)
        );
        assert_eq!(
            PhotoFormat::sniff(b"RIFF\0\0\0\0WEBPVP8 "),
            Some(PhotoFormat::Webp)
        );
        assert_eq!(PhotoFormat::sniff(b"GIF87a"), Some(PhotoFormat::Gif));
        assert_eq!(PhotoFormat::sniff(b"GIF89a"), Some(PhotoFormat::Gif));
        assert_eq!(PhotoFormat::sniff(b"GIF88a"), None);
        assert_eq!(PhotoFormat::sniff(b"BM...."), None);
        assert_eq!(PhotoFormat::Jpeg.mime(), "image/jpeg");
        assert_eq!(PhotoFormat::Gif.mime(), "image/gif");
        assert_eq!(PhotoFormat::Jpeg.max_bytes(), MAX_PHOTO_BYTES);
        assert_eq!(PhotoFormat::Gif.max_bytes(), MAX_GIF_BYTES);
    }

    #[test]
    fn a_card_names_a_web_address_its_message_shows() {
        let card = |url: &str| LinkCard {
            url: url.into(),
            title: "Заголовок".into(),
            description: String::new(),
            photo: None,
        };
        assert!(card("https://example.com/a").has_web_url());
        assert!(card("http://example.com").has_web_url());
        assert!(!card("javascript:alert(1)").has_web_url());
        assert!(!card("file:///C:/x").has_web_url());
        assert!(!card(&format!("https://e.com/{}", "a".repeat(MAX_LINK_URL_BYTES))).has_web_url());

        assert!(card("https://example.com/a").stands_in("смотри https://example.com/a!"));
        assert!(
            card("https://www.example.com").stands_in("смотри www.example.com"),
            "written without a scheme"
        );
        assert!(!card("https://evil.example").stands_in("смотри https://example.com"));
        assert!(!card("https://").stands_in("https://example.com"));
    }

    #[test]
    fn json_shapes_are_camel_case_with_snake_case_enums() {
        let body = serde_json::to_value(ErrorBody {
            error: ErrorCode::InviteRequired,
        })
        .unwrap();
        assert_eq!(body, serde_json::json!({ "error": "invite_required" }));
        let login = serde_json::to_value(LoginResponse {
            session: "s".into(),
            user_id: "u".into(),
            role: Role::Admin,
        })
        .unwrap();
        assert_eq!(
            login,
            serde_json::json!({ "session": "s", "userId": "u", "role": "admin" })
        );
        let req: LoginRequest = serde_json::from_value(serde_json::json!({
            "publicKey": "k", "name": "Дима", "nonce": "n", "signature": "s"
        }))
        .unwrap();
        assert_eq!(req.invite, None, "invite is optional");
    }
}
