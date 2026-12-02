//! Updates of the server window and its LiveKit (ADR-0082): `oc-update` looks at the releases,
//! the window hears [`UPDATE_EVENT`], and the host's click installs: a restart drops everyone from
//! voice, so it is theirs to choose when.

use std::sync::Arc;

use oc_update::{App, Service, Status, Updater};
use tauri::{AppHandle, Emitter, State};

/// The status changed: a version on offer, its download, an error.
pub const UPDATE_EVENT: &str = "app://update";

/// `None`: no key built in yet, or a debug build.
pub type UpdatesState = Option<Arc<Service>>;

/// Starts looking. Debug builds do not: their version is not a release's, and a developer
/// is not to be offered one; `OC_UPDATE=1` to try it all the same.
pub fn start(app: &tauri::App) -> UpdatesState {
    if cfg!(debug_assertions) && std::env::var_os("OC_UPDATE").is_none() {
        return None;
    }
    let handle = app.handle().clone();
    let service = Service::new(
        Updater::official(),
        App::Server,
        &app.package_info().version.to_string(),
        std::env::temp_dir().join("ourcamp-server-update"),
        move |status| {
            if let Err(e) = handle.emit(UPDATE_EVENT, status) {
                eprintln!("[ourcamp-server] update event: {e}");
            }
        },
    );
    match &service {
        Some(service) => drop(tauri::async_runtime::spawn(Arc::clone(service).watch())),
        None => eprintln!("[ourcamp-server] updates: no key built in (ADR-0082)"),
    }
    service
}

/// What a window that just opened shows.
#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands its state over by value"
)]
pub fn update_status(updates: State<'_, UpdatesState>) -> Status {
    updates.as_ref().map(|s| s.status()).unwrap_or_default()
}

/// Downloads, checks and starts the installer, then leaves: the installer starts the app
/// again. Leaving goes through `RunEvent::Exit`, so the camp and its LiveKit stop first: the
/// installer replaces them both.
#[tauri::command]
pub async fn update_install(
    app: AppHandle,
    updates: State<'_, UpdatesState>,
) -> Result<(), String> {
    let service = updates
        .as_ref()
        .ok_or(oc_i18n::tr!("Обновления выключены", "Updates are off"))?;
    service.install().await?;
    app.exit(0);
    Ok(())
}
