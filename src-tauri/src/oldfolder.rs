//! A data folder from Brevduva 0.x (the Electron app 0.11, or 0.12) that no 1.x opened yet: its accounts are still in
//! 0.x's PostgreSQL database (`postgres/`). 1.0 to 1.2 moved that into SQLite on their first start; 1.3 has no
//! PostgreSQL to read it with, so such a folder gets a screen instead (splash/old-data.html): open Brevduva 1.2.9 once,
//! which moves the accounts, then come back to this version. A button downloads 1.2.9 for this system.
//!
//! "Start fresh instead" makes an empty store beside the old database and starts as a new folder. The old database is
//! never deleted or changed, here or anywhere in 1.3: it stays in the folder as it was.
//!
//! Nothing in the folder is touched while the screen shows: no store is made, the data key isn't read or moved, and
//! `postgres/` is only looked at (`look`).

use std::path::Path;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use brevduva_core::store::{Store, FILE};

use crate::{data_dir, leftovers, log, read_config, MAIN};

/// 0.x's database folder in the data folder, and the file PostgreSQL keeps in every database folder it made.
const OLD: &str = "postgres";
const PG_VERSION: &str = "PG_VERSION";
/// The setting 1.x's move wrote into the new store when it was done.
const MOVED: &str = "moved_from_postgres";

/// Brevduva 1.2.9 on GitHub: the release that still moves a 0.x folder, and its files for each system.
pub struct Release {
    pub version: &'static str,
    /// The release's page, with every file (the .deb and .rpm too).
    pub page: &'static str,
    pub mac_arm64: File,
    pub windows_x64: File,
    pub linux_appimage: File,
}

/// One of the release's files: its address and its size in bytes (as GitHub lists it), said under the button.
pub struct File {
    pub url: &'static str,
    pub bytes: u64,
}

impl File {
    /// The file's name: the address's last part.
    pub fn name(&self) -> &'static str {
        self.url.rsplit('/').next().unwrap_or(self.url)
    }

    /// Its size as the screen says it: whole megabytes (MiB), rounded down ("76 MB").
    pub fn size(&self) -> String {
        format!("{} MB", self.bytes / (1024 * 1024))
    }
}

pub const RELEASE: Release = Release {
    version: "1.2.9",
    page: "https://github.com/martindahlswe/brevduva/releases/tag/v1.2.9",
    mac_arm64: File {
        url: "https://github.com/martindahlswe/brevduva/releases/download/v1.2.9/Brevduva-1.2.9-arm64-mac.dmg",
        bytes: 79_539_703,
    },
    windows_x64: File {
        url: "https://github.com/martindahlswe/brevduva/releases/download/v1.2.9/Brevduva-1.2.9-x64-setup.exe",
        bytes: 39_451_827,
    },
    linux_appimage: File {
        url: "https://github.com/martindahlswe/brevduva/releases/download/v1.2.9/Brevduva-1.2.9-x86_64.AppImage",
        bytes: 118_278_648,
    },
};

/// What the data folder is, as far as 0.x's database goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// No 0.x database, or one beside a store that didn't come from it ("Start fresh", or a folder put together by
    /// hand): start as usual and leave `postgres/` alone.
    Usual,
    /// 0.x's database and no store: the screen.
    Old,
    /// 1.x moved it, but stopped before renaming `postgres/` to `postgres-before-1.0/` (`finish_move`).
    Moved,
}

/// What the folder is, only looking at it (nothing is made or opened for writing, except a store that is there already).
pub fn look(data: &Path) -> Folder {
    if !data.join(OLD).join(PG_VERSION).is_file() {
        return Folder::Usual;
    }
    if !data.join(FILE).exists() {
        return Folder::Old;
    }
    match Store::open(data).and_then(|s| s.setting(MOVED)) {
        Ok(Some(_)) => Folder::Moved,
        _ => Folder::Usual,
    }
}

/// A move 1.x finished but couldn't rename after: `postgres/` becomes `postgres-before-1.0/` (or `-2` …), as 1.x would
/// have, so it is removed after 90 days (leftovers.rs). Only renamed, never changed.
pub fn finish_move(data: &Path) -> std::io::Result<()> {
    let mut to = data.join(leftovers::KEPT);
    let mut n = 2;
    while to.exists() {
        to = data.join(format!("{}-{n}", leftovers::KEPT));
        n += 1;
    }
    std::fs::rename(data.join(OLD), to)
}

/// "Start fresh instead": an empty store beside the old database, so the next start opens a new folder. `postgres/`
/// is not touched.
pub fn start_fresh(data: &Path) -> Result<(), String> {
    if look(data) != Folder::Old {
        return Ok(());
    }
    Store::open(data).map(drop).map_err(|e| e.to_string())
}

