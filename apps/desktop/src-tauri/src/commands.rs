//! Tauri commands called by `src/engine/tauri-engine.ts`.
//!
//! Names and argument shapes are the contract with the frontend; Tauri maps the JS
//! camelCase keys (`userId`) to these `snake_case` parameters.

// Tauri injects `State` and deserialized arguments by value.
#![allow(clippy::needless_pass_by_value)]

use std::sync::Arc;

use serde::Deserialize;
use tauri::{Emitter, State};

use crate::audio::engine::{Engine, MemberSpec};
use crate::camps::{CampList, CampPreview, Camps, OpenCamp};

/// Engine slot managed by Tauri: `Err` holds why audio is unavailable so every command
/// can report it instead of the app refusing to start.
pub type EngineState = Result<Engine, String>;

pub(crate) fn engine(state: &State<'_, EngineState>) -> Result<Engine, String> {
    state.inner().clone()
}

/// Camp list slot: `Err` holds why the app data directory is unusable.
pub type CampsState = Result<Arc<Camps>, String>;

fn camps(state: &State<'_, CampsState>) -> Result<Arc<Camps>, String> {
    state.inner().clone()
}

/// One remote member in a join request.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinMember {
    user_id: String,
    volume: f32,
    muted: bool,
    /// The member's own microphone state (they send no audio while muted).
    #[serde(default)]
    mic_muted: bool,
}

/// Joins a voice channel (leaving any previous one). Resolves once connected.
#[tauri::command]
pub async fn voice_join_channel(
    app: tauri::AppHandle,
    state: State<'_, EngineState>,
    camps_state: State<'_, CampsState>,
    camp_id: String,
    channel_id: String,
    members: Vec<JoinMember>,
) -> Result<(), String> {
    let specs: Vec<MemberSpec> = members
        .into_iter()
        .map(|m| MemberSpec {
            user_id: m.user_id,
            volume_percent: m.volume,
            muted: m.muted,
            remote_mic_muted: m.mic_muted,
        })
        .collect();
    let engine = engine(&state)?;
    let result = async {
        let access = if engine.needs_room() {
            Some(
                camps(&camps_state)?
                    .room_access(&camp_id, &channel_id)
                    .await?,
            )
        } else {
            None
        };
        engine.join_channel(access, &specs).await
    }
    .await;
    // In a channel now, or out of the old one (ADR-0101).
    crate::overlay::sync(&app).await;
    result.inspect_err(|e| eprintln!("[ourcamp] join {camp_id}/{channel_id}: {e}"))
}

/// The screens and windows that can be streamed (ADR-0049). Off the main thread: asking
/// the system for them takes a moment.
#[tauri::command]
pub async fn stream_sources() -> Result<Vec<crate::stream::StreamSource>, String> {
    tauri::async_runtime::spawn_blocking(crate::stream::list_sources)
        .await
        .map_err(|e| e.to_string())
}

/// The qualities a stream can have, with what each costs under the open camp's ceilings
/// (ADR-0054, 0122).
#[tauri::command]
pub fn stream_qualities(
    camps_state: State<'_, CampsState>,
) -> Result<Vec<crate::stream::QualityOption>, String> {
    Ok(crate::stream::quality_options(
        camps(&camps_state)?.ceilings(),
    ))
}

/// Opens the settings window (ADR-0057), or brings it forward. `async`, as all that make windows.
#[tauri::command]
pub async fn settings_window_open(app: tauri::AppHandle) -> Result<(), String> {
    crate::windows::open_settings(&app).map_err(|e| {
        oc_i18n::trf!(
            "Не удалось открыть настройки: {e}",
            "Couldn’t open the settings: {e}"
        )
    })
}

/// Opens the window "Начать стрим", or brings it forward. `async`, as all that make windows.
#[tauri::command]
pub async fn stream_start_window_open(app: tauri::AppHandle) -> Result<(), String> {
    crate::windows::open_stream_start(&app).map_err(|e| {
        oc_i18n::trf!(
            "Не удалось открыть окно стрима: {e}",
            "Couldn’t open the stream window: {e}"
        )
    })
}

/// Whether a stream can go with its sound on this system (ADR-0055).
#[tauri::command]
pub async fn stream_sound_available() -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(crate::stream::sound_available)
        .await
        .map_err(|e| e.to_string())
}

/// The sound settings (ADR-0066).
#[tauri::command]
pub async fn sound_view(
    state: State<'_, EngineState>,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.sound().await
}

