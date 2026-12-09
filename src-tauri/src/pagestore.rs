//! What the page remembered under Electron: its localStorage (theme, layout, last folder, reader settings), which Chromium
//! keeps in the profile in the data folder (`Local Storage/leveldb`). A new webview starts with none of it, so the
//! entries are read once here and handed to the page on its first load (docs/rust-tauri-plan.md, "Moving people over
//! from Electron", item 4). The page's own copy wins where it already has a key.
//!
//! Chromium's layout: one LevelDB database for every origin. An entry's key is `_` + origin + `\0` + the page's key, and
//! both that key and the value start with a byte that says how the text is stored: 0 is UTF-16LE, 1 is Latin-1.

use std::path::{Path, PathBuf};

/// The entries the page at `origin` (http://127.0.0.1:<port>) had under Electron. If none were kept for that origin but
/// one other loopback origin has some, that one's (the port changed at some point). Empty when there's nothing to read.
pub fn electron_entries(data: &Path, origin: &str) -> Vec<(String, String)> {
    let source = data.join("Local Storage").join("leveldb");
    if !source.join("CURRENT").exists() {
        return vec![];
    }
    // LevelDB writes while it opens (it replays its log and takes a lock), so it reads a copy: Electron's own files stay
    // as they are
    let copy = std::env::temp_dir().join(format!("brevduva-localstorage-{}", std::process::id()));
    let result = copy_dir(&source, &copy).map_err(|e| e.to_string()).and_then(|_| read(&copy));
    let _ = std::fs::remove_dir_all(&copy);
    let all = match result {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[shell] could not read what the page remembered under Electron: {e}");
            return vec![];
        }
    };
    let mine: Vec<_> = all.iter().filter(|(o, _, _)| o == origin).map(|(_, k, v)| (k.clone(), v.clone())).collect();
    if !mine.is_empty() {
        return mine;
    }
    let mut others: Vec<&str> = all.iter().map(|(o, _, _)| o.as_str()).filter(|o| o.starts_with("http://127.0.0.1:")).collect();
    others.dedup();
    match others.as_slice() {
        [one] => all.iter().filter(|(o, _, _)| o == one).map(|(_, k, v)| (k.clone(), v.clone())).collect(),
        _ => vec![],
    }
}

fn copy_dir(from: &Path, to: &PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name() != "LOCK" && entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Every (origin, key, value) in the database.
fn read(dir: &Path) -> Result<Vec<(String, String, String)>, String> {
    use rusty_leveldb::{LdbIterator, Options, DB};
    let options = Options { create_if_missing: false, ..Options::default() };
    let mut db = DB::open(dir, options).map_err(|e| e.to_string())?;
    let mut it = db.new_iter().map_err(|e| e.to_string())?;
    let mut out = vec![];
    while it.advance() {
        let Some((k, v)) = it.current() else { continue };
        let Some(rest) = k.strip_prefix(b"_") else { continue }; // META:… and VERSION are Chromium's own
        let Some(nul) = rest.iter().position(|&b| b == 0) else { continue };
        let origin = String::from_utf8_lossy(&rest[..nul]).into_owned();
        if let (Some(key), Some(value)) = (text(&rest[nul + 1..]), text(&v)) {
            out.push((origin, key, value));
        }
    }
    Ok(out)
}

/// Chromium's stored text: a format byte, then UTF-16LE (0) or Latin-1 (1).
fn text(b: &[u8]) -> Option<String> {
    match b.split_first()? {
        (0, rest) => String::from_utf16(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).ok(),
        (1, rest) => Some(rest.iter().map(|&c| c as char).collect()),
        _ => None,
    }
}

/// The script that puts the entries into the page's localStorage before the page's own scripts run, the first time the
/// app's page loads (a marker key says it was done).
pub fn import_script(entries: &[(String, String)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let data = serde_json::to_string(entries).unwrap();
    format!(
        r#"(() => {{
  if (location.protocol !== "http:") return;
  try {{
    if (localStorage.getItem("brevduva:from-electron")) return;
    for (const [k, v] of {data}) if (localStorage.getItem(k) === null) localStorage.setItem(k, v);
    localStorage.setItem("brevduva:from-electron", new Date().toISOString());
  }} catch (e) {{ console.error("could not bring over what the page remembered", e); }}
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_text_forms() {
        assert_eq!(text(&[1, b'a', 0xe5]).as_deref(), Some("aå"));
        assert_eq!(text(&[0, b'a', 0, 0xe5, 0]).as_deref(), Some("aå"));
        assert_eq!(text(&[2, b'a']), None);
    }
}
