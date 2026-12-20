//! Nextcloud Talk conversations (a meeting's link, or a chat a mail was shared to) open in a desktop app when one is
//! installed:
//!  - Hubbub (github.com/tobberydberg/hubbub): its links are the Nextcloud link with "hubbub" in place of "https" and open
//!    the conversation itself (hubbub://cloud.example.com/call/{token}, #message_{id} for a message);
//!  - Nextcloud Talk (github.com/nextcloud/talk-desktop): it has no link or command line that opens a conversation (still
//!    so in 2.3.7), so it is started (or brought forward, when it runs) and the conversation's link is put on the
//!    clipboard, to paste into any chat there.
//!
//! With both installed the page asks which (and can make the answer stick, config.json's `talkApp`, the key the Electron
//! app used); with neither, Talk opens in the browser.

use std::process::{Command, Stdio};

use serde_json::{json, Value};
use tauri::Url;

/// Where a conversation can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TalkApp {
    Hubbub,
    Talk,
    Web,
}

impl TalkApp {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "hubbub" => Some(Self::Hubbub),
            "talk" => Some(Self::Talk),
            "web" => Some(Self::Web),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Hubbub => "hubbub",
            Self::Talk => "talk",
            Self::Web => "web",
        }
    }
}

/// What is installed: Hubbub (whether something takes hubbub: links), and how to start Nextcloud Talk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Apps {
    pub hubbub: bool,
    /// a path (Windows), "flatpak:<id>" (Linux) or the bundle id (macOS)
    pub talk: Option<String>,
}

impl Apps {
    fn has(&self, a: TalkApp) -> bool {
        match a {
            TalkApp::Hubbub => self.hubbub,
            TalkApp::Talk => self.talk.is_some(),
            TalkApp::Web => true,
        }
    }
}

/// A Talk conversation link this app made or found: http(s), a host, no user or password, a path ending in /call/{token}
/// (4 to 64 letters and digits), and nothing after it but perhaps #message_{n}. Anything else is not opened.
pub fn talk_url(value: &str) -> Option<Url> {
    if value.len() > 2048 {
        return None;
    }
    let u = Url::parse(value).ok()?;
    if !matches!(u.scheme(), "https" | "http")
        || !u.host_str().is_some_and(|h| !h.is_empty())
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
    {
        return None;
    }
    let path = u.path().trim_end_matches('/');
    let token = path.rsplit_once("/call/").map(|(_, t)| t)?;
    if !(4..=64).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    match u.fragment() {
        None => Some(u),
        Some(f) => f
            .strip_prefix("message_")
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .map(|_| u.clone()),
    }
}

/// The Hubbub link of a conversation link: the same with "hubbub" in place of the scheme.
pub fn hubbub_link(u: &Url) -> String {
    let s = u.as_str();
    format!("hubbub{}", &s[u.scheme().len()..])
}

/// What to do with a link, given what is installed, what was saved and what the person just picked: open it in an app, or
/// ask (both apps are there and nothing says which).
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Open(TalkApp),
    Ask,
}

pub fn decide(apps: &Apps, saved: Option<TalkApp>, picked: Option<TalkApp>) -> Decision {
    if let Some(p) = picked.filter(|p| apps.has(*p)) {
        return Decision::Open(p);
    }
    if let Some(s) = saved.filter(|s| apps.has(*s)) {
        return Decision::Open(s);
    }
    match (apps.hubbub, apps.talk.is_some()) {
        (true, true) => Decision::Ask,
        (true, false) => Decision::Open(TalkApp::Hubbub),
        (false, true) => Decision::Open(TalkApp::Talk),
        (false, false) => Decision::Open(TalkApp::Web),
    }
}

/// No console window for the tools started on Windows (clip.exe would flash one).
fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Runs a short command and gives its output when it succeeded (never waits on a terminal; the tools asked are quick).
#[allow(dead_code)]
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = quiet(&mut Command::new(cmd)).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