/// Chooses the output; none follows the system.
#[tauri::command]
pub async fn sound_set_output(
    state: State<'_, EngineState>,
    device: Option<String>,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_output(device).await
}

/// Chooses the microphone; none follows the system.
#[tauri::command]
pub async fn sound_set_microphone(
    state: State<'_, EngineState>,
    device: Option<String>,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_microphone(device).await
}

/// The overall volume, percent; `save` when the hand is off the slider.
#[tauri::command]
pub fn sound_set_volume(
    state: State<'_, EngineState>,
    percent: f32,
    save: bool,
) -> Result<(), String> {
    engine(&state)?.set_sound_volume(percent, save)
}

/// How the microphone goes on the air (ADR-0069).
#[tauri::command]
pub async fn sound_set_mic_mode(
    state: State<'_, EngineState>,
    mode: crate::audio::devices::MicMode,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_mic_mode(mode).await
}

/// Where the voice opens the microphone, dBFS; `save` when the hand is off the slider.
#[tauri::command]
pub fn sound_set_threshold(
    state: State<'_, EngineState>,
    db: f32,
    save: bool,
) -> Result<(), String> {
    engine(&state)?.set_voice_threshold(db, save);
    Ok(())
}

/// The key that opens the microphone; none takes it away.
#[tauri::command]
pub async fn sound_set_talk_key(
    state: State<'_, EngineState>,
    key: Option<crate::audio::devices::TalkKey>,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_talk_key(key).await
}

/// The key that turns the microphone off and on; none takes it away (ADR-0105).
#[tauri::command]
pub async fn sound_set_mute_key(
    state: State<'_, EngineState>,
    key: Option<crate::audio::hotkeys::Hotkey>,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_mute_key(key).await
}

/// The noise suppression and the echo cancellation.
#[tauri::command]
pub async fn sound_set_processing(
    state: State<'_, EngineState>,
    noise_suppression: bool,
    echo_cancellation: bool,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?
        .set_processing(noise_suppression, echo_cancellation)
        .await
}

/// How far the noise suppressor goes (ADR-0123).
#[tauri::command]
pub async fn sound_set_noise_strength(
    state: State<'_, EngineState>,
    strength: crate::audio::devices::NoiseStrength,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_noise_strength(strength).await
}

/// Which event sounds are on (ADR-0075).
#[tauri::command]
pub async fn sound_set_cues(
    state: State<'_, EngineState>,
    cues: crate::audio::devices::CuePrefs,
) -> Result<crate::audio::engine::SoundView, String> {
    engine(&state)?.set_cues(cues).await
}

/// The settings' bar came on screen or left it.
#[tauri::command]
pub async fn sound_mic_check(state: State<'_, EngineState>, on: bool) -> Result<(), String> {
    engine(&state)?.mic_check(on).await
}

/// What the microphone hears now, for the settings' bar.
#[tauri::command]
pub fn sound_mic_input(
    state: State<'_, EngineState>,
) -> Result<crate::audio::engine::MicInput, String> {
    Ok(engine(&state)?.mic_input())
}

/// Local volume of the sound of streams, percent.
#[tauri::command]
pub fn stream_volume(state: State<'_, EngineState>, percent: f32) -> Result<(), String> {
    engine(&state)?.set_stream_volume(percent);
    Ok(())
}

/// Starts streaming a screen or window into the channel.
#[tauri::command]
pub async fn stream_start(
    state: State<'_, EngineState>,
    camps_state: State<'_, CampsState>,
    kind: crate::stream::SourceKind,
    id: u64,
    quality: crate::stream::StreamQuality,
    sound: bool,
) -> Result<(), String> {
    let engine = engine(&state)?;
    let camps = camps(&camps_state)?;
    // The camp's limit of streams (ADR-0091); a stream already going keeps its place.
    camps.take_stream_place().await?;
    // Its ceilings of bitrate (ADR-0122), as the place was given by them.
    let quality = crate::stream::StreamQuality {
        ceilings: camps.ceilings(),
        ..quality
    };
    engine
        .start_stream(kind, id, quality, sound)
        .await
        .inspect_err(|e| eprintln!("[ourcamp] stream: {e}"))
}

/// Stops the stream.
#[tauri::command]
pub async fn stream_stop(state: State<'_, EngineState>) -> Result<(), String> {
    engine(&state)?.stop_stream().await;
    Ok(())
}

