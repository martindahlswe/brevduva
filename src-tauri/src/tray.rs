//! The menu bar icon (a Mac) or the tray icon (Windows, Linux), and the dock badge: unread mail and the next meeting.
//! menubar.rs says what they show; this draws it, as refreshTray() and refresh() in src/main.ts do:
//!  - the page sends what it knows (each Inbox's unread count, the meetings until the end of tomorrow) with
//!    window.brevduvaDesktop.setMenuBar;
//!  - the service's own unread count comes from /api/desktop/unread, read every minute and whenever the service's event
//!    stream says something changed, so the icon is right before the page has said anything;
//!  - the view is drawn again by itself when it changes (a minute of a countdown, a meeting starting, midnight).

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use serde_json::Value;
use tauri::{
    image::Image,
    menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Wry,
};
use tokio::sync::Notify;

use crate::menubar::{self, Action, Line};

const TRAY: &str = "main";
/// Menu item ids for the page's lines: "mb:<index into Tray::actions>".
const LINE: &str = "mb:";
pub const OPEN: &str = "tray-open";
pub const QUIT: &str = "tray-quit";
pub const TOGGLE: &str = "menubar-toggle";

/// Where the tray's state lives (in Shared).
#[derive(Default)]
pub struct Tray {
    /// What the page last sent (None before it has said anything, or from a page that doesn't).
    state: Mutex<Option<menubar::State>>,
    /// The service's own unread count.
    unread: Mutex<Option<u64>>,
    /// The actions of the menu as it is drawn, by line id.
    actions: Mutex<Vec<Action>>,
    /// Bumped at each draw: a timer set for an older draw does nothing.
    generation: AtomicU64,
    /// The mail service, once it's up.
    service: Mutex<Option<Service>>,
    /// Wakes the unread-count reader.
    poke: Arc<Notify>,
}

/// The mail service, as the tray and the notifications reach it.
#[derive(Clone)]
pub enum Service {
    /// 0.12's launcher (BREVDUVA_BACKEND=node): NCMail's service on loopback, with the app's token.
    Http { origin: String, token: String },
    /// The core inside the app: its routes asked in-process, its events read directly.
    Core(Box<brevduva_tauri_adapter::Adapter>),
}

impl Service {
    /// A route's JSON (GET, or POST with no body).
    pub async fn json(&self, client: &reqwest::Client, post: bool, path: &str) -> Option<Value> {
        match self {
            Service::Http { origin, token } => {
                let url = format!("{origin}{path}");
                let req = if post { client.post(url) } else { client.get(url) };
                let r = req.header("x-brevduva-desktop", token).send().await.ok()?.error_for_status().ok()?;
                serde_json::from_slice(&r.bytes().await.ok()?).ok()
            }
            Service::Core(a) => a.json(if post { tauri::http::Method::POST } else { tauri::http::Method::GET }, path).await,
        }
    }

    /// A route's JSON, POSTed with a JSON body (a notification's buttons).
    pub async fn post(&self, client: &reqwest::Client, path: &str, body: &Value) -> Option<Value> {
        let bytes = serde_json::to_vec(body).ok()?;
        match self {
            Service::Http { origin, token } => {
                let r = client
                    .post(format!("{origin}{path}"))
                    .header("x-brevduva-desktop", token)
                    .header("content-type", "application/json")
                    .body(bytes)
                    .send()
                    .await
                    .ok()?
                    .error_for_status()
                    .ok()?;
                serde_json::from_slice(&r.bytes().await.ok()?).ok()
            }
            Service::Core(a) => {
                let req = tauri::http::Request::builder()
                    .method(tauri::http::Method::POST)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(bytes)
                    .ok()?;
                let res = a.answer(req).await;
                if !res.status().is_success() {
                    eprintln!("[spike] {path}: {} {}", res.status(), String::from_utf8_lossy(res.body()));
                    return None;
                }
                serde_json::from_slice(res.body()).ok()
            }
        }
    }
}

