//! HTTP API of the camp (`/api/v1`, ADR-0018). Clients reach it over the pinned TLS port.

mod chat;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{close_code, CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post, put};
use axum::{Json, Router};
use livekit_token::{AccessToken, VideoGrants};
use oc_invite::{Fingerprint, InviteKind};
use oc_proto::{
    login_message, user_id, verify, AvatarFormat, CampEvent, CampInfo, CampKey, CampState,
    Challenge, Channel, ChannelChange, ChannelKind, CurrentInvite, ErrorBody, ErrorCode,
    InviteInfo, InviteKindDto, LinkReport, LoginRequest, LoginResponse, MoveMember, NewChannel,
    Role, RoomToken, SetName, SetSilenced, API_VERSION, MAX_AVATAR_BYTES, PUBLIC_KEY_LEN,
};

use tokio::sync::{broadcast, watch};

use crate::links::{self, LinkReports};
use crate::manage::{Directive, ManageError, Manager};
use crate::store::{canonical_token, Device, LoginError, Store, StoreResult};
use crate::streams::StreamPlaces;
use crate::LiveKit;

/// A nonce must be signed and sent back within this time.
const NONCE_TTL: Duration = Duration::from_secs(60);
/// Outstanding nonces kept at most; beyond that challenges are refused until some expire
/// (a flood of challenge requests cannot grow memory without bound).
const MAX_NONCES: usize = 4096;
/// Session lifetime (ADR-0018).
const SESSION_TTL_SECS: i64 = 30 * 24 * 60 * 60;
/// Room token lifetime; LiveKit refreshes it for connected clients.
const ROOM_TOKEN_TTL: Duration = Duration::from_secs(60 * 60);

/// State shared by request handlers.
#[derive(Clone)]
pub struct AppState {
    store: Arc<Mutex<Store>>,
    nonces: Arc<Mutex<HashMap<String, Instant>>>,
    fingerprint: Fingerprint,
    /// The domain and port of a camp with an authority's certificate (ADR-0042): logins
    /// may be signed for them instead of the fingerprint.
    named: Option<(String, u16)>,
    livekit: Arc<LiveKit>,
    /// `host:port` of LiveKit, validated at startup (`ws://` only: it is on loopback).
    livekit_authority: Arc<str>,
    /// Latest camp snapshot (ADR-0021), streamed by `/api/v1/events`.
    events: watch::Receiver<Arc<CampState>>,
    /// Turns true when the server stops; open event streams close on it.
    shutdown: watch::Receiver<bool>,
    /// Events for one member (`moved`, `kicked`; ADR-0028), sent by the manager.
    directives: broadcast::Sender<Directive>,
    /// Moderation asked by members with the rights (ADR-0029).
    manager: Manager,
    /// How fast each member may write (ADR-0048).
    write_limit: Arc<chat::WriteLimit>,
    /// Places for streams given out (ADR-0091).
    stream_places: Arc<StreamPlaces>,
    /// What members' apps say of their connections (ADR-0113).
    link_reports: Arc<LinkReports>,
}