/// Opens someone's stream in the viewer's window (ADR-0053). Windows are made in `async`
/// commands only: from a synchronous one the whole app hangs on Windows.
#[tauri::command]
pub async fn stream_watch(
    app: tauri::AppHandle,
    state: State<'_, EngineState>,
    user_id: String,
    name: String,
) -> Result<(), String> {
    engine(&state)?
        .watch_stream(&app, user_id, name)
        .await
        .inspect_err(|e| eprintln!("[ourcamp] stream view: {e}"))
}

/// Who the viewer's window shows, for its page. `None` until the viewer is up.
#[tauri::command]
pub fn stream_view(
    state: State<'_, EngineState>,
) -> Result<Option<crate::audio::engine::StreamView>, String> {
    Ok(engine(&state)?.stream_view())
}

/// Where the viewer's page laid out the picture, in the window's pixels.
#[tauri::command]
pub fn stream_place(
    state: State<'_, EngineState>,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<(), String> {
    engine(&state)?.place_stream(x, y, width, height);
    Ok(())
}

/// Leaves the current channel.
#[tauri::command]
pub async fn voice_leave_channel(
    app: tauri::AppHandle,
    state: State<'_, EngineState>,
) -> Result<(), String> {
    let left = engine(&state)?.leave_channel().await;
    crate::overlay::sync(&app).await;
    left.inspect_err(|e| eprintln!("[ourcamp] leave: {e}"))
}

/// Sets a member's local volume (0–200 %).
#[tauri::command]
pub fn voice_set_volume(
    state: State<'_, EngineState>,
    user_id: String,
    percent: f32,
) -> Result<(), String> {
    engine(&state)?.set_volume(&user_id, percent)
}

/// Mutes or unmutes a member for this listener only.
#[tauri::command]
pub fn voice_set_local_mute(
    state: State<'_, EngineState>,
    user_id: String,
    muted: bool,
) -> Result<(), String> {
    engine(&state)?.set_local_mute(&user_id, muted)
}

/// Mutes or unmutes the local microphone.
#[tauri::command]
pub fn voice_set_mic_muted(
    app: tauri::AppHandle,
    state: State<'_, EngineState>,
    muted: bool,
) -> Result<(), String> {
    let engine = engine(&state)?;
    engine.set_mic_muted(muted);
    crate::overlay::tell_own_voice(&app, &engine);
    Ok(())
}

/// Turns all incoming sound off or on.
#[tauri::command]
pub fn voice_set_deafened(
    app: tauri::AppHandle,
    state: State<'_, EngineState>,
    deafened: bool,
) -> Result<(), String> {
    let engine = engine(&state)?;
    let result = engine.set_deafened(deafened);
    crate::overlay::tell_own_voice(&app, &engine);
    result
}

// ---- camps (ADR-0020) ----

/// Joined camps and the name you go by.
#[tauri::command]
pub fn camp_list(state: State<'_, CampsState>) -> Result<CampList, String> {
    Ok(camps(&state)?.list())
}

/// What an `ourcamp://` link leads to, before joining.
#[tauri::command]
pub async fn camp_preview(
    state: State<'_, CampsState>,
    link: String,
) -> Result<CampPreview, String> {
    camps(&state)?.preview(&link).await
}

/// Joins the camp a link points to and opens it.
#[tauri::command]
pub async fn camp_join(
    state: State<'_, CampsState>,
    engine_state: State<'_, EngineState>,
    link: String,
    name: String,
) -> Result<OpenCamp, String> {
    let camps = camps(&state)?;
    let camp = camps.join(&link, &name).await?;
    camps.follow(&camp.id);
    if let Ok(engine) = engine(&engine_state) {
        engine.set_self_id(&camp.me.user_id);
    }
    Ok(camp)
}

/// Opens a joined camp as last seen; following it brings the fresh state (ADR-0106).
#[tauri::command]
pub fn camp_open(
    state: State<'_, CampsState>,
    engine_state: State<'_, EngineState>,
    id: String,
) -> Result<OpenCamp, String> {
    let camps = camps(&state)?;
    let camp = camps.open(&id)?;
    camps.follow(&camp.id);
    if let Ok(engine) = engine(&engine_state) {
        engine.set_self_id(&camp.me.user_id);
    }
    Ok(camp)
}

/// Leaves a camp — first its voice, when it is the open one. `true`: the camp heard it;
/// `false`: it was unreachable and is only gone from this device.
#[tauri::command]
pub async fn camp_leave(
    camps_state: State<'_, CampsState>,
    engine_state: State<'_, EngineState>,
    id: String,
) -> Result<bool, String> {
    let camps = camps(&camps_state)?;
    if camps.is_current(&id) {
        if let Ok(engine) = engine(&engine_state) {
            if let Err(e) = engine.leave_channel().await {
                eprintln!("[ourcamp] leave voice: {e}");
            }
        }
    }
    camps.leave(&id).await
}

