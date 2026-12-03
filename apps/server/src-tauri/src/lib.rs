//! # OurCamp Server window (ADR-0023)
//!
//! The camp of `oc-server` runs in this process; the window shows its [`ServerStatus`]:
//! commands for the first draw, `server://status` with a full snapshot on every change.
//!
//! ```text
//! oc_server::start ─► Running ── camp_state() ─┐
//!                        └── livekit_pid_changes() ─► snapshot ─► server://status ─► UI
//! ```

mod address;
mod manage;
mod status;
mod updates;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use address::{AddressChoice, PortsDto, Reach};
use oc_server::network::{AddressKind, AddressOption};
use oc_server::ports::PortsState;
use oc_server::upnp::Gateway;
use oc_server::{find_livekit, Config, LiveKitMode, ManagedLiveKit, Running};
use status::{snapshot, Base, ServerStatus};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tokio::sync::watch;

/// Event with the whole [`ServerStatus`].
const STATUS_EVENT: &str = "server://status";
/// How long the start waits for the home router to answer UPnP (ADR-0039).
const ROUTER_SEARCH: std::time::Duration = std::time::Duration::from_secs(2);
/// Name of a camp created by the window, in the language of the moment it is created;
/// the owner renames it in the window (ADR-0023, ADR-0026).
fn new_camp_name() -> &'static str {
    oc_i18n::tr!("Мой сервер", "My server")
}

/// The camp as the window holds it.
struct Host {
    data_dir: PathBuf,
    status: Mutex<ServerStatus>,
    running: tokio::sync::Mutex<Option<Running>>,
    /// The friends address as last resolved (ADR-0037); shown in every status.
    reach: Mutex<Reach>,
}

impl Host {
    fn status(&self) -> ServerStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn publish(&self, app: &tauri::AppHandle, mut status: ServerStatus) {
        status.reach = self
            .reach
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status.clone();
        let _ = app.emit(STATUS_EVENT, status);
    }

    /// Where friends could reach this PC now: the networks by route, and the router's
    /// public address when it speaks UPnP (ADR-0039).
    async fn detect() -> (Vec<AddressOption>, Option<Gateway>) {
        let mut options = oc_server::network::address_options();
        let router = Gateway::discover(ROUTER_SEARCH).await.ok();
        if let Some(router) = &router {
            if let Ok(ip) = router.external_ip().await {
                options.push(AddressOption {
                    kind: AddressKind::Router,
                    ip,
                });
            }
        }
        (options, router)
    }

    async fn config(&self) -> Result<Config, String> {
        let binary = find_livekit().ok_or(oc_i18n::tr!(
            "livekit-server не найден: он должен лежать рядом с OurCamp Server \
             (в разработке — `pnpm livekit:fetch`)",
            "livekit-server not found: it must lie next to OurCamp Server \
             (in development — `pnpm livekit:fetch`)"
        ))?;
        // Networks come and go (a VPN switched on): detected anew on every start.
        let choice = address::load(&self.data_dir);
        let (options, router) = Self::detect().await;
        let (public_host, note) = address::resolve(&choice, &options);
        // Ports are opened only for the internet address, and only a public one.
        let open_ports = note.is_none()
            && choice
                == (AddressChoice::Detected {
                    which: AddressKind::Router.as_str().to_owned(),
                });
        *self.reach.lock().unwrap_or_else(PoisonError::into_inner) =
            Reach::new(choice, &options, note);
        Ok(Config {
            data_dir: self.data_dir.clone(),
            bind: SocketAddr::from((Ipv4Addr::UNSPECIFIED, oc_invite::DEFAULT_PORT)),
            public_host,
            public_port: None,
            camp_name: new_camp_name().into(),
            router: router.filter(|_| open_ports),
            // A domain with a certificate is for hosting, headless (ADR-0042).
            certificate: None,
            livekit: LiveKitMode::Managed(ManagedLiveKit::new(binary)),
        })
    }