// ---- what is installed ----

#[cfg(target_os = "macos")]
const TALK_MAC_ID: &str = "com.nextcloud.talk.mac";
#[cfg(target_os = "linux")]
const TALK_FLATPAK_ID: &str = "com.nextcloud.talk";

/// Looked up each time: either app may have been installed or removed meanwhile.
pub fn detect() -> Apps {
    Apps { hubbub: hubbub_installed(), talk: talk_installed() }
}

#[cfg(target_os = "macos")]
fn hubbub_installed() -> bool {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};
    #[allow(unused_unsafe)]
    unsafe {
        let Some(url) = NSURL::URLWithString(&NSString::from_str("hubbub://example.com/call/abcd")) else {
            return false;
        };
        NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url).is_some()
    }
}

#[cfg(target_os = "macos")]
fn talk_installed() -> Option<String> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    #[allow(unused_unsafe)]
    let found = unsafe {
        NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(TALK_MAC_ID)).is_some()
    };
    found.then(|| TALK_MAC_ID.to_string())
}

#[cfg(windows)]
fn hubbub_installed() -> bool {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};
    // what Electron's setAsDefaultProtocolClient writes (HKCU\Software\Classes, which HKCR includes): the command's
    // default value, whose size (with its closing nul) says there is one
    let mut size = 0u32;
    unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            w!("hubbub\\shell\\open\\command"),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size as *mut u32),
        )
    }
    .is_ok()
        && size > 2
}

#[cfg(windows)]
fn talk_installed() -> Option<String> {
    use std::path::PathBuf;
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let programs =
        std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    // the one-click installer (Squirrel, per user), an older per-user place, and the MSI (for all users)
    let mut places = Vec::new();
    if let Some(l) = &local {
        places.push(l.join("NextcloudTalk").join("Nextcloud Talk.exe"));
        places.push(l.join("Programs").join("Nextcloud Talk").join("Nextcloud Talk.exe"));
    }
    places.push(programs.join("Nextcloud Talk").join("Nextcloud Talk.exe"));
    places.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

#[cfg(target_os = "linux")]
fn hubbub_installed() -> bool {
    // the desktop file Hubbub's packages install says it takes x-scheme-handler/hubbub
    output("xdg-mime", &["query", "default", "x-scheme-handler/hubbub"]).is_some_and(|s| !s.is_empty())
}

#[cfg(target_os = "linux")]
fn talk_installed() -> Option<String> {
    output("flatpak", &["info", TALK_FLATPAK_ID]).map(|_| format!("flatpak:{TALK_FLATPAK_ID}"))
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn hubbub_installed() -> bool {
    false
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn talk_installed() -> Option<String> {
    None
}

// ---- opening ----

/// Starts Nextcloud Talk, or brings it forward when it runs (it keeps one window).
fn start_talk(at: &str) -> std::io::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.args(["-b", at]);
        c
    } else if let Some(id) = at.strip_prefix("flatpak:") {
        let mut c = Command::new("flatpak");
        c.args(["run", id]);
        c
    } else {
        Command::new(at)
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ())
}

/// Puts text on the clipboard with the system's own tool; false when there is none (Linux without wl-copy, xclip or xsel).
fn copy(text: &str) -> bool {
    use std::io::Write;
    let tools: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("clip", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])]
    };
    tools.iter().any(|(cmd, args)| {
        let Ok(mut child) = quiet(&mut Command::new(cmd))
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
        wrote && child.wait().is_ok_and(|s| s.success())
    })
}

