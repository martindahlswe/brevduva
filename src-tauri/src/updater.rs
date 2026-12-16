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
//! src/noticeview.ts as under Electron), a notification while the window isn't in front, and dialogs only when Check
//! for Updates finds nothing or fails.
//!
//! The AppImage: Linux releases after 1.3.x come as a .deb and an .rpm only (and Nix builds from the .deb), so the
//! Tauri app run as an AppImage installs nothing. It asks for the .deb's entry in latest.json only to learn whether
//! there is a newer version (offered as a download, never installed: the plugin would write the .deb over the
//! AppImage), and says once, in the window, how to switch (the "appimage" notice, until it is closed). An AppImage of
//! 1.3.x or earlier, without this, finds no entry for itself once the AppImage is gone from latest.json, so its
//! check fails (shown only when asked for from the menu); latest.json must never give it a bare `linux-x86_64`
//! entry, which it would take and write over itself.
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
/// `latest` skips drafts and pre-releases, as GitHub's API did for src/update.ts.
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
    Available { version: String },
    /// Downloaded and checked: installed when the app quits.
    Ready { version: String, update: Box<Update>, bytes: Vec<u8> },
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
    items: Mutex<Option<(MenuItem<tauri::Wry>, CheckMenuItem<tauri::Wry>)>>,
}

// ---- versions and release notes (src/update.ts, src/notice.ts, src/noticeview.ts) ----

/// "v1.2.3" → (1, 2, 3); None for anything else (pre-release versions are never offered).
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.');
    let n = |s: Option<&str>| s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse().ok());
    let r = (n(it.next())?, n(it.next())?, n(it.next())?);
    it.next().is_none().then_some(r)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