/// The mail service, once it's up.
pub fn service(app: &AppHandle) -> Option<Service> {
    tray(app).service.lock().unwrap().clone()
}

fn tray(app: &AppHandle) -> &Tray {
    &app.state::<crate::Shared>().inner().tray
}

/// The page sent what it knows (only the main window's page is listened to).
pub fn set_state(app: &AppHandle, raw: &Value) {
    let next = if raw.is_null() { None } else { menubar::parse(raw) };
    {
        let mut state = tray(app).state.lock().unwrap();
        if *state == next {
            return;
        }
        *state = next;
    }
    draw(app);
}

/// The menu bar icon is wanted (config.json "menuBar", on unless switched off).
pub fn wanted(app: &AppHandle) -> bool {
    crate::read_config(app)["menuBar"] != Value::Bool(false)
}

/// "Show in Menu Bar" was picked: the check mark has already turned over, the setting follows it.
pub fn toggle(app: &AppHandle) {
    crate::write_config(app, "menuBar", Value::Bool(!wanted(app)));
    draw(app);
}

/// A line of the menu was picked: the page opens the event, joins the meeting, opens the Inbox…
pub fn picked(app: &AppHandle, id: &str) -> bool {
    let Some(index) = id.strip_prefix(LINE).and_then(|i| i.parse::<usize>().ok()) else { return false };
    let action = tray(app).actions.lock().unwrap().get(index).cloned();
    if let Some(action) = action {
        crate::show(app);
        let _ = app.emit_to(crate::MAIN, "brevduva:menubar-action", action);
    }
    true
}

/// The pictures Electron uses (build/tray), built into the binary so a bundled app doesn't need the repository.
macro_rules! pictures {
    ($($name:literal),* $(,)?) => {
        fn picture(name: &str) -> Option<Image<'static>> {
            let bytes: &'static [u8] = match name {
                $($name => include_bytes!(concat!("../../build/tray/", $name)),)*
                _ => return None,
            };
            Image::from_bytes(bytes).map_err(|e| eprintln!("[spike] tray picture {name}: {e}")).ok()
        }
    };
}
pictures!(
    "overlay-1.png",
    "overlay-1@2x.png",
    "overlay-2.png",
    "overlay-2@2x.png",
    "overlay-3.png",
    "overlay-3@2x.png",
    "overlay-4.png",
    "overlay-4@2x.png",
    "overlay-5.png",
    "overlay-5@2x.png",
    "overlay-6.png",
    "overlay-6@2x.png",
    "overlay-7.png",
    "overlay-7@2x.png",
    "overlay-8.png",
    "overlay-8@2x.png",
    "overlay-9.png",
    "overlay-9@2x.png",
    "overlay-9plus.png",
    "overlay-9plus@2x.png",
    "tray-1.png",
    "tray-1@2x.png",
    "tray-2.png",
    "tray-2@2x.png",
    "tray-3.png",
    "tray-3@2x.png",
    "tray-4.png",
    "tray-4@2x.png",
    "tray-5.png",
    "tray-5@2x.png",
    "tray-6.png",
    "tray-6@2x.png",
    "tray-7.png",
    "tray-7@2x.png",
    "tray-8.png",
    "tray-8@2x.png",
    "tray-9.png",
    "tray-9@2x.png",
    "tray-9plus.png",
    "tray-9plus@2x.png",
    "tray.png",
    "tray@2x.png",
    "trayTemplate.png",
    "trayTemplate@2x.png",
);

/// The icon's picture: on a Mac the template image (the count is written next to it), elsewhere the icon with the
/// count on it.
fn image(unread: u64) -> Option<Image<'static>> {
    let file = if cfg!(target_os = "macos") {
        "trayTemplate@2x.png".to_string()
    } else {
        // Linux trays take the picture at its size: the sharper one, which they scale to the panel
        let name = menubar::count_name(unread).map(|n| format!("tray-{n}")).unwrap_or_else(|| "tray".into());
        if cfg!(target_os = "linux") { format!("{name}@2x.png") } else { format!("{name}.png") }
    };
    picture(&file)
}

