//! Brevduva on Tauri (docs/history/rust-tauri-plan.md).
//!
//! What it does, in the order src/main.ts did it under Electron:
//!  1. opens the window on a splash page, with the page's header as the title bar on a Mac (inset traffic lights, vibrancy);
//!  2. opens the mail service in the app: the Rust core (service.rs); a data folder from 0.x that no 1.x moved yet gets a
//!     screen instead, pointing to Brevduva 1.2.9 (oldfolder.rs);
//!  3. loads the page from the app's own scheme, whose requests the core's routes answer in-process (adapters/tauri):
//!     no port and no token (the first time, what the page remembered on the loopback origin comes along: pagemove.rs);
//!  4. gives the page window.brevduvaDesktop (bridge.js) and the menus that drive it (View > Mail, Calendar, Contacts…);
//!  5. draws the menu bar icon and the dock badge (tray.rs, menubar.rs) and passes on the system accent colour (accent.rs).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accent;
mod certstore;
mod keystore;
mod lang;
mod leftovers;
mod menubar;
mod notify;
mod oldfolder;
mod pagemove;
mod pagestore;
mod quick;
mod safestorage;
mod saved;
mod service;
#[cfg(target_os = "macos")]
mod single;
mod smart;
mod spotlight;
mod talkapps;
mod tray;
mod updater;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Mutex,
    },
};

use base64::Engine;
use serde_json::{json, Value};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    AppHandle, Emitter, Manager, RunEvent, State, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

const APP_NAME: &str = "Brevduva";
const MAIN: &str = "main";

/// What lives as long as the app.
#[derive(Default)]
struct Shared {
    /// The Rust core and its routes (service.rs).
    core: Mutex<Option<service::Running>>,
    /// Lines for the service ("certs": read the certificate store again).
    to_backend: Mutex<Option<tokio::sync::mpsc::UnboundedSender<&'static str>>>,
    /// The page's origin (the app's scheme), once it's up.
    origin: Mutex<Option<String>>,
    /// Requests to open something, held until the page says it is ready (as in src/main.ts).
    nav: Mutex<Nav>,
    /// The menu bar / tray icon and the dock badge (tray.rs).
    tray: tray::Tray,
    /// The system-wide New Message shortcut (quick.rs).
    quick: quick::Quick,
    /// Where the main window is, written to config.json when it closes (note_bounds).
    bounds: Mutex<Option<Value>>,
    /// The page's windows by the name it gave them (window.open's target) → their labels.
    named: Mutex<std::collections::HashMap<String, String>>,
}

#[derive(Default)]
struct Nav {
    ready: bool,
    pending: Vec<Value>,
}

impl Nav {
    /// What to send the page now: `open` when the main window is there and its page is ready; otherwise it is held for
    /// `ready`. Without the main window the page is not ready either (it was closed, and is made again).
    fn take(&mut self, open: Value, main_window: bool) -> Option<Value> {
        if !main_window {
            self.ready = false;
        }
        if self.ready {
            Some(open)
        } else {
            self.pending.push(open);
            None
        }
    }

    /// The page said it is ready: what was held for it.
    fn ready(&mut self) -> Vec<Value> {
        self.ready = true;
        std::mem::take(&mut self.pending)
    }
}

fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// The data folder: the same one the Electron app uses (src/main.ts), so 0.12 opens the mail and settings that are
/// there. A debug build uses the development folder, as Electron's development build does, and the test app its own.
/// BREVDUVA_SPIKE_DATA points the checks at a folder of their own.
fn data_dir(app: &AppHandle) -> PathBuf {
    if let Some(d) = std::env::var_os("BREVDUVA_SPIKE_DATA") {
        return PathBuf::from(d);
    }
    // the test app (stage.mjs --bundle: its own bundle ID, ending in .test) has a folder of its own, so trying a build
    // never touches the installed Brevduva's data
    let name = if cfg!(debug_assertions) {
        format!("{APP_NAME} (development)")
    } else if app.config().identifier.ends_with(".test") {
        format!("{APP_NAME} Test")
    } else {
        APP_NAME.to_string()
    };
    app.path().config_dir().expect("a config folder").join(name)
}

/// The repository: the spike runs the service and the web build from it.
fn repo_root() -> PathBuf {
    std::env::var_os("BREVDUVA_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."))
}

/// window.brevduvaDesktop, with how this window was made filled in.
fn bridge_script() -> String {
    let icon = base64::engine::general_purpose::STANDARD.encode(include_bytes!("../../assets/icon.svg"));
    let native = json!({
        // on a Mac the page's header is the title bar (traffic lights over it), as in src/main.ts
        "chrome": cfg!(target_os = "macos"),
        "accent": accent::current(),
        "platform": platform(),
        "appName": APP_NAME,
        "appIcon": format!("data:image/svg+xml;base64,{icon}"),
    });
    include_str!("bridge.js").replace("__NATIVE__", &native.to_string())
}

/// Ask the page to open something, and show the main window.
fn navigate(app: &AppHandle, open: Value) {
    ask(app, open);
    show(app);
}

/// Ask the page to open something, leaving the windows as they are: held until the page is ready.
fn ask(app: &AppHandle, open: Value) {
    let main_window = app.get_webview_window(MAIN).is_some();
    let shared = app.state::<Shared>();
    let mut nav = shared.nav.lock().unwrap();
    if cfg!(debug_assertions) {
        eprintln!("[spike] navigate {open} (page ready: {})", nav.ready);
    }
    if let Some(open) = nav.take(open, main_window) {
        if let Err(e) = app.emit_to(MAIN, "brevduva:navigate", open) {
            eprintln!("[spike] could not send brevduva:navigate: {e}");
        }
    }
    drop(nav);
    if !main_window {
        main_window_again(app);
    }
}

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    } else {
        main_window_again(app);
    }
}

/// Makes the main window again. On Windows and Linux closing it closes it for good, and the app goes on while another
/// of its windows (a message being written, Settings) is open: the tray's Open, a notification, a mailto: link and the
/// New Message shortcut then bring it back. What was asked meanwhile waits for its page (Nav).
fn main_window_again(app: &AppHandle) {
    static MAKING: AtomicBool = AtomicBool::new(false);
    if MAKING.swap(true, Ordering::SeqCst) {
        return;
    }
    app.state::<Shared>().nav.lock().unwrap().ready = false;
    let app = app.clone();
    // making a window waits for the main thread, where menu and tray clicks come in: not on it
    std::thread::spawn(move || {
        if app.get_webview_window(MAIN).is_none() {
            log("the main window was closed: making it again");
            match build_window(&app) {
                Ok(()) => {
                    let origin = app.state::<Shared>().origin.lock().unwrap().clone();
                    if let (Some(w), Some(url)) =
                        (app.get_webview_window(MAIN), origin.and_then(|o| Url::parse(&format!("{o}/")).ok()))
                    {
                        let _ = w.navigate(url);
                        let _ = w.set_focus();
                    }
                }
                Err(e) => log(&format!("could not make the main window again: {e}")),
            }
        }
        MAKING.store(false, Ordering::SeqCst);
    });
}

// ---- requests from the page (window.brevduvaDesktop) ----

#[tauri::command]
fn bridge_ready(app: AppHandle, shared: State<'_, Shared>) {
    let held = shared.nav.lock().unwrap().ready();
    for open in held {
        let _ = app.emit_to(MAIN, "brevduva:navigate", open);
    }
    run_test_script(&app);
}

/// Development builds only (and release builds with the `bench` feature, for timings): BREVDUVA_SPIKE_SCRIPT names a JavaScript file that runs in the main window each time its page
/// says it is ready. It stands in for WebDriver, which WKWebView doesn't have, to drive the page in automated checks; it
/// reports with `window.__TAURI_INTERNALS__.invoke("spike_log", { msg })`.
#[cfg(any(debug_assertions, feature = "bench"))]
fn run_test_script(app: &AppHandle) {
    let Some(path) = std::env::var_os("BREVDUVA_SPIKE_SCRIPT") else { return };
    match std::fs::read_to_string(&path) {
        Ok(js) => {
            if let Some(w) = app.get_webview_window(MAIN) {
                // in front: WebKit stops drawing a window that is covered, which stalls timings (a check started from a
                // terminal opens the window behind the terminal)
                let _ = w.unminimize();
                let _ = w.set_focus();
                let _ = w.eval(&js);
            }
        }
        Err(e) => eprintln!("[spike] could not read {}: {e}", PathBuf::from(path).display()),
    }
}
#[cfg(not(any(debug_assertions, feature = "bench")))]
fn run_test_script(_app: &AppHandle) {}

/// Development builds only: a menu item picked by a test script, through the same handler as a click.
/// The page asks for its own window to come to the front (Settings, asked to show another page).
#[tauri::command]
fn focus_window(window: tauri::WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

#[tauri::command]
fn spike_menu(app: AppHandle, id: String) {
    if cfg!(any(debug_assertions, feature = "bench")) {
        on_menu(&app, &id);
    }
}

/// Development builds only: shows a notification as one for new mail would be (a click opens message `id`), for checks.
#[tauri::command]
fn spike_notify(id: String, title: String, subtitle: String, body: String) {
    if cfg!(any(debug_assertions, feature = "bench")) {
        notify::show(&id, &title, &subtitle, &body);
    }
}

/// Development builds only: logs which notifications are in Notification Centre now.
#[tauri::command]
fn spike_delivered() {
    if cfg!(any(debug_assertions, feature = "bench")) {
        notify::delivered(|ids| eprintln!("[spike] notifications in Notification Centre: {ids:?}"));
    }
}

/// macOS: the traffic lights where Electron put them (src/main.ts, trafficLightPosition: { x: 20, y: 19 } in the main
/// window, { x: 18, y: 18 } in the others, here y 19), so they sit level with the header's text. Tao's own inset (Tauri's
/// traffic_light_position) is applied when its view draws, which a window that is all web view never does, so the
/// buttons stayed where AppKit puts them, 10 points too high. As Electron does: the strip that holds them is their
/// height plus y above and below, and each button is placed in it. AppKit puts them back on a title change, a resize
/// and the like, so this runs again then (on_window_event, the title handlers). On the main thread. Checked with
/// checks/traffic-lights.js.
#[cfg(target_os = "macos")]
fn place_traffic_lights(ns_window: usize, main: bool) {
    use objc2_app_kit::{NSWindow, NSWindowButton};
    use objc2_foundation::NSPoint;
    // y 19 in every window: the composer's header is as tall as the main window's (Electron's 18 left its title 1 pt low)
    let (x, y) = if main { (20.0, 19.0) } else { (18.0, 19.0) };
    // SAFETY: ns_window is a live NSWindow of this app, and this runs on the main thread.
    let win = unsafe { &*(ns_window as *const NSWindow) };
    let buttons: Vec<_> = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton]
        .into_iter()
        .filter_map(|b| win.standardWindowButton(b))
        .collect();
    let [close, mini, ..] = buttons.as_slice() else { return };
    let Some(strip) = (unsafe { close.superview() }).and_then(|v| unsafe { v.superview() }) else { return };
    let (size, space) = (close.frame().size, mini.frame().origin.x - close.frame().origin.x);
    let height = size.height + 2.0 * y;
    let mut frame = strip.frame();
    frame.size.height = height;
    frame.origin.y = win.frame().size.height - height;
    strip.setFrame(frame);
    for (i, b) in buttons.iter().enumerate() {
        b.setFrameOrigin(NSPoint::new(x + i as f64 * space, (height - size.height) / 2.0));
    }
}

