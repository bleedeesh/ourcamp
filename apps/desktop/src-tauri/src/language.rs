//! The interface language (ADR-0104): chosen in the settings, kept in `language.json`,
//! the system's until chosen. Rust texts follow `oc_i18n::current`; the windows hear
//! `language://changed` and re-render.

use std::path::PathBuf;

use oc_i18n::Lang;
use tauri::{AppHandle, Emitter, Manager};

/// Where the choice is kept.
pub struct Language {
    dir: Option<PathBuf>,
}

impl Language {
    /// Sets the process's language from the kept choice (or the system's).
    pub fn load(dir: Option<PathBuf>) -> Self {
        oc_i18n::set(oc_i18n::load_or_system(dir.as_deref()));
        Self { dir }
    }
}

#[tauri::command]
pub fn language_get() -> Lang {
    oc_i18n::current()
}

#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands its state over by value"
)]
pub fn language_set(
    app: AppHandle,
    state: tauri::State<'_, Language>,
    language: Lang,
) -> Result<(), String> {
    oc_i18n::set(language);
    let saved = state.dir.as_deref().map(|dir| oc_i18n::save(dir, language));
    crate::refresh_tray(&app);
    for (label, window) in app.webview_windows() {
        if let Some(title) = crate::windows::title(&label) {
            let _ = window.set_title(title);
        }
    }
    let _ = app.emit("language://changed", language);
    match saved {
        Some(Err(e)) => Err(oc_i18n::trf!(
            "Не удалось сохранить язык: {e}",
            "Couldn't save the language: {e}"
        )),
        _ => Ok(()),
    }
}
