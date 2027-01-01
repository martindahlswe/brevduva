//! The menu bar icon (a Mac) or the tray icon (Windows, Linux), and the dock badge: unread mail and the next meeting.
//! menubar.rs says what they show; this draws it:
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
    /// The core inside the app: its routes asked in-process, its events read directly.
    Core(Box<brevduva_tauri_adapter::Adapter>),
}

impl Service {
    /// A route's JSON (GET, or POST with no body).
    pub async fn json(&self, post: bool, path: &str) -> Option<Value> {
        match self {
            Service::Core(a) => {
                a.json(if post { tauri::http::Method::POST } else { tauri::http::Method::GET }, path).await
            }
        }
    }

    /// A route's JSON, POSTed with a JSON body (a notification's buttons).
    pub async fn post(&self, path: &str, body: &Value) -> Option<Value> {
        let bytes = serde_json::to_vec(body).ok()?;
        match self {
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

/// "Show in Menu Bar" was picked, in the menu or in Settings on a phone: the setting turns over, and the check mark with it.
pub fn toggle(app: &AppHandle) {
    let on = !wanted(app);
    crate::write_config(app, "menuBar", Value::Bool(on));
    // (picked in the page's Settings, the menu's check mark has not turned over by itself)
    for sub in app.menu().and_then(|m| m.items().ok()).unwrap_or_default() {
        if let Some(item) = sub.as_submenu().and_then(|s| s.get(TOGGLE)).and_then(|i| i.as_check_menuitem().cloned()) {
            let _ = item.set_checked(on);
        }
    }
    draw(app);
}

/// A line of the menu was picked: the page opens the event, joins the meeting, opens the Inbox…
pub fn picked(app: &AppHandle, id: &str) -> bool {
    let Some(index) = line_index(id) else { return false };
    let action = tray(app).actions.lock().unwrap().get(index).cloned();
    if let Some(action) = action {
        crate::show(app);
        let _ = app.emit_to(crate::MAIN, "brevduva:menubar-action", action);
    }
    true
}

/// The page's line a menu item id stands for ("mb:<index>"), or None for the app's own items.
fn line_index(id: &str) -> Option<usize> {
    id.strip_prefix(LINE).and_then(|i| i.parse::<usize>().ok())
}

/// The pictures in assets/tray, built into the binary so a bundled app doesn't need the repository.
macro_rules! pictures {
    ($($name:literal),* $(,)?) => {
        fn picture(name: &str) -> Option<Image<'static>> {
            let bytes: &'static [u8] = match name {
                $($name => include_bytes!(concat!("../../assets/tray/", $name)),)*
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
    picture(&icon_file(unread, cfg!(target_os = "macos"), cfg!(target_os = "linux")))
}

/// The icon's picture's file for `unread` (on a Mac, on Linux, or else on Windows).
fn icon_file(unread: u64, mac: bool, linux: bool) -> String {
    if mac {
        return "trayTemplate@2x.png".to_string();
    }
    // Linux trays take the picture at its size: the sharper one, which they scale to the panel
    let name = menubar::count_name(unread).map(|n| format!("tray-{n}")).unwrap_or_else(|| "tray".into());
    if linux {
        format!("{name}@2x.png")
    } else {
        format!("{name}.png")
    }
}

/// Windows: the taskbar overlay's picture for `unread` (None: no overlay).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn overlay_file(unread: u64) -> Option<String> {
    menubar::count_name(unread).map(|n| format!("overlay-{n}.png"))
}

/// What a Mac shows next to the icon: the title after a space, or nothing.
fn mac_title(title: &str) -> String {
    if title.is_empty() {
        String::new()
    } else {
        format!(" {title}")
    }
}

/// How long until the view is drawn again for a change at `at` (ms): a little after it, and at least every six hours.
fn redraw_in(at: i64, now: i64) -> u64 {
    ((at - now).max(0) as u64 + 250).min(6 * 3_600_000)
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
    let now = brevduva_time::now_ms();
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
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            } = event
                            {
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
                let _ = icon.set_title(Some(mac_title(&v.title)));
            } else {
                let _ = icon.set_icon(image(v.unread));
            }
            if cfg!(debug_assertions) {
                let lines: Vec<String> = v
                    .lines
                    .iter()
                    .map(|l| match l {
                        Line::Separator => "---".into(),
                        Line::Item { label, .. } => label.clone(),
                    })
                    .collect();
                eprintln!(
                    "[spike] tray: title {:?}, tooltip {:?}, at {:?}",
                    v.title,
                    v.tooltip,
                    icon.rect().ok().flatten()
                );
                eprintln!(
                    "[spike] tray menu: {}",
                    if from_page_state(&state) { lines.join(" | ") } else { "(the app's own items only)".into() }
                );
            }
        }
        Err(e) => eprintln!("[spike] could not make the tray menu: {e}"),
    }

