//! The core's log: what went wrong in the background (a sync, the outbox, an invitation), on stderr and, once the app
//! says where ([`to_file`]), in `logs/service.log` in the data folder, as NCMail's service wrote it under 0.12. A file
//! over 10 MB is moved to `service.log.1` first, as the launcher did. Never a password or a key: callers write errors.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);
const MAX: u64 = 10 * 1024 * 1024;

/// From now on lines go to this file too (its folder is made when needed).
pub fn to_file(path: PathBuf) {
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

/// The log file, once there is one (None while another thread writes to it).
pub fn path() -> Option<PathBuf> {
    FILE.try_lock().ok().and_then(|f| f.clone())
}

/// A line for the log.
pub fn line(msg: &str) {
    eprintln!("brevduva: {msg}");
    let file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = file.as_ref() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX) {
        let mut old = path.clone().into_os_string();
        old.push(".1");
        let _ = std::fs::rename(path, old);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {msg}", chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ"));
    }
}

/// `note!("sync failed: {e}")`: a line for the log, formatted as `format!` does.
#[macro_export]
macro_rules! note {
    ($($arg:tt)*) => { $crate::log::line(&format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_and_moves_a_full_file_aside() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("logs").join("service.log");
        super::to_file(path.clone());
        crate::note!("outbox failed: {}", "no route");
        let text = std::fs::read_to_string(&path).unwrap();
        // other tests may write lines meanwhile: look for this one
        assert!(text.contains("Z outbox failed: no route\n"), "{text}");
        std::fs::write(&path, vec![b'x'; (super::MAX + 1) as usize]).unwrap();
        crate::note!("again");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("Z again\n") && !text.contains("xxx"), "{}", &text[..text.len().min(200)]);
        assert!(d.path().join("logs").join("service.log.1").exists());
        *super::FILE.lock().unwrap() = None;
    }
}
