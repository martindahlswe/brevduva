//! The system-wide New Message shortcut (Ctrl+Alt+N, ⌃⌥N on a Mac, unless changed): a new message window from
//! anywhere, with Brevduva in the background or only in the menu bar. The core keeps whether it's on and its keys
//! (`/api/desktop/quick-compose`, core/src/settings.rs); the shell registers them with the system through Tauri's
//! global-shortcut plugin once the service is up, and again when Settings changes them (the page's
//! `quickCompose()`, bridge.js), which also learns whether the system took them.
//!
//! A press before the page is ready opens the message once it is (`crate::ask`). On Linux under Wayland the plugin
//! can only listen through X11 (XWayland), which sees keys only while an X11 window has the focus: it may simply never
//! fire there, and nothing says so; Settings says it may not work.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

use serde_json::{json, Value};
use tauri::{plugin::TauriPlugin, AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::log;

/// The route with the setting (core/src/settings.rs).
const ROUTE: &str = "/api/desktop/quick-compose";
/// Its default, should the route not answer.
const DEFAULT: &str = "Ctrl+Alt+KeyN";

/// What is registered now (in Shared).
#[derive(Default)]
pub struct Quick {
    state: Mutex<Registered>,
    /// The window whose Settings let go of the shortcut to record new keys, until it registers it again.
    paused_by: Mutex<Option<String>>,
}

impl Quick {
    /// A window let go of the shortcut (`Some`), or registered it again (`None`).
    fn paused(&self, by: Option<&str>) {
        *self.paused_by.lock().unwrap() = by.map(str::to_string);
    }

    /// A window closed: whether it had let go of the shortcut and never registered it again (a window closed while
    /// recording runs none of its page's clean-up).
    fn resume_for(&self, closed: &str) -> bool {
        let mut by = self.paused_by.lock().unwrap();
        if by.as_deref() == Some(closed) {
            *by = None;
            true
        } else {
            false
        }
    }
}

/// A window closed: the shortcut comes back if its Settings had let go of it.
pub fn window_gone(app: &AppHandle, label: &str) {
    if quick(app).resume_for(label) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            refresh(&app).await;
        });
    }
}

#[derive(Default)]
struct Registered {
    /// The keys asked for (None: off, or not read yet).
    keys: Option<String>,
    /// The shortcut the system took for them.
    shortcut: Option<Shortcut>,
    /// Why the system didn't take them.
    error: Option<String>,
}

/// A press came while a window of the app's own might open: the next one comes to the front (the app may be in the
/// background, where a new window would otherwise open behind the app in front).
static PRESSED: AtomicBool = AtomicBool::new(false);

/// The plugin, with what a press does: only our one shortcut is registered, so any press is it.
pub fn plugin() -> TauriPlugin<Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                pressed(app);
            }
        })
        .build()
}

fn pressed(app: &AppHandle) {
    PRESSED.store(true, Ordering::SeqCst);
    // the main window stays where it is: only the new message's window comes up
    crate::ask(app, json!({ "compose": "" }));
}

/// A window of the app's own was just made: in front if the shortcut asked for it.
pub fn window_made(window: &tauri::WebviewWindow) {
    if PRESSED.swap(false, Ordering::SeqCst) {
        let _ = window.set_focus();
    }
}

/// A shortcut as the core writes it ("Ctrl+Alt+KeyN": modifiers Ctrl, Alt, Shift, Super, then the key's `code`), as the
/// plugin reads it.
pub fn shortcut(keys: &str) -> Result<Shortcut, String> {
    let words: Vec<&str> = keys
        .split('+')
        .map(|w| match w {
            "Ctrl" => "Control",
            w => w,
        })
        .collect();
    if words.len() < 2 || words.iter().any(|w| w.is_empty()) {
        return Err(format!("{keys} is not a shortcut"));
    }
    words.join("+").parse::<Shortcut>().map_err(|e| format!("{keys} is not a shortcut: {e}"))
}

/// Whether this is a Wayland session on Linux, where global shortcuts may not work.
pub fn wayland() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland")))
}

/// Reads the setting from the service and registers its keys (or none): at start, and when Settings changed it. Keys
/// the system refused are tried again each time.
pub async fn refresh(app: &AppHandle) -> Option<String> {
    let setting = match crate::tray::service(app) {
        Some(s) => s.json(false, ROUTE).await,
        None => return quick(app).state.lock().unwrap().error.clone(),
    };
    apply(app, wanted(setting.as_ref()))
}

/// The keys to register for the setting as the service answered it (None: it couldn't be read), or None when it is
/// turned off. Unread or unset, it is on, with the default keys.
fn wanted(setting: Option<&Value>) -> Option<String> {
    let enabled = setting.is_none_or(|v| v["enabled"].as_bool() != Some(false));
    let keys = setting.and_then(|v| v["shortcut"].as_str()).unwrap_or(DEFAULT).to_string();
    enabled.then_some(keys)
}

fn quick(app: &AppHandle) -> &Quick {
    &app.state::<crate::Shared>().inner().quick
}

