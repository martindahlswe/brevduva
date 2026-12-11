//! Electron's leftovers in the data folder: Chromium's profile (caches, cookies, `Local Storage` and so on), which the
//! Tauri app has no use for once it has taken over (docs/rust-tauri-plan.md, "Moving people over from Electron", item
//! 5). They go after the second start whose mail service came up: by then the page has taken over what it remembered
//! under Electron (pagestore.rs) on a start before.
//!
//! Only names Chromium writes are deleted; the app's own files (`config.json`, `postgres`, `uploads`, `logs`, `run`,
//! `secret-key*`, `trusted-certs.pem`) and anything unknown stay. So does Chromium's `Local State`, always: on Windows
//! it holds the DPAPI-wrapped key that `secret-key.enc` needs, so if the app's own key entry is ever lost (a moved
//! profile, cleared credentials) the data key can still be read from there again (service.rs `data_key`); it's a few
//! hundred bytes. Nothing is deleted while an Electron Brevduva runs on the same folder.

use std::path::Path;

/// What Chromium (Electron 45) keeps in the profile.
const CHROMIUM: &[&str] = &[
    "Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "GPUPersistentCache",
    "GraphiteDawnCache", "ShaderCache", "Shared Dictionary", "SharedStorage", "blob_storage", "Session Storage",
    "Local Storage", "IndexedDB", "Service Worker", "WebStorage", "databases", "shared_proto_db", "VideoDecodeStats",
    "Network", "Cookies", "Cookies-journal", "DIPS", "DIPS-wal", "DIPS-shm", "DIPS-journal", "Network Persistent State",
    "TransportSecurity", "Trust Tokens", "Trust Tokens-journal", "Extension State", "Preferences", "Dictionaries",
    "Crashpad", "declarative_performance_observer.db", "declarative_performance_observer.db-journal", "SingletonCookie",
    "SingletonSocket", "SingletonLock", "lockfile",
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
    eprintln!("[shell] removed what Electron left in the data folder: {}", if removed.is_empty() { "nothing".into() } else { removed.join(", ") });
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
        std::process::Command::new("kill").args(["-0", &pid.to_string()]).output().map(|o| o.status.success()).unwrap_or(true)
    }
    #[cfg(windows)]
    {
        let lock = data.join("lockfile");
        lock.exists() && std::fs::remove_file(&lock).is_err()
    }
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
        for f in ["config.json", "secret-key.enc", "secret-key.check", "trusted-certs.pem", "Cookies", "Preferences", "Local State"] {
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
        for kept in ["postgres", "uploads", "logs", "Something Else", "config.json", "secret-key.enc", "trusted-certs.pem", "Local State"] {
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
}