impl AppState {
    /// Everything the handlers need.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<Mutex<Store>>,
        fingerprint: Fingerprint,
        named: Option<(String, u16)>,
        livekit: LiveKit,
        livekit_authority: &str,
        events: watch::Receiver<Arc<CampState>>,
        shutdown: watch::Receiver<bool>,
        directives: broadcast::Sender<Directive>,
        manager: Manager,
    ) -> Self {
        Self {
            livekit_authority: Arc::from(livekit_authority),
            events,
            shutdown,
            directives,
            manager,
            write_limit: Arc::default(),
            stream_places: Arc::default(),
            link_reports: Arc::default(),
            store,
            nonces: Arc::default(),
            fingerprint,
            named,
            livekit: Arc::new(livekit),
        }
    }

    /// Members' link reports, for the log (ADR-0113).
    pub fn link_reports(&self) -> Arc<LinkReports> {
        Arc::clone(&self.link_reports)
    }

    /// The store, for the presence poller.
    pub fn store_handle(&self) -> Arc<Mutex<Store>> {
        Arc::clone(&self.store)
    }

    /// Runs a store call on the blocking pool: SQLite I/O must not stall the async
    /// workers that serve every other connection.
    async fn with_store<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> StoreResult<R> + Send + 'static,
    ) -> Result<R, ApiError> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            // A panic mid-query cannot leave SQLite inconsistent (transactions roll back).
            let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut store)
        })
        .await
        .map_err(|_| ApiError(ErrorCode::Internal))?
        .map_err(|e| {
            eprintln!("[oc-server] {e}");
            ApiError(ErrorCode::Internal)
        })
    }

    /// Where `/rtc` requests are forwarded.
    pub fn livekit_authority(&self) -> &str {
        &self.livekit_authority
    }

    fn issue_nonce(&self) -> Option<String> {
        let mut nonces = self.nonces.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        nonces.retain(|_, issued| now.duration_since(*issued) < NONCE_TTL);
        if nonces.len() >= MAX_NONCES {
            return None;
        }
        let nonce = oc_proto::encode_bytes(&random::<32>());
        nonces.insert(nonce.clone(), now);
        Some(nonce)
    }

    /// Removes the nonce whether or not it is still valid: each one is tried once.
    fn take_nonce(&self, nonce: &str) -> bool {
        let mut nonces = self.nonces.lock().unwrap_or_else(PoisonError::into_inner);
        nonces
            .remove(nonce)
            .is_some_and(|issued| issued.elapsed() < NONCE_TTL)
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    // The OS CSPRNG failing is unrecoverable for a server that issues secrets.
    getrandom::fill(&mut bytes).expect("operating system random number generator");
    bytes
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .to_vec()
}

/// An error as the client sees it: a status and an [`ErrorCode`].
#[derive(Debug)]
struct ApiError(ErrorCode);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0 {
            ErrorCode::BadRequest => StatusCode::BAD_REQUEST,
            ErrorCode::BadSignature | ErrorCode::NonceInvalid | ErrorCode::Unauthorized => {
                StatusCode::UNAUTHORIZED
            }
            ErrorCode::InviteRequired
            | ErrorCode::InviteInvalid
            | ErrorCode::Forbidden
            | ErrorCode::Silenced
            | ErrorCode::ChannelClosed => StatusCode::FORBIDDEN,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::NotInVoice | ErrorCode::TooManyStreams => StatusCode::CONFLICT,
            ErrorCode::TooFast => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(ErrorBody { error: self.0 })).into_response()
    }
}

/// Malformed JSON gets the same error shape as everything else.
impl From<JsonRejection> for ApiError {
    fn from(_: JsonRejection) -> Self {
        Self(ErrorCode::BadRequest)
    }
}

/// The API router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/camp", get(camp))
        .route("/api/v1/invites/current", get(current_invite))
        .route("/api/v1/invites/{token}", get(invite))
        .route("/api/v1/auth/challenge", post(challenge))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/members/me", delete(leave))
        .route("/api/v1/members/me/name", put(put_name))
        .route(
            "/api/v1/members/me/avatar",
            put(put_avatar).delete(delete_avatar),
        )
        .route("/api/v1/members/{id}/avatar", get(avatar))
        .route("/api/v1/members/{id}", delete(kick))
        .route("/api/v1/members/{id}/move", post(move_member))
        .route("/api/v1/members/{id}/silenced", put(set_silenced))
        .route("/api/v1/streams", post(take_stream_place))
        .route("/api/v1/link", post(report_link))
        .route("/api/v1/channels", post(create_channel))
        .route(
            "/api/v1/channels/{id}",
            put(change_channel).delete(delete_channel),
        )
        .route("/api/v1/channels/{id}/token", post(room_token))
        .route(
            "/api/v1/channels/{id}/messages",
            get(chat::history).post(chat::post_message),
        )
        // Bodies above axum's 2 MB default are refused before the handler sees them.
        .route(
            "/api/v1/photos",
            post(chat::put_photo).layer(DefaultBodyLimit::max(oc_proto::MAX_GIF_BYTES + 1)),
        )
        .route(
            "/api/v1/channels/{id}/messages/{seq}",
            delete(chat::delete_message),
        )
        .route("/api/v1/photos/{hash}", get(chat::photo))
        .route("/api/v1/events", get(events))
        .route("/rtc", any(crate::rtc::proxy))
        .route("/rtc/{*rest}", any(crate::rtc::proxy))
        .with_state(state)
}