/// What the screen offers on this system.
pub struct Offer {
    /// "mac", "windows", "linux", "nix" (installed with Nix: no .deb, the AppImage), "other" (no file for this system:
    /// the release page).
    pub kind: &'static str,
    /// The file the big button downloads; none: it opens the release page.
    pub file: Option<&'static File>,
}

impl Offer {
    /// The big button's address.
    pub fn download(&self) -> &'static str {
        self.file.map_or(RELEASE.page, |f| f.url)
    }
}

/// The file for a system (`std::env::consts` OS and ARCH), installed with Nix or not.
pub fn offer(os: &str, arch: &str, nix: bool) -> Offer {
    let (kind, file) = match (os, arch) {
        ("macos", "aarch64") => ("mac", Some(&RELEASE.mac_arm64)),
        // the x64 installer runs on Windows on Arm too
        ("windows", _) => ("windows", Some(&RELEASE.windows_x64)),
        ("linux", "x86_64") if nix => ("nix", Some(&RELEASE.linux_appimage)),
        ("linux", "x86_64") => ("linux", Some(&RELEASE.linux_appimage)),
        _ => ("other", None),
    };
    Offer { kind, file }
}

/// Installed with Nix (nix/package.nix): the program runs from the read-only Nix store, as updater.rs also checks.
fn installed_with_nix() -> bool {
    cfg!(target_os = "linux") && std::env::current_exe().is_ok_and(|e| e.starts_with("/nix/store"))
}

/// Puts the screen in the main window, in place of the splash page (whose folder it shares).
pub fn show(app: &AppHandle) {
    log(&format!(
        "the data folder has Brevduva 0.x's database ({OLD}/) and no store: showing how to move it with {}",
        RELEASE.version
    ));
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.eval("location.replace('old-data.html')");
    }
}

/// The screen's words and links (splash/old-data.html asks once it loads).
#[tauri::command]
pub fn old_folder(app: AppHandle, webview: tauri::WebviewWindow) -> Value {
    if webview.label() != MAIN {
        return Value::Null;
    }
    let o = offer(std::env::consts::OS, std::env::consts::ARCH, installed_with_nix());
    json!({
        "lang": read_config(&app)["language"].as_str(),
        "kind": o.kind,
        "download": o.download(),
        "file": o.file.map(|f| f.name()),
        "size": o.file.map(|f| f.size()),
        "page": RELEASE.page,
        "version": RELEASE.version,
        "folder": data_dir(&app).display().to_string(),
    })
}