/// Registers `keys` in place of what was, unless they are already. Returns why the system refused them.
fn apply(app: &AppHandle, keys: Option<String>) -> Option<String> {
    let mut st = quick(app).state.lock().unwrap();
    if st.keys == keys && st.error.is_none() {
        return None;
    }
    let plugin = app.global_shortcut();
    if let Some(old) = st.shortcut.take() {
        if let Err(e) = plugin.unregister(old) {
            log(&format!("could not let go of the New Message shortcut: {e}"));
        }
    }
    st.keys = keys.clone();
    st.error = None;
    let Some(keys) = keys else {
        log("the New Message shortcut is off");
        return None;
    };
    match shortcut(&keys).and_then(|s| plugin.register(s).map(|()| s).map_err(|e| e.to_string())) {
        Ok(s) => {
            log(&format!("the New Message shortcut is {keys}"));
            st.shortcut = Some(s);
        }
        Err(e) => {
            log(&format!("the system did not take the New Message shortcut {keys}: {e}"));
            st.error = Some(
                crate::lang::tr(
                    "The system did not accept this shortcut. Another app may be using it: choose another.",
                )
                .into(),
            );
        }
    }
    st.error.clone()
}

/// The page's `quickCompose(pause)` (Settings): registers what the service now says (after a change, and when Settings
/// opens), and answers whether the system took it and whether this is Wayland. With `pause`, lets go of it instead
/// while Settings records new keys, so pressing the current ones reaches the page rather than opening a message.
#[tauri::command]
pub async fn quick_compose(app: AppHandle, webview: tauri::Webview, pause: Option<bool>) -> Value {
    let pause = pause == Some(true);
    quick(&app).paused(pause.then(|| webview.label()));
    let error = if pause { apply(&app, None) } else { refresh(&app).await };
    json!({ "error": error, "wayland": wayland() })
}

#[cfg(test)]
mod tests {
    use super::{shortcut, wanted, Quick, DEFAULT};

    /// Settings closed while recording new keys: the shortcut it let go of comes back, once, and only for that window.
    #[test]
    fn a_window_closed_while_recording_gives_the_shortcut_back() {
        let q = Quick::default();
        q.paused(Some("window-2"));
        assert!(!q.resume_for("window-3"));
        assert!(q.resume_for("window-2"));
        assert!(!q.resume_for("window-2"));
        // recording ended as usual (registered again): closing the window later changes nothing
        q.paused(Some("window-2"));
        q.paused(None);
        assert!(!q.resume_for("window-2"));
    }
    use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

    /// Off only when the setting says so; otherwise its keys, or the default ones.
    #[test]
    fn the_setting_gives_the_keys_to_register() {
        use serde_json::json;
        assert_eq!(wanted(None).as_deref(), Some(DEFAULT));
        assert_eq!(wanted(Some(&json!({}))).as_deref(), Some(DEFAULT));
        assert_eq!(
            wanted(Some(&json!({ "enabled": true, "shortcut": "Ctrl+Alt+KeyM" }))).as_deref(),
            Some("Ctrl+Alt+KeyM")
        );
        assert_eq!(wanted(Some(&json!({ "enabled": false, "shortcut": "Ctrl+Alt+KeyM" }))), None);
        assert_eq!(wanted(Some(&json!({ "enabled": "no" }))).as_deref(), Some(DEFAULT));
    }

    #[test]
    fn the_cores_shortcuts_as_the_plugin_reads_them() {
        assert_eq!(
            shortcut("Ctrl+Alt+KeyN").unwrap(),
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyN)
        );
        assert_eq!(
            shortcut("Alt+Shift+Super+Digit1").unwrap(),
            Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT | Modifiers::SUPER), Code::Digit1)
        );
        assert_eq!(shortcut("Super+F12").unwrap(), Shortcut::new(Some(Modifiers::SUPER), Code::F12));
        assert_eq!(shortcut("Ctrl+ArrowUp").unwrap(), Shortcut::new(Some(Modifiers::CONTROL), Code::ArrowUp));
        assert_eq!(shortcut("Ctrl+Numpad5").unwrap(), Shortcut::new(Some(Modifiers::CONTROL), Code::Numpad5));
        assert!(shortcut("").is_err());
        assert!(shortcut("KeyN").is_err());
        assert!(shortcut("Ctrl++KeyN").is_err());
        assert!(shortcut("Ctrl+Nope").is_err());
    }

    #[test]
    fn every_key_the_core_lets_through_is_one_the_plugin_knows() {
        let mut keys: Vec<String> = brevduva_core::settings::QUICK_NAMED_KEYS.iter().map(|k| k.to_string()).collect();
        keys.extend(('A'..='Z').map(|c| format!("Key{c}")));
        keys.extend(('0'..='9').flat_map(|c| [format!("Digit{c}"), format!("Numpad{c}")]));
        keys.extend((1..=24).map(|n| format!("F{n}")));
        for k in keys {
            let combo = brevduva_core::settings::quick_combination(&format!("Ctrl+{k}"))
                .unwrap_or_else(|| panic!("the core refused {k}"));
            let s = shortcut(&combo).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(s.key.to_string(), k, "{combo}");
        }
    }
}