    /// Starts the camp (again, after a failure) and follows its state.
    async fn start(self: Arc<Self>, app: tauri::AppHandle) {
        let mut running = self.running.lock().await;
        if running.is_some() {
            return;
        }
        self.publish(&app, ServerStatus::starting());
        let started = match self.config().await {
            Ok(config) => oc_server::start(config).await.map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        match started {
            Ok(camp) => {
                let base = Base::of(&camp);
                let state = camp.camp_state();
                let pid = camp.livekit_pid_changes();
                let traffic = camp.traffic();
                let ports = camp.ports();
                self.set_ports(&ports.borrow());
                let measured = traffic.as_ref().and_then(|t| *t.borrow());
                self.publish(
                    &app,
                    snapshot(&base, &state.borrow(), camp.livekit_pid(), measured),
                );
                tauri::async_runtime::spawn(
                    Arc::clone(&self).follow(app, base, state, pid, traffic, ports),
                );
                *running = Some(camp);
            }
            Err(message) => {
                eprintln!("[ourcamp-server] {message}");
                self.publish(&app, ServerStatus::failed(message));
            }
        }
    }

    /// Republishes on every change of the camp or of LiveKit, until the camp stops
    /// (its senders drop).
    async fn follow(
        self: Arc<Self>,
        app: tauri::AppHandle,
        base: Base,
        mut state: watch::Receiver<Arc<oc_proto::CampState>>,
        mut pid: Option<watch::Receiver<Option<u32>>>,
        mut traffic: Option<watch::Receiver<Option<oc_server::Traffic>>>,
        mut ports: watch::Receiver<PortsState>,
    ) {
        loop {
            let pid_changed = async {
                match pid.as_mut() {
                    Some(pid) => pid.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            // Every 2 s with the camp's own LiveKit (ADR-0090).
            let traffic_changed = async {
                match traffic.as_mut() {
                    Some(traffic) => traffic.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            let alive = tokio::select! {
                changed = state.changed() => changed.is_ok(),
                alive = pid_changed => alive,
                alive = traffic_changed => alive,
                changed = ports.changed() => {
                    self.set_ports(&ports.borrow_and_update());
                    changed.is_ok()
                }
            };
            if !alive {
                return;
            }
            let livekit_pid = pid.as_ref().and_then(|p| *p.borrow());
            let measured = traffic.as_mut().and_then(|t| *t.borrow_and_update());
            let status = snapshot(&base, &state.borrow_and_update(), livekit_pid, measured);
            self.publish(&app, status);
        }
    }

    fn set_ports(&self, state: &PortsState) {
        self.reach
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ports = PortsDto::of(state);
    }

    /// Stops the camp and starts it again: a new address goes into links and LiveKit.
    async fn restart(self: Arc<Self>, app: tauri::AppHandle) {
        self.stop().await;
        self.start(app).await;
    }

    /// The running camp's owner handle; `None` while it is not running.
    async fn manager(&self) -> Option<oc_server::Manager> {
        self.running.lock().await.as_ref().map(Running::manager)
    }

    async fn stop(&self) {
        if let Some(camp) = self.running.lock().await.take() {
            camp.stop().await;
        }
    }
}

#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri injects `State` by value"
)]
fn server_status(host: tauri::State<'_, Arc<Host>>) -> ServerStatus {
    host.status()
}

#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri injects `State` by value"
)]
fn server_retry(app: tauri::AppHandle, host: tauri::State<'_, Arc<Host>>) {
    tauri::async_runtime::spawn(Arc::clone(&host).start(app));
}

/// Keeps a new friends address and restarts the camp with it (ADR-0037). Voice drops
/// for a moment; apps reconnect by themselves.
#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri injects `State` and arguments by value"
)]
async fn server_set_address(
    app: tauri::AppHandle,
    host: tauri::State<'_, Arc<Host>>,
    choice: AddressChoice,
) -> Result<(), String> {
    if let AddressChoice::Custom { host: typed } = &choice {
        address::check_custom(typed)?;
    }
    address::save(&host.data_dir, &choice).map_err(|e| {
        oc_i18n::trf!(
            "Не удалось сохранить адрес: {e}",
            "Couldn’t save the address: {e}"
        )
    })?;
    Arc::clone(&host).restart(app).await;
    Ok(())
}

/// Looks for networks again (a VPN switched on after the start) without a restart.
#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri injects `State` by value"
)]
async fn server_refresh_addresses(
    app: tauri::AppHandle,
    host: tauri::State<'_, Arc<Host>>,
) -> Result<(), String> {
    let (options, _) = Host::detect().await;
    {
        let mut reach = host.reach.lock().unwrap_or_else(PoisonError::into_inner);
        let mut fresh = Reach::new(reach.choice.clone(), &options, reach.note.clone());
        fresh.ports = reach.ports.take();
        *reach = fresh;
    }
    host.publish(&app, host.status());
    Ok(())
}