async fn camp(State(state): State<AppState>) -> Result<Json<CampInfo>, ApiError> {
    let camp = state.with_store(|s| s.camp()).await?;
    Ok(Json(CampInfo {
        api_version: API_VERSION,
        name: camp.name,
        channels: camp.channels,
        open: camp.open,
    }))
}

async fn invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Json<InviteInfo>, ApiError> {
    // Lenient like the link parser (case, look-alikes), then an exact lookup.
    let token = canonical_token(&token).ok_or(ApiError(ErrorCode::NotFound))?;
    let status = state
        .with_store(move |s| s.invite_status(token.as_str()))
        .await?
        .ok_or(ApiError(ErrorCode::NotFound))?;
    Ok(Json(InviteInfo {
        kind: match status.kind {
            InviteKind::Join => InviteKindDto::Join,
            InviteKind::ClaimAdmin => InviteKindDto::Claim,
        },
        usable: status.usable,
    }))
}

async fn challenge(State(state): State<AppState>) -> Result<Json<Challenge>, ApiError> {
    let nonce = state.issue_nonce().ok_or(ApiError(ErrorCode::Internal))?;
    Ok(Json(Challenge { nonce }))
}

async fn login(
    State(state): State<AppState>,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Json<LoginResponse>, ApiError> {
    let Json(req) = body?;
    let bad = || ApiError(ErrorCode::BadRequest);
    let public_key: [u8; PUBLIC_KEY_LEN] = oc_proto::decode_bytes(&req.public_key)
        .and_then(|k| k.try_into().ok())
        .ok_or_else(bad)?;
    let signature = oc_proto::decode_bytes(&req.signature).ok_or_else(bad)?;
    let name = oc_proto::clean_name(&req.name).ok_or_else(bad)?;

    // Nonce first: whatever happens next, this nonce cannot be tried again.
    if !state.take_nonce(&req.nonce) {
        return Err(ApiError(ErrorCode::NonceInvalid));
    }
    // Signed for what the client checked: the pinned certificate, or the domain.
    let signed_for = |camp| verify(&public_key, &login_message(camp, &req.nonce), &signature);
    let named = state
        .named
        .as_ref()
        .is_some_and(|(host, port)| signed_for(CampKey::Named { host, port: *port }));
    if !named && !signed_for(CampKey::Pinned(&state.fingerprint)) {
        return Err(ApiError(ErrorCode::BadSignature));
    }

    let id = user_id(&public_key);
    // A token that does not even parse can still be passed through: for a new device
    // it is simply not found (`invite_invalid`), for a known one it is irrelevant.
    let invite = req
        .invite
        .map(|t| canonical_token(&t).map_or(t, |c| c.as_str().to_owned()));
    let session = random::<32>();
    let session_hash = sha256(&session);
    let (user_id, role) = {
        let id = id.clone();
        state
            .with_store(move |s| {
                let device = Device {
                    user_id: &id,
                    public_key: &public_key,
                    name: &name,
                };
                let role = match s.login(device, invite.as_deref())? {
                    Ok(role) => role,
                    Err(e) => return Ok(Err(e)),
                };
                s.create_session(&session_hash, &id, SESSION_TTL_SECS)?;
                Ok(Ok((id, role)))
            })
            .await?
            .map_err(|e| {
                ApiError(match e {
                    LoginError::InviteRequired => ErrorCode::InviteRequired,
                    LoginError::InviteInvalid => ErrorCode::InviteInvalid,
                })
            })?
    };
    Ok(Json(LoginResponse {
        session: oc_proto::encode_bytes(&session),
        user_id,
        role,
    }))
}

/// SHA-256 of the bearer session token, or `unauthorized`.
fn session_hash(headers: &HeaderMap) -> Result<Vec<u8>, ApiError> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(oc_proto::decode_bytes)
        .map(|session| sha256(&session))
        .ok_or(ApiError(ErrorCode::Unauthorized))
}