/// Moves someone sitting in voice to another campfire of the open camp (ADR-0029).
#[tauri::command]
pub async fn camp_move_member(
    state: State<'_, CampsState>,
    id: String,
    user_id: String,
    channel_id: String,
) -> Result<(), String> {
    camps(&state)?.move_member(&id, &user_id, &channel_id).await
}

/// Adds a campfire or a chat to the open camp (ADR-0098).
#[tauri::command]
pub async fn camp_create_channel(
    state: State<'_, CampsState>,
    id: String,
    name: String,
    kind: oc_proto::ChannelKind,
    closed: bool,
) -> Result<(), String> {
    camps(&state)?
        .create_channel(&id, &name, kind, closed)
        .await
}

/// Renames a channel of the open camp, closes or opens a campfire (ADR-0098).
#[tauri::command]
pub async fn camp_change_channel(
    state: State<'_, CampsState>,
    id: String,
    channel_id: String,
    name: Option<String>,
    closed: Option<bool>,
) -> Result<(), String> {
    camps(&state)?
        .change_channel(&id, &channel_id, oc_proto::ChannelChange { name, closed })
        .await
}

/// Removes a channel of the open camp; admins only (ADR-0098).
#[tauri::command]
pub async fn camp_delete_channel(
    state: State<'_, CampsState>,
    id: String,
    channel_id: String,
) -> Result<(), String> {
    camps(&state)?.delete_channel(&id, &channel_id).await
}

/// Kicks someone of a lower rank out of the open camp (ADR-0033).
#[tauri::command]
pub async fn camp_kick(
    state: State<'_, CampsState>,
    id: String,
    user_id: String,
) -> Result<(), String> {
    camps(&state)?.kick(&id, &user_id).await
}

/// Forbids someone of a lower rank to speak, or lifts it (ADR-0033).
#[tauri::command]
pub async fn camp_set_silenced(
    state: State<'_, CampsState>,
    id: String,
    user_id: String,
    silenced: bool,
) -> Result<(), String> {
    camps(&state)?.set_silenced(&id, &user_id, silenced).await
}

/// The other windows take a changed profile from this (ADR-0057).
const PROFILE_CHANGED_EVENT: &str = "profile://changed";

/// Sets your name (ADR-0057).
#[tauri::command]
pub async fn profile_set_name(
    app: tauri::AppHandle,
    state: State<'_, CampsState>,
    name: String,
) -> Result<(), String> {
    camps(&state)?.set_name(&name).await?;
    let _ = app.emit(PROFILE_CHANGED_EVENT, ());
    Ok(())
}

/// Your avatar on this device, base64url (ADR-0035); `None` without one.
#[tauri::command]
pub fn profile_avatar(state: State<'_, CampsState>) -> Result<Option<String>, String> {
    Ok(camps(&state)?.avatar().map(|b| oc_proto::encode_bytes(&b)))
}

/// Sets your avatar (base64url of a PNG/WebP), or drops it with `None`.
#[tauri::command]
pub async fn profile_set_avatar(
    app: tauri::AppHandle,
    state: State<'_, CampsState>,
    picture: Option<String>,
) -> Result<(), String> {
    let picture = picture
        .map(|p| {
            oc_proto::decode_bytes(&p).ok_or_else(|| {
                oc_i18n::tr!("Повреждённая картинка", "The picture is damaged").to_owned()
            })
        })
        .transpose()?;
    camps(&state)?.set_avatar(picture).await?;
    let _ = app.emit(PROFILE_CHANGED_EVENT, ());
    Ok(())
}

/// A member's avatar by its hash, base64url (from the cache or the camp).
#[tauri::command]
pub async fn camp_avatar(
    state: State<'_, CampsState>,
    id: String,
    user_id: String,
    hash: String,
) -> Result<String, String> {
    camps(&state)?
        .member_avatar(&id, &user_id, &hash)
        .await
        .map(|b| oc_proto::encode_bytes(&b))
}

/// A page of a chat, oldest first (ADR-0044).
#[tauri::command]
pub async fn chat_history(
    state: State<'_, CampsState>,
    id: String,
    channel_id: String,
    before: Option<u64>,
    limit: u32,
) -> Result<Vec<oc_proto::ChatMessage>, String> {
    camps(&state)?
        .history(&id, &channel_id, before, limit)
        .await
}