/// place_traffic_lights for a window, from any thread.
fn traffic_lights_for(window: &tauri::Window) {
    #[cfg(target_os = "macos")]
    if let Ok(ptr) = window.ns_window() {
        let (ptr, main) = (ptr as usize, window.label() == MAIN);
        let _ = window.run_on_main_thread(move || place_traffic_lights(ptr, main));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// Development and bench builds, macOS: where the window's traffic-light buttons are, as [x, y] of the close button's
/// centre in the page's points from its top left, so a check can hold the header's text against them
/// (checks/traffic-lights.js). Null elsewhere.
#[tauri::command]
fn spike_buttons(webview: tauri::WebviewWindow) -> Option<(f64, f64)> {
    if !cfg!(any(debug_assertions, feature = "bench")) {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSWindow, NSWindowButton};
        let ptr = webview.ns_window().ok()?;
        // SAFETY: ns_window is the window's NSWindow, and commands that take a window run on the main thread on macOS.
        let win = unsafe { &*(ptr as *const NSWindow) };
        let button = win.standardWindowButton(NSWindowButton::CloseButton)?;
        let content = win.contentView()?;
        let r = button.convertRect_toView(button.bounds(), Some(&content));
        let h = content.frame().size.height;
        let y =
            if content.isFlipped() { r.origin.y + r.size.height / 2.0 } else { h - (r.origin.y + r.size.height / 2.0) };
        Some((r.origin.x + r.size.width / 2.0, y))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = webview;
        None
    }
}

/// Development and bench builds: every window light or dark ("light", "dark", or "" for the system's), as the system's
/// setting would make them, for pictures of the themes that follow it (macOS, GNOME, KDE).
#[tauri::command]
fn spike_theme(app: AppHandle, scheme: String) {
    if !cfg!(any(debug_assertions, feature = "bench")) {
        return;
    }
    let theme = match scheme.as_str() {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    };
    for w in app.webview_windows().values() {
        let _ = w.set_theme(theme);
    }
}

/// Development and bench builds: saves a picture of the window's page as <BREVDUVA_SPIKE_SHOTS>/<name>.tiff, for
/// comparing themes with Electron (checks/capture-themes.mjs). WebKit draws it, so it needs no screen-recording
/// permission; it has the page only, not the window's frame or the translucency behind it. Logs "snapshot <name>" when
/// the file is written.
#[tauri::command]
fn spike_snapshot(webview: tauri::WebviewWindow, name: String) {
    if !cfg!(any(debug_assertions, feature = "bench")) {
        return;
    }
    let Some(dir) = std::env::var_os("BREVDUVA_SPIKE_SHOTS").map(PathBuf::from) else { return };
    let name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let path = dir.join(format!("{name}.tiff"));
    // WebKit's snapshot is macOS only: elsewhere the checks photograph the screen (src-tauri/linux/run.sh themes)
    #[cfg(not(target_os = "macos"))]
    let _ = (webview, path);
    #[cfg(target_os = "macos")]
    let _ = webview.with_webview(move |pw| {
        use block2::RcBlock;
        use objc2_app_kit::NSImage;
        use objc2_foundation::NSError;
        use objc2_web_kit::WKWebView;
        // SAFETY: on macOS the platform webview is a WKWebView, and this closure runs on the main thread.
        let wk = unsafe { &*(pw.inner() as *const WKWebView) };
        let done = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
            // SAFETY: the framework passes null or a valid image for the duration of the call.
            let tiff = unsafe { img.as_ref() }.and_then(|i| i.TIFFRepresentation());
            match tiff {
                Some(data) => match std::fs::write(&path, data.to_vec()) {
                    Ok(()) => eprintln!("[spike] snapshot {name}"),
                    Err(e) => eprintln!("[spike] snapshot {name} not saved: {e}"),
                },
                None => eprintln!("[spike] snapshot {name}: WebKit gave no picture"),
            }
        });
        unsafe { wk.takeSnapshotWithConfiguration_completionHandler(None, &done) };
    });
}

/// What a test script reports (development builds, or the `bench` feature).
#[tauri::command]
fn spike_log(webview: tauri::WebviewWindow, msg: String) {
    if cfg!(any(debug_assertions, feature = "bench")) {
        eprintln!("[test {}] {msg}", webview.label());
    }
}

/// A Talk conversation link (a meeting, a chat a mail was shared to): opened in Hubbub, Nextcloud Talk or the browser
/// (talkapps.rs). `app` is what the person picked when asked, `remember` whether that sticks. The answer is
/// `{ app, copied? }`, or `{ ask: true }` when both apps are installed and nothing says which: the page asks, then calls
/// again with the pick.
#[tauri::command]
async fn open_talk(app: AppHandle, url: String, pick: Option<String>, remember: Option<bool>) -> Result<Value, String> {
    let Some(link) = talkapps::talk_url(&url) else { return Ok(json!({ "app": Value::Null })) };
    let picked = pick.as_deref().and_then(talkapps::TalkApp::parse);
    tauri::async_runtime::spawn_blocking(move || {
        let apps = talkapps::detect();
        let saved = saved_talk_app(&app);
        match talkapps::decide(&apps, saved, picked) {
            talkapps::Decision::Ask => Ok(json!({ "ask": true })),
            talkapps::Decision::Open(chosen) => {
                if remember == Some(true) && picked == Some(chosen) {
                    write_config(&app, "talkApp", json!(chosen.name()));
                }
                talkapps::open_in(chosen, &link, &apps)
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn saved_talk_app(app: &AppHandle) -> Option<talkapps::TalkApp> {
    read_config(app)["talkApp"].as_str().and_then(talkapps::TalkApp::parse)
}

/// Which apps are installed, and the one saved (Settings > Nextcloud > Nextcloud Talk).
#[tauri::command]
async fn talk_apps(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let apps = talkapps::detect();
        json!({ "hubbub": apps.hubbub, "talk": apps.talk, "choice": saved_talk_app(&app).map(talkapps::TalkApp::name) })
    })
    .await
    .map_err(|e| e.to_string())
}

/// Saves where conversations open; none (null, or anything else) asks again.
#[tauri::command]
fn set_talk_app(app: AppHandle, choice: Option<String>) {
    let chosen = choice.as_deref().and_then(talkapps::TalkApp::parse);
    update_config(&app, |config| {
        match chosen {
            Some(a) => config["talkApp"] = json!(a.name()),
            None => {
                config.as_object_mut().map(|o| o.remove("talkApp"));
            }
        }
        true
    });
}

#[tauri::command]
fn set_native_look(app: AppHandle, webview: tauri::WebviewWindow, on: bool) {
    // only the main window's page chooses the look (as in src/main.ts)
    if webview.label() != MAIN {
        return;
    }
    write_config(&app, "nativeLook", json!(on));
    apply_look(&app);
}

/// Alt on its own in one of the app's own windows (bridge.js) shows or hides its menu bar (Windows, Linux). The main
/// window keeps its menu bar showing, as under Electron.
#[tauri::command]
fn toggle_menu(webview: tauri::WebviewWindow) {
    if webview.label() == MAIN || cfg!(target_os = "macos") {
        return;
    }
    let _ = if webview.is_menu_visible().unwrap_or(true) { webview.hide_menu() } else { webview.show_menu() };
}

/// The choices a phone finds in Settings (ui/src/AppSettings.tsx), as a phone has no room for menus: the page's name for
/// one → the menu item that does it. Nothing else can be picked from the page.
fn page_choice(id: &str) -> Option<&'static str> {
    Some(match id {
        "update" => updater::ACTION,
        "auto" => updater::AUTO,
        "tray" => tray::TOGGLE,
        "default" => "make-default",
        "logs" => "open-logs",
        "data" => "show-data",
        "reload" => "reload",
        "github" => "github",
        "quit" => tray::QUIT,
        _ => return None,
    })
}

/// How those choices are now: this version, the update item's label, what is switched on.
#[tauri::command]
fn app_state(app: AppHandle) -> Value {
    let mut state = updater::for_page(&app);
    state["tray"] = json!(tray::wanted(&app));
    state
}

/// The page shows them as they are now.
fn tell_app_state(app: &AppHandle) {
    let _ = app.emit("brevduva:app-state", app_state(app.clone()));
}

/// One of them was picked: the same as its menu item (on the main thread, where the menus' own clicks arrive).
#[tauri::command]
fn app_choice(app: AppHandle, id: String) {
    let Some(item) = page_choice(&id) else { return };
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        on_menu(&handle, item);
        tell_app_state(&handle);
    });
}

/// The widest window with the page's phone layout, in points (ui/src/phone.tsx PHONE).
const PHONE_WIDTH: f64 = 560.0;

/// Whether the main window has its menu bar (File, Edit, …), by its width in pixels: not in the phone layout, which has
/// everything needed on the page and no height to spare. The menus' shortcuts work all the same.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn has_menu_bar(width: u32, scale: f64) -> bool {
    f64::from(width) / scale > PHONE_WIDTH
}

/// Shows or hides the main window's menu bar for the width it has now (Windows, Linux; a Mac's isn't in the window).
#[allow(unused_variables)]
fn fit_menu_bar(app: &AppHandle) {
    #[cfg(not(target_os = "macos"))]
    if let Some(w) = app.get_webview_window(MAIN) {
        if let (Ok(size), Ok(scale), Ok(shown)) = (w.inner_size(), w.scale_factor(), w.is_menu_visible()) {
            // (a minimized window on Windows has no width)
            let wanted = size.width == 0 || has_menu_bar(size.width, scale);
            if wanted != shown {
                let _ = if wanted { w.show_menu() } else { w.hide_menu() };
            }
        }
    }
}

/// What the menu bar icon shows: each Inbox's unread count and the meetings until the end of tomorrow (the main
/// window's page only, not a message written in a window of its own).
#[tauri::command]
fn set_menubar(app: AppHandle, webview: tauri::WebviewWindow, state: Value) {
    if webview.label() == MAIN {
        tray::set_state(&app, &state);
    }
}

// ---- start-up ----

/// A bundled app's resources (the web build; src-tauri/stage.mjs), or None when
/// it runs from the repository.
fn bundled(app: &AppHandle) -> Option<PathBuf> {
    app.path().resource_dir().ok().map(plain_path).filter(|r| r.join("web").join("index.html").is_file())
}

/// Windows: a path without the long-path prefix (\\?\C:\... becomes C:\...), which Tauri's resource folder has (some
/// programs, Node among them, can't start from such a path). Elsewhere, and for a path that needs the prefix (a share),
/// unchanged.
fn plain_path(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

static LOGS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// A line for the logs folder's desktop.log (the launcher writes the backend's there too, as under Electron) and stderr.
fn log(msg: &str) {
    eprintln!("[tauri] {msg}");
    if let Some(dir) = LOGS.get() {
        use std::io::Write;
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("desktop.log")) {
            let _ = writeln!(f, "{} [tauri] {msg}", utc_now());
        }
    }
}

/// Now in UTC as the launcher writes it ("2026-12-09T20:04:18.424Z").
fn utc_now() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (secs, ms) = (t.as_secs() as i64, t.subsec_millis());
    // days to a civil date (Howard Hinnant's days_from_civil, backwards)
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let s = secs.rem_euclid(86_400);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z", s / 3600, s / 60 % 60, s % 60)
}

async fn start(app: AppHandle) {
    // a data folder from 0.x that no 1.x moved yet: the screen pointing to 1.2.9, and nothing in the folder touched
    // (oldfolder.rs); "Start fresh instead" comes back here
    if oldfolder::look(&data_dir(&app)) == oldfolder::Folder::Old {
        oldfolder::show(&app);
        return;
    }
    let result = async {
        // the Rust core in the app (service.rs): the page on the app's own scheme, no port and no token
        let origin = service::start(&app).await?;
        let adapter = service::adapter(&app).ok_or("the mail service stopped")?;
        // what the page remembered on the loopback origin, moved over once (pagemove.rs)
        let old = pagemove::read_old(&app).await;
        let url = Url::parse(&pagemove::first_page(&app, &origin, old)).map_err(|e| e.to_string())?;
        Ok::<_, String>((origin, url, tray::Service::Core(Box::new(adapter))))
    }
    .await;
    match result {
        Ok((origin, url, service)) => {
            eprintln!("[spike] the app is at {origin}");
            *app.state::<Shared>().origin.lock().unwrap() = Some(origin.clone());
            if let Some(w) = app.get_webview_window(MAIN) {
                let _ = w.navigate(url);
            }
            tray::start(&app, service);
            quick::refresh(&app).await;
            let data = data_dir(&app);
            tauri::async_runtime::spawn_blocking(move || leftovers::after_clean_start(&data));
        }
        Err(e) => {
            eprintln!("[spike] could not start: {e}");
            if let Some(w) = app.get_webview_window(MAIN) {
                let msg =
                    serde_json::to_string(&lang::trf("Brevduva could not start: {0}", &[&e.to_string()])).unwrap();
                let _ = w.eval(format!("document.getElementById('t').textContent = {msg}"));
            }
        }
    }
}

