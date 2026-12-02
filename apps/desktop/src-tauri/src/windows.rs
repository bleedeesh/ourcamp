//! Windows besides the main one (ADR-0046): the chat opens in its own, next to the main
//! window, like the mockup's screen 9. It is a page of the same frontend (`chat.html`)
//! and talks to the same Rust state; closing it closes it, unlike the main window.

use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

/// The chat window's label. Must match `capabilities/default.json`.
pub const CHAT: &str = "chat";
/// The main window's label (`tauri.conf.json`).
pub const MAIN: &str = "main";
/// The viewer's window label. Must match `capabilities/default.json`.
pub const STREAM: &str = "stream";
/// The label of the window "Начать стрим". Must match `capabilities/default.json`.
pub const STREAM_START: &str = "stream-start";

/// The settings window's label. Must match `capabilities/default.json`.
pub const SETTINGS: &str = "settings";

/// The title of a window whose title is fixed, in the current language (the taskbar and
/// Alt+Tab show it). `None` for the main window (always "OurCamp") and the stream's.
pub fn title(label: &str) -> Option<&'static str> {
    Some(match label {
        CHAT => oc_i18n::tr!("Чат — OurCamp", "Chat — OurCamp"),
        STREAM_START => oc_i18n::tr!("Начать стрим — OurCamp", "Start a stream — OurCamp"),
        SETTINGS => oc_i18n::tr!("Настройки — OurCamp", "Settings — OurCamp"),
        crate::overlay::OVERLAY => oc_i18n::tr!("Оверлей — OurCamp", "Overlay — OurCamp"),
        _ => return None,
    })
}

/// Logical size of a new chat window, as in the mockup.
const CHAT_SIZE: (f64, f64) = (420.0, 660.0);
/// Logical size of the window "Начать стрим", as in the mockup.
const STREAM_START_SIZE: (f64, f64) = (520.0, 640.0);
/// Logical size of the settings window, as in the mockup.
const SETTINGS_SIZE: (f64, f64) = (720.0, 600.0);
/// `minHeight` of the main window in `tauri.conf.json`, logical pixels.
const MAIN_MIN_HEIGHT: f64 = 480.0;
/// Gap between the main window and the chat beside it, in logical pixels.
const GAP: f64 = 12.0;

/// Shows the chat window, opening it beside the main window the first time.
///
/// # Errors
/// If the webview cannot be created.
pub fn open_chat(app: &AppHandle) -> tauri::Result<()> {
    if let Some(chat) = app.get_webview_window(CHAT) {
        chat.unminimize()?;
        chat.show()?;
        crate::chat_dock::follow_main(app);
        return chat.set_focus();
    }
    let attached = app
        .try_state::<crate::chat_dock::ChatDock>()
        .is_some_and(|dock| dock.attached());
    let mut builder = WebviewWindowBuilder::new(app, CHAT, WebviewUrl::App("chat.html".into()));
    // Attached, the chat is the main window's own (ADR-0103): minimized and restored with it,
    // above it, without a taskbar button of its own.
    if let (true, Some(main)) = (attached, app.get_webview_window(MAIN)) {
        builder = builder.parent(&main)?;
    }
    let chat = builder
        .title(title(CHAT).unwrap_or_default())
        .inner_size(CHAT_SIZE.0, CHAT_SIZE.1)
        // Attached, the two share a height (ADR-0107): the chat goes no lower than the main
        // window can, or at the limit each would undo the other.
        .min_inner_size(340.0, if attached { MAIN_MIN_HEIGHT } else { 420.0 })
        .decorations(false)
        .background_color(tauri::window::Color(0x10, 0x10, 0x10, 0xff))
        .visible(false)
        .build()?;
    if attached {
        crate::chat_dock::follow_main(app);
    } else {
        place_beside_main(app, &chat, CHAT_SIZE.0);
    }
    chat.show()?;
    chat.set_focus()
}

/// Shows the window "Начать стрим" (ADR-0054), opening it beside the main window.
///
/// # Errors
/// If the webview cannot be created.
pub fn open_stream_start(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(STREAM_START) {
        window.unminimize()?;
        window.show()?;
        return window.set_focus();
    }
    let window = WebviewWindowBuilder::new(
        app,
        STREAM_START,
        WebviewUrl::App("stream-start.html".into()),
    )
    .title(title(STREAM_START).unwrap_or_default())
    .inner_size(STREAM_START_SIZE.0, STREAM_START_SIZE.1)
    .min_inner_size(420.0, 480.0)
    .decorations(false)
    .background_color(tauri::window::Color(0x10, 0x10, 0x10, 0xff))
    .visible(false)
    .build()?;
    place_beside_main(app, &window, STREAM_START_SIZE.0);
    window.show()?;
    window.set_focus()
}

/// Shows the settings window (ADR-0057), opening it beside the main window.
///
/// # Errors
/// If the webview cannot be created.
pub fn open_settings(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        window.unminimize()?;
        window.show()?;
        return window.set_focus();
    }
    let window = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
        .title(title(SETTINGS).unwrap_or_default())
        .inner_size(SETTINGS_SIZE.0, SETTINGS_SIZE.1)
        .min_inner_size(560.0, 420.0)
        .decorations(false)
        .background_color(tauri::window::Color(0x10, 0x10, 0x10, 0xff))
        .visible(false)
        .build()?;
    place_beside_main(app, &window, SETTINGS_SIZE.0);
    window.show()?;
    window.set_focus()
}

/// Opens the viewer's window (ADR-0053). The page is ordinary; the picture lies over it.
///
/// # Errors
/// If the webview cannot be created.
pub fn open_stream(app: &AppHandle, name: &str) -> tauri::Result<tauri::WebviewWindow> {
    let window = WebviewWindowBuilder::new(app, STREAM, WebviewUrl::App("stream.html".into()))
        .title(oc_i18n::trf!(
            "Стрим {name} — OurCamp",
            "{name}’s stream — OurCamp"
        ))
        .inner_size(960.0, 620.0)
        .min_inner_size(480.0, 340.0)
        .decorations(false)
        .background_color(tauri::window::Color(0x10, 0x10, 0x10, 0xff))
        .build()?;
    window.set_focus()?;
    Ok(window)
}

/// To the right of the main window when the screen has room, else where the system puts
/// it. Placement is a nicety: any failure leaves the default.
fn place_beside_main(app: &AppHandle, window: &tauri::WebviewWindow, width: f64) {
    let Some(main) = app.get_webview_window(MAIN) else {
        return;
    };
    let (Ok(position), Ok(size), Ok(scale)) = (
        main.outer_position(),
        main.outer_size(),
        main.scale_factor(),
    ) else {
        return;
    };
    let x = f64::from(position.x) + f64::from(size.width) + GAP * scale;
    let fits = main
        .current_monitor()
        .ok()
        .flatten()
        .is_some_and(|monitor| {
            let right = f64::from(monitor.position().x) + f64::from(monitor.size().width);
            x + width * scale <= right
        });
    if fits {
        // Pixels are whole; the rounding is the intent.
        #[allow(clippy::cast_possible_truncation)]
        let _ = window.set_position(PhysicalPosition::new(x.round() as i32, position.y));
    }
}
