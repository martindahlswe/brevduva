//! Updates, from 0.12 on, through Tauri's updater plugin: each GitHub release carries a `latest.json` that names this
//! system's package and its signature, made with the release key (the public half is built in: BREVDUVA_UPDATER_PUBKEY,
//! from src-tauri/updater.pub, see stage.mjs). As src/updater.ts did under Electron:
//!   1. a minute after starting and every six hours (unless "Check for Updates Automatically" is off), or from the menu,
//!      ask for the latest release;
//!   2. when it is newer, download it (the plugin checks its signature, and that the signature is for that version);
//!   3. install it when the app quits, after the service and the database have stopped, or now with "Restart now".
//!
//! A copy that can't replace itself (a Mac app run from the disk image or Downloads, a folder it can't write to) only
//! says there is a new version and links to it. The user is told by the notice inside the window (notice.js, drawn by
//! src-tauri/notice/view.ts as under Electron), a notification while the window isn't in front, and dialogs only when Check
//! for Updates finds nothing or fails.
//!
//! Linux releases come as a .deb and an .rpm, each under its own key in latest.json (`linux-x86_64-deb`, `-rpm`, and
//! `linux-aarch64-deb` for 64-bit ARM, which has no .rpm; Nix builds from the x86-64 .deb). The last AppImage (1.3.4)
//! offers those as a download and installs nothing; older AppImages find no entry for themselves, so their check fails.
//! latest.json must never have a bare `linux-<arch>` entry: an old AppImage falls back to it and would write the package
//! it names over itself (release.yml checks it hasn't).
//!
//! Electron's Brevduva (0.11) updates to 0.12 with its own updater, from release files it understands (stage.mjs
//! --release makes them); this one takes over from there.

use std::{
    collections::HashSet,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};

use serde_json::{json, Value};
use tauri::{
    menu::{CheckMenuItem, MenuItem},
    AppHandle, Emitter, Manager, Runtime,
};
use tauri_plugin_updater::{Update, UpdaterExt};

const REPO: &str = "martindahlswe/brevduva";
/// `latest` skips drafts and pre-releases, as GitHub's API did for the Electron updater (src-tauri/notice/electron-update.ts).
const ENDPOINT: &str = "https://github.com/martindahlswe/brevduva/releases/latest/download/latest.json";
/// The release key's public half, given to the build (stage.mjs reads it from src-tauri/updater.pub). Without one this
/// build updates nothing.
pub const PUBKEY: Option<&str> = option_env!("BREVDUVA_UPDATER_PUBKEY");
const CHANGELOG: &str = include_str!("../../CHANGELOG.md");
const FIRST_CHECK: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// The menu items' ids (main.rs on_menu sends their clicks here).
pub const ACTION: &str = "update-action";
pub const AUTO: &str = "update-auto";
/// The notification's id (notify.rs sends its click here).
pub const NOTIFICATION: &str = "brevduva-update";

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Busy(String),
    /// Newer, but this copy can't install it: the user downloads it.
    Available {
        version: String,
    },
    /// Downloaded and checked: installed when the app quits.
    Ready {
        version: String,
        update: Box<Update>,
        bytes: Vec<u8>,
    },
}

/// The state, without the update itself: what the menu, the notice and the notification follow.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pending<'a> {
    Idle,
    Busy(&'a str),
    Available(&'a str),
    Ready(&'a str),
}

impl State {
    fn pending(&self) -> Pending<'_> {
        match self {
            State::Idle => Pending::Idle,
            State::Busy(what) => Pending::Busy(what),
            State::Available { version } => Pending::Available(version),
            State::Ready { version, .. } => Pending::Ready(version),
        }
    }
}

/// What lives as long as the app (managed by main.rs).
#[derive(Default)]
pub struct Updates {
    state: Mutex<State>,
    /// The first start after an update: its version and a few lines of what changed, until the note is closed.
    updated: Mutex<Option<(String, Vec<String>)>>,
    /// Notices put off with Later or Close, by key, until the notice changes.
    dismissed: Mutex<HashSet<String>>,
    relaunch: AtomicBool,
    installed: AtomicBool,
    /// The newest version this copy said was available but couldn't install (once is enough: a check every six hours
    /// would say it again).
    announced: Mutex<Option<String>>,
    items: Mutex<Option<(MenuItem<tauri::Wry>, CheckMenuItem<tauri::Wry>)>>,
}

// ---- versions and release notes (src-tauri/notice/: electron-update.ts, state.ts, view.ts) ----

/// "v1.2.3" → (1, 2, 3); None for anything else (pre-release versions are never offered).
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.');
    let n = |s: Option<&str>| {
        s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse().ok())
    };
    let r = (n(it.next())?, n(it.next())?, n(it.next())?);
    it.next().is_none().then_some(r)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

