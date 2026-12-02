//! The overlay (ADR-0101): a small window over every other, games included, while you are in
//! a voice channel. It shows who is in the channel and who speaks, your microphone and
//! sound, and how your stream goes. Clicks go through it; it never takes the focus.
//!
//! The page reads what the main window reads (`voice://participants`, `voice://levels`,
//! `voice://link`, `voice://stream`, `camp://state`) and two events of its own: your
//! microphone and sound ([`SELF_EVENT`]) and what your stream sends ([`SENDING_EVENT`]).
//! A window opened late asks for the moment's state with `overlay_now`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::audio::engine::Engine;

/// The overlay's window label. Must match `capabilities/default.json`.
pub const OVERLAY: &str = "overlay";
/// Must match `SELF_EVENT` in `src/domain/overlay.ts`. Payload: [`OwnVoice`].
pub const SELF_EVENT: &str = "voice://self";
/// Must match `SENDING_EVENT` in `src/domain/overlay.ts`. Payload: `Option<SendingNow>`.
pub const SENDING_EVENT: &str = "voice://sending";

/// Where the choice is kept, in the app's data folder.
const FILE: &str = "overlay.json";
/// Logical size of the window. The page draws only what it shows, in the chosen corner;
/// the rest is transparent and lets clicks through, so a roomy window costs nothing.
const SIZE: (f64, f64) = (260.0, 440.0);
/// From the screen's edge, logical pixels.
const MARGIN: f64 = 12.0;
/// How often the stream's numbers are counted.
const EVERY: Duration = Duration::from_secs(1);

/// A corner of the main screen, or the middle of its top or bottom edge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Corner {
    TopLeft,
    TopCenter,
    /// Where game windows keep the least: their menus and maps sit on the left and below.
    #[default]
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// What the user chose (the settings' "Оверлей").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OverlayPrefs {
    pub enabled: bool,
    pub corner: Corner,
    /// Only your microphone, sound and stream: no one's names over the game.
    pub hide_people: bool,
}

impl Default for OverlayPrefs {
    /// On, top right: the user asked for it as a feature, and turning it off is one switch.
    fn default() -> Self {
        Self {
            enabled: true,
            corner: Corner::TopRight,
            hide_people: false,
        }
    }
}

impl OverlayPrefs {
    /// A missing or unreadable file is the default: a choice lost is not worth a failure.
    fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Through a temporary file, as `sound.json`: a crash never leaves half a file.
    fn save(self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let json = serde_json::to_vec_pretty(&self).map_err(std::io::Error::other)?;
        let temporary = dir.join(format!("{FILE}.tmp"));
        std::fs::write(&temporary, json)?;
        std::fs::rename(temporary, dir.join(FILE))
    }
}

/// Your microphone and sound, for the overlay's icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnVoice {
    pub mic_muted: bool,
    pub deafened: bool,
}

/// What your stream sends: the height of its pictures and how many went out in the last second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendingNow {
    pub height: u32,
    pub fps: u32,
}

/// The overlay's choice and where it is kept; managed by the app.
pub struct Overlay {
    dir: Option<PathBuf>,
    prefs: Mutex<OverlayPrefs>,
}

impl Overlay {
    /// Reads the choice from `dir`; without a folder it lives only until the app closes.
    #[must_use]
    pub fn load(dir: Option<PathBuf>) -> Self {
        let prefs = dir.as_deref().map(OverlayPrefs::load).unwrap_or_default();
        Self {
            dir,
            prefs: Mutex::new(prefs),
        }
    }

    #[must_use]
    pub fn prefs(&self) -> OverlayPrefs {
        *self.prefs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the new choice.
    ///
    /// # Errors
    /// The file cannot be written; the choice still holds until the app closes.
    pub fn set(&self, prefs: OverlayPrefs) -> Result<(), String> {
        *self.prefs.lock().unwrap_or_else(PoisonError::into_inner) = prefs;
        match &self.dir {
            Some(dir) => prefs.save(dir).map_err(|e| {
                oc_i18n::trf!(
                    "Не удалось сохранить настройку оверлея: {e}",
                    "Couldn’t save the overlay setting: {e}"
                )
            }),
            None => Ok(()),
        }
    }
}

/// Whether the overlay should be on screen.
fn wanted(prefs: OverlayPrefs, in_channel: bool) -> bool {
    prefs.enabled && in_channel
}

/// Opens or closes the overlay to match the choice and whether you are in a channel. Only
/// from async code: a window made on the UI thread from a synchronous command hangs the
/// whole app on Windows.
#[allow(
    clippy::unused_async,
    reason = "async on purpose: it may open a window, which a synchronous caller must not"
)]
pub async fn sync(app: &AppHandle) {
    let in_channel = app
        .try_state::<crate::commands::EngineState>()
        .and_then(|state| state.inner().as_ref().ok().map(Engine::in_channel))
        .unwrap_or(false);
    let prefs = app
        .try_state::<Overlay>()
        .map_or(OverlayPrefs::default(), |overlay| overlay.prefs());
    let window = app.get_webview_window(OVERLAY);
    let result = match (window, wanted(prefs, in_channel)) {
        (Some(window), false) => window.destroy(),
        (Some(window), true) => place(&window, prefs.corner),
        (None, true) => open(app, prefs.corner),
        (None, false) => Ok(()),
    };
    if let Err(e) = result {
        eprintln!("[ourcamp] overlay: {e}");
    }
}