/// Writes in a chat; `photo` (base64url, as the window encoded it) goes up first.
#[tauri::command]
pub async fn chat_send(
    state: State<'_, CampsState>,
    id: String,
    channel_id: String,
    text: String,
    photo: Option<OutgoingPhotoDto>,
    link: Option<OutgoingLinkDto>,
) -> Result<oc_proto::ChatMessage, String> {
    let photo = photo.map(OutgoingPhotoDto::decode).transpose()?;
    let link = link
        .map(|l| {
            Ok::<_, String>(crate::camps::OutgoingLink {
                url: l.url,
                title: l.title,
                description: l.description,
                photo: l.photo.map(OutgoingPhotoDto::decode).transpose()?,
            })
        })
        .transpose()?;
    camps(&state)?
        .send(&id, &channel_id, text, photo, link)
        .await
}

/// A link's card as it crosses IPC.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingLinkDto {
    url: String,
    title: String,
    description: String,
    photo: Option<OutgoingPhotoDto>,
}

/// What a link leads to, for its card (ADR-0077); `None` when it goes without one.
#[tauri::command]
pub async fn link_preview(url: String) -> Option<LinkPreviewDto> {
    let found = oc_link_preview::preview(&url).await.ok()?;
    Some(LinkPreviewDto {
        title: found.title,
        description: found.description,
        picture: found.picture.map(|bytes| oc_proto::encode_bytes(&bytes)),
    })
}

/// A preview as it crosses IPC: the picture in base64url, as it came.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreviewDto {
    title: String,
    description: String,
    picture: Option<String>,
}

/// The `ourcamp://` link that opened the app and was not taken yet (ADR-0078).
#[tauri::command]
#[must_use]
pub fn take_link(pending: State<'_, crate::deep_link::PendingLink>) -> Option<String> {
    pending.take()
}

/// Opens a link of a chat in the system's browser (ADR-0077).
#[tauri::command]
pub async fn open_link(url: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::open_link::open(&url))
        .await
        .map_err(|e| e.to_string())?
}

/// A photo of the open camp's chats as it crosses IPC: base64url bytes and its size.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingPhotoDto {
    bytes: String,
    width: u32,
    height: u32,
}

impl OutgoingPhotoDto {
    fn decode(self) -> Result<crate::camps::OutgoingPhoto, String> {
        let bytes = oc_proto::decode_bytes(&self.bytes)
            .ok_or(oc_i18n::tr!("Повреждённое фото", "The photo is damaged"))?;
        Ok(crate::camps::OutgoingPhoto {
            bytes,
            width: self.width,
            height: self.height,
        })
    }
}

/// Removes a message: your own, or that of someone of a lower rank (ADR-0048).
#[tauri::command]
pub async fn chat_delete(
    state: State<'_, CampsState>,
    id: String,
    channel_id: String,
    seq: u64,
) -> Result<(), String> {
    camps(&state)?.delete_message(&id, &channel_id, seq).await
}

/// A photo by its hash, base64url (from the cache or the camp).
#[tauri::command]
pub async fn chat_photo(
    state: State<'_, CampsState>,
    id: String,
    hash: String,
) -> Result<String, String> {
    camps(&state)?
        .photo(&id, &hash)
        .await
        .map(|b| oc_proto::encode_bytes(&b))
}

/// This device has read a chat up to `seq`; every window hears it.
#[tauri::command]
pub fn chat_mark_read(
    state: State<'_, CampsState>,
    id: String,
    channel_id: String,
    seq: u64,
) -> Result<(), String> {
    camps(&state)?.mark_read(&id, &channel_id, seq)
}

/// The open camp for the chat window: as opened, with its latest snapshot (ADR-0046).
#[tauri::command]
pub fn chat_context(
    state: State<'_, CampsState>,
) -> Result<Option<crate::camps::ChatContext>, String> {
    Ok(camps(&state)?.chat_context())
}

/// Opens the chat window beside the main one, or brings it forward. `async` is what makes
/// this work: a command without it runs on the main thread, and creating a window there
/// deadlocks on Windows (`WebView2`) — the whole app stops, tray and close button included.
#[tauri::command]
pub async fn chat_window_open(app: tauri::AppHandle) -> Result<(), String> {
    crate::windows::open_chat(&app).map_err(|e| {
        oc_i18n::trf!(
            "Не удалось открыть окно чата: {e}",
            "Couldn’t open the chat window: {e}"
        )
    })
}

/// The camp's friends link, to copy.
#[tauri::command]
pub async fn camp_invite(state: State<'_, CampsState>, id: String) -> Result<String, String> {
    camps(&state)?.invite_link(&id).await
}
