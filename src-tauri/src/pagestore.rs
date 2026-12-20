//! What the page remembered under Electron: its localStorage (theme, layout, last folder, reader settings), which Chromium
//! keeps in the profile in the data folder (`Local Storage/leveldb`). A new webview starts with none of it, so the
//! entries are read once here and handed to the page on its first load (docs/history/rust-tauri-plan.md, "Moving people over
//! from Electron", item 4). The page's own copy wins where it already has a key.
//!
//! Chromium's layout: one LevelDB database for every origin. An entry's key is `_` + origin + `\0` + the page's key, and
//! both that key and the value start with a byte that says how the text is stored: 0 is UTF-16LE, 1 is Latin-1.

use std::path::Path;

/// The entries the page at `origin` (http://127.0.0.1:<port>) had under Electron. If none were kept for that origin but
/// one other loopback origin has some, that one's (the port changed at some point). Empty when there's nothing to read.
pub fn electron_entries(data: &Path, origin: &str) -> Vec<(String, String)> {
    let source = data.join("Local Storage").join("leveldb");
    if !source.join("CURRENT").exists() {
        return vec![];
    }
    // LevelDB writes while it opens (it replays its log and takes a lock), so it reads a copy: Electron's own files stay
    // as they are. The copy goes in a new folder only this user can open (the temp folder may be shared by every user),
    // so no one else can read it, swap its files or have it written through a link of theirs
    let result = fresh_private_dir(&std::env::temp_dir(), "brevduva-localstorage-")
        .map_err(|e| e.to_string())
        .and_then(|copy| {
            let read = copy_dir(&source, &copy).map_err(|e| e.to_string()).and_then(|_| read(&copy));
            let _ = std::fs::remove_dir_all(&copy);
            read
        });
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
    let mut others: Vec<&str> =
        all.iter().map(|(o, _, _)| o.as_str()).filter(|o| o.starts_with("http://127.0.0.1:")).collect();
    others.dedup();
    match others.as_slice() {
        [one] => all.iter().filter(|(o, _, _)| o == one).map(|(_, k, v)| (k.clone(), v.clone())).collect(),
        _ => vec![],
    }
}

/// Copies the files of `from` into `to`, a folder made for it: each one new (an existing file or link there is an
/// error, never written through).
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name() != "LOCK" && entry.file_type()?.is_file() {
            let mut dest = std::fs::OpenOptions::new().write(true).create_new(true).open(to.join(entry.file_name()))?;
            std::io::copy(&mut std::fs::File::open(entry.path())?, &mut dest)?;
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
        (0, rest) => {
            String::from_utf16(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()).ok()
        }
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

/// A new folder in `parent` that only this user can open, under a random name (after `prefix`), for files that must
/// not be swapped or read by anyone else. The temp folder may be shared by every user (Linux): an existing folder or
/// link of that name is never used, as someone else may have put it there, and the folder is made with its mode in one
/// step, so it is never open to others in between.
pub fn fresh_private_dir(parent: &Path, prefix: &str) -> std::io::Result<std::path::PathBuf> {
    let mut last = None;
    for _ in 0..8 {
        let b: [u8; 6] = rand::random();
        let name: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let dir = parent.join(format!("{prefix}{name}"));
        match make_private_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free name")))
}

/// Makes `dir` (0700 on unix), failing if anything is there already.
fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_folder_is_new_and_for_this_user_only() {
        let t = std::env::temp_dir().join(format!("brevduva-private-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let (a, b) = (fresh_private_dir(&t, "bd-").unwrap(), fresh_private_dir(&t, "bd-").unwrap());
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("bd-"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // a folder or link already there is never used
        assert!(make_private_dir(&a).is_err());
        #[cfg(unix)]
        {
            let link = t.join("link");
            std::os::unix::fs::symlink(&a, &link).unwrap();
            assert!(make_private_dir(&link).is_err());
        }
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn the_copy_never_writes_through_a_file_or_link_already_there() {
        let base = std::env::temp_dir().join(format!(
            "brevduva-pagestore-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let (from, to, other) = (base.join("from"), base.join("to"), base.join("other"));
        for d in [&from, &to] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(from.join("CURRENT"), b"MANIFEST-000001\n").unwrap();
        std::fs::write(&other, b"keep me").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, to.join("CURRENT")).unwrap();
        #[cfg(not(unix))]
        std::fs::write(to.join("CURRENT"), b"there before").unwrap();
        assert!(copy_dir(&from, &to).is_err());
        assert_eq!(std::fs::read(&other).unwrap(), b"keep me");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn reads_both_text_forms() {
        assert_eq!(text(&[1, b'a', 0xe5]).as_deref(), Some("aå"));
        assert_eq!(text(&[0, b'a', 0, 0xe5, 0]).as_deref(), Some("aå"));
        assert_eq!(text(&[2, b'a']), None);
    }
}
