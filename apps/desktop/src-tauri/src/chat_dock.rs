//! The chat window attached to the main one (ADR-0103), a choice in the settings. Attached,
//! the chat stands right against the main window (to its right, or to its left when the
//! screen has no room), as tall as it, and the two move as one: drag either, the other
//! follows. On Windows it is the main window's owned window, so the system minimizes and
//! restores it with the main one, keeps it above it and gives it no taskbar button of its own.
//! Hiding into the tray is not minimizing: that one is done here (`hide_with_main`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize};

use crate::windows::{CHAT, MAIN};

/// Where the choice is kept, in the app's data folder.
const FILE: &str = "chat-window.json";

/// What the user chose (the settings' "Чат").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatWindowPrefs {
    /// On by default; off, the chat opens beside the main window and lives on its own.
    pub attached: bool,
}

impl Default for ChatWindowPrefs {
    fn default() -> Self {
        Self { attached: true }
    }
}

impl ChatWindowPrefs {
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

/// Which side of the main window the chat stands on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Right,
    Left,
}

/// A window's or a screen area's rectangle, physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }
}

/// Where the chat stands against `main`: to the right when the `area` (the main window's
/// screen) has room for `width`, else to the left when it has there, else to the right
/// anyway, like a window the user pushed past the edge. Top to bottom as the main window.
#[must_use]
pub fn beside(main: Rect, width: u32, area: Rect, gap: u32) -> (Side, Rect) {
    let right_x = main.right() + i64::from(gap);
    let left_x = i64::from(main.x) - i64::from(gap) - i64::from(width);
    let side = if right_x + i64::from(width) <= area.right() || left_x < i64::from(area.x) {
        Side::Right
    } else {
        Side::Left
    };
    let x = match side {
        Side::Right => right_x,
        Side::Left => left_x,
    };
    let rect = Rect {
        x: clamp(x),
        y: main.y,
        width,
        height: main.height,
    };
    (side, rect)
}

/// Where the main window stands when the chat on `side` is at `chat`: the other half of
/// [`beside`], for a drag of the chat.
#[must_use]
pub fn main_for(chat: Rect, main_width: u32, side: Side, gap: u32) -> (i32, i32) {
    let x = match side {
        Side::Right => i64::from(chat.x) - i64::from(gap) - i64::from(main_width),
        Side::Left => chat.right() + i64::from(gap),
    };
    (clamp(x), chat.y)
}

/// The main window against a chat the user resized: the chat's top and height, its own
/// width (ADR-0107).
#[must_use]
pub fn main_beside(chat: Rect, main_width: u32, side: Side, gap: u32) -> Rect {
    let (x, y) = main_for(chat, main_width, side, gap);
    Rect {
        x,
        y,
        width: main_width,
        height: chat.height,
    }
}