/// A link the app was asked to open (a start argument, a second start, macOS's open-url): a mailto: link becomes a new
/// message, as in src/main.ts. Anything else is ignored. Says whether the window should come to the front (not for a
/// notification's background buttons: Archive, Mark as read, Snooze).
fn open_link(app: &AppHandle, link: &str) -> bool {
    let Ok(u) = Url::parse(link) else { return true };
    if u.scheme().eq_ignore_ascii_case("mailto") {
        navigate(app, mailto(&u));
    } else if u.scheme() == "brevduva" {
        // a Windows notification (notify.rs): brevduva:message/<id> is a click on it, brevduva:<button>/<id> one of its
        // buttons; a background button only with the proof the app put in its own toast (notify::asked), and anything
        // else just shows the window
        match notify::asked(notify::link_key(), u.path(), u.query()) {
            notify::Asked::Click(id) => notify::clicked(app, &id),
            notify::Asked::Background(action, id) => {
                notify::acted(app, &id, action);
                return false;
            }
            notify::Asked::Open(action, id) => notify::acted(app, &id, action),
            notify::Asked::Show => show(app),
        }
    }
    true
}

/// %XX → the byte, for ids in brevduva: links, file names and mailto: addresses; anything else stays as it is.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Makes this app the one that opens mailto: links (File or app menu), and says how it went, as in src/main.ts. macOS
/// asks the user to confirm the change itself.
#[cfg(target_os = "macos")]
fn make_default(app: &AppHandle) {
    use objc2::rc::Retained;
    use objc2_foundation::NSString;
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSSetDefaultHandlerForURLScheme(scheme: *const std::ffi::c_void, handler: *const std::ffi::c_void) -> i32;
    }
    // NSString and CFString are the same object (toll-free bridged)
    let scheme = NSString::from_str("mailto");
    let handler = NSString::from_str(&app.config().identifier);
    let status =
        unsafe { LSSetDefaultHandlerForURLScheme(Retained::as_ptr(&scheme).cast(), Retained::as_ptr(&handler).cast()) };
    if status != 0 {
        eprintln!("[shell] could not become the default mail app (status {status})");
    }
    default_said(
        status == 0,
        OPENS_LINKS,
        "Clicking an email address in a browser or another app starts a new message here.",
    );
}

/// Windows: registers the app, for this user, as a mail app that can open mailto: links (its link type, its entry
/// among the mail apps with what it can open, and RegisteredApplications), tells Windows the associations changed,
/// then opens Settings at its default apps, as Windows lets only the user choose the default. The installer's hooks
/// remove the keys (windows/hooks.nsh).
#[cfg(windows)]
fn make_default(_app: &AppHandle) {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().map(plain_path).unwrap_or_default();
    let command = format!("\"{}\" \"%1\"", exe.display());
    let icon = format!("\"{}\",0", exe.display());
    let client = r"HKCU\Software\Clients\Mail\Brevduva";
    let caps = r"HKCU\Software\Clients\Mail\Brevduva\Capabilities";
    let link = r"HKCU\Software\Classes\Brevduva.mailto";
    let keys: Vec<(String, &str, &str, String)> = vec![
        (link.into(), "", "REG_SZ", "Brevduva mail link".into()),
        (link.into(), "URL Protocol", "REG_SZ", String::new()),
        (link.into(), "EditFlags", "REG_DWORD", "2".into()),
        (format!(r"{link}\DefaultIcon"), "", "REG_SZ", icon.clone()),
        (format!(r"{link}\shell\open\command"), "", "REG_SZ", command),
        (caps.into(), "ApplicationName", "REG_SZ", APP_NAME.into()),
        (
            caps.into(),
            "ApplicationDescription",
            "REG_SZ",
            "Mail, calendar and contacts for Nextcloud and any IMAP server".into(),
        ),
        (caps.into(), "ApplicationIcon", "REG_SZ", icon),
        (format!(r"{caps}\URLAssociations"), "mailto", "REG_SZ", "Brevduva.mailto".into()),
        (format!(r"{client}\shell\open\command"), "", "REG_SZ", format!("\"{}\"", exe.display())),
        (
            r"HKCU\Software\RegisteredApplications".into(),
            APP_NAME,
            "REG_SZ",
            r"Software\Clients\Mail\Brevduva\Capabilities".into(),
        ),
        (r"HKCU\Software\Classes\mailto\OpenWithProgids".into(), "Brevduva.mailto", "REG_NONE", String::new()),
    ];
    let mut ok = true;
    for (key, name, kind, value) in &keys {
        let mut cmd = std::process::Command::new("reg");
        cmd.args(["add", key]);
        if name.is_empty() {
            cmd.arg("/ve");
        } else {
            cmd.args(["/v", name]);
        }
        cmd.args(["/t", kind]);
        if *kind != "REG_NONE" {
            cmd.args(["/d", value]);
        }
        cmd.arg("/f").creation_flags(0x0800_0000);
        ok &= cmd.output().map(|o| o.status.success()).unwrap_or(false);
    }
    // what an earlier build registered instead
    let _ = std::process::Command::new("reg")
        .args(["delete", r"HKCU\Software\Brevduva", "/f"])
        .creation_flags(0x0800_0000)
        .output();
    // without this, Settings may go on with what it read before
    unsafe {
        use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
    if ok {
        let _ = open::that_detached("ms-settings:defaultapps?registeredAppUser=Brevduva");
    }
    default_said(
        ok,
        "Choose Brevduva in Settings.",
        "Windows lets only you choose it: in the Settings window that opened, choose Brevduva for MAILTO.",
    );
}

/// Linux: makes the app's desktop file the one for mailto: links (xdg-mime); the .deb's and the .rpm's list mailto:
/// (stage.mjs).
#[cfg(target_os = "linux")]
fn make_default(_app: &AppHandle) {
    let desktop = "Brevduva.desktop";
    // xdg-mime writes mimeapps.list in the config folder, and says it worked even when that folder isn't there yet: it's
    // made first, and what xdg-mime then answers for mailto: is what counts
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| dirs_home().join(".config"));
    let _ = std::fs::create_dir_all(&config);
    let xdg_mime = |args: &[&str]| std::process::Command::new("xdg-mime").args(args).output().ok();
    let _ = xdg_mime(&["default", desktop, "x-scheme-handler/mailto"]);
    let now = xdg_mime(&["query", "default", "x-scheme-handler/mailto"])
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let ok = now == desktop;
    eprintln!("[shell] mailto: opens {}", if now.is_empty() { "nothing set" } else { now.as_str() });
    default_said(ok, OPENS_LINKS, "Clicking an email address in a browser or another app starts a new message here.");
}

#[cfg(target_os = "linux")]
fn dirs_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

#[cfg(not(windows))]
const OPENS_LINKS: &str = "Brevduva now opens mail links.";

/// How making the app the default went, as in src/main.ts.
fn default_said(ok: bool, title: &'static str, how: &'static str) {
    rfd::MessageDialog::new()
        .set_level(if ok { rfd::MessageLevel::Info } else { rfd::MessageLevel::Warning })
        .set_title(lang::tr(if ok { title } else { "Brevduva could not be made the default mail app." }))
        .set_description(lang::tr(if ok { how } else { "Choose it in your system's default apps settings instead." }))
        .show();
}

/// mailto:a@example.com,b@example.com?subject=…&body=… → a new message, as openMailto in src/main.ts (same limits).
fn mailto(url: &Url) -> Value {
    // percent-decoding of the address part (the query is decoded by query_pairs)
    let decode = percent_decode;
    let cut = |s: String, max: usize| s.chars().take(max).collect::<String>();
    let mut to = vec![decode(url.path())];
    let (mut subject, mut body) = (String::new(), String::new());
    for (k, v) in url.query_pairs() {
        match k.to_ascii_lowercase().as_str() {
            "to" => to.push(v.into_owned()),
            "subject" if subject.is_empty() => subject = v.into_owned(),
            "body" if body.is_empty() => body = v.into_owned(),
            _ => {}
        }
    }
    let to = to.join(",").split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    json!({ "compose": cut(to, 2000), "subject": cut(subject, 998), "body": cut(body, 100_000) })
}

/// Where a link the window was about to follow goes.
#[derive(Debug, PartialEq)]
enum Going {
    /// A download on the app's scheme, which WebKit wouldn't make: the shell saves it (service.rs).
    Save,
    /// The app's own pages (and the webview's own: tauri:, about:) stay in the window.
    Stay,
    /// Web links open in the browser.
    Browser,
    /// Mail links start a new message.
    Compose,
    /// Anything else goes nowhere.
    Nowhere,
}

/// Where `url` goes: `own` is whether it's on the app's own page's origin, `scheme` whether the service answers on the
/// app's scheme (it saves downloads itself).
fn where_link_goes(url: &Url, own: bool, scheme: bool) -> Going {
    if scheme && own && service::is_download(url) {
        Going::Save
    } else if own || stays_in_window(url) {
        Going::Stay
    } else if matches!(url.scheme(), "http" | "https") {
        Going::Browser
    } else if url.scheme() == "mailto" {
        Going::Compose
    } else {
        Going::Nowhere
    }
}

/// The app's own pages stay in the window; web and mail links go to the system.
fn allow_navigation(app: &AppHandle, url: &Url) -> bool {
    match where_link_goes(url, is_own(app, url), service::adapter(app).is_some()) {
        Going::Save => service::download(app, url.clone()),
        Going::Stay => return true,
        Going::Browser => {
            let _ = open::that_detached(url.as_str());
        }
        Going::Compose => navigate(app, mailto(url)),
        Going::Nowhere => {}
    }
    false
}

/// The bundle's own pages (the splash page, old-data.html) and about: pages (about:blank, a frame's about:srcdoc). Not
/// data: pages: none of the app's windows needs one (the print window has its own rule), and a page made up in a link
/// shouldn't load in a window that can reach the app's scheme and commands.
fn stays_in_window(url: &Url) -> bool {
    matches!(url.scheme(), "tauri" | "about") || url.host_str() == Some("tauri.localhost")
}

/// The app's own page, as the main window or a window opened from it (a message being written in a window of its own).
fn is_own(app: &AppHandle, url: &Url) -> bool {
    let own = app.state::<Shared>().origin.lock().unwrap().clone();
    on_origin(own.as_deref(), url)
}

/// `url` is the origin `own` itself or a page under it (not just an address that starts the same).
fn on_origin(own: Option<&str>, url: &Url) -> bool {
    own.is_some_and(|o| url.as_str() == o || url.as_str().starts_with(&format!("{o}/")))
}

/// Only the app's own downloads (and the page's blob: and data: ones) are saved.
fn may_download(own: bool, url: &Url) -> bool {
    own || matches!(url.scheme(), "blob" | "data")
}