/// [`sync`] from anywhere: a listener of the engine, a synchronous command.
pub fn sync_later(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { sync(&app).await });
}

fn open(app: &AppHandle, corner: Corner) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, OVERLAY, WebviewUrl::App("overlay.html".into()))
        .title(crate::windows::title(OVERLAY).unwrap_or_default())
        .inner_size(SIZE.0, SIZE.1)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        // Not in your own stream: screen capture skips the window (WDA_EXCLUDEFROMCAPTURE).
        .content_protected(true)
        .visible(false)
        .build()?;
    // Clicks go to whatever is under it: the game, the desktop.
    window.set_ignore_cursor_events(true)?;
    place(&window, corner)?;
    window.show()
}

/// Into the corner of the main screen: games mostly run there.
fn place(window: &tauri::WebviewWindow, corner: Corner) -> tauri::Result<()> {
    let Some(monitor) = window.primary_monitor()? else {
        return Ok(());
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let (x, y) = corner_position(
        (area.position.x, area.position.y),
        (area.size.width, area.size.height),
        scale,
        corner,
    );
    window.set_position(tauri::PhysicalPosition::new(x, y))
}

/// The window's top left corner, physical pixels, in `corner` of the area at `origin` of `size`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "pixels are whole; the rounding is the intent"
)]
fn corner_position(origin: (i32, i32), size: (u32, u32), scale: f64, corner: Corner) -> (i32, i32) {
    let margin = (MARGIN * scale).round() as i32;
    let width = (SIZE.0 * scale).round() as i32;
    let height = (SIZE.1 * scale).round() as i32;
    let right = origin.0 + size.0.cast_signed() - width - margin;
    let bottom = origin.1 + size.1.cast_signed() - height - margin;
    let (left, top) = (origin.0 + margin, origin.1 + margin);
    let center = origin.0 + (size.0.cast_signed() - width) / 2;
    match corner {
        Corner::TopLeft => (left, top),
        Corner::TopCenter => (center, top),
        Corner::TopRight => (right, top),
        Corner::BottomLeft => (left, bottom),
        Corner::BottomCenter => (center, bottom),
        Corner::BottomRight => (right, bottom),
    }
}

/// Tells the windows your microphone and sound, after a change.
pub fn tell_own_voice(app: &AppHandle, engine: &Engine) {
    let (mic_muted, deafened) = engine.own_voice();
    if let Err(e) = app.emit(
        SELF_EVENT,
        OwnVoice {
            mic_muted,
            deafened,
        },
    ) {
        eprintln!("[ourcamp] own voice event: {e}");
    }
}

/// Pictures a second from two counts `over` apart; the count wraps.
fn per_second(before: u32, now: u32, over: Duration) -> u32 {
    let frames = f64::from(now.wrapping_sub(before));
    let seconds = over.as_secs_f64().max(1e-3);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a frame rate: small, whole and not negative"
    )]
    let fps = (frames / seconds).round() as u32;
    fps
}

/// Counts what your stream sends, once a second, and tells the overlay — only while it is
/// open, and `None` once when the stream ends.
pub fn spawn_counter(app: AppHandle, engine: Engine) {
    let result = thread::Builder::new()
        .name("oc-overlay".into())
        .spawn(move || {
            // The stream counted last time, its count and when.
            let mut last: Option<(Arc<crate::stream::Sending>, u32, Instant)> = None;
            loop {
                thread::sleep(EVERY);
                let Some(window) = app.get_webview_window(OVERLAY) else {
                    last = None;
                    continue;
                };
                let now = if let Some(sending) = engine.sending() {
                    let (frames, height) = sending.now();
                    let at = Instant::now();
                    let fps = match &last {
                        Some((same, before, then)) if Arc::ptr_eq(same, &sending) => {
                            Some(per_second(*before, frames, at - *then))
                        }
                        _ => None,
                    };
                    last = Some((sending, frames, at));
                    // A new stream's first second only starts the count.
                    let Some(fps) = fps else { continue };
                    Some(SendingNow { height, fps })
                } else if last.take().is_some() {
                    None
                } else {
                    continue;
                };
                if window.emit_to(OVERLAY, SENDING_EVENT, now).is_err() {
                    break; // the app is closing
                }
            }
        });
    if let Err(e) = result {
        eprintln!("[ourcamp] overlay counter: {e}");
    }
}