/// Held for the whole run: one window per data directory, as in the client.
struct DirLock(#[allow(dead_code, reason = "held only to keep the lock")] std::fs::File);

fn lock_dir(dir: &Path) -> std::io::Result<DirLock> {
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(DirLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(std::io::ErrorKind::WouldBlock.into()),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Shows the window again (from the tray).
fn show_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Puts the friends link on the clipboard (from the tray, the window may be hidden).
fn copy_join_link(app: &tauri::AppHandle) {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let link = app.state::<Arc<Host>>().status().join_link;
    if let Some(link) = link {
        if let Err(e) = app.clipboard().write_text(link) {
            eprintln!("[ourcamp-server] clipboard: {e}");
        }
    }
}

/// The tray's menu, in the current language.
fn tray_menu<R: tauri::Runtime, M: Manager<R>>(app: &M) -> tauri::Result<Menu<R>> {
    let open = MenuItem::with_id(
        app,
        "open",
        oc_i18n::tr!("Открыть", "Open"),
        true,
        None::<&str>,
    )?;
    let copy = MenuItem::with_id(
        app,
        "copy",
        oc_i18n::tr!("Скопировать ссылку для друзей", "Copy the link for friends"),
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(
        app,
        "quit",
        oc_i18n::tr!("Остановить сервер и выйти", "Stop the server and quit"),
        true,
        None::<&str>,
    )?;
    Menu::with_items(app, &[&open, &copy, &quit])
}

#[tauri::command]
fn language_get() -> oc_i18n::Lang {
    oc_i18n::current()
}

/// The quick switch in the window's title bar (ADR-0104): kept in `language.json`.
#[tauri::command]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands its state over by value"
)]
fn language_set(
    app: tauri::AppHandle,
    host: tauri::State<'_, Arc<Host>>,
    language: oc_i18n::Lang,
) -> Result<(), String> {
    oc_i18n::set(language);
    let saved = oc_i18n::save(&host.data_dir, language);
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("main"), tray_menu(&app)) {
        let _ = tray.set_menu(Some(menu));
    }
    let _ = app.emit("language://changed", language);
    // Texts made in Rust (a failure, an address note) come again in the new language.
    host.publish(&app, host.status());
    saved.map_err(|e| {
        oc_i18n::trf!(
            "Не удалось сохранить язык: {e}",
            "Couldn't save the language: {e}"
        )
    })
}

/// The tray icon: a click opens the window, the menu also stops the camp.
fn tray(app: &tauri::App) -> tauri::Result<()> {
    let menu = tray_menu(app)?;
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("OurCamp Server")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app),
            "copy" => copy_join_link(app),
            // `RunEvent::Exit` below stops the camp and LiveKit before the process ends.
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Runs the window until it is closed.
///
/// # Panics
/// If Tauri cannot start (no webview runtime), with its own message.
pub fn run() {
    let app = tauri::Builder::default()
        // Registered first, as the plugin asks: a second launch only brings this
        // window back (it may be hidden in the tray) and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app);
        }))
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let lock = match lock_dir(&data_dir) {
                Ok(lock) => lock,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    eprintln!("[ourcamp-server] this camp is served by another process");
                    std::process::exit(0);
                }
                Err(e) => return Err(e.into()),
            };
            app.manage(lock);
            eprintln!("[ourcamp-server] data: {}", data_dir.display());
            // First: every text made from here on is in the owner's language (ADR-0104).
            oc_i18n::set(oc_i18n::load_or_system(Some(&data_dir)));
            let host = Arc::new(Host {
                data_dir,
                status: Mutex::new(ServerStatus::starting()),
                running: tokio::sync::Mutex::new(None),
                reach: Mutex::default(),
            });
            tauri::async_runtime::spawn(Arc::clone(&host).start(app.handle().clone()));
            app.manage(host);
            let updates = updates::start(app);
            app.manage(updates);
            tray(app)?;
            Ok(())
        })
        // The close button hides the window: the camp keeps running for friends;
        // it stops from the tray menu (ADR-0023).
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            server_status,
            server_retry,
            server_set_address,
            server_refresh_addresses,
            manage::server_rename_camp,
            manage::server_set_open,
            manage::server_set_upload,
            manage::server_set_ceiling,
            manage::server_set_role,
            manage::server_create_channel,
            manage::server_rename_channel,
            manage::server_delete_channel,
            manage::server_set_channel_closed,
            manage::server_kick,
            manage::server_move_member,
            manage::server_set_silenced,
            manage::server_avatar,
            updates::update_status,
            updates::update_install,
            language_get,
            language_set,
        ])
        .build(tauri::generate_context!())
        .expect("Tauri could not start");
    app.run(|app, event| {
        // The camp (and its LiveKit) stop before the process ends, in order.
        if let RunEvent::Exit = event {
            let host = Arc::clone(app.state::<Arc<Host>>().inner());
            tauri::async_runtime::block_on(async move { host.stop().await });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::lock_dir;

    #[test]
    fn a_data_directory_is_served_by_one_window() {
        let dir = std::env::temp_dir().join(format!("oc-server-lock-{}", std::process::id()));
        let first = lock_dir(&dir).expect("first lock");
        let second = lock_dir(&dir).err().expect("second must fail");
        assert_eq!(second.kind(), std::io::ErrorKind::WouldBlock);
        drop(first);
        lock_dir(&dir).expect("free again");
        let _ = std::fs::remove_dir_all(dir);
    }
}