/// A window for one of the app's own pages (the composer, Settings), asked for by the page's `window.open` (bridge.js
/// open_app_window). It is a window of Tauri's own, with its own webview and its own channel to the app, so what its page
/// asks (dragging by its header, closing, the app's commands) is about it, not the main window. (Making it from the
/// opener's webview settings, as WebKit's own window.open does, shared the main window's channel too: a drag in the
/// composer moved the main window.) Same site, same storage: it shares localStorage and BroadcastChannel with the main
/// window, which popout.ts hands the message over through.
fn build_app_window(
    app: &AppHandle,
    url: Url,
    name: &str,
    size: Option<(f64, f64)>,
) -> tauri::Result<tauri::WebviewWindow> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let label = format!("window-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let handle = app.clone();
    let (width, height) = size.unwrap_or((760.0, 640.0));
    // as src/main.ts's appWindowOptions(): small minimum size, and on a Mac the traffic lights over the page's own header
    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title(APP_NAME)
        .inner_size(width.max(MIN_WIDTH), height.max(MIN_WINDOW_HEIGHT))
        .min_inner_size(MIN_WIDTH, MIN_WINDOW_HEIGHT)
        // the page's own drag and drop (messages onto folders, files onto a message): Tauri's handler would take every
        // drag in the window and the page would never see the drop
        .disable_drag_drop_handler()
        .initialization_script(bridge_script())
        .on_navigation(move |u| allow_navigation(&handle, u))
        .on_new_window({
            let app = app.clone();
            move |url, features| open_window(&app, url, features)
        })
        .on_download({
            let app = app.clone();
            move |webview, event| on_download(&app, &webview, event)
        })
        .on_document_title_changed(|w, title| {
            let _ = w.set_title(if title.trim().is_empty() { APP_NAME } else { title.as_str() });
            traffic_lights_for(&w.as_ref().window());
        });
    // the checks' script runs in these windows too (it tells them apart by their address)
    if cfg!(any(debug_assertions, feature = "bench")) {
        if let Some(js) = std::env::var_os("BREVDUVA_SPIKE_SCRIPT").and_then(|p| std::fs::read_to_string(p).ok()) {
            builder = builder.initialization_script(js);
        }
    }
    // in the middle of the main window, as a browser puts a popup
    if let Some(main) = app.get_webview_window(MAIN) {
        if let (Ok(pos), Ok(inner), Ok(scale)) = (main.outer_position(), main.inner_size(), main.scale_factor()) {
            let (mx, my) = (pos.x as f64 / scale, pos.y as f64 / scale);
            let (mw, mh) = (inner.width as f64 / scale, inner.height as f64 / scale);
            builder = builder.position(mx + ((mw - width) / 2.0).max(0.0), my + ((mh - height) / 2.0).max(0.0));
        }
    }
    #[cfg(target_os = "macos")]
    let builder = builder.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    let window = builder.build()?;
    quick::window_made(&window);
    traffic_lights_for(&window.as_ref().window());
    trim_context_menu(&window);
    // Windows, Linux: the menu bar out of the way until Alt (toggle_menu), as Electron's autoHideMenuBar
    #[cfg(not(target_os = "macos"))]
    let _ = window.hide_menu();
    if !name.is_empty() {
        app.state::<Shared>().named.lock().unwrap().insert(name.to_string(), label);
    }
    Ok(window)
}

/// The page's `window.open` for one of the app's own pages (bridge.js): a window of its own, or the open one of that
/// name brought to the front. Async: on Windows a window built in a synchronous command never draws (WebView2 waits
/// for the main thread the command holds), and stays white.
#[tauri::command]
async fn open_app_window(
    app: AppHandle,
    url: String,
    name: String,
    width: Option<f64>,
    height: Option<f64>,
) -> Result<(), String> {
    let url = Url::parse(&url).map_err(|e| e.to_string())?;
    if !is_own(&app, &url) {
        return Err("not one of the app's pages".into());
    }
    let open = app.state::<Shared>().named.lock().unwrap().get(&name).cloned();
    if let Some(w) = open.and_then(|label| app.get_webview_window(&label)) {
        let _ = w.unminimize();
        let _ = w.set_focus();
        return Ok(());
    }
    build_app_window(&app, url, &name, width.zip(height)).map(|_| ()).map_err(|e| e.to_string())
}

/// Prints a message (the page's Print, ui/src/mailDoc.ts printMessage; bridge.js printDocument). macOS only: WKWebView
/// ignores `window.print()` unless the app's webview delegate answers it, and wry's doesn't, so the page's own printing
/// (a hidden frame) did nothing. The message's print page (`html`, which carries its own policy: no scripts, nothing
/// from elsewhere unless remote images were allowed) opens in a window of its own, which shows what is printed and gets
/// no channel to the app (its label is in no capability) and goes nowhere else; once it has loaded, the print sheet opens
/// on it. Elsewhere the page prints itself (Err).
#[tauri::command]
async fn print_document(app: AppHandle, html: String, title: String) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, html, title);
        Err("the page prints itself here".into())
    }
    #[cfg(target_os = "macos")]
    {
        use base64::Engine;
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let label = format!("print-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let url =
            format!("data:text/html;charset=utf-8;base64,{}", base64::engine::general_purpose::STANDARD.encode(html));
        let url = Url::parse(&url).map_err(|e| e.to_string())?;
        let printed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url))
            .title(if title.trim().is_empty() { APP_NAME.to_string() } else { title })
            .inner_size(760.0, 900.0)
            .min_inner_size(MIN_WIDTH, MIN_WINDOW_HEIGHT)
            // the message's page only: no link it has, no refresh it asks for, goes anywhere
            .on_navigation(|u| u.scheme() == "data")
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .on_page_load(move |webview, payload| {
                if payload.event() == tauri::webview::PageLoadEvent::Finished
                    && !printed.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    // a moment for its pictures to be laid out
                    let webview = webview.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                        if let Err(e) = webview.print() {
                            eprintln!("[shell] print: {e}");
                        }
                    });
                }
            });
        if let Some(main) = app.get_webview_window(MAIN) {
            if let (Ok(pos), Ok(scale)) = (main.outer_position(), main.scale_factor()) {
                builder = builder.position(pos.x as f64 / scale + 60.0, pos.y as f64 / scale + 40.0);
            }
        }
        let window = builder.build().map_err(|e| e.to_string())?;
        let _ = window.set_focus();
        Ok(())
    }
}

/// Closes the window the page opened with that name (popout.ts cancel()).
#[tauri::command]
fn close_app_window(app: AppHandle, name: String) {
    let label = app.state::<Shared>().named.lock().unwrap().get(&name).cloned();
    if let Some(w) = label.and_then(|l| app.get_webview_window(&l)) {
        let _ = w.close();
    }
}

/// The page closes its own window (`window.close()` in the composer and Settings, bridge.js): WebKit only lets a page
/// close a window that a script opened, which these no longer are.
#[tauri::command]
fn close_window(window: tauri::WebviewWindow) {
    if window.label() != MAIN {
        let _ = window.close();
    }
}

/// `window.open` that reached the webview itself (bridge.js sends the app's own pages to open_app_window): the app's own
/// address still gets a proper window of its own, anything else opens in the browser.
fn open_window(
    app: &AppHandle,
    url: Url,
    _features: tauri::webview::NewWindowFeatures,
) -> tauri::webview::NewWindowResponse<tauri::Wry> {
    if is_own(app, &url) {
        // not inside WebView2's own callback, which would hold it up (see open_app_window)
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = build_app_window(&app, url.clone(), "", None) {
                eprintln!("[spike] could not open a window for {url}: {e}");
            }
        });
    } else if matches!(url.scheme(), "http" | "https") {
        let _ = open::that_detached(url.as_str());
    }
    tauri::webview::NewWindowResponse::Deny
}

/// Saving an attachment or a whole message (the page's links answered with Content-Disposition: attachment): ask where,
/// starting in Downloads with the file's own name, as src/main.ts does. Only the app's own downloads are allowed.
/// Development builds can save without asking, for automated checks (BREVDUVA_SPIKE_DOWNLOADS=<folder>), like
/// NCMAIL_DESKTOP_TEST_DOWNLOADS under Electron.
fn on_download(app: &AppHandle, webview: &tauri::Webview, event: tauri::webview::DownloadEvent<'_>) -> bool {
    use tauri::webview::DownloadEvent;
    match event {
        DownloadEvent::Requested { url, destination } => {
            if !may_download(is_own(app, &url), &url) {
                eprintln!("[spike] refused a download from {url}");
                return false;
            }
            let name =
                destination.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
            #[cfg(any(debug_assertions, feature = "bench"))]
            if let Some(dir) = std::env::var_os("BREVDUVA_SPIKE_DOWNLOADS") {
                *destination = PathBuf::from(dir).join(&name);
                eprintln!("[spike] download: {name} to {}", destination.display());
                return true;
            }
            let mut dialog = rfd::FileDialog::new().set_title(lang::tr("Save")).set_file_name(&name);
            if let Some(dir) = destination.parent() {
                dialog = dialog.set_directory(dir);
            }
            let window = webview.window();
            match dialog.set_parent(&window).save_file() {
                Some(path) => {
                    eprintln!("[spike] download: {name} to {}", path.display());
                    *destination = path;
                    true
                }
                None => false,
            }
        }
        DownloadEvent::Finished { url, path, success } => {
            // (macOS doesn't say where: there the app saves its own downloads itself, service::download)
            if let Some(file) = path.filter(|_| success && saved::from_mail(url.path())) {
                saved::mark(&file);
            }
            eprintln!("[spike] download {}: {url}", if success { "completed" } else { "failed" });
            true
        }
        _ => true,
    }
}

// ---- settings kept between starts (config.json in the data folder, the same file and keys as src/main.ts) ----

fn read_config(app: &AppHandle) -> Value {
    read_config_at(&data_dir(app).join("config.json"))
}

fn read_config_at(path: &std::path::Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn write_config(app: &AppHandle, key: &str, value: Value) {
    update_config(app, |config| {
        config[key] = value;
        true
    });
}

/// Changes config.json: read, changed by `change` (which says whether to write), written. One change at a time
/// (settings are saved from several threads: the window's bounds, the page's commands, the updater), so none is lost.
fn update_config(app: &AppHandle, change: impl FnOnce(&mut Value) -> bool) {
    update_config_at(&data_dir(app).join("config.json"), change);
}

fn update_config_at(path: &std::path::Path, change: impl FnOnce(&mut Value) -> bool) {
    static CONFIG: Mutex<()> = Mutex::new(());
    let _one = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    let mut config = read_config_at(path);
    if !change(&mut config) {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // written whole, then put in place: a reader never sees half a file
    let tmp = path.with_extension("json.tmp");
    let written =
        std::fs::write(&tmp, serde_json::to_string_pretty(&config).unwrap()).and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        eprintln!("[spike] could not save settings: {e}");
    }
}

/// The platform's own look (the macOS theme) is on: a Mac window then gets the translucent sidebar.
#[cfg(target_os = "macos")]
fn want_look(app: &AppHandle) -> bool {
    cfg!(target_os = "macos") && read_config(app)["nativeLook"] == true
}

/// The main window's translucent sidebar, on with the macOS theme and off with the others (it can change on an open window).
#[allow(unused_variables)]
fn apply_look(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    if let Some(w) = app.get_webview_window(MAIN) {
        use window_vibrancy::{apply_vibrancy, clear_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
        let result = if want_look(app) {
            apply_vibrancy(
                &w,
                NSVisualEffectMaterial::Sidebar,
                Some(NSVisualEffectState::FollowsWindowActiveState),
                None,
            )
        } else {
            clear_vibrancy(&w).map(|_| ())
        };
        if let Err(e) = result {
            eprintln!("[spike] could not change the sidebar: {e}");
        }
    }
}

/// Spelling is checked as you type, as under Electron (`spellcheck: true`). WKWebView follows the app's
/// WebContinuousSpellCheckingEnabled default, which WebKit reads when it starts and which is off until set. It's set only
/// when the user hasn't chosen (WebKit writes the user's own choice to the same key).
#[cfg(target_os = "macos")]
fn spellcheck_by_default() {
    use objc2_foundation::{NSString, NSUserDefaults};
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str("WebContinuousSpellCheckingEnabled");
    if defaults.objectForKey(&key).is_none() {
        defaults.setBool_forKey(true, &key);
    }
}

/// What the page remembered under Electron, for the page to take over on its first load here (pagestore.rs). The page
/// is served on the port in config.json, Electron's too, so it's that origin's entries.
fn page_memory(app: &AppHandle) -> String {
    let Some(port) = read_config(app)["port"].as_u64() else { return String::new() };
    let entries = pagestore::electron_entries(&data_dir(app), &format!("http://127.0.0.1:{port}"));
    eprintln!("[shell] {} things the page remembered under Electron", entries.len());
    pagestore::import_script(&entries)
}

// ---- where the window was: config.json "bounds", the same as src/main.ts ({ x, y, width, height, maximized }, in points) ----

#[derive(Debug, PartialEq)]
struct Bounds {
    position: Option<(f64, f64)>,
    width: f64,
    height: f64,
    maximized: bool,
}

/// The window's last place and size. The place only if it's still on a screen (a screen may have been unplugged).
fn saved_bounds(app: &AppHandle) -> Bounds {
    let screens: Vec<Rect> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let s = m.scale_factor();
            (
                m.position().x as f64 / s,
                m.position().y as f64 / s,
                m.size().width as f64 / s,
                m.size().height as f64 / s,
            )
        })
        .collect();
    bounds_from(&read_config(app)["bounds"], &screens)
}