/// Screen coordinates fit `i32` many times over; a value out of it is clamped, not wrapped.
fn clamp(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

/// The choice, where it is kept, and the pair's state; managed by the app.
pub struct ChatDock {
    dir: Option<PathBuf>,
    prefs: Mutex<ChatWindowPrefs>,
    side: Mutex<Side>,
    /// The chat was shown when the main window went into the tray: it comes back with it.
    hidden_with_main: AtomicBool,
    /// Where this module last put each window. A window found there moved because of the
    /// other one, not the user: following it back would answer a move with a move, and with
    /// events a step behind the two would pull each other to and fro.
    placed: Mutex<Placed>,
}

/// See [`ChatDock::placed`].
#[derive(Debug, Default)]
struct Placed {
    main: Option<Rect>,
    chat: Option<Rect>,
}

impl ChatDock {
    /// Reads the choice from `dir`; without a folder it lives only until the app closes.
    #[must_use]
    pub fn load(dir: Option<PathBuf>) -> Self {
        let prefs = dir
            .as_deref()
            .map(ChatWindowPrefs::load)
            .unwrap_or_default();
        Self {
            dir,
            prefs: Mutex::new(prefs),
            side: Mutex::new(Side::default()),
            hidden_with_main: AtomicBool::new(false),
            placed: Mutex::default(),
        }
    }

    fn placed(&self) -> std::sync::MutexGuard<'_, Placed> {
        self.placed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn prefs(&self) -> ChatWindowPrefs {
        *self.prefs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn attached(&self) -> bool {
        self.prefs().attached
    }

    /// Keeps the new choice.
    ///
    /// # Errors
    /// The file cannot be written; the choice still holds until the app closes.
    pub fn set(&self, prefs: ChatWindowPrefs) -> Result<(), String> {
        *self.prefs.lock().unwrap_or_else(PoisonError::into_inner) = prefs;
        match &self.dir {
            Some(dir) => prefs.save(dir).map_err(|e| {
                oc_i18n::trf!(
                    "Не удалось сохранить настройку окна чата: {e}",
                    "Couldn’t save the chat window setting: {e}"
                )
            }),
            None => Ok(()),
        }
    }

    fn side(&self) -> Side {
        *self.side.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_side(&self, side: Side) {
        *self.side.lock().unwrap_or_else(PoisonError::into_inner) = side;
    }
}

/// What the window shows, if the system tells it: its inner rectangle. A window without a
/// frame on Windows keeps invisible resize borders outside it, so its outer rectangle is
/// wider than what one sees, and windows put by it would stand apart.
fn rect_of(window: &tauri::WebviewWindow) -> Option<Rect> {
    let position = window.inner_position().ok()?;
    let size = window.inner_size().ok()?;
    Some(Rect {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    })
}

/// Moves the window so that what it shows starts at `(x, y)`: the system places the outer
/// rectangle, which begins its borders' width further out.
fn show_at(window: &tauri::WebviewWindow, (x, y): (i32, i32)) {
    let (Ok(outer), Ok(inner)) = (window.outer_position(), window.inner_position()) else {
        return;
    };
    let _ = window.set_position(PhysicalPosition::new(
        x - (inner.x - outer.x),
        y - (inner.y - outer.y),
    ));
}

/// From the main window's inner edge to the chat's, physical pixels. Windows draws a one-pixel
/// border around what a window shows; one pixel apart, the two borders fall on one line.
/// A move answering a move starts none: [`main_for`] undoes [`beside`] exactly.
const GAP: u32 = 1;

/// The attached chat, when it is on screen to follow: not while the main window is
/// minimized (the system hides the chat then and moves the main window off-screen).
fn pair(app: &AppHandle) -> Option<(&ChatDock, tauri::WebviewWindow, tauri::WebviewWindow)> {
    let dock = app.try_state::<ChatDock>()?.inner();
    if !dock.attached() {
        return None;
    }
    let main = app.get_webview_window(MAIN)?;
    let chat = app.get_webview_window(CHAT)?;
    if main.is_minimized().unwrap_or(true) || !main.is_visible().unwrap_or(false) {
        return None;
    }
    Some((dock, main, chat))
}

/// The main window moved or resized: the attached chat follows, unless the main window is
/// where the chat put it.
pub fn main_changed(app: &AppHandle) {
    let Some((dock, main, _)) = pair(app) else {
        return;
    };
    if rect_of(&main).is_some_and(|now| dock.placed().main == Some(now)) {
        return;
    }
    follow_main(app);
}

/// The user resized the attached chat: the main window takes its height and top (ADR-0107).
/// Its width is the chat's own.
pub fn chat_resized(app: &AppHandle) {
    let Some((dock, main, chat)) = pair(app) else {
        return;
    };
    if !chat.is_visible().unwrap_or(false) {
        return;
    }
    let (Some(main_rect), Some(chat_rect)) = (rect_of(&main), rect_of(&chat)) else {
        return;
    };
    if dock.placed().chat == Some(chat_rect) {
        return;
    }
    let want = main_beside(chat_rect, main_rect.width, dock.side(), GAP);
    if want == main_rect {
        return;
    }
    dock.placed().main = Some(want);
    if want.height != main_rect.height {
        let _ = main.set_size(PhysicalSize::new(want.width, want.height));
    }
    show_at(&main, (want.x, want.y));
}

/// Puts the attached chat against the main window: when it opens, and when the main window
/// moved or resized.
pub fn follow_main(app: &AppHandle) {
    let Some((dock, main, chat)) = pair(app) else {
        return;
    };
    let (Some(main_rect), Some(chat_rect)) = (rect_of(&main), rect_of(&chat)) else {
        return;
    };
    let area = main
        .current_monitor()
        .ok()
        .flatten()
        .map_or(main_rect, |m| {
            let area = m.work_area();
            Rect {
                x: area.position.x,
                y: area.position.y,
                width: area.size.width,
                height: area.size.height,
            }
        });
    let (side, want) = beside(main_rect, chat_rect.width, area, GAP);
    dock.set_side(side);
    dock.placed().chat = Some(want);
    if chat_rect.height != want.height {
        let _ = chat.set_size(PhysicalSize::new(want.width, want.height));
    }
    if (chat_rect.x, chat_rect.y) != (want.x, want.y) {
        show_at(&chat, (want.x, want.y));
    }
}

/// The user dragged the attached chat: the main window comes along.
pub fn follow_chat(app: &AppHandle) {
    let Some((dock, main, chat)) = pair(app) else {
        return;
    };
    // A chat still hidden is being built or placed by us: Windows creates it wherever it
    // likes, and following that move would drag the main window there.
    if !chat.is_visible().unwrap_or(false) {
        return;
    }
    let (Some(main_rect), Some(chat_rect)) = (rect_of(&main), rect_of(&chat)) else {
        return;
    };
    if dock.placed().chat == Some(chat_rect) {
        return;
    }
    let want = main_for(chat_rect, main_rect.width, dock.side(), GAP);
    if (main_rect.x, main_rect.y) != want {
        dock.placed().main = Some(Rect {
            x: want.0,
            y: want.1,
            ..main_rect
        });
        show_at(&main, want);
    }
}

/// The main window goes into the tray: an attached chat goes with it. Hiding is not
/// minimizing, and an owned window stays on screen when its owner is hidden.
pub fn hide_with_main(app: &AppHandle) {
    let Some(dock) = app.try_state::<ChatDock>() else {
        return;
    };
    let Some(chat) = app.get_webview_window(CHAT) else {
        return;
    };
    if dock.attached() && chat.is_visible().unwrap_or(false) {
        let _ = chat.hide();
        dock.hidden_with_main.store(true, Ordering::Relaxed);
    }
}

/// The main window is back from the tray: so is the chat that went with it.
pub fn show_with_main(app: &AppHandle) {
    let Some(dock) = app.try_state::<ChatDock>() else {
        return;
    };
    if !dock.hidden_with_main.swap(false, Ordering::Relaxed) {
        return;
    }
    if let Some(chat) = app.get_webview_window(CHAT) {
        let _ = chat.show();
        follow_main(app);
    }
}

#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands its state over by value"
)]
pub fn chat_window_prefs(dock: tauri::State<'_, ChatDock>) -> ChatWindowPrefs {
    dock.prefs()
}

/// Keeps the choice. An open chat window is opened anew, attached or not: whose window it is
/// is set when a window is made. Async: it opens a window.
#[tauri::command]
pub async fn chat_window_set(
    app: AppHandle,
    dock: tauri::State<'_, ChatDock>,
    prefs: ChatWindowPrefs,
) -> Result<ChatWindowPrefs, String> {
    let changed = dock.prefs() != prefs;
    let saved = dock.set(prefs);
    if changed {
        if let Some(chat) = app.get_webview_window(CHAT) {
            let shown = chat.is_visible().unwrap_or(false);
            // `destroy` only queues the close: until `Destroyed` the label is still taken,
            // and `open_chat` would show the window that is on its way out.
            let (gone, destroyed) = tokio::sync::oneshot::channel();
            let gone = Mutex::new(Some(gone));
            chat.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    if let Some(gone) = gone.lock().ok().and_then(|mut g| g.take()) {
                        let _ = gone.send(());
                    }
                }
            });
            chat.destroy().map_err(|e| e.to_string())?;
            let _ = destroyed.await;
            dock.hidden_with_main.store(false, Ordering::Relaxed);
            if shown {
                crate::windows::open_chat(&app).map_err(|e| {
                    oc_i18n::trf!(
                        "Не удалось открыть окно чата: {e}",
                        "Couldn’t open the chat window: {e}"
                    )
                })?;
            }
        }
    }
    saved.map(|()| prefs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    };

    fn main_at(x: i32) -> Rect {
        Rect {
            x,
            y: 100,
            width: 570,
            height: 1080,
        }
    }

    #[test]
    fn the_chat_stands_right_of_the_main_window_and_as_tall() {
        let (side, chat) = beside(main_at(200), 630, SCREEN, 0);
        assert_eq!(side, Side::Right);
        assert_eq!(
            chat,
            Rect {
                x: 770,
                y: 100,
                width: 630,
                height: 1080
            }
        );
    }

    #[test]
    fn without_room_on_the_right_it_goes_left_and_without_either_right() {
        let (side, chat) = beside(main_at(1300), 630, SCREEN, 0);
        assert_eq!((side, chat.x), (Side::Left, 670));
        // A screen too narrow for both sides: right, past the edge, as the user put it.
        let narrow = Rect {
            width: 1000,
            ..SCREEN
        };
        let (side, chat) = beside(main_at(200), 630, narrow, 0);
        assert_eq!((side, chat.x), (Side::Right, 770));
    }

    #[test]
    fn a_screen_left_of_the_first_counts_from_its_own_edge() {
        let left_screen = Rect { x: -1920, ..SCREEN };
        let (side, chat) = beside(main_at(-700), 630, left_screen, 0);
        assert_eq!((side, chat.x), (Side::Left, -1330));
    }

    #[test]
    fn dragging_the_chat_brings_the_main_window_where_it_attaches() {
        for at in [200, 1300] {
            let main = main_at(at);
            let (side, chat) = beside(main, 630, SCREEN, 0);
            assert_eq!(main_for(chat, main.width, side, 0), (main.x, main.y));
            let moved = Rect {
                x: chat.x + 40,
                y: chat.y - 25,
                ..chat
            };
            assert_eq!(
                main_for(moved, main.width, side, 0),
                (main.x + 40, main.y - 25)
            );
        }
    }

    #[test]
    fn resizing_the_chat_gives_the_main_window_its_top_and_height() {
        for at in [200, 1300] {
            let main = main_at(at);
            let (side, chat) = beside(main, 630, SCREEN, 1);
            // Taller by the top edge, and wider: the main window keeps its width and side.
            let resized = Rect {
                y: chat.y - 60,
                height: chat.height + 60,
                width: chat.width + 50,
                x: if side == Side::Left {
                    chat.x - 50
                } else {
                    chat.x
                },
            };
            let followed = main_beside(resized, main.width, side, 1);
            assert_eq!(
                followed,
                Rect {
                    y: main.y - 60,
                    height: main.height + 60,
                    ..main
                }
            );
            // And the chat put against it lands where the user left it: no move answers.
            assert_eq!(beside(followed, resized.width, SCREEN, 1), (side, resized));
        }
    }

    #[test]
    fn the_choice_survives_a_restart_and_a_bad_file_is_the_default() {
        let dir = std::env::temp_dir().join(format!("oc-chat-dock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            ChatDock::load(Some(dir.clone())).attached(),
            "attached until chosen otherwise"
        );
        let off = ChatWindowPrefs { attached: false };
        ChatDock::load(Some(dir.clone())).set(off).unwrap();
        assert_eq!(ChatDock::load(Some(dir.clone())).prefs(), off);
        std::fs::write(dir.join(FILE), b"{oops").unwrap();
        assert_eq!(
            ChatDock::load(Some(dir.clone())).prefs(),
            ChatWindowPrefs::default()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