/// The section of CHANGELOG.md for a version, without its heading ("" when there is none).
fn changelog_section(changelog: &str, version: &str) -> String {
    let lines: Vec<&str> = changelog.lines().collect();
    let Some(start) = lines.iter().position(|l| l.starts_with(&format!("## [{version}]"))) else {
        return String::new();
    };
    let end = lines.iter().skip(start + 1).position(|l| l.starts_with("## ")).map_or(lines.len(), |i| start + 1 + i);
    lines[start + 1..end].join("\n").trim().to_string()
}

/// The first few changes of a changelog section, as plain text: one line each, cut at a word when long.
fn highlights(section: &str, max: usize, width: usize) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for line in section.lines() {
        if let Some(rest) = line.strip_prefix("- ") {
            items.push(rest.to_string());
        } else if line.starts_with(char::is_whitespace) && !line.trim().is_empty() {
            if let Some(last) = items.last_mut() {
                last.push(' ');
                last.push_str(line.trim());
            }
        }
    }
    items
        .into_iter()
        .take(max)
        .map(|t| {
            let plain = plain_text(&t);
            if plain.chars().count() <= width {
                return plain;
            }
            let cut: String = plain.chars().take(width - 1).collect();
            let at = cut.rfind(' ').filter(|&i| i > width / 2).unwrap_or(cut.len());
            format!("{}…", cut[..at].trim_end_matches(|c: char| c.is_whitespace() || ",;:.(-".contains(c)))
        })
        .collect()
}

/// Markdown links become their text, emphasis and code marks go, and runs of space become one.
fn plain_text(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| after[close..].find(')').map(|end| (close, close + end))) {
            Some((close, end)) => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..close]);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace("__", "").replace('`', "").split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- the app's side ----

fn current_version<R: Runtime>(app: &AppHandle<R>) -> String {
    app.package_info().version.to_string()
}

