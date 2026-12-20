//! Electron's leftovers in the data folder: Chromium's profile (caches, cookies, `Local Storage` and so on), which the
//! Tauri app has no use for once it has taken over (docs/history/rust-tauri-plan.md, "Moving people over from Electron", item
//! 5). They go after the second start whose mail service came up: by then the page has taken over what it remembered
//! under Electron (pagestore.rs) on a start before.
//!
//! Only names Chromium writes are deleted; the app's own files (`config.json`, `postgres`, `uploads`, `logs`, `run`,
//! `secret-key*`, `trusted-certs.pem`) and anything unknown stay. So does Chromium's `Local State`, always: on Windows
//! it holds the DPAPI-wrapped key that `secret-key.enc` needs, so if the app's own key entry is ever lost (a moved
//! profile, cleared credentials) the data key can still be read from there again (service.rs `data_key`); it's a few
//! hundred bytes. Nothing is deleted while an Electron Brevduva runs on the same folder.
//!
//! And 0.x's PostgreSQL database, kept by 1.x's move as `postgres-before-1.0/` for going back: removed once it is
//! [`KEEP_FOR_DAYS`] old ([`remove_kept_database`]). `postgres/` itself, a folder no 1.x moved yet, is never touched.

use std::path::{Path, PathBuf};

use brevduva_core::store::{Store, FILE};

/// The old database as 1.x's move kept it (`-2`, `-3` … when the name was taken).
pub const KEPT: &str = "postgres-before-1.0";
/// When 1.x's move finished, in milliseconds (a setting in the store): from then `KEPT` stays `KEEP_FOR_DAYS`.
const MOVED_MS: &str = "moved_from_postgres_ms";
/// How long the old database is kept after the move, for going back to 0.x.
const KEEP_FOR_DAYS: i64 = 90;

/// What Chromium (Electron 45) keeps in the profile.
const CHROMIUM: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GPUPersistentCache",
    "GraphiteDawnCache",
    "ShaderCache",
    "Shared Dictionary",
    "SharedStorage",
    "blob_storage",
    "Session Storage",
    "Local Storage",
    "IndexedDB",
    "Service Worker",
    "WebStorage",
    "databases",
    "shared_proto_db",
    "VideoDecodeStats",
    "Network",
    "Cookies",
    "Cookies-journal",
    "DIPS",
    "DIPS-wal",
    "DIPS-shm",
    "DIPS-journal",
    "Network Persistent State",
    "TransportSecurity",
    "Trust Tokens",
    "Trust Tokens-journal",
    "Extension State",
    "Preferences",
    "Dictionaries",
    "Crashpad",
    "declarative_performance_observer.db",
    "declarative_performance_observer.db-journal",
    "SingletonCookie",
    "SingletonSocket",
    "SingletonLock",
    "lockfile",
];
/// The starts counted so far, then "done".
const MARK: &str = "tauri-starts";
const STARTS: u32 = 2;

/// Called once the mail service is up: counts the start, and on the second deletes the leftovers.
pub fn after_clean_start(data: &Path) {
    let mark = data.join(MARK);
    let seen = std::fs::read_to_string(&mark).unwrap_or_default();
    if seen.trim() == "done" {
        return;
    }
    let starts = seen.trim().parse::<u32>().unwrap_or(0) + 1;
    if starts < STARTS {
        let _ = std::fs::write(&mark, starts.to_string());
        return;
    }
    if electron_running(data) {
        eprintln!("[shell] Electron's Brevduva is running on this folder: its files stay for now");
        return;
    }
    let removed = remove(data);
    let _ = std::fs::write(&mark, "done");
    eprintln!(
        "[shell] removed what Electron left in the data folder: {}",
        if removed.is_empty() { "nothing".into() } else { removed.join(", ") }
    );
}

fn remove(data: &Path) -> Vec<String> {
    let mut removed = vec![];
    for name in CHROMIUM {
        let path = data.join(name);
        // symlink_metadata: SingletonLock and its kin are symbolic links, often to nothing
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let gone = if meta.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        if gone.is_ok() {
            removed.push((*name).to_string());
        }
    }
    removed
}

/// Whether an Electron Brevduva holds the folder. macOS and Linux: Chromium's `SingletonLock` is a symbolic link to
/// "<host>-<pid>", there while it runs (and after a crash); a process with that number means it may be running.
/// Windows: Chromium keeps `lockfile` open while it runs, so it can't be deleted then.
fn electron_running(data: &Path) -> bool {
    #[cfg(unix)]
    {
        let Ok(target) = std::fs::read_link(data.join("SingletonLock")) else { return false };
        let target = target.to_string_lossy().into_owned();
        let Some(pid) = target.rsplit('-').next().and_then(|p| p.parse::<u32>().ok()) else { return false };
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(true)
    }
    #[cfg(windows)]
    {
        let lock = data.join("lockfile");
        lock.exists() && std::fs::remove_file(&lock).is_err()
    }
}