async fn current_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CurrentInvite>, ApiError> {
    let hash = session_hash(&headers)?;
    let (member, token) = state
        .with_store(move |s| Ok((s.session_member(&hash)?, s.join_token()?)))
        .await?;
    member.ok_or(ApiError(ErrorCode::Unauthorized))?;
    Ok(Json(CurrentInvite {
        token: token.as_str().to_owned(),
    }))
}

/// `DELETE /api/v1/members/me`: the member leaves the camp. Their sessions end with it;
/// coming back takes a new invite. The next presence snapshot no longer lists them.
async fn leave(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let hash = session_hash(&headers)?;
    let left = state
        .with_store(move |s| match s.session_member(&hash)? {
            Some(member) => s.remove_member(&member.user_id),
            None => Ok(false),
        })
        .await?;
    if left {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(ErrorCode::Unauthorized))
    }
}

/// `POST /api/v1/streams`: a member asks for a place before streaming (ADR-0091). The
/// app asks; LiveKit itself does not stop a stream past the limit.
async fn take_stream_place(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let hash = session_hash(&headers)?;
    let member = state
        .with_store(move |s| s.session_member(&hash))
        .await?
        .ok_or(ApiError(ErrorCode::Unauthorized))?;
    let camp = Arc::clone(&state.events.borrow());
    state
        .stream_places
        .take(&member.user_id, &camp, Instant::now())
        .map_err(|_| ApiError(ErrorCode::TooManyStreams))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/link`: a member in voice says how their connection fares (ADR-0113). For the
/// owner's log only; nothing else depends on it.
async fn report_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<LinkReport>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(mut report) = body?;
    let hash = session_hash(&headers)?;
    let member = state
        .with_store(move |s| s.session_member(&hash))
        .await?
        .ok_or(ApiError(ErrorCode::Unauthorized))?;
    // How a stream went is logged as it comes: each report covers its own seconds (ADR-0115).
    if let Some(stream) = report.stream.take() {
        eprintln!(
            "[oc-server] stream {}",
            links::describe_stream(&member.name, &stream)
        );
    }
    if let Some(watch) = report.watch.take() {
        let camp = Arc::clone(&state.events.borrow());
        let streamer = camp
            .members
            .iter()
            .find(|m| m.user_id == watch.streamer)
            .map_or("someone gone", |m| m.name.as_str());
        eprintln!(
            "[oc-server] stream {}",
            links::describe_watch(&member.name, streamer, &watch)
        );
    }
    state
        .link_reports
        .put(&member.user_id, report, Instant::now());
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/members/{id}/move`: a moderator or admin moves someone sitting in voice
/// to another campfire; their app joins it (ADR-0029). Members move only themselves — by
/// joining, which needs no call here.
async fn move_member(
    State(state): State<AppState>,
    Path(target): Path<String>,
    headers: HeaderMap,
    body: Result<Json<MoveMember>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(req) = body?;
    authorize(&state, &headers, &target, Role::moves).await?;
    state
        .manager
        .move_member(&target, &req.channel_id)
        .await
        .map_err(|e| {
            ApiError(match e {
                ManageError::NotFound => ErrorCode::NotFound,
                ManageError::NotACampfire => ErrorCode::BadRequest,
                ManageError::NotInVoice => ErrorCode::NotInVoice,
                other => {
                    eprintln!("[oc-server] move: {other}");
                    ErrorCode::Internal
                }
            })
        })?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/channels`: a moderator or admin adds a campfire or a chat (ADR-0098).
async fn create_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<NewChannel>, JsonRejection>,
) -> Result<Json<Channel>, ApiError> {
    let Json(req) = body?;
    member_who(&state, &headers, Role::edits_channels).await?;
    let channel = state
        .manager
        .add_channel(&req.name, req.kind, req.closed)
        .await
        .map_err(|e| channel_error(e, "add channel"))?;
    Ok(Json(channel))
}

/// `PUT /api/v1/channels/{id}`: a moderator or admin renames a channel, closes or opens a
/// campfire (ADR-0098).
async fn change_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<ChannelChange>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(req) = body?;
    member_who(&state, &headers, Role::edits_channels).await?;
    if let Some(name) = &req.name {
        state
            .manager
            .rename_channel(&id, name)
            .await
            .map_err(|e| channel_error(e, "rename channel"))?;
    }
    if let Some(closed) = req.closed {
        state
            .manager
            .set_channel_closed(&id, closed)
            .await
            .map_err(|e| channel_error(e, "close channel"))?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/channels/{id}`: an admin removes a channel, a chat with its messages
/// (ADR-0098). The AFK campfire stays.
async fn delete_channel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    member_who(&state, &headers, Role::removes_channels).await?;
    match state.manager.delete_channel(&id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        // The channel is gone; LiveKit closes an empty room by itself.
        Err(ManageError::RoomNotClosed(e)) => {
            eprintln!("[oc-server] remove channel: {e}");
            Ok(StatusCode::NO_CONTENT)
        }
        Err(e) => Err(channel_error(e, "remove channel")),
    }
}

/// The session's member, if `rule` allows their role: `forbidden` otherwise.
async fn member_who(
    state: &AppState,
    headers: &HeaderMap,
    rule: fn(Role) -> bool,
) -> Result<crate::store::Member, ApiError> {
    let member = session_member(state, headers).await?;
    if rule(member.role) {
        Ok(member)
    } else {
        Err(ApiError(ErrorCode::Forbidden))
    }
}

/// The answer for a refused or failed change of a channel.
fn channel_error(e: ManageError, what: &str) -> ApiError {
    ApiError(match e {
        ManageError::NotFound => ErrorCode::NotFound,
        ManageError::BadName(_) | ManageError::NotACampfire => ErrorCode::BadRequest,
        ManageError::AfkIsPermanent => ErrorCode::Forbidden,
        other => {
            eprintln!("[oc-server] {what}: {other}");
            ErrorCode::Internal
        }
    })
}

/// The session's member may act on `target` by `rule` (ADR-0029, 0033). Unknown target:
/// `not_found`; no right: `forbidden`.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    target: &str,
    rule: fn(Role, Role) -> bool,
) -> Result<(), ApiError> {
    let hash = session_hash(headers)?;
    let target = target.to_owned();
    let (actor, target_role) = state
        .with_store(move |s| {
            let target_role = s
                .members()?
                .into_iter()
                .find(|m| m.user_id == target)
                .map(|m| m.role);
            Ok((s.session_member(&hash)?, target_role))
        })
        .await?;
    let actor = actor.ok_or(ApiError(ErrorCode::Unauthorized))?;
    let target_role = target_role.ok_or(ApiError(ErrorCode::NotFound))?;
    if rule(actor.role, target_role) {
        Ok(())
    } else {
        Err(ApiError(ErrorCode::Forbidden))
    }
}