/// Called once at start: notes the first start after an update (as src/main.ts), remembers this version, and starts the
/// checks.
pub fn start(app: &AppHandle) {
    let current = current_version(app);
    let config = crate::read_config(app);
    if let Some((previous, lines)) = just_updated(&current, &config, CHANGELOG) {
        *app.state::<Updates>().updated.lock().unwrap() = Some((current.clone(), lines));
        crate::log(&format!(
            "updated from {} to {current}",
            if previous == "0.0.0" { "an earlier version" } else { &previous }
        ));
    }
    if config["lastVersion"].as_str() != Some(&current) {
        crate::write_config(app, "lastVersion", json!(current));
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // (BREVDUVA_UPDATE_DELAY, in seconds, for checks of the updater)
        let first = first_check(std::env::var("BREVDUVA_UPDATE_DELAY").ok().as_deref());
        tokio::time::sleep(first).await;
        loop {
            if auto(&app) {
                check(app.clone(), false).await;
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// The first start of a newer version than the one that ran before (config.json): the version before, and a few lines of
/// what changed (this version's section of the changelog, or the changelog's first lines when it has none).
fn just_updated(current: &str, config: &Value, changelog: &str) -> Option<(String, Vec<String>)> {
    // remembered since 0.9.1; before that, a saved port means an earlier version ran (src-tauri/notice/state.ts previousVersion)
    let previous =
        config["lastVersion"].as_str().map(str::to_string).or_else(|| config["port"].is_u64().then(|| "0.0.0".into()));
    let previous = previous.filter(|p| is_newer(current, p))?;
    let section = changelog_section(changelog, current);
    Some((previous, highlights(if section.is_empty() { changelog } else { &section }, 3, 110)))
}

/// When the first check is made: a minute after starting, or after BREVDUVA_UPDATE_DELAY seconds (checks of the updater).
fn first_check(delay: Option<&str>) -> Duration {
    delay.and_then(|s| s.parse().ok()).map_or(FIRST_CHECK, Duration::from_secs)
}

fn auto(app: &AppHandle) -> bool {
    crate::read_config(app)["autoUpdate"] != false
}

/// Where to ask: the release, or a test server (BREVDUVA_UPDATE_ENDPOINT; the package must still carry the release
/// key's signature).
fn endpoint() -> Option<String> {
    std::env::var("BREVDUVA_UPDATE_ENDPOINT").ok().filter(|s| !s.is_empty())
}

/// Why this copy can't replace itself, if it can't.
fn cannot_install() -> Option<String> {
    if PUBKEY.is_none() {
        return Some("this build has no update key".into());
    }
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    return mac_app_problem(&exe, &writable);
    #[cfg(target_os = "linux")]
    return nix_problem(&exe);
    #[allow(unreachable_code)]
    {
        let _ = exe;
        None
    }
}

/// macOS: why the app `exe` runs from can't replace itself (None also when it isn't in an app bundle).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_app_problem(exe: &Path, writable: &dyn Fn(&Path) -> bool) -> Option<String> {
    let app = exe.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app"))?;
    let s = app.to_string_lossy();
    // started from the disk image or the Downloads folder without being moved: macOS runs a read-only copy
    if s.contains("/AppTranslocation/") || s.starts_with("/Volumes/") {
        return Some("move Brevduva to the Applications folder to get updates".into());
    }
    app.parent().filter(|d| !writable(d)).map(|d| format!("cannot write to {}", d.display()))
}

/// Linux: installed with Nix (flake.nix), the store is read-only, and Nix updates it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn nix_problem(exe: &Path) -> Option<String> {
    exe.starts_with("/nix/store").then(|| "installed with Nix: update it with Nix".into())
}

#[allow(dead_code)]
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".brevduva-update-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

fn set(app: &AppHandle, s: State) {
    *app.state::<Updates>().state.lock().unwrap() = s;
    refresh_menu(app);
    push_notice(app);
}

/// Asks for the latest release, and downloads it when it is newer and this copy can install it. `manual`: from the
/// menu, which says what happened even when there is nothing new.
pub async fn check(app: AppHandle, manual: bool) {
    {
        let state = app.state::<Updates>();
        let s = state.state.lock().unwrap();
        match &*s {
            State::Busy(_) => return,
            State::Ready { .. } => {
                drop(s);
                if manual {
                    reveal(&app);
                }
                return;
            }
            _ => {}
        }
    }
    let url = endpoint().unwrap_or_else(|| ENDPOINT.into());
    if let Some((title, text)) =
        not_updating(crate::bundled(&app).is_some(), app.config().identifier.ends_with(".test"), endpoint().is_some())
    {
        if manual {
            dialog(&app, false, crate::lang::tr(title), crate::lang::tr(text));
        }
        return;
    }
    set(&app, State::Busy(crate::lang::tr("Checking for Updates…").into()));
    let current = current_version(&app);
    let found = async {
        let updater = app
            .updater_builder()
            .endpoints(vec![url.parse().map_err(|e| format!("{e}"))?])
            .map_err(|e| e.to_string())?
            .build()
            .map_err(|e| e.to_string())?;
        updater.check().await.map_err(|e| e.to_string())
    }
    .await;
    let update = match found {
        Err(e) => {
            crate::log(&format!("update check failed: {e}"));
            set(&app, State::Idle);
            if manual {
                dialog(&app, true, crate::lang::tr("Could not check for updates."), &e);
            }
            return;
        }
        Ok(None) => {
            crate::log(&format!("update check: {current} is the latest"));
            set(&app, State::Idle);
            if manual {
                dialog(
                    &app,
                    false,
                    crate::lang::tr("Brevduva is up to date."),
                    &crate::lang::trf("You have version {0}, the latest.", &[&current.to_string()]),
                );
            }
            return;
        }
        Ok(Some(u)) => u,
    };
    let version = update.version.clone();
    if let Some(why) = cannot_install() {
        crate::log(&format!("update check: {version} is newer than {current}, and this copy cannot install it: {why}"));
        set(&app, State::Available { version: version.clone() });
        let tell = announce(&mut app.state::<Updates>().announced.lock().unwrap(), &version);
        if manual {
            reveal(&app)
        } else if tell {
            notify(
                &app,
                &crate::lang::trf("Brevduva {0} is available", &[&version]),
                crate::lang::tr("Click to download it."),
            )
        }
        return;
    }
    crate::log(&format!("update check: {version} is newer than {current}: downloading"));
    set(&app, State::Busy(crate::lang::trf("Downloading Brevduva {0}…", &[&version])));
    match update.download(|_, _| {}, || {}).await {
        Ok(bytes) => {
            crate::log(&format!("update: downloaded and checked {version} ({} bytes)", bytes.len()));
            set(&app, State::Ready { version: version.clone(), update: Box::new(update), bytes });
            if manual {
                reveal(&app)
            } else {
                notify(
                    &app,
                    &crate::lang::trf("Brevduva {0} is ready", &[&version]),
                    crate::lang::tr("It is installed when you quit. Click to restart now."),
                )
            }
        }
        Err(e) => {
            crate::log(&format!("update: the download of {version} failed: {e}"));
            set(&app, State::Idle);
            if manual {
                dialog(&app, true, crate::lang::tr("Could not download the update."), &e.to_string());
            }
        }
    }
}

/// Whether to say that `version` is available, given the newest one said so far (noted): only a version newer than that.
fn announce(announced: &mut Option<String>, version: &str) -> bool {
    if announced.as_deref().is_some_and(|a| !is_newer(version, a)) {
        return false;
    }
    *announced = Some(version.to_string());
    true
}

/// Why this build doesn't check for updates (what the menu's check says), unless it's pointed at a test server: a
/// development build (not bundled), and the test app (stage.mjs --bundle), which would otherwise replace itself with the
/// published release.
fn not_updating(bundled: bool, test_app: bool, test_server: bool) -> Option<(&'static str, &'static str)> {
    if test_server {
        None
    } else if !bundled {
        Some((
            "Development builds do not update.",
            "Build from the latest source instead, or set BREVDUVA_UPDATE_ENDPOINT to try the checking.",
        ))
    } else if test_app {
        Some(("Test builds do not update.", "Build a new test app from the source instead."))
    } else {
        None
    }
}

/// Restarts into the downloaded version (Restart now, the menu, the notification).
pub fn restart_now(app: &AppHandle) {
    app.state::<Updates>().relaunch.store(true, Ordering::SeqCst);
    app.exit(0);
}

/// Called while quitting, after the service and the database have stopped: installs a downloaded version. With Restart
/// now the new version starts once it is in place.
pub fn install_on_quit(app: &AppHandle) {
    let updates = app.state::<Updates>();
    if updates.installed.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = std::mem::take(&mut *updates.state.lock().unwrap());
    let State::Ready { version, update, bytes } = state else { return };
    let relaunch = updates.relaunch.load(Ordering::SeqCst);
    // Windows: the installer runs and the app exits; it starts the new version only after Restart now
    let update = update.restart_after_install(relaunch);
    match update.install(bytes) {
        Ok(()) => {
            crate::log(&format!("update: installed {version}{}", if relaunch { ", restarting" } else { "" }));
            if relaunch {
                tauri::process::restart(&app.env());
            }
        }
        Err(e) => {
            crate::log(&format!("update: installing {version} failed: {e}"));
            if relaunch {
                tauri::process::restart(&app.env());
            }
        }
    }
}

// ---- telling the user ----

fn release_page(version: &str) -> String {
    format!("https://github.com/{REPO}/releases/tag/v{version}")
}

fn changes_page(version: &str) -> String {
    format!("https://github.com/{REPO}/blob/v{version}/CHANGELOG.md")
}

/// The notice to show now (src-tauri/notice/state.ts noticeFor); with `all`, also one that was put off.
fn current_notice(app: &AppHandle, all: bool) -> Option<Value> {
    let updates = app.state::<Updates>();
    let state = updates.state.lock().unwrap();
    let updated = updates.updated.lock().unwrap();
    let dismissed = updates.dismissed.lock().unwrap();
    notice_for(state.pending(), &current_version(app), updated.as_ref(), &dismissed, all)
}

/// The notice to show for this state (a version ready or available before the note about the update just made), unless
/// put off (with `all`, also one that was).
fn notice_for(
    pending: Pending,
    current: &str,
    updated: Option<&(String, Vec<String>)>,
    dismissed: &HashSet<String>,
    all: bool,
) -> Option<Value> {
    let mut notices = Vec::new();
    match pending {
        Pending::Ready(version) => notices.push(json!({ "kind": "ready", "version": version })),
        Pending::Available(version) => {
            notices.push(json!({ "kind": "available", "version": version, "current": current }))
        }
        _ => {}
    }
    if let Some((version, lines)) = updated {
        notices.push(json!({ "kind": "updated", "version": version, "highlights": lines }));
    }
    notices.into_iter().find(|n| all || !dismissed.contains(&key(n)))
}

fn key(n: &Value) -> String {
    format!("{}:{}", n["kind"].as_str().unwrap_or(""), n["version"].as_str().unwrap_or(""))
}

fn push_notice(app: &AppHandle) {
    let _ = app.emit_to(crate::MAIN, "brevduva:notice", current_notice(app, false));
}

/// Check for Updates found something: bring the window forward with its notice (shown again if it was put off).
fn reveal(app: &AppHandle) {
    if let Some(n) = current_notice(app, true) {
        app.state::<Updates>().dismissed.lock().unwrap().remove(&key(&n));
    }
    push_notice(app);
    crate::show(app);
}

/// A system notification, only while the window isn't in front (the notice inside it is enough then).
fn notify(app: &AppHandle, title: &str, body: &str) {
    let focused = app
        .get_webview_window(crate::MAIN)
        .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
    if !focused {
        crate::notify::show(NOTIFICATION, title, "", body);
    }
}

/// A click on the notification (macOS so far, as notify.rs).
#[cfg(target_os = "macos")]
pub fn clicked(app: &AppHandle) {
    let act = picked(app.state::<Updates>().state.lock().unwrap().pending());
    match act {
        Picked::Restart => restart_now(app),
        Picked::Download(page) => {
            let _ = open::that_detached(page);
        }
        // nothing to install: the notification is old
        Picked::Check | Picked::Nothing => {}
    }
}

/// What the menu's update item (or the notification) does now.
#[derive(Debug, PartialEq)]
enum Picked {
    /// Busy: nothing.
    Nothing,
    /// Restart into the downloaded version.
    Restart,
    /// The release page, to download it by hand.
    Download(String),
    /// Check now.
    Check,
}

fn picked(pending: Pending) -> Picked {
    match pending {
        Pending::Busy(_) => Picked::Nothing,
        Pending::Ready(_) => Picked::Restart,
        Pending::Available(version) => Picked::Download(release_page(version)),
        Pending::Idle => Picked::Check,
    }
}

fn dialog(app: &AppHandle, warning: bool, title: &str, text: &str) {
    let (title, text) = (title.to_string(), text.to_string());
    let _ = app.run_on_main_thread(move || {
        rfd::MessageDialog::new()
            .set_level(if warning { rfd::MessageLevel::Warning } else { rfd::MessageLevel::Info })
            .set_title(&title)
            .set_description(&text)
            .show();
    });
}

/// The notice for the window that asks (only the main window shows it).
#[tauri::command]
pub fn update_notice(app: AppHandle, webview: tauri::WebviewWindow) -> Option<Value> {
    (webview.label() == crate::MAIN).then(|| current_notice(&app, false)).flatten()
}

/// A button in the notice, for the notice that is showing (a click on one that has just changed does nothing).
#[tauri::command]
pub fn update_notice_action(
    app: AppHandle,
    webview: tauri::WebviewWindow,
    action: String,
    kind: String,
    version: String,
) {
    if webview.label() != crate::MAIN {
        return;
    }
    let Some(n) = current_notice(&app, false) else { return };
    if n["kind"] != kind.as_str() || n["version"] != version.as_str() {
        return;
    }
    match notice_button(&action, &kind, &version) {
        Button::Open(page) => {
            let _ = open::that_detached(page);
        }
        Button::Restart => return restart_now(&app),
        Button::PutOff => {
            app.state::<Updates>().dismissed.lock().unwrap().insert(key(&n));
            if kind == "updated" {
                *app.state::<Updates>().updated.lock().unwrap() = None;
            }
        }
        Button::Nothing => return,
    }
    push_notice(&app);
}

/// What a button in the notice does.
#[derive(Debug, PartialEq)]
enum Button {
    /// Opens a page in the browser (the release, what changed).
    Open(String),
    Restart,
    /// Later, Close: the notice goes until it changes.
    PutOff,
    Nothing,
}

/// The button `action` of a notice of `kind` (src-tauri/notice/view.ts) for `version`.
fn notice_button(action: &str, kind: &str, version: &str) -> Button {
    match action {
        "download" | "notes" if kind == "available" => Button::Open(release_page(version)),
        "changes" => Button::Open(changes_page(version)),
        "restart" if kind == "ready" => Button::Restart,
        "later" | "close" => Button::PutOff,
        _ => Button::Nothing,
    }
}

// ---- the menu ----

fn action_label(app: &AppHandle) -> (String, bool) {
    label_for(app.state::<Updates>().state.lock().unwrap().pending())
}

/// The update item's label, and whether it can be picked.
fn label_for(pending: Pending) -> (String, bool) {
    match pending {
        Pending::Busy(what) => (what.to_string(), false),
        Pending::Ready(version) => (crate::lang::trf("Restart to Install Brevduva {0}", &[version]), true),
        Pending::Available(version) => (crate::lang::trf("Download Brevduva {0}…", &[version]), true),
        Pending::Idle => (crate::lang::tr("Check for Updates…").into(), true),
    }
}

/// "Check for Updates…" (which follows the state) and "Check for Updates Automatically", for build_menu.
pub fn menu_items(app: &AppHandle) -> tauri::Result<(MenuItem<tauri::Wry>, CheckMenuItem<tauri::Wry>)> {
    let (label, enabled) = action_label(app);
    let action = MenuItem::with_id(app, ACTION, label, enabled, None::<&str>)?;
    let auto = CheckMenuItem::with_id(
        app,
        AUTO,
        crate::lang::tr("Check for Updates Automatically"),
        true,
        auto(app),
        None::<&str>,
    )?;
    *app.state::<Updates>().items.lock().unwrap() = Some((action.clone(), auto.clone()));
    Ok((action, auto))
}

fn refresh_menu(app: &AppHandle) {
    let (label, enabled) = action_label(app);
    if let Some((action, _)) = &*app.state::<Updates>().items.lock().unwrap() {
        let _ = action.set_text(label);
        let _ = action.set_enabled(enabled);
    }
    // the page's Settings has the same button (main.rs app_state)
    crate::tell_app_state(app);
}

/// The update item as the page shows it: its label, whether it can be picked, and whether checking is automatic.
pub fn for_page(app: &AppHandle) -> Value {
    let (label, enabled) = action_label(app);
    json!({ "version": current_version(app), "update": label, "canUpdate": enabled, "auto": auto(app) })
}

/// A click on one of the menu items.
pub fn menu(app: &AppHandle, id: &str) {
    if id == AUTO {
        let on = !auto(app);
        crate::write_config(app, "autoUpdate", json!(on));
        if let Some((_, item)) = &*app.state::<Updates>().items.lock().unwrap() {
            let _ = item.set_checked(on);
        }
        return;
    }
    let act = picked(app.state::<Updates>().state.lock().unwrap().pending());
    match act {
        Picked::Nothing => {}
        Picked::Restart => restart_now(app),
        Picked::Download(page) => {
            let _ = open::that_detached(page);
        }
        Picked::Check => {
            tauri::async_runtime::spawn(check(app.clone(), true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.12.0", "0.11.3"));
        assert!(is_newer("v1.0.0", "0.12.9"));
        assert!(!is_newer("0.12.0", "0.12.0"));
        assert!(!is_newer("0.11.3", "0.12.0"));
        assert!(!is_newer("0.12.0-beta.1", "0.11.3"));
        assert!(!is_newer("0.12", "0.11.3"));
    }

    /// A copy that can't install an update says it's available once per version, not at every check.
    #[test]
    fn an_available_version_is_announced_once() {
        let mut said = None;
        assert!(announce(&mut said, "1.6.1"));
        assert!(!announce(&mut said, "1.6.1"));
        assert!(!announce(&mut said, "1.6.0"));
        assert!(announce(&mut said, "1.7.0"));
        assert!(!announce(&mut said, "1.7.0"));
        assert_eq!(said.as_deref(), Some("1.7.0"));
    }

    #[test]
    fn release_notes() {
        let log = "# Changes\n\n## [0.12.0] - 2026-12-20\n\n- **Tauri**: a [smaller](https://x) app\n  with `less`.\n- Two\n- Three\n- Four\n\n## [0.11.3]\n\n- Old\n";
        let s = changelog_section(log, "0.12.0");
        assert!(s.starts_with("- **Tauri**") && !s.contains("Old"));
        assert_eq!(highlights(&s, 3, 110), ["Tauri: a smaller app with less.", "Two", "Three"]);
        assert_eq!(changelog_section(log, "9.9.9"), "");
        let long = format!("- {}", "word ".repeat(40));
        let h = &highlights(&long, 3, 30)[0];
        assert!(h.ends_with('…') && h.chars().count() <= 30, "{h}");
    }

    /// The first start after an update notes the version before and what changed; any other start notes nothing.
    #[test]
    fn the_first_start_after_an_update() {
        let log = "# Changes\n\n## [1.6.0]\n\n- New one\n- New two\n\n## [1.5.1]\n\n- Old\n";
        assert_eq!(
            just_updated("1.6.0", &json!({ "lastVersion": "1.5.1" }), log),
            Some(("1.5.1".into(), vec!["New one".into(), "New two".into()]))
        );
        assert_eq!(just_updated("1.6.0", &json!({ "lastVersion": "1.6.0" }), log), None);
        // a downgrade isn't an update
        assert_eq!(just_updated("1.5.1", &json!({ "lastVersion": "1.6.0" }), log), None);
        // the first start ever
        assert_eq!(just_updated("1.6.0", &json!({}), log), None);
        // from before 0.9.1, which only kept a port
        assert_eq!(just_updated("1.6.0", &json!({ "port": 51234 }), log).map(|u| u.0), Some("0.0.0".into()));
        // a version the changelog doesn't have: its first lines
        assert_eq!(
            just_updated("1.7.0", &json!({ "lastVersion": "1.6.0" }), log).unwrap().1,
            ["New one", "New two", "Old"]
        );
    }

    #[test]
    fn the_first_check_waits_a_minute_unless_told_otherwise() {
        assert_eq!(first_check(None), FIRST_CHECK);
        assert_eq!(first_check(Some("5")), Duration::from_secs(5));
        assert_eq!(first_check(Some("soon")), FIRST_CHECK);
    }

    /// Development builds and the test app don't update, unless pointed at a test server.
    #[test]
    fn which_builds_check_for_updates() {
        assert_eq!(not_updating(true, false, false), None);
        assert_eq!(not_updating(false, false, false).map(|w| w.0), Some("Development builds do not update."));
        assert_eq!(not_updating(true, true, false).map(|w| w.0), Some("Test builds do not update."));
        assert_eq!(not_updating(false, false, true), None);
        assert_eq!(not_updating(true, true, true), None);
    }

    /// A Mac app that can't replace itself: run from the disk image or Downloads (translocated), or from a folder it
    /// can't write to.
    #[test]
    fn a_mac_app_that_cannot_replace_itself() {
        let yes = |_: &Path| true;
        let no = |_: &Path| false;
        let exe = |s: &str| std::path::PathBuf::from(s);
        assert_eq!(mac_app_problem(&exe("/Applications/Brevduva.app/Contents/MacOS/brevduva"), &yes), None);
        assert_eq!(
            mac_app_problem(&exe("/Applications/Brevduva.app/Contents/MacOS/brevduva"), &no).as_deref(),
            Some("cannot write to /Applications")
        );
        let moved = Some("move Brevduva to the Applications folder to get updates");
        assert_eq!(
            mac_app_problem(&exe("/Volumes/Brevduva/Brevduva.app/Contents/MacOS/brevduva"), &yes).as_deref(),
            moved
        );
        assert_eq!(
            mac_app_problem(
                &exe("/private/var/folders/x/T/AppTranslocation/1234/d/Brevduva.app/Contents/MacOS/brevduva"),
                &yes
            )
            .as_deref(),
            moved
        );
        // not in an app bundle (a build run from the repository): nothing in the way here
        assert_eq!(mac_app_problem(&exe("/repo/target/release/brevduva"), &no), None);
        assert_eq!(
            nix_problem(&exe("/nix/store/abc-brevduva-1.6.0/bin/brevduva")).as_deref(),
            Some("installed with Nix: update it with Nix")
        );
        assert_eq!(nix_problem(&exe("/usr/bin/brevduva")), None);
        let dir = tempfile::tempdir().unwrap();
        assert!(writable(dir.path()));
        assert!(!writable(&dir.path().join("missing")));
    }

    /// The notice: a version ready or available first, then the note about the update just made; one put off stays
    /// away until asked for (Check for Updates).
    #[test]
    fn which_notice_shows() {
        let none = HashSet::new();
        let updated = ("1.6.0".to_string(), vec!["New".to_string()]);
        assert_eq!(notice_for(Pending::Idle, "1.6.0", None, &none, false), None);
        assert_eq!(notice_for(Pending::Busy("Checking"), "1.6.0", None, &none, false), None);
        assert_eq!(
            notice_for(Pending::Ready("1.7.0"), "1.6.0", Some(&updated), &none, false),
            Some(json!({ "kind": "ready", "version": "1.7.0" }))
        );
        let available = json!({ "kind": "available", "version": "1.7.0", "current": "1.6.0" });
        assert_eq!(notice_for(Pending::Available("1.7.0"), "1.6.0", None, &none, false), Some(available.clone()));
        let put_off: HashSet<String> = [key(&available)].into();
        assert_eq!(key(&available), "available:1.7.0");
        assert_eq!(
            notice_for(Pending::Available("1.7.0"), "1.6.0", Some(&updated), &put_off, false),
            Some(json!({ "kind": "updated", "version": "1.6.0", "highlights": ["New"] }))
        );
        assert_eq!(notice_for(Pending::Available("1.7.0"), "1.6.0", None, &put_off, false), None);
        assert_eq!(notice_for(Pending::Available("1.7.0"), "1.6.0", None, &put_off, true), Some(available));
        // a newer version put off doesn't hide the next one
        assert!(notice_for(Pending::Available("1.8.0"), "1.6.0", None, &put_off, false).is_some());
    }

    #[test]
    fn the_notices_buttons() {
        let release = "https://github.com/martindahlswe/brevduva/releases/tag/v1.7.0".to_string();
        assert_eq!(notice_button("download", "available", "1.7.0"), Button::Open(release.clone()));
        assert_eq!(notice_button("notes", "available", "1.7.0"), Button::Open(release));
        assert_eq!(notice_button("download", "ready", "1.7.0"), Button::Nothing);
        assert_eq!(
            notice_button("changes", "updated", "1.6.0"),
            Button::Open("https://github.com/martindahlswe/brevduva/blob/v1.6.0/CHANGELOG.md".into())
        );
        assert_eq!(notice_button("restart", "ready", "1.7.0"), Button::Restart);
        assert_eq!(notice_button("restart", "available", "1.7.0"), Button::Nothing);
        assert_eq!(notice_button("later", "available", "1.7.0"), Button::PutOff);
        assert_eq!(notice_button("close", "updated", "1.6.0"), Button::PutOff);
        assert_eq!(notice_button("install", "ready", "1.7.0"), Button::Nothing);
    }

    /// The menu's update item follows the state: what it says, whether it can be picked, and what picking it does.
    #[test]
    fn the_update_item_follows_the_state() {
        assert_eq!(label_for(Pending::Idle), ("Check for Updates…".into(), true));
        assert_eq!(
            label_for(Pending::Busy("Downloading Brevduva 1.7.0…")),
            ("Downloading Brevduva 1.7.0…".into(), false)
        );
        assert_eq!(label_for(Pending::Available("1.7.0")), ("Download Brevduva 1.7.0…".into(), true));
        assert_eq!(label_for(Pending::Ready("1.7.0")), ("Restart to Install Brevduva 1.7.0".into(), true));
        assert_eq!(picked(Pending::Idle), Picked::Check);
        assert_eq!(picked(Pending::Busy("Checking for Updates…")), Picked::Nothing);
        assert_eq!(picked(Pending::Available("1.7.0")), Picked::Download(release_page("1.7.0")));
        assert_eq!(picked(Pending::Ready("1.7.0")), Picked::Restart);
        assert_eq!(State::Available { version: "1.7.0".into() }.pending(), Pending::Available("1.7.0"));
        assert_eq!(State::Busy("x".into()).pending(), Pending::Busy("x"));
        assert_eq!(State::Idle.pending(), Pending::Idle);
    }

    /// The release notes built into the app have a section for the app's own version (the note after an update).
    #[test]
    fn the_changelog_has_this_version() {
        assert!(!changelog_section(CHANGELOG, env!("CARGO_PKG_VERSION")).is_empty());
    }

    /// The updater is built without its "zip" feature (Cargo.toml), which only unpacks a zipped Windows installer:
    /// releases sign and publish the setup .exe itself, so no update ever needs it.
    #[test]
    fn windows_updates_are_not_zipped() {
        let release = include_str!("../../.github/workflows/release.yml");
        assert!(release.contains("x64-setup.exe.sig"));
        assert!(!release.contains("setup.exe.zip") && !release.contains(".msi.zip"));
        let manifest = include_str!("../Cargo.toml");
        let updater = manifest.lines().find(|l| l.starts_with("tauri-plugin-updater")).unwrap();
        assert!(updater.contains("default-features = false") && !updater.contains("\"zip\""));
    }
}