/// Removes the old database 1.x's move kept (`postgres-before-1.0`, `-2` …) once it is `KEEP_FOR_DAYS` old; returns
/// what was removed. A folder moved before the time was recorded starts counting now. Never touches `postgres/`.
pub fn remove_kept_database(data: &Path, now_ms: i64) -> Result<Vec<PathBuf>, String> {
    let kept: Vec<PathBuf> = match std::fs::read_dir(data) {
        Ok(entries) => entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| {
                e.file_name().to_str().is_some_and(|n| {
                    n == KEPT
                        || n.strip_prefix(KEPT)
                            .and_then(|r| r.strip_prefix('-'))
                            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
                })
            })
            .map(|e| e.path())
            .collect(),
        Err(_) => return Ok(Vec::new()),
    };
    if kept.is_empty() || !data.join(FILE).exists() {
        return Ok(Vec::new());
    }
    let store = Store::open(data).map_err(|e| e.to_string())?;
    let Some(since) = store.setting(MOVED_MS).map_err(|e| e.to_string())?.and_then(|v| v.parse::<i64>().ok()) else {
        store.set_setting(MOVED_MS, Some(&now_ms.to_string())).map_err(|e| e.to_string())?;
        return Ok(Vec::new());
    };
    if now_ms - since < KEEP_FOR_DAYS * 24 * 60 * 60 * 1000 {
        return Ok(Vec::new());
    }
    for k in &kept {
        std::fs::remove_dir_all(k).map_err(|e| format!("removing {}: {e}", k.display()))?;
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftovers_go_on_the_second_start_and_the_rest_stays() {
        let dir = std::env::temp_dir().join(format!("brevduva-leftovers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["Cache/x", "Local Storage/leveldb", "postgres", "uploads", "logs", "Something Else"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in [
            "config.json",
            "secret-key.enc",
            "secret-key.check",
            "trusted-certs.pem",
            "Cookies",
            "Preferences",
            "Local State",
        ] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("somehost-999999999", dir.join("SingletonLock")).unwrap();

        after_clean_start(&dir);
        assert!(dir.join("Cache").exists(), "the first start keeps them");
        after_clean_start(&dir);
        for gone in ["Cache", "Local Storage", "Cookies", "Preferences"] {
            assert!(!dir.join(gone).exists(), "{gone} is gone");
        }
        #[cfg(unix)]
        assert!(std::fs::symlink_metadata(dir.join("SingletonLock")).is_err(), "a stale lock is gone");
        // Local State stays on every system, with or without the app's own key entry (secret-key.check)
        for kept in [
            "postgres",
            "uploads",
            "logs",
            "Something Else",
            "config.json",
            "secret-key.enc",
            "trusted-certs.pem",
            "Local State",
        ] {
            assert!(dir.join(kept).exists(), "{kept} stays");
        }
        assert_eq!(std::fs::read_to_string(dir.join(MARK)).unwrap(), "done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn nothing_goes_while_electron_runs() {
        let dir = std::env::temp_dir().join(format!("brevduva-leftovers-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Cache")).unwrap();
        // this test's own process stands in for a running Electron
        std::os::unix::fs::symlink(format!("somehost-{}", std::process::id()), dir.join("SingletonLock")).unwrap();
        std::fs::write(dir.join(MARK), "1").unwrap();
        after_clean_start(&dir);
        assert!(dir.join("Cache").exists());
        assert_eq!(std::fs::read_to_string(dir.join(MARK)).unwrap(), "1", "it tries again next start");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_kept_database_goes_after_90_days() {
        let d = std::env::temp_dir().join(format!("brevduva-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let day = 24 * 60 * 60 * 1000;
        for n in [KEPT, "postgres-before-1.0-2", "postgres-before-1.0-x", "postgres"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        // no store yet: nothing happens
        assert!(remove_kept_database(&d, 0).unwrap().is_empty());
        drop(Store::open(&d).unwrap());
        // moved before the time was kept: counting starts now
        assert!(remove_kept_database(&d, 1000 * day).unwrap().is_empty());
        assert!(remove_kept_database(&d, 1089 * day).unwrap().is_empty());
        let mut gone = remove_kept_database(&d, 1090 * day).unwrap();
        gone.sort();
        assert_eq!(gone, [d.join(KEPT), d.join("postgres-before-1.0-2")]);
        assert!(d.join("postgres").exists() && d.join("postgres-before-1.0-x").exists());
        assert!(remove_kept_database(&d, 2000 * day).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