/// The section of CHANGELOG.md for a version, without its heading ("" when there is none).
fn changelog_section(changelog: &str, version: &str) -> String {
    let lines: Vec<&str> = changelog.lines().collect();
    let Some(start) = lines.iter().position(|l| l.starts_with(&format!("## [{version}]"))) else { return String::new() };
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
    // remembered since 0.9.1; before that, a saved port means an earlier version ran (src/notice.ts previousVersion)
    let previous = config["lastVersion"].as_str().map(str::to_string).or_else(|| config["port"].is_u64().then(|| "0.0.0".into()));
    if let Some(previous) = previous.as_deref().filter(|p| is_newer(&current, p)) {
        let section = changelog_section(CHANGELOG, &current);
        let lines = highlights(if section.is_empty() { CHANGELOG } else { &section }, 3, 110);
        *app.state::<Updates>().updated.lock().unwrap() = Some((current.clone(), lines));
        crate::log(&format!("updated from {} to {current}", if previous == "0.0.0" { "an earlier version" } else { previous }));
    }
    if config["lastVersion"].as_str() != Some(&current) {
        crate::write_config(app, "lastVersion", json!(current));
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // (BREVDUVA_UPDATE_DELAY, in seconds, for checks of the updater)
        let first = std::env::var("BREVDUVA_UPDATE_DELAY").ok().and_then(|s| s.parse().ok()).map_or(FIRST_CHECK, Duration::from_secs);
        tokio::time::sleep(first).await;
        loop {
            if auto(&app) {
                check(app.clone(), false).await;
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

/// Run as an AppImage: the Tauri app's AppImage bundle, started from its file (APPIMAGE, set by the AppImage runtime;
/// both, so an APPIMAGE passed down from another AppImage to a .deb install doesn't count).
pub fn appimage() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("APPIMAGE").is_some()
        && matches!(tauri::utils::platform::bundle_type(), Some(tauri::utils::config::BundleType::AppImage))
}

/// Where the AppImage notice sends people: the latest release, with its .deb and .rpm.
const DOWNLOADS: &str = "https://github.com/martindahlswe/brevduva/releases/latest";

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
    // the AppImage gets no more updates of its own: what it would be given is the .deb (see the top)
    if appimage() {
        return Some("Brevduva no longer comes as an AppImage: install the .deb or .rpm".into());
    }
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    {
        let app = exe.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app"))?;
        let s = app.to_string_lossy();
        // started from the disk image or the Downloads folder without being moved: macOS runs a read-only copy
        if s.contains("/AppTranslocation/") || s.starts_with("/Volumes/") {
            return Some("move Brevduva to the Applications folder to get updates".into());
        }
        return app.parent().filter(|d| !writable(d)).map(|d| format!("cannot write to {}", d.display()));
    }
    // installed with Nix (flake.nix): the store is read-only, and Nix updates it
    #[cfg(target_os = "linux")]
    if exe.starts_with("/nix/store") {
        return Some("installed with Nix: update it with Nix".into());
    }
    #[allow(unreachable_code)]
    {
        let _ = exe;
        None
    }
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
    if crate::bundled(&app).is_none() && endpoint().is_none() {
        if manual {
            dialog(&app, false, "Development builds do not update.", "Build from the latest source instead, or set BREVDUVA_UPDATE_ENDPOINT to try the checking.");
        }
        return;
    }
    // the test app (stage.mjs --bundle) would otherwise replace itself with the published release
    if app.config().identifier.ends_with(".test") && endpoint().is_none() {
        if manual {
            dialog(&app, false, "Test builds do not update.", "Build a new test app from the source instead.");
        }
        return;
    }
    set(&app, State::Busy(crate::lang::tr("Checking for Updates…").into()));
    let current = current_version(&app);
    let found = async {
        let mut builder = app.updater_builder().endpoints(vec![url.parse().map_err(|e| format!("{e}"))?]).map_err(|e| e.to_string())?;
        // the AppImage: the .deb's entry, for its version only (cannot_install keeps it from being installed)
        if appimage() {
            if let Some(t) = tauri_plugin_updater::target() {
                builder = builder.target(format!("{t}-deb"));
            }
        }
        let updater = builder.build().map_err(|e| e.to_string())?;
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
                dialog(&app, false, crate::lang::tr("Brevduva is up to date."), &crate::lang::trf("You have version {0}, the latest.", &[&current.to_string()]));
            }
            return;
        }
        Ok(Some(u)) => u,
    };
    let version = update.version.clone();
    if let Some(why) = cannot_install() {
        crate::log(&format!("update check: {version} is newer than {current}, and this copy cannot install it: {why}"));
        set(&app, State::Available { version: version.clone() });
        if manual { reveal(&app) } else { notify(&app, &crate::lang::trf("Brevduva {0} is available", &[&version]), crate::lang::tr("Click to download it.")) }
        return;
    }
    crate::log(&format!("update check: {version} is newer than {current}: downloading"));
    set(&app, State::Busy(crate::lang::trf("Downloading Brevduva {0}…", &[&version])));
    match update.download(|_, _| {}, || {}).await {
        Ok(bytes) => {
            crate::log(&format!("update: downloaded and checked {version} ({} bytes)", bytes.len()));
            set(&app, State::Ready { version: version.clone(), update: Box::new(update), bytes });
            if manual { reveal(&app) } else { notify(&app, &crate::lang::trf("Brevduva {0} is ready", &[&version]), crate::lang::tr("It is installed when you quit. Click to restart now.")) }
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

/// The notice to show now (src/notice.ts noticeFor); with `all`, also one that was put off.
fn current_notice(app: &AppHandle, all: bool) -> Option<Value> {
    let updates = app.state::<Updates>();
    let mut notices = Vec::new();
    // first, until it is closed: the AppImage gets no more updates (an update found is shown after it)
    if appimage() && crate::read_config(app)["appImageNoticeClosed"] != true {
        notices.push(json!({ "kind": "appimage", "version": current_version(app) }));
    }
    match &*updates.state.lock().unwrap() {
        State::Ready { version, .. } => notices.push(json!({ "kind": "ready", "version": version })),
        State::Available { version } => notices.push(json!({ "kind": "available", "version": version, "current": current_version(app) })),
        _ => {}
    }
    if let Some((version, lines)) = &*updates.updated.lock().unwrap() {
        notices.push(json!({ "kind": "updated", "version": version, "highlights": lines }));
    }
    let dismissed = updates.dismissed.lock().unwrap();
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
    let focused = app.get_webview_window(crate::MAIN).is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
    if !focused {
        crate::notify::show(NOTIFICATION, title, "", body);
    }
}

/// A click on the notification (macOS so far, as notify.rs).
#[cfg(target_os = "macos")]
pub fn clicked(app: &AppHandle) {
    let available = match &*app.state::<Updates>().state.lock().unwrap() {
        State::Ready { .. } => None,
        State::Available { version } => Some(version.clone()),
        _ => return,
    };
    match available {
        None => restart_now(app),
        Some(v) => {
            let _ = open::that_detached(release_page(&v));
        }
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
pub fn update_notice_action(app: AppHandle, webview: tauri::WebviewWindow, action: String, kind: String, version: String) {
    if webview.label() != crate::MAIN {
        return;
    }
    let Some(n) = current_notice(&app, false) else { return };
    if n["kind"] != kind.as_str() || n["version"] != version.as_str() {
        return;
    }
    match action.as_str() {
        "download" | "notes" if kind == "available" => {
            let _ = open::that_detached(release_page(&version));
        }
        "download" if kind == "appimage" => {
            let _ = open::that_detached(DOWNLOADS);
        }
        "close" if kind == "appimage" => {
            // once: not shown again on later starts
            crate::write_config(&app, "appImageNoticeClosed", json!(true));
        }
        "changes" => {
            let _ = open::that_detached(changes_page(&version));
        }
        "restart" if kind == "ready" => return restart_now(&app),
        "later" | "close" => {
            app.state::<Updates>().dismissed.lock().unwrap().insert(key(&n));
            if kind == "updated" {
                *app.state::<Updates>().updated.lock().unwrap() = None;
            }
        }
        _ => return,
    }
    push_notice(&app);
}

// ---- the menu ----

fn action_label(app: &AppHandle) -> (String, bool) {
    match &*app.state::<Updates>().state.lock().unwrap() {
        State::Busy(what) => (what.clone(), false),
        State::Ready { version, .. } => (crate::lang::trf("Restart to Install Brevduva {0}", &[version]), true),
        State::Available { version } => (crate::lang::trf("Download Brevduva {0}…", &[version]), true),
        State::Idle => (crate::lang::tr("Check for Updates…").into(), true),
    }
}

/// "Check for Updates…" (which follows the state) and "Check for Updates Automatically", for build_menu.
pub fn menu_items(app: &AppHandle) -> tauri::Result<(MenuItem<tauri::Wry>, CheckMenuItem<tauri::Wry>)> {
    let (label, enabled) = action_label(app);
    let action = MenuItem::with_id(app, ACTION, label, enabled, None::<&str>)?;
    let auto = CheckMenuItem::with_id(app, AUTO, crate::lang::tr("Check for Updates Automatically"), true, auto(app), None::<&str>)?;
    *app.state::<Updates>().items.lock().unwrap() = Some((action.clone(), auto.clone()));
    Ok((action, auto))
}

fn refresh_menu(app: &AppHandle) {
    let (label, enabled) = action_label(app);
    if let Some((action, _)) = &*app.state::<Updates>().items.lock().unwrap() {
        let _ = action.set_text(label);
        let _ = action.set_enabled(enabled);
    }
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
    let available = match &*app.state::<Updates>().state.lock().unwrap() {
        State::Busy(_) => return,
        State::Ready { .. } => None,
        State::Available { version } => Some(Some(version.clone())),
        State::Idle => Some(None),
    };
    match available {
        None => restart_now(app),
        Some(Some(v)) => {
            let _ = open::that_detached(release_page(&v));
        }
        Some(None) => {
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
}