    if let Some(at) = v.refresh_at {
        let wait = redraw_in(at, now);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            if tray(&app).generation.load(Ordering::SeqCst) == generation {
                draw(&app);
            }
        });
    }
}

fn from_page_state(state: &Option<menubar::State>) -> bool {
    state.is_some()
}

/// An item of the tray's menu.
#[derive(Debug, PartialEq)]
enum Entry {
    Separator,
    /// One of the page's lines: with an id ("mb:<index>") when it does something, else a heading (shown dimmed).
    Line {
        id: Option<String>,
        label: String,
    },
    Open,
    Quit,
}

/// The menu's items, and the actions of the page's lines by index: the page's lines once it has sent them (an older page
/// sends none: then the icon has the count and the app's items).
fn menu_entries(v: &menubar::View, from_page: bool) -> (Vec<Entry>, Vec<Action>) {
    let mut entries = Vec::new();
    let mut actions = Vec::new();
    if from_page {
        for line in &v.lines {
            match line {
                Line::Separator => entries.push(Entry::Separator),
                // (a menu item can't be bold here: "Join Meeting" is plain, unlike under Electron)
                Line::Item { label, action: Some(action), .. } => {
                    entries.push(Entry::Line { id: Some(format!("{LINE}{}", actions.len())), label: label.clone() });
                    actions.push(action.clone());
                }
                Line::Item { label, action: None, .. } => entries.push(Entry::Line { id: None, label: label.clone() }),
            }
        }
        entries.push(Entry::Separator);
    }
    entries.extend([Entry::Open, Entry::Separator, Entry::Quit]);
    (entries, actions)
}

fn build_menu(app: &AppHandle, v: &menubar::View, from_page: bool) -> tauri::Result<Menu<Wry>> {
    let (entries, actions) = menu_entries(v, from_page);
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for entry in entries {
        items.push(match entry {
            Entry::Separator => Box::new(PredefinedMenuItem::separator(app)?),
            Entry::Line { id: Some(id), label } => Box::new(MenuItem::with_id(app, id, label, true, None::<&str>)?),
            Entry::Line { id: None, label } => Box::new(MenuItem::new(app, label, false, None::<&str>)?),
            Entry::Open => {
                Box::new(MenuItem::with_id(app, OPEN, crate::lang::tr("Open Brevduva"), true, None::<&str>)?)
            }
            Entry::Quit => {
                Box::new(MenuItem::with_id(app, QUIT, crate::lang::tr("Quit Brevduva"), true, None::<&str>)?)
            }
        });
    }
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
        let img = overlay_file(unread).and_then(|f| picture(&f));
        let _ = w.set_overlay_icon(img);
    }
}