/// The smallest a window goes, in points: as narrow as a phone's screen, where the page has a layout of its own
/// (ui/src/phone.tsx). The main window, and the other windows (the composer, Settings, a message).
const MIN_WIDTH: f64 = 360.0;
const MIN_HEIGHT: f64 = 480.0;
const MIN_WINDOW_HEIGHT: f64 = 360.0;

/// A place and size in points: (x, y, width, height).
type Rect = (f64, f64, f64, f64);

/// config.json's "bounds" → where the window opens, on these screens: a size too small (or none) is the default, and the
/// place counts only while a good part of the title bar would be on one of them.
fn bounds_from(b: &Value, screens: &[Rect]) -> Bounds {
    let num = |k: &str| b[k].as_f64();
    let width = num("width").filter(|w| *w >= MIN_WIDTH).unwrap_or(1280.0);
    let height = num("height").filter(|h| *h >= MIN_HEIGHT).unwrap_or(820.0);
    let on_screen = |x: f64, y: f64| {
        screens.iter().any(|&(mx, my, mw, mh)| {
            // at least a good part of the title bar is on this screen
            x + width > mx + 40.0 && x < mx + mw - 40.0 && y >= my - 10.0 && y < my + mh - 40.0
        })
    };
    let position = match (num("x"), num("y")) {
        (Some(x), Some(y)) if on_screen(x, y) => Some((x, y)),
        _ => None,
    };
    Bounds { position, width, height, maximized: b["maximized"] == true }
}

/// Notes where the window is now (on every move and resize), for remember_bounds. A maximized window keeps the size it
/// had before, as under Electron; a minimized or full-screen one isn't noted.
fn note_bounds(window: &tauri::Window) {
    if window.is_minimized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) {
        return;
    }
    let app = window.app_handle();
    let shared = app.state::<Shared>();
    let mut noted = shared.bounds.lock().unwrap();
    let maximized = window.is_maximized().unwrap_or(false);
    let before = noted.clone().unwrap_or_else(|| read_config(app)["bounds"].clone());
    let s = window.scale_factor().unwrap_or(1.0);
    let now = match (window.outer_position(), window.inner_size()) {
        (Ok(p), Ok(z)) if !maximized => {
            let p = p.to_logical::<f64>(s);
            let z = z.to_logical::<f64>(s);
            Some((p.x, p.y, z.width, z.height))
        }
        _ => None,
    };
    *noted = Some(bounds_to_note(before, maximized, now));
}

/// What to note: the window's place and size now (`now`, unless maximized), or the size noted `before` it was maximized.
/// The place is the window's outer corner (build_window's position), the size its inside (build_window's inner_size):
/// keeping the outer size made a window with a frame (Windows, Linux) grow by the frame at every start.
fn bounds_to_note(before: Value, maximized: bool, now: Option<Rect>) -> Value {
    let mut b = if before.is_object() { before } else { json!({}) };
    if let (false, Some((x, y, width, height))) = (maximized, now) {
        b = json!({ "x": x.round(), "y": y.round(), "width": width.round(), "height": height.round() });
    }
    b["maximized"] = json!(maximized);
    b
}

/// Writes the noted place to config.json (when the window closes and when the app quits).
fn remember_bounds(app: &AppHandle) {
    if let Some(b) = app.state::<Shared>().bounds.lock().unwrap().clone() {
        write_config(app, "bounds", b);
    }
}

fn build_window(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    spellcheck_by_default();
    let nav = app.clone();
    let opener = app.clone();
    let bounds = saved_bounds(app);
    let mut builder = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title(APP_NAME)
        .inner_size(bounds.width, bounds.height)
        .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
        // the page's own drag and drop (messages onto folders, files onto a message): Tauri's handler would take every
        // drag in the window and the page would never see the drop
        .disable_drag_drop_handler()
        .initialization_script(bridge_script())
        .initialization_script(page_memory(app))
        // the update notice, drawn by Brevduva over the page (updater.rs, src-tauri/notice/view.ts)
        .initialization_script(include_str!("notice.js"))
        .initialization_script(splash_words())
        .on_navigation(move |url| allow_navigation(&nav, url))
        .on_new_window(move |url, features| open_window(&opener, url, features))
        .on_download({
            let app = app.clone();
            move |webview, event| on_download(&app, &webview, event)
        })
        // a page that loads again (Reload, the crash page's Reload) is not ready until it says so: what is asked
        // meanwhile waits for it
        .on_page_load(|window, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Started {
                window.state::<Shared>().nav.lock().unwrap().ready = false;
            }
        })
        // the window's title is the page's (the Window menu, the Dock's list of windows, Mission Control), as under Electron
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(if title.trim().is_empty() { APP_NAME } else { title.as_str() });
            traffic_lights_for(&window.as_ref().window());
        });
    if let Some((x, y)) = bounds.position {
        builder = builder.position(x, y);
    }
    if bounds.maximized {
        builder = builder.maximized(true);
    }
    #[cfg(target_os = "macos")]
    let builder = builder.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true).transparent(true);
    let window = builder.build()?;
    traffic_lights_for(&window.as_ref().window());
    let_page_open_windows(&window);
    trim_context_menu(&window);
    fit_menu_bar(app);
    apply_look(app);
    Ok(())
}

/// The page may open a window without a click just before (WebKit allows window.open only then; Chromium, and so
/// Electron, always). The app's own pages no longer reach WebKit's window.open (bridge.js sends them to open_app_window);
/// this is for the rest, such as a link the page opens in the browser after a moment: open_window sends it there.
#[allow(unused_variables)]
fn let_page_open_windows(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "macos")]
    let _ = window.with_webview(|pw| {
        use objc2_web_kit::WKWebView;
        // SAFETY: on macOS the platform webview is a WKWebView, and this closure runs on the main thread.
        let wk = unsafe { &*(pw.inner() as *const WKWebView) };
        unsafe { wk.configuration().preferences().setJavaScriptCanOpenWindowsAutomatically(true) };
    });
    #[cfg(target_os = "linux")]
    let _ = window.with_webview(|pw| {
        use webkit2gtk::{SettingsExt, WebViewExt};
        if let Some(settings) = WebViewExt::settings(&pw.inner()) {
            settings.set_javascript_can_open_windows_automatically(true);
        }
    });
}

/// WebView2's names for the browser's own right-click items (Windows): these go, anything else (spelling, editing, Copy
/// Link) stays.
const BROWSER_ITEMS: &[&str] = &[
    "back",
    "forward",
    "reload",
    "saveAs",
    "print",
    "createQrCode",
    "inspectElement",
    "share",
    "webCapture",
    "openLinkInNewWindow",
    "saveLinkAs",
    "saveImageAs",
    "copyImageLocation",
    "copyLinkToHighlight",
    "other",
    "magnify",
];

/// A right-click item of WebView2's that is the browser's, not the page's (Windows).
#[cfg_attr(not(windows), allow(dead_code))]
fn is_browser_item(name: &str) -> bool {
    BROWSER_ITEMS.contains(&name)
}

/// The separators that go from a right-click menu once the browser's items are gone: none first, last or twice in a row.
/// `separators` says, item by item, whether it is one; the answer is the indices to remove, in order.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn separators_to_drop(separators: &[bool]) -> Vec<usize> {
    let mut drop = Vec::new();
    let (mut last_sep, mut last_kept) = (true, None);
    for (i, &sep) in separators.iter().enumerate() {
        if sep && last_sep {
            drop.push(i);
        } else {
            last_sep = sep;
            last_kept = Some(i);
        }
    }
    if let Some(i) = last_kept.filter(|&i| separators[i]) {
        drop.push(i);
        drop.sort_unstable();
    }
    drop
}

/// The languages to check spelling in (Linux), from the system's language names: "sv_SE.UTF-8" → "sv_SE", without the C
/// locale; English when the system names none.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn spelling_languages(names: &[String]) -> Vec<String> {
    let mut langs: Vec<String> = names
        .iter()
        .map(|l| l.split(['.', '@']).next().unwrap_or_default().to_string())
        .filter(|l| l.len() >= 2 && l != "C" && l != "POSIX")
        .collect();
    langs.dedup();
    if langs.is_empty() {
        langs.push("en_US".into());
    }
    langs
}