/// The member behind the request's session.
async fn session_member(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<crate::store::Member, ApiError> {
    let hash = session_hash(headers)?;
    state
        .with_store(move |s| s.session_member(&hash))
        .await?
        .ok_or(ApiError(ErrorCode::Unauthorized))
}

/// `PUT /api/v1/members/me/name`: what the member is called from now on (ADR-0057). A name
/// the camp would refuse at login is `bad_request` here too.
async fn put_name(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<SetName>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(req) = body?;
    let member = session_member(&state, &headers).await?;
    let name = oc_proto::clean_name(&req.name).ok_or(ApiError(ErrorCode::BadRequest))?;
    state
        .manager
        .set_member_name(&member.user_id, name)
        .await
        .map_err(manage_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/members/me/avatar`: the member's own avatar, the picture itself as the
/// body (ADR-0035). PNG or WebP by its signature, at most `MAX_AVATAR_BYTES`; anything
/// else is `bad_request` — the camp never decodes it, the apps' webviews do.
async fn put_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let member = session_member(&state, &headers).await?;
    let format = (body.len() <= MAX_AVATAR_BYTES)
        .then(|| AvatarFormat::sniff(&body))
        .flatten()
        .ok_or(ApiError(ErrorCode::BadRequest))?;
    state
        .manager
        .set_avatar(&member.user_id, format, body.to_vec())
        .await
        .map_err(manage_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/members/me/avatar`: back to the initial.
async fn delete_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let member = session_member(&state, &headers).await?;
    state
        .manager
        .clear_avatar(&member.user_id)
        .await
        .map_err(manage_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/members/{id}/avatar`: a member's avatar, for members only. Apps keep it
/// by the hash the snapshot names and ask again only when that changes.
async fn avatar(
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    session_member(&state, &headers).await?;
    let (mime, data) = state
        .with_store(move |s| s.avatar(&user_id))
        .await?
        .ok_or(ApiError(ErrorCode::NotFound))?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            // The type is ours (from the signature); no guessing a script out of it.
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        data,
    )
        .into_response())
}

fn manage_error(e: ManageError) -> ApiError {
    ApiError(match e {
        ManageError::NotFound => ErrorCode::NotFound,
        other => {
            eprintln!("[oc-server] {other}");
            ErrorCode::Internal
        }
    })
}

/// `DELETE /api/v1/members/{id}`: a moderator or admin kicks someone of a lower rank —
/// no ban, the friends link brings them back (ADR-0028, 0033).
async fn kick(
    State(state): State<AppState>,
    Path(target): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    authorize(&state, &headers, &target, Role::governs).await?;
    match state.manager.kick(&target).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(ManageError::NotFound) => Err(ApiError(ErrorCode::NotFound)),
        // They are no member any more and their app was told to leave: done, though
        // LiveKit did not take them out of the room itself.
        Err(ManageError::LiveKit(e)) => {
            eprintln!("[oc-server] kick: {e}");
            Ok(StatusCode::NO_CONTENT)
        }
        Err(other) => {
            eprintln!("[oc-server] kick: {other}");
            Err(ApiError(ErrorCode::Internal))
        }
    }
}

/// `PUT /api/v1/members/{id}/silenced`: a moderator or admin forbids someone of a lower
/// rank to speak, or lifts it; LiveKit enforces it (ADR-0028, 0033).
async fn set_silenced(
    State(state): State<AppState>,
    Path(target): Path<String>,
    headers: HeaderMap,
    body: Result<Json<SetSilenced>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(req) = body?;
    authorize(&state, &headers, &target, Role::governs).await?;
    state
        .manager
        .set_silenced(&target, req.silenced)
        .await
        .map_err(|e| {
            ApiError(match e {
                ManageError::NotFound => ErrorCode::NotFound,
                // Saved, but LiveKit did not apply it now: the asker must not believe
                // the person went quiet.
                other => {
                    eprintln!("[oc-server] silence: {other}");
                    ErrorCode::Internal
                }
            })
        })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn room_token(
    State(state): State<AppState>,
    Path(channel): Path<String>,
    headers: HeaderMap,
) -> Result<Json<RoomToken>, ApiError> {
    let unauthorized = || ApiError(ErrorCode::Unauthorized);
    let hash = session_hash(&headers)?;
    let (member, found) = {
        let channel = channel.clone();
        state
            .with_store(move |s| Ok((s.session_member(&hash)?, s.channel(&channel)?)))
            .await?
    };
    let member = member.ok_or_else(unauthorized)?;
    let found = found
        .filter(|c| c.kind == ChannelKind::Voice)
        .ok_or(ApiError(ErrorCode::NotFound))?;
    // A closed campfire: the rights, a pass from a move, or a seat there already (ADR-0098).
    let admitted = state
        .manager
        .may_enter(&member.user_id, member.role, &found)
        .await
        .map_err(|e| {
            eprintln!("[oc-server] room token: {e}");
            ApiError(ErrorCode::Internal)
        })?;
    if !admitted {
        return Err(ApiError(ErrorCode::ChannelClosed));
    }

    let token = AccessToken::with_api_key(&state.livekit.api_key, &state.livekit.api_secret)
        .with_identity(&member.user_id)
        .with_name(&member.name)
        .with_ttl(ROOM_TOKEN_TTL)
        .with_grants(VideoGrants {
            room_join: true,
            room: channel,
            // A silenced member joins listening only; LiveKit enforces it (ADR-0028).
            can_publish: Some(!member.silenced),
            // Always: a silenced member still sets up a direct stream to watch over the data
            // channel; absent, it would follow `can_publish` (ADR-0081).
            can_publish_data: Some(true),
            can_subscribe: Some(true),
            // Whose stream they watch, for the count of viewers (ADR-0053).
            can_update_own_metadata: Some(true),
            ..VideoGrants::default()
        })
        .to_jwt()
        .map_err(|e| {
            eprintln!("[oc-server] room token: {e}");
            ApiError(ErrorCode::Internal)
        })?;
    Ok(Json(RoomToken { token }))
}

/// Keeps idle event connections alive through NATs and proxies.
const EVENTS_PING: Duration = Duration::from_secs(30);

/// `GET /api/v1/events`: a WebSocket of [`CampEvent`]s for members (ADR-0021). The session
/// is checked before the upgrade, so strangers get a plain 401.
async fn events(
    State(state): State<AppState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let hash = session_hash(&headers)?;
    let member = state
        .with_store(move |s| s.session_member(&hash))
        .await?
        .ok_or(ApiError(ErrorCode::Unauthorized))?;
    let stream = EventStream {
        user_id: member.user_id,
        events: state.events.clone(),
        directives: state.directives.subscribe(),
        shutdown: state.shutdown.clone(),
    };
    Ok(upgrade.on_upgrade(move |socket| stream_events(socket, stream)))
}

/// One member's `/api/v1/events` stream.
struct EventStream {
    /// Whose stream it is: directives for anyone else are skipped.
    user_id: String,
    events: watch::Receiver<Arc<CampState>>,
    directives: broadcast::Receiver<Directive>,
    shutdown: watch::Receiver<bool>,
}

async fn stream_events(mut socket: WebSocket, stream: EventStream) {
    let EventStream {
        user_id,
        mut events,
        mut directives,
        mut shutdown,
    } = stream;
    // `wait_for` hands back a read guard (`watch::Ref`, not `Send`); drop it right away
    // so it is not held across the `await` that sends the close frame.
    let stopping = async move {
        let _ = shutdown.wait_for(|&stopping| stopping).await;
    };
    tokio::pin!(stopping);
    let send =
        |event: &CampEvent| serde_json::to_string(event).map(|json| Message::Text(json.into()));
    let first = send(&CampEvent::State((**events.borrow_and_update()).clone()));
    let Ok(first) = first else { return };
    if socket.send(first).await.is_err() {
        return;
    }
    let mut ping = tokio::time::interval(EVENTS_PING);
    ping.tick().await; // the first tick is immediate
    loop {
        tokio::select! {
            changed = events.changed() => {
                if changed.is_err() {
                    break; // the poller is gone: the server is stopping
                }
                let state = (**events.borrow_and_update()).clone();
                let Ok(message) = send(&CampEvent::State(state)) else { return };
                if socket.send(message).await.is_err() {
                    return;
                }
            }
            directive = directives.recv() => match directive {
                Ok(directive) if directive.to.includes(&user_id) => {
                    let Ok(message) = send(&directive.event) else { return };
                    if socket.send(message).await.is_err() {
                        return;
                    }
                    if directive.event == CampEvent::Kicked {
                        // No longer a member: say goodbye and end the stream.
                        let close = CloseFrame {
                            code: close_code::POLICY,
                            reason: "removed from the camp".into(),
                        };
                        let _ = socket.send(Message::Close(Some(close))).await;
                        return;
                    }
                }
                // Someone else's, or missed while slow: a missed `kicked` still ends in
                // a refused reconnect, a missed `moved` is only a missed move, and a
                // missed `message` shows in the next snapshot's `chats` for the app to
                // fetch.
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                // Clients send nothing but control frames; any close or error ends it.
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
            () = &mut stopping => break,
            _ = ping.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return;
                }
            }
        }
    }
    // Stopping says so at once instead of leaving clients to notice a dead connection:
    // they show the camp as offline right away.
    let close = CloseFrame {
        code: close_code::AWAY,
        reason: "camp server stopping".into(),
    };
    let _ = socket.send(Message::Close(Some(close))).await;
}