/// "Start fresh instead", confirmed on the screen: an empty store, then the usual start (main.rs `start`).
#[tauri::command]
pub async fn old_folder_start_fresh(app: AppHandle, webview: tauri::WebviewWindow) -> Result<(), String> {
    if webview.label() != MAIN {
        return Err("not the main window".into());
    }
    let data = data_dir(&app);
    let d = data.clone();
    tauri::async_runtime::spawn_blocking(move || start_fresh(&d)).await.map_err(|e| e.to_string())??;
    log(&format!(
        "started fresh: a new store beside Brevduva 0.x's database, which stays as it was ({})",
        data.join(OLD).display()
    ));
    let _ = webview.eval(format!(
        "location.replace('index.html'); document.title = {}",
        serde_json::to_string(crate::APP_NAME).unwrap_or_default()
    ));
    tauri::async_runtime::spawn(crate::start(app));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "brevduva-oldfolder-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A 0.x folder as the Electron app (0.11) and 0.12 left it: `postgres/` with PG_VERSION and a few of PostgreSQL's
    /// files, the key file and config.json beside it.
    fn old_folder(name: &str) -> PathBuf {
        let d = folder(name);
        let pg = d.join(OLD);
        std::fs::create_dir_all(pg.join("base").join("1")).unwrap();
        std::fs::write(pg.join(PG_VERSION), "17\n").unwrap();
        std::fs::write(pg.join("postgresql.conf"), "listen_addresses = ''\n").unwrap();
        std::fs::write(pg.join("base").join("1").join("1259"), [0u8, 1, 2, 3, 255]).unwrap();
        std::fs::write(d.join("secret-key"), "a key\n").unwrap();
        std::fs::write(d.join("config.json"), "{\"port\":51234}").unwrap();
        d
    }

    /// Every file under `dir` with its bytes, and every folder: what "untouched" is checked against.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut out = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let rel = p.strip_prefix(dir).unwrap().to_path_buf();
                if e.file_type().unwrap().is_dir() {
                    out.insert(rel, None);
                    todo.push(p);
                } else {
                    out.insert(rel, Some(std::fs::read(&p).unwrap()));
                }
            }
        }
        out
    }

    #[test]
    fn a_0x_folder_gets_the_screen_and_nothing_in_it_is_touched() {
        let d = old_folder("screen");
        let before = snapshot(&d);
        assert_eq!(look(&d), Folder::Old);
        assert_eq!(look(&d), Folder::Old, "looking again changes nothing");
        assert_eq!(snapshot(&d), before, "no store made, no key moved, postgres/ as it was");
        assert!(!d.join(FILE).exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn start_fresh_leaves_the_old_database_byte_for_byte() {
        let d = old_folder("fresh");
        let before = snapshot(&d.join(OLD));
        start_fresh(&d).unwrap();
        assert!(d.join(FILE).exists(), "an empty store");
        assert_eq!(snapshot(&d.join(OLD)), before, "postgres/ untouched");
        assert_eq!(look(&d), Folder::Usual, "the next start opens the new store and leaves postgres/ alone");
        // and again: nothing more happens
        start_fresh(&d).unwrap();
        assert_eq!(snapshot(&d.join(OLD)), before);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_1x_folder_starts_as_before() {
        // a new folder, and one 1.x made or moved (the old database kept, or gone after 90 days)
        let d = folder("new");
        assert_eq!(look(&d), Folder::Usual);
        drop(Store::open(&d).unwrap());
        assert_eq!(look(&d), Folder::Usual);
        std::fs::create_dir_all(d.join(leftovers::KEPT)).unwrap();
        std::fs::write(d.join(leftovers::KEPT).join(PG_VERSION), "17\n").unwrap();
        assert_eq!(look(&d), Folder::Usual);
        // an empty postgres/ that PostgreSQL never made a database in is not 0.x's data
        std::fs::create_dir_all(d.join(OLD)).unwrap();
        assert_eq!(look(&d), Folder::Usual);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_move_1x_finished_is_only_renamed() {
        let d = old_folder("moved");
        Store::open(&d).unwrap().set_setting(MOVED, Some("2026-01-01T00:00:00.000Z")).unwrap();
        std::fs::create_dir_all(d.join(leftovers::KEPT)).unwrap();
        let before = snapshot(&d.join(OLD));
        assert_eq!(look(&d), Folder::Moved);
        finish_move(&d).unwrap();
        assert!(!d.join(OLD).exists());
        assert_eq!(
            snapshot(&d.join(format!("{}-2", leftovers::KEPT))),
            before,
            "renamed as it was, beside the one kept before"
        );
        assert_eq!(look(&d), Folder::Usual);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_download_for_each_system() {
        let pick = |os, arch, nix| {
            let o = offer(os, arch, nix);
            (o.kind, o.download(), o.file.map(|f| (f.name(), f.size())))
        };
        assert_eq!(
            pick("macos", "aarch64", false),
            ("mac", RELEASE.mac_arm64.url, Some(("Brevduva-1.2.9-arm64-mac.dmg", "75 MB".to_string())))
        );
        assert_eq!(
            pick("windows", "x86_64", false),
            ("windows", RELEASE.windows_x64.url, Some(("Brevduva-1.2.9-x64-setup.exe", "37 MB".to_string())))
        );
        assert_eq!(pick("windows", "aarch64", false).1, RELEASE.windows_x64.url);
        let appimage = Some(("Brevduva-1.2.9-x86_64.AppImage", "112 MB".to_string()));
        assert_eq!(pick("linux", "x86_64", false), ("linux", RELEASE.linux_appimage.url, appimage.clone()));
        assert_eq!(pick("linux", "x86_64", true), ("nix", RELEASE.linux_appimage.url, appimage));
        // no 1.2.9 built for these: the release page, with every file
        assert_eq!(pick("macos", "x86_64", false), ("other", RELEASE.page, None));
        assert_eq!(pick("linux", "aarch64", false).1, RELEASE.page);
    }

    #[test]
    fn the_links_are_well_formed_and_name_1_2_8() {
        let files = [RELEASE.mac_arm64.url, RELEASE.windows_x64.url, RELEASE.linux_appimage.url];
        let base = format!("https://github.com/martindahlswe/brevduva/releases/download/v{}/", RELEASE.version);
        for link in files {
            let u = tauri::Url::parse(link).unwrap();
            assert_eq!((u.scheme(), u.host_str()), ("https", Some("github.com")), "{link}");
            assert!(link.starts_with(&base), "{link}");
            let file = &link[base.len()..];
            assert!(file.starts_with(&format!("Brevduva-{}-", RELEASE.version)) && !file.contains('/'), "{link}");
            assert!(u.query().is_none() && u.fragment().is_none(), "{link}");
        }
        assert!(RELEASE.mac_arm64.url.ends_with("-arm64-mac.dmg"));
        assert!(RELEASE.windows_x64.url.ends_with("-x64-setup.exe"));
        assert!(RELEASE.linux_appimage.url.ends_with("-x86_64.AppImage"));
        let page = tauri::Url::parse(RELEASE.page).unwrap();
        assert_eq!(page.scheme(), "https");
        assert_eq!(
            RELEASE.page,
            format!("https://github.com/martindahlswe/brevduva/releases/tag/v{}", RELEASE.version)
        );
        assert_eq!(RELEASE.version, "1.2.9");
    }
}