/// The right-click menu as Electron's was (src/main.ts): spelling suggestions, Copy Link, and Cut, Copy, Paste and Select
/// All, without the browser's own items (Back, Reload, Save Page, Inspect and so on). macOS keeps WebKit's own menu,
/// which has nothing of a browser's. On Linux it also turns on spelling as you type, which WebKitGTK leaves off, in the
/// user's language (the system's dictionaries, through Enchant).
fn trim_context_menu(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    let _ = window.with_webview(|pw| {
        use webkit2gtk::{ContextMenuAction as A, ContextMenuExt, ContextMenuItemExt, WebContextExt, WebViewExt};
        if let Some(context) = pw.inner().context() {
            if !context.is_spell_checking_enabled() {
                let names: Vec<String> = webkit2gtk::glib::language_names().iter().map(|l| l.to_string()).collect();
                let langs = spelling_languages(&names);
                let langs: Vec<&str> = langs.iter().map(String::as_str).collect();
                context.set_spell_checking_languages(&langs);
                context.set_spell_checking_enabled(true);
            }
        }
        pw.inner().connect_context_menu(|_, menu, _, _| {
            if cfg!(feature = "bench") {
                let all: Vec<String> = menu.items().iter().map(|i| format!("{:?}", i.stock_action())).collect();
                eprintln!("[spike] context menu offered: {}", all.join(" "));
            }
            for item in menu.items() {
                let keep = item.is_separator()
                    || matches!(
                        item.stock_action(),
                        A::SpellingGuess
                            | A::NoGuessesFound
                            | A::IgnoreSpelling
                            | A::LearnSpelling
                            | A::CopyLinkToClipboard
                            | A::CopyImageToClipboard
                            | A::Cut
                            | A::Copy
                            | A::Paste
                            | A::Delete
                            | A::SelectAll
                    );
                if !keep {
                    menu.remove(&item);
                }
            }
            // no separator first, last or twice
            let items = menu.items();
            let separators: Vec<bool> = items.iter().map(|i| i.is_separator()).collect();
            for i in separators_to_drop(&separators) {
                menu.remove(&items[i]);
            }
            if cfg!(feature = "bench") {
                let kept: Vec<String> = menu.items().iter().map(|i| format!("{:?}", i.stock_action())).collect();
                eprintln!("[spike] context menu kept: {}", kept.join(" "));
            }
            menu.n_items() == 0 // true: handled, so no (empty) menu
        });
    });
    #[cfg(windows)]
    let _ = window.with_webview(|pw| unsafe {
        use webview2_com::{ContextMenuRequestedEventHandler, Microsoft::Web::WebView2::Win32::*};
        use windows::core::{Interface, PWSTR};
        let Ok(core) = pw.controller().CoreWebView2() else { return };
        let Ok(core) = core.cast::<ICoreWebView2_11>() else { return };
        let handler = ContextMenuRequestedEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            let items = args.MenuItems()?;
            let count = || -> windows::core::Result<u32> {
                let mut n = 0;
                items.Count(&mut n)?;
                Ok(n)
            };
            let is_separator = |i: u32| -> windows::core::Result<bool> {
                let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
                items.GetValueAtIndex(i)?.Kind(&mut kind)?;
                Ok(kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR)
            };
            let mut i = count()?;
            while i > 0 {
                i -= 1;
                let mut name = PWSTR::null();
                items.GetValueAtIndex(i)?.Name(&mut name)?;
                let n = name.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _));
                if is_browser_item(&n) {
                    items.RemoveValueAtIndex(i)?;
                }
            }
            // no separator first, last or twice (removed from the end, so the indices before stay right)
            let separators = (0..count()?).map(&is_separator).collect::<windows::core::Result<Vec<bool>>>()?;
            for i in separators_to_drop(&separators).into_iter().rev() {
                items.RemoveValueAtIndex(i as u32)?;
            }
            if count()? == 0 {
                args.SetHandled(true)?;
            }
            Ok(())
        }));
        let mut token = Default::default();
        let _ = core.add_ContextMenuRequested(&handler, &mut token);
    });
    #[cfg(target_os = "macos")]
    let _ = window;
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let mac = cfg!(target_os = "macos");
    let item =
        |id: &str, label: &'static str, accel: Option<&str>| MenuItem::with_id(app, id, lang::tr(label), true, accel);
    // the standard items: the system's names in English, the app's own in Swedish (lang.rs)
    let sys = lang::system;
    let settings = item("settings", if mac { "Settings…" } else { "Settings" }, Some("CmdOrCtrl+,"))?;
    // ⌘N / Ctrl+N makes a new one of what the window shows (set_view)
    let new_message = item(NEW_ITEM, new_label(), Some("CmdOrCtrl+N"))?;
    let file = Submenu::with_id_and_items(
        app,
        FILE_MENU,
        lang::tr("File"),
        true,
        &[
            &new_message,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, sys("Close Window"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        lang::tr("Edit"),
        true,
        &[
            &PredefinedMenuItem::undo(app, sys("Undo"))?,
            &PredefinedMenuItem::redo(app, sys("Redo"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, sys("Cut"))?,
            &PredefinedMenuItem::copy(app, sys("Copy"))?,
            &PredefinedMenuItem::paste(app, sys("Paste"))?,
            &PredefinedMenuItem::select_all(app, sys("Select All"))?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        lang::tr("View"),
        true,
        &[
            &item("view-mail", "Mail", Some("CmdOrCtrl+1"))?,
            &item("view-calendar", "Calendar", Some("CmdOrCtrl+2"))?,
            &item("view-contacts", "Contacts", Some("CmdOrCtrl+3"))?,
            &item("view-tasks", "Tasks", Some("CmdOrCtrl+4"))?,
            &PredefinedMenuItem::separator(app)?,
            &item("devtools", "Toggle Developer Tools", Some("Alt+CmdOrCtrl+I"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::fullscreen(app, sys("Toggle Full Screen"))?,
        ],
    )?;
    let menu_bar = CheckMenuItem::with_id(
        app,
        tray::TOGGLE,
        lang::tr(if mac { "Show in Menu Bar" } else { "Show in System Tray" }),
        true,
        tray::wanted(app),
        None::<&str>,
    )?;
    if !mac {
        view.insert(&menu_bar, 4)?;
    }
    let window = Submenu::with_id_and_items(
        app,
        "window-menu",
        lang::tr("Window"),
        true,
        &[&PredefinedMenuItem::minimize(app, sys("Minimize"))?, &PredefinedMenuItem::maximize(app, sys("Maximize"))?],
    )?;
    let (update_action, update_auto) = updater::menu_items(app)?;
    // as src/main.ts: the logs and the data folder, for when something needs looking into
    let help = Submenu::with_id_and_items(
        app,
        "help-menu",
        lang::tr("Help"),
        true,
        &[
            &item("shortcuts", "Keyboard Shortcuts", Some("CmdOrCtrl+/"))?,
            &PredefinedMenuItem::separator(app)?,
            &item("open-logs", "Open Logs Folder", None)?,
            &item("show-data", "Show Data Folder", None)?,
            // no shortcut: ⌘R / Ctrl+R is Reply in Mail and Refresh elsewhere; this is for when a window has gone wrong
            &item("reload", "Reload Window", None)?,
            &PredefinedMenuItem::separator(app)?,
            &item("github", "Brevduva on GitHub", None)?,
        ],
    )?;
    if mac {
        let app_menu = Submenu::with_items(
            app,
            APP_NAME,
            true,
            &[
                &PredefinedMenuItem::about(app, sys("About Brevduva"), None)?,
                &PredefinedMenuItem::separator(app)?,
                &settings,
                &PredefinedMenuItem::separator(app)?,
                &update_action,
                &update_auto,
                &PredefinedMenuItem::separator(app)?,
                &menu_bar,
                &item("make-default", "Make Brevduva the Default Mail App", None)?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::hide(app, sys("Hide Brevduva"))?,
                &PredefinedMenuItem::hide_others(app, sys("Hide Others"))?,
                &PredefinedMenuItem::show_all(app, sys("Show All"))?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::quit(app, sys("Quit Brevduva"))?,
            ],
        )?;
        Menu::with_items(app, &[&app_menu, &file, &edit, &view, &window, &help])
    } else {
        // as src/main.ts: the update items at the end of Help on Windows and Linux
        help.append(&PredefinedMenuItem::separator(app)?)?;
        help.append(&update_action)?;
        help.append(&update_auto)?;
        // as src/main.ts: in File on Windows and Linux
        file.append(&settings)?;
        file.append(&item("make-default", "Make Brevduva the Default Mail App", None)?)?;
        file.append(&PredefinedMenuItem::separator(app)?)?;
        file.append(&PredefinedMenuItem::quit(app, sys("Quit"))?)?;
        Menu::with_items(app, &[&file, &edit, &view, &window, &help])
    }
}

/// The splash page's words in the app's language (splash/index.html is written in English).
fn splash_words() -> String {
    if !lang::swedish() {
        return String::new();
    }
    let (en, sv) = ("Starting Mail…", lang::tr("Starting Mail…"));
    format!(
        "document.addEventListener('DOMContentLoaded', () => {{ const t = document.getElementById('t'); if (t && t.textContent === {}) t.textContent = {}; }});",
        serde_json::to_string(en).unwrap(),
        serde_json::to_string(sv).unwrap()
    )
}

/// macOS: the Help menu gets the menu search field, the Window menu the list of windows.
fn menu_roles(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    if let Some(menu) = app.menu() {
        for (id, help) in [("help-menu", true), ("window-menu", false)] {
            if let Some(sub) = menu.get(id).and_then(|i| i.as_submenu().cloned()) {
                let _ = if help { sub.set_as_help_menu_for_nsapp() } else { sub.set_as_windows_menu_for_nsapp() };
            }
        }
    }
    let _ = app;
}

/// The page's language changed (Settings → Language, ui/src/i18n.ts): the app's menus, the tray and the notifications'
/// buttons follow it, and the next start begins in it.
#[tauri::command]
fn set_language(app: AppHandle, lang: String) {
    let sv = lang::is_swedish(&lang);
    update_config(&app, |config| {
        let changed = config["language"].as_str() != Some(lang.as_str());
        if changed {
            config["language"] = json!(lang);
        }
        changed
    });
    if !lang::set_swedish(sv) {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        match build_menu(&handle) {
            Ok(menu) => {
                let _ = handle.set_menu(menu);
                menu_roles(&handle);
                // (a new menu comes showing)
                fit_menu_bar(&handle);
            }
            Err(e) => eprintln!("[shell] could not remake the menu: {e}"),
        }
        tray::draw(&handle);
        notify::relabel();
    });
}

const FILE_MENU: &str = "file-menu";
const NEW_ITEM: &str = "new-message";
/// The view the main window shows: 0 Mail, 1 Calendar, 2 Contacts, 3 Tasks (set_view).
static VIEW: AtomicU8 = AtomicU8::new(0);

/// File → New as the view is: New Message, New Event, New Contact, New Task.
fn new_label() -> &'static str {
    new_label_for(VIEW.load(Ordering::Relaxed))
}

/// File → New for view `n` (as VIEW counts them).
fn new_label_for(n: u8) -> &'static str {
    match n {
        1 => "New Event",
        2 => "New Contact",
        3 => "New Task",
        _ => "New Message",
    }
}

/// The page's name for a view → its number in VIEW (anything else is Mail).
fn view_number(view: &str) -> u8 {
    match view {
        "calendar" => 1,
        "contacts" => 2,
        "tasks" => 3,
        _ => 0,
    }
}

/// The page shows another view (ui/src/App.tsx): File → New says what ⌘N / Ctrl+N makes there.
#[tauri::command]
fn set_view(app: AppHandle, view: String) {
    let n = view_number(&view);
    if VIEW.swap(n, Ordering::Relaxed) == n {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let item = handle
            .menu()
            .and_then(|m| m.get(FILE_MENU))
            .and_then(|f| f.as_submenu().and_then(|s| s.get(NEW_ITEM)))
            .and_then(|i| i.as_menuitem().cloned());
        if let Some(item) = item {
            let _ = item.set_text(lang::tr(new_label()));
        }
    });
}

/// What a menu item asks for (the app's menus and the tray's own items; the tray's lines are tray::picked's).
#[derive(Debug, PartialEq)]
enum MenuAct {
    Show,
    Quit,
    ToggleTray,
    Update,
    /// Something for the page to open (navigate).
    Page(Value),
    MakeDefault,
    OpenLogs,
    ShowData,
    GitHub,
    Reload,
    DevTools,
    Nothing,
}

/// A menu item's id → what it asks for.
fn menu_act(id: &str) -> MenuAct {
    match id {
        tray::OPEN => MenuAct::Show,
        tray::QUIT => MenuAct::Quit,
        tray::TOGGLE => MenuAct::ToggleTray,
        updater::ACTION | updater::AUTO => MenuAct::Update,
        "settings" => MenuAct::Page(json!({ "settings": true })),
        // a new one of what the window shows (the page knows which: New Message, New Event…)
        NEW_ITEM => MenuAct::Page(json!({ "new": true })),
        "shortcuts" => MenuAct::Page(json!({ "help": true })),
        "view-mail" => MenuAct::Page(json!({ "view": "mail" })),
        "view-calendar" => MenuAct::Page(json!({ "view": "calendar" })),
        "view-contacts" => MenuAct::Page(json!({ "view": "contacts" })),
        "view-tasks" => MenuAct::Page(json!({ "view": "tasks" })),
        "make-default" => MenuAct::MakeDefault,
        "open-logs" => MenuAct::OpenLogs,
        "show-data" => MenuAct::ShowData,
        "github" => MenuAct::GitHub,
        "reload" => MenuAct::Reload,
        "devtools" => MenuAct::DevTools,
        _ => MenuAct::Nothing,
    }
}

fn on_menu(app: &AppHandle, id: &str) {
    if tray::picked(app, id) {
        return;
    }
    match menu_act(id) {
        MenuAct::Show => show(app),
        MenuAct::Quit => app.exit(0),
        MenuAct::ToggleTray => tray::toggle(app),
        MenuAct::Update => updater::menu(app, id),
        MenuAct::Page(open) => navigate(app, open),
        MenuAct::MakeDefault => make_default(app),
        MenuAct::OpenLogs => {
            let logs = data_dir(app).join("logs");
            let _ = std::fs::create_dir_all(&logs);
            let _ = open::that_detached(logs);
        }
        MenuAct::ShowData => {
            let _ = open::that_detached(data_dir(app));
        }
        MenuAct::GitHub => {
            let _ = open::that_detached("https://github.com/martindahlswe/brevduva");
        }
        MenuAct::Reload => {
            if let Some(w) = app.get_webview_window(MAIN) {
                app.state::<Shared>().nav.lock().unwrap().ready = false;
                let _ = w.eval("location.reload()");
            }
        }
        MenuAct::DevTools => {
            if let Some(w) = app.get_webview_window(MAIN) {
                if w.is_devtools_open() {
                    w.close_devtools()
                } else {
                    w.open_devtools()
                }
            }
        }
        MenuAct::Nothing => {}
    }
}

/// The app was started again while it runs: the link it was started with opens here, else the main window shows.
fn started_again(app: &AppHandle, argv: &[String]) {
    let mut front = argv.len() < 2;
    for a in argv.iter().skip(1) {
        front |= open_link(app, a);
    }
    if front {
        show(app);
    }
}

/// Stops the mail service.
fn stop_backend(app: &AppHandle) {
    service::stop(app);
    drop(app.state::<Shared>().to_backend.lock().unwrap().take());
}

fn main() {
    // a panic anywhere (this thread or a background task) leaves a crash report in logs/crashes, offered at the next
    // start (core/src/crash.rs); nothing is ever sent
    brevduva_core::crash::install(env!("CARGO_PKG_VERSION"));
    // HTTPS (the tray's reads, the updater) uses rustls with ring, as the core does: no OpenSSL to link to
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let context: tauri::Context = tauri::generate_context!();
    // Linux: the windows carry the name of the app's menu entry (<product name>.desktop, as Tauri's packages call it),
    // in the same case. By that name the desktop finds their icon for Alt+Tab and the taskbar; under Wayland KDE looks
    // for a file with exactly that name. GTK would take the program's name, "brevduva". Before GTK starts.
    #[cfg(target_os = "linux")]
    if let Some(name) = context.config().product_name.as_deref() {
        webkit2gtk::glib::set_prgname(Some(name));
    }
    let mut builder = tauri::Builder::default();
    // One copy at a time, as under Electron: a second start shows the first copy's window, and a mailto: link it was
    // started with (Windows, Linux) goes to that copy. Checks with a data folder of their own may run beside it (unless
    // they check this: BREVDUVA_SPIKE_SINGLE).
    if std::env::var_os("BREVDUVA_SPIKE_DATA").is_none() || std::env::var_os("BREVDUVA_SPIKE_SINGLE").is_some() {
        #[cfg(target_os = "macos")]
        let one = single::plugin(|app, argv| started_again(app, &argv));
        #[cfg(not(target_os = "macos"))]
        let one = tauri_plugin_single_instance::init(|app, argv, _cwd| started_again(app, &argv));
        builder = builder.plugin(one);
    }
    let app = builder
        .manage(Shared::default())
        .manage(updater::Updates::default())
        .plugin(tauri_plugin_updater::Builder::new().pubkey(updater::PUBKEY.unwrap_or_default()).build())
        // the system-wide New Message shortcut (quick.rs), registered once the service is up
        .plugin(quick::plugin())
        .invoke_handler(tauri::generate_handler![
            bridge_ready,
            focus_window,
            open_app_window,
            close_app_window,
            close_window,
            print_document,
            updater::update_notice,
            updater::update_notice_action,
            open_talk,
            talk_apps,
            set_talk_app,
            set_language,
            set_view,
            set_native_look,
            set_menubar,
            toggle_menu,
            app_state,
            app_choice,
            spike_log,
            spike_menu,
            spike_notify,
            spike_delivered,
            spike_snapshot,
            spike_buttons,
            spike_theme,
            service::events,
            pagemove::page_memory,
            oldfolder::old_folder,
            oldfolder::old_folder_start_fresh,
            quick::quick_compose,
            smart::pick_model_file
        ])
        // the core's routes, for the page on the app's own scheme (adapters/tauri)
        .register_asynchronous_uri_scheme_protocol(brevduva_tauri_adapter::SCHEME, |ctx, req, responder| {
            service::answer(ctx.app_handle(), req, responder)
        })
        .menu(|app| {
            // the language the page last chose, so the menus are in it from the start (lang.rs)
            lang::set_swedish(lang::is_swedish(read_config(app)["language"].as_str().unwrap_or("")));
            build_menu(app)
        })
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .on_window_event(|window, event| {
            // AppKit puts the traffic lights back where it wants them on these
            if matches!(
                event,
                WindowEvent::Resized(_)
                    | WindowEvent::Focused(_)
                    | WindowEvent::ThemeChanged(_)
                    | WindowEvent::ScaleFactorChanged { .. }
            ) {
                traffic_lights_for(window);
            }
            if let WindowEvent::Destroyed = event {
                // its live updates stop, and a New Message shortcut its Settings had let go of while recording comes back
                service::window_gone(window.label());
                quick::window_gone(window.app_handle(), window.label());
                if window.label() == MAIN {
                    window.app_handle().state::<Shared>().nav.lock().unwrap().ready = false;
                }
            }
            if window.label() != MAIN {
                // the page's handle on it (bridge.js) learns it closed: Settings opens a new one next time
                if let WindowEvent::Destroyed = event {
                    let app = window.app_handle();
                    let shared = app.state::<Shared>();
                    let mut named = shared.named.lock().unwrap();
                    let gone: Vec<String> =
                        named.iter().filter(|(_, l)| l.as_str() == window.label()).map(|(n, _)| n.clone()).collect();
                    for n in gone {
                        named.remove(&n);
                        let _ = app.emit("brevduva:window-closed", json!({ "name": n }));
                    }
                }
                return;
            }
            match event {
                WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                    if let WindowEvent::Resized(_) = event {
                        fit_menu_bar(window.app_handle());
                    }
                    note_bounds(window);
                }
                // a certificate saved meanwhile counts at once, as under Electron
                WindowEvent::Focused(true) => {
                    if let Some(tx) = &*window.app_handle().state::<Shared>().to_backend.lock().unwrap() {
                        let _ = tx.send("certs\n");
                    }
                }
                WindowEvent::CloseRequested { api, .. } => {
                    remember_bounds(window.app_handle());
                    // On a Mac the app keeps running with the window closed, as under Electron; Cmd+Q quits.
                    if cfg!(target_os = "macos") {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
                _ => {}
            }
        })
        .setup(|app| {
            let _ = LOGS.set(data_dir(app.handle()).join("logs"));
            brevduva_core::crash::set_dir(data_dir(app.handle()).join("logs").join("crashes"));
            updater::start(app.handle());
            build_window(app.handle())?;
            menu_roles(app.handle());
            accent::watch(app.handle());
            notify::keep_links_in(&data_dir(app.handle()));
            notify::setup(app.handle());
            spotlight::setup(app.handle());
            // started for a mailto: link (Windows, Linux; macOS sends it as an Opened event)
            for a in std::env::args().skip(1) {
                let _ = open_link(app.handle(), &a);
            }
            tauri::async_runtime::spawn(start(app.handle().clone()));
            Ok(())
        })
        .build(context)
        .expect("the Tauri app");
    // before the app runs: a Spotlight result that started the app comes in as soon as it has launched
    spotlight::install();

    app.run(|app, event| match event {
        RunEvent::Exit => {
            remember_bounds(app);
            stop_backend(app);
            // a downloaded update replaces the app once nothing runs from it any more
            updater::install_on_quit(app);
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show(app),
        // macOS: a mailto: link clicked elsewhere (the app is the default mail app, or opened with it)
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => {
            for u in urls {
                let _ = open_link(app, u.as_str());
            }
            show(app);
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    /// Settings saved at the same time from several threads all stay.
    #[test]
    fn config_changes_at_once_are_all_kept() {
        let d = tempfile_dir();
        let path = d.join("config.json");
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for i in 0..25 {
                        super::update_config_at(&path, |c| {
                            c[format!("k{t}-{i}")] = serde_json::json!(i);
                            true
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let config = super::read_config_at(&path);
        assert_eq!(config.as_object().unwrap().len(), 8 * 25);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "brevduva-config-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The app's windows get the app's commands; the old loopback origin only the one command its page sends
    /// (pagemove.rs); the checks' hooks are in a file of their own, which build.rs leaves out of release builds.
    #[test]
    fn capabilities_grant_only_what_each_page_needs() {
        let read = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        let perms = |v: &serde_json::Value| {
            v["permissions"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        let main = read(include_str!("../capabilities/default.json"));
        assert!(main.get("remote").is_none(), "the app's windows' commands are for their own pages only");
        assert!(perms(&main).iter().all(|p| !p.starts_with("allow-spike-") && p != "allow-page-memory"), "{main}");
        let loopback = read(include_str!("../capabilities/loopback.json"));
        assert_eq!(loopback["local"], false);
        assert_eq!(perms(&loopback), ["allow-page-memory"]);
        assert_eq!(loopback["windows"], serde_json::json!(["main"]));
        let checks = read(include_str!("../capabilities/checks/checks.json"));
        assert!(checks.get("remote").is_none());
        assert_eq!(perms(&checks).len(), 7);
        assert!(perms(&checks).iter().all(|p| p.starts_with("allow-spike-")), "{checks}");
    }

    #[test]
    fn data_pages_stay_out_of_the_windows() {
        let ok = |u: &str| super::stays_in_window(&tauri::Url::parse(u).unwrap());
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/old-data.html"));
        assert!(ok("about:blank"));
        assert!(ok("about:srcdoc"));
        assert!(!ok("data:text/html,<p>hi</p>"));
        assert!(!ok("data:text/html;base64,PHA+aGk8L3A+"));
        assert!(!ok("https://example.com/"));
    }

    /// The size kept is the window's inside, which build_window gives back as such: a window with a frame (Windows,
    /// Linux) comes back the same size at every start instead of growing by its frame.
    #[test]
    fn a_window_comes_back_the_same_size() {
        let mut inner = (1280.0, 820.0);
        for _ in 0..3 {
            let kept = super::bounds_to_note(serde_json::Value::Null, false, Some((100.4, 80.6, inner.0, inner.1)));
            assert_eq!(
                kept,
                serde_json::json!({ "x": 100.0, "y": 81.0, "width": 1280.0, "height": 820.0, "maximized": false })
            );
            // the next start: build_window's inner_size
            inner = (kept["width"].as_f64().unwrap(), kept["height"].as_f64().unwrap());
        }
    }

    /// What is asked while the main window is closed waits for the page of the window made again, and isn't sent
    /// into nothing because the old page had been ready.
    #[test]
    fn asking_without_the_main_window_waits_for_its_page() {
        let mut nav = super::Nav::default();
        assert_eq!(nav.take(serde_json::json!(1), true), None);
        assert_eq!(nav.ready(), vec![serde_json::json!(1)]);
        assert_eq!(nav.take(serde_json::json!(2), true), Some(serde_json::json!(2)));
        // the main window was closed
        assert_eq!(nav.take(serde_json::json!({ "compose": "" }), false), None);
        assert!(!nav.ready);
        assert_eq!(nav.take(serde_json::json!(3), true), None, "the new page isn't ready yet");
        assert_eq!(nav.ready(), vec![serde_json::json!({ "compose": "" }), serde_json::json!(3)]);
        assert!(nav.pending.is_empty());
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(super::percent_decode("12%3Aab%2Fc"), "12:ab/c");
        assert_eq!(super::percent_decode("plain"), "plain");
        assert_eq!(super::percent_decode("odd%2"), "odd%2");
        assert_eq!(super::percent_decode("%zz"), "%zz");
    }

    /// A % before a character of more than one byte stays as it is (it cut that character in two, and the app panicked).
    #[test]
    fn percent_decoding_keeps_a_percent_before_other_letters() {
        assert_eq!(super::percent_decode("%aé.pdf"), "%aé.pdf");
        assert_eq!(super::percent_decode("50%é"), "50%é");
        assert_eq!(super::percent_decode("r%C3%A9sum%C3%A9"), "résumé");
        // only hex digits: "+1" is a number to from_str_radix, not an escape
        assert_eq!(super::percent_decode("%+1"), "%+1");
        assert_eq!(super::percent_decode("%-1x"), "%-1x");
    }

    #[test]
    fn plain_paths() {
        use std::path::PathBuf;
        assert_eq!(
            super::plain_path(PathBuf::from(r"\\?\C:\Users\a\AppData\Local\Brevduva")),
            PathBuf::from(r"C:\Users\a\AppData\Local\Brevduva")
        );
        assert_eq!(super::plain_path(PathBuf::from(r"\\?\UNC\server\share")), PathBuf::from(r"\\?\UNC\server\share"));
        assert_eq!(super::plain_path(PathBuf::from("/usr/lib/Brevduva")), PathBuf::from("/usr/lib/Brevduva"));
    }

    /// The right-click menu never starts or ends with a separator, nor shows two in a row, whatever the browser's items
    /// left behind (Linux and Windows).
    #[test]
    fn the_phone_layout_has_no_menu_bar() {
        use super::{has_menu_bar, PHONE_WIDTH};
        assert!(!has_menu_bar(360, 1.0));
        assert!(!has_menu_bar(560, 1.0));
        assert!(has_menu_bar(561, 1.0));
        // in points, not pixels: a Poco F1's 1080 pixels at 300 % and at 250 %
        assert!(!has_menu_bar(1080, 3.0));
        assert!(!has_menu_bar(1080, 2.5));
        assert!(has_menu_bar(1080, 1.0));
        // the page turns to its phone layout at the same width
        let page = include_str!("../../ui/src/phone.tsx");
        assert!(page.contains(&format!("PHONE = \"(max-width: {PHONE_WIDTH}px)\"")));
    }

    #[test]
    fn right_click_menus_lose_stray_separators() {
        use super::separators_to_drop as drop;
        let (s, i) = (true, false);
        assert_eq!(drop(&[]), Vec::<usize>::new());
        assert_eq!(drop(&[i, s, i]), Vec::<usize>::new());
        assert_eq!(drop(&[s, i, s, s, i, s]), [0, 3, 5]);
        assert_eq!(drop(&[s, s, i, i, s, s, s]), [0, 1, 4, 5, 6]);
        // the last one kept is the trailing separator, before ones already dropped: still in order
        assert_eq!(drop(&[i, s, s]), [1, 2]);
        assert_eq!(drop(&[s, s]), [0, 1]);
        assert_eq!(drop(&[s]), [0]);
    }

    /// Windows: the browser's items go (by WebView2's names), the page's editing and spelling items stay.
    #[test]
    fn only_the_browsers_own_right_click_items_go() {
        for name in ["back", "reload", "saveAs", "print", "inspectElement", "openLinkInNewWindow", "other"] {
            assert!(super::is_browser_item(name), "{name}");
        }
        for name in ["cut", "copy", "paste", "selectAll", "copyLinkLocation", "spellCheck", "Back", ""] {
            assert!(!super::is_browser_item(name), "{name}");
        }
    }

    /// Linux spells in the system's languages, named as Enchant wants them.
    #[test]
    fn spelling_languages_from_the_systems_names() {
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::spelling_languages(&names(&["sv_SE.UTF-8", "sv_SE", "sv", "C"])), ["sv_SE", "sv"]);
        assert_eq!(super::spelling_languages(&names(&["de_DE@euro", "en_GB.UTF-8"])), ["de_DE", "en_GB"]);
        assert_eq!(super::spelling_languages(&names(&["C", "POSIX"])), ["en_US"]);
        assert_eq!(super::spelling_languages(&[]), ["en_US"]);
    }

    /// Every item of the app's menus and the tray's own reaches what it says.
    #[test]
    fn menu_items_do_what_they_say() {
        use super::{menu_act, MenuAct};
        use serde_json::json;
        assert_eq!(menu_act(super::tray::OPEN), MenuAct::Show);
        assert_eq!(menu_act(super::tray::QUIT), MenuAct::Quit);
        assert_eq!(menu_act(super::tray::TOGGLE), MenuAct::ToggleTray);
        assert_eq!(menu_act(super::updater::ACTION), MenuAct::Update);
        assert_eq!(menu_act(super::updater::AUTO), MenuAct::Update);
        assert_eq!(menu_act("settings"), MenuAct::Page(json!({ "settings": true })));
        assert_eq!(menu_act(super::NEW_ITEM), MenuAct::Page(json!({ "new": true })));
        assert_eq!(menu_act("shortcuts"), MenuAct::Page(json!({ "help": true })));
        for view in ["mail", "calendar", "contacts", "tasks"] {
            assert_eq!(menu_act(&format!("view-{view}")), MenuAct::Page(json!({ "view": view })));
        }
        assert_eq!(menu_act("make-default"), MenuAct::MakeDefault);
        assert_eq!(menu_act("open-logs"), MenuAct::OpenLogs);
        assert_eq!(menu_act("show-data"), MenuAct::ShowData);
        assert_eq!(menu_act("github"), MenuAct::GitHub);
        assert_eq!(menu_act("reload"), MenuAct::Reload);
        assert_eq!(menu_act("devtools"), MenuAct::DevTools);
        // the tray's lines are picked before this; anything unknown does nothing
        assert_eq!(menu_act("mb:0"), MenuAct::Nothing);
        assert_eq!(menu_act(""), MenuAct::Nothing);
    }

    /// What a phone picks in Settings does what its menu item does, and the page can pick nothing else.
    #[test]
    fn settings_on_a_phone_picks_menu_items() {
        use super::{menu_act, page_choice, MenuAct};
        let act = |id: &str| page_choice(id).map(menu_act);
        assert_eq!(act("update"), Some(MenuAct::Update));
        assert_eq!(act("auto"), Some(MenuAct::Update));
        assert_ne!(page_choice("update"), page_choice("auto"));
        assert_eq!(act("tray"), Some(MenuAct::ToggleTray));
        assert_eq!(act("default"), Some(MenuAct::MakeDefault));
        assert_eq!(act("logs"), Some(MenuAct::OpenLogs));
        assert_eq!(act("data"), Some(MenuAct::ShowData));
        assert_eq!(act("reload"), Some(MenuAct::Reload));
        assert_eq!(act("github"), Some(MenuAct::GitHub));
        assert_eq!(act("quit"), Some(MenuAct::Quit));
        for other in ["", "devtools", "shortcuts", "make-default", "mb:0"] {
            assert_eq!(page_choice(other), None, "{other}");
        }
    }

    /// File → New follows the view the page shows (⌘N makes one of those).
    #[test]
    fn file_new_follows_the_view() {
        let label = |v: &str| super::new_label_for(super::view_number(v));
        assert_eq!(label("mail"), "New Message");
        assert_eq!(label("calendar"), "New Event");
        assert_eq!(label("contacts"), "New Contact");
        assert_eq!(label("tasks"), "New Task");
        assert_eq!(label("something new"), "New Message");
    }

    /// mailto: links become a new message as openMailto in src/main.ts: every address, the first subject and body.
    #[test]
    fn mailto_links_become_a_new_message() {
        use serde_json::json;
        let m = |s: &str| super::mailto(&tauri::Url::parse(s).unwrap());
        assert_eq!(m("mailto:a@example.com"), json!({ "compose": "a@example.com", "subject": "", "body": "" }));
        assert_eq!(
            m("mailto:a@example.com,%20b@example.com?to=c@example.com&Subject=Hi%20there&subject=no&BODY=Line%0Atwo"),
            json!({ "compose": "a@example.com, b@example.com, c@example.com", "subject": "Hi there", "body": "Line\ntwo" })
        );
        assert_eq!(
            m("mailto:?to=x@example.com&cc=y@example.com"),
            json!({ "compose": "x@example.com", "subject": "", "body": "" })
        );
        assert_eq!(m("mailto:j%C3%B6rg@example.com")["compose"], "jörg@example.com");
        // the same limits as Electron's
        let long = format!("mailto:a@example.com?subject={}", "x".repeat(2000));
        assert_eq!(m(&long)["subject"].as_str().unwrap().len(), 998);
    }

    /// The window keeps the app's own pages, and sends web and mail links to the system.
    #[test]
    fn where_links_go() {
        use super::{where_link_goes as goes, Going};
        let u = |s: &str| tauri::Url::parse(s).unwrap();
        let own = "brevduva://localhost";
        let is_own = |s: &str| super::on_origin(Some(own), &u(s));
        assert!(is_own("brevduva://localhost/") && is_own("brevduva://localhost/api/x"));
        assert!(!is_own("brevduva://localhost.evil/") && !super::on_origin(None, &u("brevduva://localhost/")));
        assert_eq!(goes(&u("brevduva://localhost/api/messages/1/raw"), true, true), Going::Save);
        assert_eq!(goes(&u("brevduva://localhost/api/messages/1/raw?inline=1"), true, true), Going::Stay);
        assert_eq!(goes(&u("brevduva://localhost/api/messages/1/raw"), true, false), Going::Stay);
        assert_eq!(goes(&u("brevduva://localhost/inbox"), true, true), Going::Stay);
        assert_eq!(goes(&u("about:blank"), false, true), Going::Stay);
        assert_eq!(goes(&u("http://tauri.localhost/x"), false, true), Going::Stay);
        assert_eq!(goes(&u("https://example.com/"), false, true), Going::Browser);
        assert_eq!(goes(&u("mailto:a@example.com"), false, true), Going::Compose);
        assert_eq!(goes(&u("file:///etc/passwd"), false, true), Going::Nowhere);
        assert_eq!(goes(&u("data:text/html,<p>hi</p>"), false, true), Going::Nowhere);
        assert!(super::may_download(true, &u("brevduva://localhost/api/x")));
        assert!(super::may_download(false, &u("blob:brevduva://localhost/1234")));
        assert!(!super::may_download(false, &u("https://example.com/file.exe")));
    }

    /// The window opens where it was, as big as it was, unless that's off every screen now or was too small.
    #[test]
    fn the_window_opens_where_it_was() {
        use super::{bounds_from, Bounds};
        use serde_json::json;
        let screen = [(0.0, 0.0, 1440.0, 900.0)];
        let b = bounds_from(&json!({ "x": 100, "y": 50, "width": 1000, "height": 700, "maximized": true }), &screen);
        assert_eq!(b, Bounds { position: Some((100.0, 50.0)), width: 1000.0, height: 700.0, maximized: true });
        // the screen it was on has gone
        assert_eq!(bounds_from(&json!({ "x": 2000, "y": 50 }), &screen).position, None);
        assert_eq!(
            bounds_from(&json!({ "x": 2000, "y": 50 }), &[screen[0], (1440.0, 0.0, 1920.0, 1080.0)]).position,
            Some((2000.0, 50.0))
        );
        // the title bar above the screen
        assert_eq!(bounds_from(&json!({ "x": 100, "y": -20 }), &screen).position, None);
        // as narrow as a phone's screen is a size of its own
        let phone = bounds_from(&json!({ "width": 432, "height": 824 }), &[(0.0, 0.0, 432.0, 898.0)]);
        assert_eq!((phone.width, phone.height), (432.0, 824.0));
        // too small, or nothing saved: the default size, no place
        assert_eq!(
            bounds_from(&json!({ "width": 300, "height": 200 }), &screen),
            Bounds { position: None, width: 1280.0, height: 820.0, maximized: false }
        );
        assert_eq!(
            bounds_from(&serde_json::Value::Null, &[]),
            Bounds { position: None, width: 1280.0, height: 820.0, maximized: false }
        );
    }

    /// A maximized window keeps the size it had before; otherwise its place and size now are noted.
    #[test]
    fn a_maximized_window_keeps_its_size_before() {
        use super::bounds_to_note as note;
        use serde_json::json;
        let before = json!({ "x": 10.0, "y": 20.0, "width": 900.0, "height": 600.0, "maximized": false });
        assert_eq!(
            note(before.clone(), false, Some((1.4, 2.6, 1000.2, 700.0))),
            json!({ "x": 1.0, "y": 3.0, "width": 1000.0, "height": 700.0, "maximized": false })
        );
        assert_eq!(
            note(before, true, Some((0.0, 0.0, 1440.0, 900.0))),
            json!({ "x": 10.0, "y": 20.0, "width": 900.0, "height": 600.0, "maximized": true })
        );
        assert_eq!(note(json!("junk"), true, None), json!({ "maximized": true }));
    }

    #[test]
    fn utc_now_looks_like_the_launchers() {
        let now = super::utc_now();
        assert_eq!(now.len(), 24, "{now}");
        assert!(now.starts_with("20") && now.ends_with('Z') && &now[10..11] == "T", "{now}");
    }
}