/// Reads the service's unread count now (soon after a poke, at most every 800 ms; and every minute).
async fn read_unread(app: &AppHandle) {
    let Some(service) = tray(app).service.lock().unwrap().clone() else { return };
    let got = service.json(false, "/api/desktop/unread").await.and_then(|v| v["unread"].as_u64());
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
    let poke = tray(app).poke.clone();
    // event reminders, at the turn of each minute
    tauri::async_runtime::spawn(crate::notify::remind(app.clone()));

    // the reader: waits for a poke, lets a burst of events settle, reads the count
    {
        let (app, poke) = (app.clone(), poke.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                poke.notified().await;
                tokio::time::sleep(Duration::from_millis(800)).await;
                read_unread(&app).await;
                // and the notifications for new mail, with the count
                let service = tray(&app).service.lock().unwrap().clone();
                if let Some(service) = service {
                    crate::notify::check(&app, &service).await;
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
    let Service::Core(a) = service;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menubar::View;

    /// Every picture the icon and the taskbar overlay may ask for is built in, and decodes.
    #[test]
    fn every_count_has_its_picture() {
        for unread in [0, 1, 5, 9, 10, 250] {
            for (mac, linux) in [(true, false), (false, true), (false, false)] {
                let file = icon_file(unread, mac, linux);
                assert!(picture(&file).is_some(), "{file}");
            }
            if let Some(file) = overlay_file(unread) {
                assert!(picture(&file).is_some(), "{file}");
            }
        }
        assert!(picture("nothing.png").is_none());
    }

    /// A Mac shows the template picture (the count is written beside it); Linux the sharper one; Windows the plain one.
    #[test]
    fn which_picture_for_which_count() {
        assert_eq!(icon_file(0, true, false), "trayTemplate@2x.png");
        assert_eq!(icon_file(12, true, false), "trayTemplate@2x.png");
        assert_eq!(icon_file(0, false, true), "tray@2x.png");
        assert_eq!(icon_file(3, false, true), "tray-3@2x.png");
        assert_eq!(icon_file(10, false, true), "tray-9plus@2x.png");
        assert_eq!(icon_file(0, false, false), "tray.png");
        assert_eq!(icon_file(9, false, false), "tray-9.png");
        assert_eq!(icon_file(1000, false, false), "tray-9plus.png");
        assert_eq!(overlay_file(0), None);
        assert_eq!(overlay_file(7).as_deref(), Some("overlay-7.png"));
        assert_eq!(overlay_file(99).as_deref(), Some("overlay-9plus.png"));
    }

    #[test]
    fn the_page_lines_ids() {
        assert_eq!(line_index("mb:0"), Some(0));
        assert_eq!(line_index("mb:12"), Some(12));
        assert_eq!(line_index("mb:x"), None);
        assert_eq!(line_index(OPEN), None);
        assert_eq!(line_index("settings"), None);
    }

    #[test]
    fn mac_title_and_redraw_timing() {
        assert_eq!(mac_title(""), "");
        assert_eq!(mac_title("4 · Standup in 12 min"), " 4 · Standup in 12 min");
        assert_eq!(redraw_in(10_000, 4_000), 6_250);
        // already due: at once (a little after)
        assert_eq!(redraw_in(1_000, 4_000), 250);
        // far off: looked at again in six hours
        assert_eq!(redraw_in(i64::MAX / 2, 0), 6 * 3_600_000);
    }

    fn view(lines: Vec<Line>) -> View {
        View { title: String::new(), tooltip: String::new(), unread: 0, lines, refresh_at: None }
    }

    /// The page's lines with an action get ids by index into the actions, headings none; the app's own items close it.
    #[test]
    fn the_menu_has_the_pages_lines_then_the_apps_own() {
        let item = |label: &str, action: Option<Action>| Line::Item { label: label.into(), action, bold: false };
        let v = view(vec![
            item("Mail", None),
            item("Work: 4 unread", Some(Action::Inbox { account_id: "a1".into() })),
            Line::Separator,
            item("Standup in 12 min", Some(Action::Event { id: "e1".into() })),
            item("Join Meeting", Some(Action::Join { id: "e1".into() })),
        ]);
        let (entries, actions) = menu_entries(&v, true);
        let line = |id: Option<&str>, label: &str| Entry::Line { id: id.map(str::to_string), label: label.into() };
        assert_eq!(
            entries,
            [
                line(None, "Mail"),
                line(Some("mb:0"), "Work: 4 unread"),
                Entry::Separator,
                line(Some("mb:1"), "Standup in 12 min"),
                line(Some("mb:2"), "Join Meeting"),
                Entry::Separator,
                Entry::Open,
                Entry::Separator,
                Entry::Quit,
            ]
        );
        assert_eq!(
            actions,
            [
                Action::Inbox { account_id: "a1".into() },
                Action::Event { id: "e1".into() },
                Action::Join { id: "e1".into() }
            ]
        );
        // each id leads back to its action
        for (i, a) in actions.iter().enumerate() {
            assert_eq!(actions.get(line_index(&format!("mb:{i}")).unwrap()), Some(a));
        }
        // before the page has said anything: only the app's own items
        let (entries, actions) = menu_entries(&v, false);
        assert_eq!(entries, [Entry::Open, Entry::Separator, Entry::Quit]);
        assert!(actions.is_empty());
    }
}