/// The moment's state, for an overlay that has just opened.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayNow {
    pub corner: Corner,
    pub hide_people: bool,
    pub own: OwnVoice,
    pub streaming: bool,
    /// Who is in the channel and how the connection is, as last sent.
    #[serde(flatten)]
    pub heard: crate::participants::HeardNow,
}

#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands its state over by value"
)]
pub fn overlay_now(
    state: tauri::State<'_, crate::commands::EngineState>,
    overlay: tauri::State<'_, Overlay>,
    heard: tauri::State<'_, Arc<crate::participants::Heard>>,
) -> Result<OverlayNow, String> {
    let engine = crate::commands::engine(&state)?;
    let (mic_muted, deafened) = engine.own_voice();
    let prefs = overlay.prefs();
    Ok(OverlayNow {
        corner: prefs.corner,
        hide_people: prefs.hide_people,
        own: OwnVoice {
            mic_muted,
            deafened,
        },
        streaming: engine.sending().is_some(),
        heard: heard.now(),
    })
}

#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands its state over by value"
)]
pub fn overlay_prefs(overlay: tauri::State<'_, Overlay>) -> OverlayPrefs {
    overlay.prefs()
}

/// Keeps the choice and opens, moves or closes the overlay to match. Async: it may open
/// the window.
#[tauri::command]
pub async fn overlay_set(
    app: AppHandle,
    overlay: tauri::State<'_, Overlay>,
    prefs: OverlayPrefs,
) -> Result<OverlayPrefs, String> {
    let saved = overlay.set(prefs);
    sync(&app).await;
    // The page lays itself out in its corner, with or without the people.
    let _ = app.emit_to(OVERLAY, PREFS_EVENT, prefs);
    saved.map(|()| prefs)
}

/// Must match `PREFS_EVENT` in `src/domain/overlay.ts`. Payload: [`OverlayPrefs`].
pub const PREFS_EVENT: &str = "overlay://prefs";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shows_only_when_on_and_in_a_channel() {
        let on = OverlayPrefs::default();
        let off = OverlayPrefs {
            enabled: false,
            ..on
        };
        assert!(wanted(on, true));
        assert!(!wanted(on, false));
        assert!(!wanted(off, true));
    }

    #[test]
    fn each_corner_keeps_the_margin_on_its_screen() {
        // A 1920×1040 work area at 150 %, right of a first screen.
        let at = |corner| corner_position((1920, 0), (1920, 1040), 1.5, corner);
        assert_eq!(at(Corner::TopLeft), (1920 + 18, 18));
        assert_eq!(at(Corner::TopRight), (1920 + 1920 - 390 - 18, 18));
        assert_eq!(at(Corner::BottomLeft), (1920 + 18, 1040 - 660 - 18));
        assert_eq!(
            at(Corner::BottomRight),
            (1920 + 1920 - 390 - 18, 1040 - 660 - 18)
        );
        assert_eq!(at(Corner::TopCenter), (1920 + (1920 - 390) / 2, 18));
        assert_eq!(
            at(Corner::BottomCenter),
            (1920 + (1920 - 390) / 2, 1040 - 660 - 18)
        );
    }

    #[test]
    fn the_frame_rate_counts_across_a_wrap() {
        assert_eq!(per_second(100, 160, Duration::from_secs(1)), 60);
        assert_eq!(per_second(u32::MAX - 9, 50, Duration::from_secs(1)), 60);
        assert_eq!(per_second(0, 59, Duration::from_millis(990)), 60);
    }

    #[test]
    fn the_choice_survives_a_restart_and_a_bad_file_is_the_default() {
        let dir = std::env::temp_dir().join(format!("oc-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let chosen = OverlayPrefs {
            enabled: false,
            corner: Corner::BottomRight,
            hide_people: true,
        };
        Overlay::load(Some(dir.clone())).set(chosen).unwrap();
        assert_eq!(Overlay::load(Some(dir.clone())).prefs(), chosen);
        // A file from before the switch keeps what it had, the rest is the default.
        std::fs::write(dir.join(FILE), br#"{"enabled":false,"corner":"topLeft"}"#).unwrap();
        assert_eq!(
            Overlay::load(Some(dir.clone())).prefs(),
            OverlayPrefs {
                enabled: false,
                corner: Corner::TopLeft,
                hide_people: false,
            }
        );
        std::fs::write(dir.join(FILE), b"{oops").unwrap();
        assert_eq!(
            Overlay::load(Some(dir.clone())).prefs(),
            OverlayPrefs::default()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