/// Draws the icon and its menu as things are now, and sets a timer for when they change by themselves.
pub fn draw(app: &AppHandle) {
    let t = tray(app);
    let generation = t.generation.fetch_add(1, Ordering::SeqCst) + 1;
    if !wanted(app) || t.service.lock().unwrap().is_none() {
        let _ = app.remove_tray_by_id(TRAY);
        return;
    }
    let state = t.state.lock().unwrap().clone();
    let unread = *t.unread.lock().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let v = menubar::view(state.as_ref(), now, &menubar::clock, unread);

    match build_menu(app, &v, state.is_some()) {
        Ok(menu) => {
            let icon = match app.tray_by_id(TRAY) {
                Some(icon) => icon,
                None => {
                    let mac = cfg!(target_os = "macos");
                    let mut builder = TrayIconBuilder::with_id(TRAY).show_menu_on_left_click(mac);
                    if let Some(img) = image(v.unread) {
                        // on a Mac a template image, drawn in the menu bar's own colours (light, dark, tinted)
                        builder = builder.icon_templated(img);
                    }
                    let built = builder
                        .on_tray_icon_event(|icon, event| {
                            // Windows and Linux: a click opens the window, the menu is on the right button
                            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                                if !cfg!(target_os = "macos") {
                                    crate::show(icon.app_handle());
                                }
                            }
                        })
                        .build(app);
                    match built {
                        Ok(icon) => icon,
                        Err(e) => return eprintln!("[spike] could not make the tray icon: {e}"),
                    }
                }
            };
            let _ = icon.set_menu(Some(menu));
            let _ = icon.set_tooltip(Some(&v.tooltip));
            if cfg!(target_os = "macos") {
                let _ = icon.set_title(Some(if v.title.is_empty() { String::new() } else { format!(" {}", v.title) }));
            } else {
                let _ = icon.set_icon(image(v.unread));
            }
            if cfg!(debug_assertions) {
                let lines: Vec<String> = v.lines.iter().map(|l| match l {
                    Line::Separator => "---".into(),
                    Line::Item { label, .. } => label.clone(),
                }).collect();
                eprintln!("[spike] tray: title {:?}, tooltip {:?}, at {:?}", v.title, v.tooltip, icon.rect().ok().flatten());
                eprintln!("[spike] tray menu: {}", if from_page_state(&state) { lines.join(" | ") } else { "(the app's own items only)".into() });
            }
        }
        Err(e) => eprintln!("[spike] could not make the tray menu: {e}"),
    }

    if let Some(at) = v.refresh_at {
        let wait = (at - now).max(0) as u64 + 250;
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(wait.min(6 * 3_600_000))).await;
            if tray(&app).generation.load(Ordering::SeqCst) == generation {
                draw(&app);
            }
        });
    }
}

fn from_page_state(state: &Option<menubar::State>) -> bool {
    state.is_some()
}

/// The page's lines once it has sent them (an older page sends none: then the icon has the count and the app's items).
fn build_menu(app: &AppHandle, v: &menubar::View, from_page: bool) -> tauri::Result<Menu<Wry>> {
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    let mut actions = Vec::new();
    if from_page {
        for line in &v.lines {
            match line {
                Line::Separator => items.push(Box::new(PredefinedMenuItem::separator(app)?)),
                // (a menu item can't be bold here: "Join Meeting" is plain, unlike under Electron)
                Line::Item { label, action: Some(action), .. } => {
                    items.push(Box::new(MenuItem::with_id(app, format!("{LINE}{}", actions.len()), label, true, None::<&str>)?));
                    actions.push(action.clone());
                }
                Line::Item { label, action: None, .. } => items.push(Box::new(MenuItem::new(app, label, false, None::<&str>)?)),
            }
        }
        items.push(Box::new(PredefinedMenuItem::separator(app)?));
    }
    items.push(Box::new(MenuItem::with_id(app, OPEN, format!("Open {}", crate::APP_NAME), true, None::<&str>)?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(app, QUIT, format!("Quit {}", crate::APP_NAME), true, None::<&str>)?));
    *tray(app).actions.lock().unwrap() = actions;
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|i| i.as_ref()).collect();
    Menu::with_items(app, &refs)
}