/// Opens the conversation in `app`. The answer tells the page what happened: `copied` when Nextcloud Talk was started with
/// the link on the clipboard (false: it couldn't be copied, so the page offers to).
pub fn open_in(app: TalkApp, url: &Url, apps: &Apps) -> Result<Value, String> {
    match app {
        TalkApp::Hubbub => {
            open::that_detached(hubbub_link(url)).map(|_| json!({ "app": "hubbub" })).map_err(|e| e.to_string())
        }
        TalkApp::Talk => {
            let at = apps.talk.as_deref().ok_or("Nextcloud Talk was not found")?;
            let copied = copy(url.as_str());
            start_talk(at).map_err(|e| e.to_string())?;
            Ok(json!({ "app": "talk", "copied": copied }))
        }
        TalkApp::Web => open::that_detached(url.as_str()).map(|_| json!({ "app": "web" })).map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_conversation_links_are_opened() {
        for ok in [
            "https://cloud.example.org/call/abcd1234",
            "https://cloud.example.org/nc/index.php/call/AbCd1234/",
            "http://localhost:8080/call/wxyz#message_12",
        ] {
            assert!(talk_url(ok).is_some(), "{ok}");
        }
        for bad in [
            "hubbub://cloud.example.org/call/abcd1234",
            "file:///call/abcd1234",
            "https://user:pw@cloud.example.org/call/abcd1234",
            "https://cloud.example.org/call/abc",
            "https://cloud.example.org/call/abcd-1234",
            "https://cloud.example.org/call/abcd1234#message_",
            "https://cloud.example.org/call/abcd1234#other",
            "https://cloud.example.org/call/abcd1234?x=1",
            "https://cloud.example.org/apps/files",
            "javascript:alert(1)//call/abcd1234",
        ] {
            assert!(talk_url(bad).is_none(), "{bad}");
        }
        assert!(talk_url(&format!("https://cloud.example.org/call/{}", "a".repeat(65))).is_none());
        assert!(talk_url(&format!("https://e.org/{}/call/abcd", "x".repeat(2050))).is_none());
    }

    #[test]
    fn hubbub_links_swap_the_scheme() {
        let u = talk_url("https://cloud.example.org/nc/call/abcd1234#message_7").unwrap();
        assert_eq!(hubbub_link(&u), "hubbub://cloud.example.org/nc/call/abcd1234#message_7");
        let u = talk_url("http://localhost:8080/call/wxyz").unwrap();
        assert_eq!(hubbub_link(&u), "hubbub://localhost:8080/call/wxyz");
    }

    #[test]
    fn the_app_is_chosen_as_before() {
        let both = Apps { hubbub: true, talk: Some("t".into()) };
        let hubbub = Apps { hubbub: true, talk: None };
        let talk = Apps { hubbub: false, talk: Some("t".into()) };
        let none = Apps::default();
        assert_eq!(decide(&both, None, None), Decision::Ask);
        assert_eq!(decide(&both, Some(TalkApp::Talk), None), Decision::Open(TalkApp::Talk));
        assert_eq!(decide(&both, Some(TalkApp::Talk), Some(TalkApp::Hubbub)), Decision::Open(TalkApp::Hubbub));
        assert_eq!(decide(&hubbub, None, None), Decision::Open(TalkApp::Hubbub));
        assert_eq!(decide(&talk, None, None), Decision::Open(TalkApp::Talk));
        assert_eq!(decide(&none, None, None), Decision::Open(TalkApp::Web));
        // a saved app that is gone counts as nothing saved; so does a pick that isn't there
        assert_eq!(decide(&talk, Some(TalkApp::Hubbub), None), Decision::Open(TalkApp::Talk));
        assert_eq!(decide(&none, None, Some(TalkApp::Talk)), Decision::Open(TalkApp::Web));
        assert_eq!(decide(&both, Some(TalkApp::Web), None), Decision::Open(TalkApp::Web));
        assert_eq!(TalkApp::parse("talk").map(TalkApp::name), Some("talk"));
        assert_eq!(TalkApp::parse("other"), None);
    }
}

#[cfg(test)]
mod live {
    /// `cargo test -p brevduva --bin brevduva live_detect -- --ignored --nocapture`: what this computer has.
    #[test]
    #[ignore]
    fn live_detect() {
        println!("detected: {:?}", super::detect());
    }
}