/// The dock badge (macOS, some Linux docks) and the taskbar overlay (Windows): the unread count.
fn badge(app: &AppHandle, unread: u64) {
    let Some(w) = app.get_webview_window(crate::MAIN) else { return };
    #[cfg(not(target_os = "windows"))]
    let _ = w.set_badge_count(if unread > 0 { Some(unread as i64) } else { None });
    #[cfg(target_os = "windows")]
    {
        let img = menubar::count_name(unread)
            .and_then(|n| picture(&format!("overlay-{n}.png")));
        let _ = w.set_overlay_icon(img);
    }
}

/// Reads the service's unread count now (soon after a poke, at most every 800 ms; and every minute).
async fn read_unread(app: &AppHandle, client: &reqwest::Client) {
    let Some(service) = tray(app).service.lock().unwrap().clone() else { return };
    let got = service.json(client, false, "/api/desktop/unread").await.and_then(|v| v["unread"].as_u64());
    let Some(n) = got else { return };
    badge(app, n);
    let changed = tray(app).unread.lock().unwrap().replace(n) != Some(n);
    if changed {
        if cfg!(debug_assertions) {
            eprintln!("[spike] unread in the inboxes: {n}");
        }
        draw(app);
    }
}

/// Once the service is up: the icon appears, and the unread count follows the service's event stream (the same one
/// the page uses), with a reading every minute in case the stream drops.
pub fn start(app: &AppHandle, service: Service) {
    *tray(app).service.lock().unwrap() = Some(service.clone());
    draw(app);
    let client = reqwest::Client::new();
    let poke = tray(app).poke.clone();
    // event reminders, at the turn of each minute
    tauri::async_runtime::spawn(crate::notify::remind(app.clone(), client.clone()));

    // the reader: waits for a poke, lets a burst of events settle, reads the count
    {
        let (app, client, poke) = (app.clone(), client.clone(), poke.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                poke.notified().await;
                tokio::time::sleep(Duration::from_millis(800)).await;
                read_unread(&app, &client).await;
                // and the notifications for new mail, as refresh() in src/main.ts does with the count
                let service = tray(&app).service.lock().unwrap().clone();
                if let Some(service) = service {
                    crate::notify::check(&app, &client, &service).await;
                }
            }
        });
    }
    // every minute
    {
        let poke = poke.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                poke.notify_one();
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
    }
    // the event stream: any event may have changed the count; reconnects when the stream drops
    let (origin, token) = match service {
        Service::Core(a) => {
            let mut rx = a.core().events();
            tauri::async_runtime::spawn(async move {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    match rx.recv().await {
                        Ok(_) | Err(RecvError::Lagged(_)) => poke.notify_one(),
                        Err(RecvError::Closed) => return,
                    }
                }
            });
            return;
        }
        Service::Http { origin, token } => (origin, token),
    };
    tauri::async_runtime::spawn(async move {
        use futures_util::StreamExt;
        loop {
            let res = client
                .get(format!("{origin}/api/events"))
                .header("x-brevduva-desktop", &token)
                .header("accept", "text/event-stream")
                .send()
                .await;
            if let Ok(r) = res.and_then(|r| r.error_for_status()) {
                let mut body = r.bytes_stream();
                while let Some(Ok(chunk)) = body.next().await {
                    if chunk.windows(5).any(|w| w == b"data:") {
                        poke.notify_one();
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}
