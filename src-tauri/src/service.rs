//! The mail service inside the app (phase 2 step 12): the Rust core, in place of 0.12's launcher (which started
//! PostgreSQL and NCMail's service with Node). There is no port: the window's page is on the app's own scheme, whose
//! requests the Tauri adapter answers in-process (adapters/tauri), its live updates come over a channel (the `events`
//! command), and the tray and the notifications ask the same routes in-process.
//!
//! A data folder from 0.x that no 1.x moved yet never gets here: main.rs shows oldfolder.rs's screen instead. The
//! launcher's other jobs come along: the data key (the app's keychain entry, else 0.12's plain file, else Electron's
//! safeStorage, else a new one), people's certificates from this computer's certificate store (certstore.rs, now, every
//! ten minutes and when the window comes to the front), and the web build, served by the same routes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use tauri::{AppHandle, Manager};

use brevduva_tauri_adapter::Adapter;

use crate::{bundled, data_dir, keystore, log, repo_root, saved, Shared, MAIN};

/// The core while it runs, with its routes.
pub struct Running {
    adapter: Adapter,
}

/// The core's routes, once it runs.
pub fn adapter(app: &AppHandle) -> Option<Adapter> {
    app.state::<Shared>().core.lock().unwrap().as_ref().map(|r| r.adapter.clone())
}

/// The key that encrypts stored passwords: the app's own keychain entry (kept since 0.12), else the plain file 0.12
/// and Electron keep when there is no keychain, else Electron's safeStorage (`secret-key.enc`), else a new folder's new
/// key.
///
/// The key belongs in the keychain, not beside the data it protects: whoever had a copy of the folder (a backup, a
/// synced folder) could otherwise read the stored passwords and keys. So a new key is kept in the keychain, and a key
/// found in the plain file is moved there. Only where no keychain can be used (Linux without a keyring) does the plain
/// file stay, as before. A move never risks the key: the plain file goes only once the keychain gave the same key back
/// the way the next start will read it, and anything else leaves the file as it was.
///
/// When the keychain can't be used or the move fails at any step, the app goes on with the key in the file, as before,
/// says so once in the window (the second value is true then: [`brevduva_core::Core::set_data_key_in_file`]), and tries
/// the move again at the next start. It never stops for that.
///
/// It stops only when there is no file and the keychain has the key (it was kept there before) but can't give it back
/// (a locked keychain or keyring, a folder copied from another computer): a new key would make everything sealed with
/// the old one unreadable for good, so it explains what to do instead. A folder with nothing sealed in it yet (no
/// database) just gets a new key.
fn data_key(data: &Path) -> Result<([u8; 32], bool), String> {
    data_key_in(&keystore::System, data)
}

fn data_key_in(store: &dyn keystore::Backend, data: &Path) -> Result<([u8; 32], bool), String> {
    let plain = data.join("secret-key");
    // the key stays in the plain file although this run uses a keychain: said once in the window
    let mut in_file = false;
    let (text, how) = match keystore::get_in(store, data) {
        Some(k) => {
            // a plain copy of the same key, left by an earlier start that could not remove it
            if std::fs::read_to_string(&plain).is_ok_and(|p| p.trim() == k.trim())
                && std::fs::remove_file(&plain).is_ok()
            {
                log("removed the plain secret-key file: the key is in the app's own keychain entry");
            }
            (k, "the app's own keychain entry")
        }
        None if plain.is_file() => {
            let text = std::fs::read_to_string(&plain).map_err(|e| format!("could not read the data key: {e}"))?;
            match keystore::keep(store, data, text.trim()) {
                Ok(()) => match std::fs::remove_file(&plain) {
                    Ok(()) => {
                        log("moved the data key from the plain secret-key file into the app's own keychain entry")
                    }
                    Err(e) => log(&format!(
                        "the data key is in the app's own keychain entry, but secret-key could not be removed: {e}"
                    )),
                },
                Err(e) => {
                    log(&format!("warning: the data key stays in the plain secret-key file, as it could not be kept in the keychain ({e}); it is tried again at the next start"));
                    in_file = store.used();
                }
            }
            (text, "secret-key")
        }
        None if data.join("secret-key.enc").is_file() => {
            // Electron's safeStorage (0.11 and before; and on Linux without a keyring the app's own entry can't be kept,
            // so it's read from there each time): read, then kept in the app's own entry where there is one, as 0.12 did
            let (key, how) = crate::safestorage::read_data_key(data)
                .map_err(|e| format!("could not read the data key Electron kept: {e}"))?;
            log(&format!("read the key with {how}"));
            match keystore::keep(store, data, &key) {
                Ok(()) => log("the key is now kept in the app's own keychain entry"),
                Err(e) => log(&format!(
                    "could not keep the key in the keychain ({e}): it's read from secret-key.enc again next time"
                )),
            }
            (key, "secret-key.enc")
        }
        None if store.used()
            && keystore::kept_before(data)
            && (data.join(brevduva_core::store::FILE).exists() || data.join("postgres").exists()) =>
        {
            return Err(crate::lang::tr(KEY_UNREADABLE).to_string());
        }
        None => {
            let mut k = [0u8; 32];
            rand::RngCore::fill_bytes(&mut rand::rng(), &mut k);
            let text = STANDARD.encode(k);
            std::fs::create_dir_all(data).map_err(|e| format!("could not make the data folder: {e}"))?;
            match keystore::keep(store, data, &text) {
                Ok(()) => (text, "a new key, kept in the app's own keychain entry"),
                Err(e) => {
                    log(&format!("warning: the new data key goes in a plain secret-key file, as it could not be kept in the keychain ({e}); it is tried again at the next start"));
                    in_file = store.used();
                    let mut o = std::fs::OpenOptions::new();
                    o.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        o.mode(0o600);
                    }
                    use std::io::Write;
                    o.open(&plain)
                        .and_then(|mut f| f.write_all(text.as_bytes()))
                        .map_err(|e| format!("could not keep the data key: {e}"))?;
                    (text, "a new key")
                }
            }
        }
    };
    log(&format!("the data key came from {how}"));
    STANDARD
        .decode(text.trim())
        .ok()
        .and_then(|k| <[u8; 32]>::try_from(k).ok())
        .map(|k| (k, in_file))
        .ok_or_else(|| format!("the key in {} is not one Brevduva made", data.display()))
}

/// Said when the start stops: the keychain has the key and can't give it back, and there is no key file.
const KEY_UNREADABLE: &str = "The key to your stored passwords is kept in this computer's keychain, and it can't be read right now. Unlock the keychain (on Linux, start the keyring or secret service), then open Brevduva again. If you kept a copy of this data folder's key file (secret-key), you can put it back in the folder instead. A data folder copied from another computer can't be opened without that computer's keychain or its key file.";

/// The web build: the app's resources, or the repository's (BREVDUVA_WEB says where else).
fn web_build(app: &AppHandle) -> PathBuf {
    match bundled(app) {
        Some(res) => res.join("web"),
        None => {
            std::env::var_os("BREVDUVA_WEB").map(PathBuf::from).unwrap_or_else(|| repo_root().join("ui").join("dist"))
        }
    }
}

/// Opens the core. Returns the page's origin (the app's own scheme).
pub async fn start(app: &AppHandle) -> Result<String, String> {
    let data = data_dir(app);
    log(&format!("data folder: {}", data.display()));
    let web = web_build(app);
    if !web.join("index.html").is_file() {
        return Err(format!(
            "{} is missing: build the page first (pnpm --dir ui build)",
            web.join("index.html").display()
        ));
    }
    let d = data.clone();
    let (key, key_in_file) =
        tauri::async_runtime::spawn_blocking(move || data_key(&d)).await.map_err(|e| e.to_string())??;

    // a move 1.x finished but stopped before renaming postgres/: renamed now, as 1.x would have (oldfolder.rs)
    if crate::oldfolder::look(&data) == crate::oldfolder::Folder::Moved {
        match crate::oldfolder::finish_move(&data) {
            Ok(()) => log("renamed postgres/ to postgres-before-1.0/: its data was moved over before"),
            Err(e) => log(&format!("could not rename postgres/, whose data was moved over before: {e}")),
        }
    }
    // 0.x's database, kept by 1.x's move for going back, removed once it's 90 days old (leftovers.rs)
    match crate::leftovers::remove_kept_database(
        &data,
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64),
    ) {
        Ok(gone) => {
            gone.iter().for_each(|p| log(&format!("removed the old database kept since the move: {}", p.display())))
        }
        Err(e) => log(&format!("could not remove the old database kept since the move: {e}")),
    }

    // what goes wrong in the background, in the logs folder as under 0.12
    brevduva_core::log::to_file(data.join("logs").join("service.log"));
    // people's certificates from this computer, for signed mail (as the launcher read them)
    let certs = data.join("trusted-certs.pem");
    brevduva_core::set_trusted_certs(certs.clone(), crate::certstore::source());
    refresh_certs(certs.clone());
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(600)).await;
            refresh_certs(certs.clone());
        }
    });

    let core =
        brevduva_core::Core::open(&data, key).await.map_err(|e| format!("could not open the mail storage: {e}"))?;
    // the window says once that the key stays in a file (and forgets it once the key is in the keychain)
    if let Err(e) = core.set_data_key_in_file(key_in_file).await {
        log(&format!("could not note where the data key is: {e}"));
    }
    // the checks' big mailbox (core/src/seed.rs), in bench builds only
    #[cfg(feature = "bench")]
    if let Some(n) = std::env::var("BREVDUVA_BENCH_SEED").ok().and_then(|v| v.parse::<u32>().ok()) {
        match core.bench_seed(n).await {
            Ok(what) => log(&format!("bench: {what}")),
            Err(e) => log(&format!("bench: could not fill the Inbox: {e}")),
        }
    }
    core.start_background();
    let origin = brevduva_tauri_adapter::origin();
    *app.state::<Shared>().core.lock().unwrap() = Some(Running { adapter: Adapter::new(core, Some(web)) });
    // mail in Spotlight, when switched on (spotlight.rs)
    crate::spotlight::start(app);

    // "certs" from the window coming to the front: read the store again
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
    let certs = data.join("trusted-certs.pem");
    tauri::async_runtime::spawn(async move {
        while let Some(line) = rx.recv().await {
            if line.trim() == "certs" {
                refresh_certs(certs.clone());
            }
        }
    });
    *app.state::<Shared>().to_backend.lock().unwrap() = Some(tx);
    log(&format!("the mail service is ready, in the app ({origin})"));
    Ok(origin)
}

/// Reads the certificate store again, off the async threads (it runs a program).
fn refresh_certs(file: PathBuf) {
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(n) = crate::certstore::sync(&file) {
            log(&format!("{n} certificates from {}", crate::certstore::source()));
        }
    });
}

/// The window's request on the app's scheme, answered by the core's routes (or 503 while it starts).
pub fn answer(app: &AppHandle, req: tauri::http::Request<Vec<u8>>, responder: tauri::UriSchemeResponder) {
    if req.uri().path() == crate::pagemove::IMPORT_PATH {
        if let Some(html) = crate::pagemove::import_page() {
            let mut r = tauri::http::Response::new(html.into_bytes());
            r.headers_mut().insert(
                tauri::http::header::CONTENT_TYPE,
                tauri::http::HeaderValue::from_static("text/html; charset=utf-8"),
            );
            responder.respond(r);
            return;
        }
    }
    let adapter = adapter(app);
    tauri::async_runtime::spawn(async move {
        match adapter {
            Some(a) => responder.respond(a.answer(req).await),
            None => {
                let mut r = tauri::http::Response::new(b"Brevduva is starting".to_vec());
                *r.status_mut() = tauri::http::StatusCode::SERVICE_UNAVAILABLE;
                responder.respond(r);
            }
        }
    });
}

/// The page's live updates (bridge.js gives it an EventSource for /api/events that reads them): each event as the
/// stream's `data:` JSON, until the window is gone.
/// One stream per webview: a page that loads again (or reconnects) asks anew, and the stream it had stops, as its
/// channel's callback went with the old page and sending to it would go on succeeding.
#[tauri::command]
pub async fn events(
    app: AppHandle,
    webview: tauri::Webview,
    channel: tauri::ipc::Channel<String>,
) -> Result<(), String> {
    let a = adapter(&app).ok_or("Brevduva is starting")?;
    let handle = a.forward_events(move |data| channel.send(data).is_ok());
    keep_stream(webview.label(), handle);
    Ok(())
}

/// The webview's stream from now on, in place of the one it had.
fn keep_stream(label: &str, handle: tokio::task::AbortHandle) {
    let mut streams = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = streams.get_or_insert_with(Default::default).insert(label.to_string(), handle) {
        old.abort();
    }
}

/// Each webview's live updates (`events`), by its label.
static STREAMS: std::sync::Mutex<Option<std::collections::HashMap<String, tokio::task::AbortHandle>>> =
    std::sync::Mutex::new(None);

/// A window closed: its stream stops, and is forgotten (each window has a label of its own, so it would stay forever).
pub fn window_gone(label: &str) {
    let gone = STREAMS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|s| s.remove(label));
    if let Some(h) = gone {
        h.abort();
    }
}

/// Stops the core: the window's requests get 503 from now on.
pub fn stop(app: &AppHandle) {
    if let Some(r) = app.state::<Shared>().core.lock().unwrap().take() {
        // the smart features' model goes first: left loaded, llama.cpp's Metal backend aborts the app as it exits
        r.adapter.core().unload_smart_model();
    }
}

/// A download the page asked for on the app's scheme: it went to a same-origin `/api/…` address answered with
/// `Content-Disposition: attachment` (an attachment, a message's .eml, a saved upload). WebKit makes no download from a
/// load on a custom scheme (it drops the navigation), so the shell asks the core for it in-process and saves it as the
/// download handler did: in a Save dialog (BREVDUVA_SPIKE_DOWNLOADS: straight into that folder, for the checks).
pub fn is_download(url: &tauri::Url) -> bool {
    url.path().starts_with("/api/") && !url.query_pairs().any(|(k, _)| k == "inline")
}

pub fn download(app: &AppHandle, url: tauri::Url) {
    let Some(a) = adapter(app) else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let path = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_string(),
        };
        let Ok(req) = tauri::http::Request::builder().uri(path).body(Vec::new()) else { return };
        let res = a.answer(req).await;
        let disposition = res
            .headers()
            .get(tauri::http::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if !res.status().is_success() || !disposition.to_ascii_lowercase().starts_with("attachment") {
            let why = serde_json::from_slice::<serde_json::Value>(res.body())
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| res.status().to_string());
            log(&format!("could not download {}: {why}", url.path()));
            let _ = app.run_on_main_thread(move || {
                rfd::MessageDialog::new()
                    .set_title(crate::lang::tr("Download"))
                    .set_description(crate::lang::trf("Brevduva could not download this: {0}", &[&why.to_string()]))
                    .show();
            });
            return;
        }
        let name = file_name(&disposition);
        let body = res.into_body();
        let by_mail = saved::from_mail(url.path());
        #[cfg(any(debug_assertions, feature = "bench"))]
        if let Some(dir) = std::env::var_os("BREVDUVA_SPIKE_DOWNLOADS") {
            let to = PathBuf::from(dir).join(&name);
            match saved::save(&to, &body, by_mail) {
                Ok(()) => eprintln!("[spike] download completed: {name} to {}", to.display()),
                Err(e) => eprintln!("[spike] download failed: {e}"),
            }
            return;
        }
        let a2 = app.clone();
        let _ = app.run_on_main_thread(move || {
            let mut dialog = rfd::FileDialog::new().set_title(crate::lang::tr("Save")).set_file_name(&name);
            if let Ok(dir) = a2.path().download_dir() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(w) = a2.get_webview_window(MAIN) {
                dialog = dialog.set_parent(&w);
            }
            if let Some(to) = dialog.save_file() {
                match saved::save(&to, &body, by_mail) {
                    Ok(()) => log(&format!("downloaded {name} to {}", to.display())),
                    Err(e) => {
                        log(&format!("could not save {name}: {e}"));
                        rfd::MessageDialog::new()
                            .set_title(crate::lang::tr("Download"))
                            .set_description(crate::lang::trf(
                                "Brevduva could not save {0}: {1}",
                                &[&name, &e.to_string()],
                            ))
                            .show();
                    }
                }
            }
        });
    });
}

/// The file name in a Content-Disposition (the routes write both forms: filename*=UTF-8''… wins), without folders and
/// without characters that turn text around: the Save dialog shows the name, and its ending, as it is.
fn file_name(disposition: &str) -> String {
    let mut plain = None;
    let mut utf8 = None;
    for part in disposition.split(';').map(str::trim) {
        if let Some(v) = part.strip_prefix("filename*=") {
            utf8 = v.strip_prefix("UTF-8''").or_else(|| v.strip_prefix("utf-8''")).map(crate::percent_decode);
        } else if let Some(v) = part.strip_prefix("filename=") {
            plain = Some(v.trim_matches('"').to_string());
        }
    }
    let name = utf8.or(plain).unwrap_or_default();
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let turns =
        |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let name = name.replace(turns, "").trim().to_string();
    if name.is_empty() || name == "." || name == ".." {
        "download".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_from_the_routes() {
        assert_eq!(
            file_name("attachment; filename=\"r_sum_.pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf"),
            "résumé.pdf"
        );
        assert_eq!(file_name("attachment; filename=\"Hello.eml\""), "Hello.eml");
        assert_eq!(file_name("attachment; filename*=UTF-8''..%2F..%2Fetc%2Fpasswd"), "passwd");
        assert_eq!(file_name("attachment"), "download");
        assert_eq!(file_name("attachment; filename*=UTF-8''invoice_%E2%80%AEfdp.exe"), "invoice_fdp.exe");
        assert_eq!(file_name("attachment; filename*=UTF-8''%D7%97%D7%A9%D7%91%D7%95%D7%9F.pdf"), "חשבון.pdf");
        let u = |s: &str| tauri::Url::parse(s).unwrap();
        assert!(is_download(&u("brevduva-app://localhost/api/messages/1/attachments/0")));
        assert!(!is_download(&u("brevduva-app://localhost/api/messages/1/attachments/0?inline=1")));
        assert!(!is_download(&u("brevduva-app://localhost/inbox")));
    }

    /// A closed window's live updates stop and its entry goes (labels aren't reused, so entries would pile up).
    #[tokio::test]
    async fn a_closed_windows_stream_stops_and_is_forgotten() {
        let task = tokio::spawn(std::future::pending::<()>());
        keep_stream("window-stream-test", task.abort_handle());
        super::window_gone("window-stream-test");
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!super::STREAMS.lock().unwrap().as_ref().is_some_and(|s| s.contains_key("window-stream-test")));
        // a window with no stream: nothing happens
        super::window_gone("window-never-streamed");
    }

    /// A keychain in memory: the real one is never reached from a test.
    #[derive(Default)]
    struct Keychain {
        entries: std::cell::RefCell<std::collections::HashMap<String, String>>,
        /// Nothing can be kept (Linux without a keyring).
        none: bool,
        /// Takes the key but gives nothing back (locked, or another computer's).
        locked: std::cell::Cell<bool>,
        /// Gives back something other than what it was given.
        wrong: bool,
    }

    impl keystore::Backend for Keychain {
        fn used(&self) -> bool {
            true
        }
        fn get(&self, service: &str, account: &str) -> Option<String> {
            if self.locked.get() {
                return None;
            }
            let got = self.entries.borrow().get(&format!("{service}|{account}")).cloned();
            if self.wrong {
                got.map(|k| format!("{k}x"))
            } else {
                got
            }
        }
        fn set(&self, service: &str, account: &str, key: &str) -> Result<(), String> {
            if self.none {
                return Err("no keyring".into());
            }
            self.entries.borrow_mut().insert(format!("{service}|{account}"), key.to_string());
            Ok(())
        }
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "brevduva-key-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_new_folders_key_is_kept_in_the_keychain_not_beside_the_data() {
        let (d, chain) = (folder("new"), Keychain::default());
        let (key, said) = data_key_in(&chain, &d).unwrap();
        assert!(!said, "nothing to say: the key is in the keychain");
        assert!(!d.join("secret-key").exists(), "no plain copy in the folder");
        assert_eq!(chain.entries.borrow().len(), 1);
        assert_eq!(data_key_in(&chain, &d).unwrap().0, key, "the next start reads the same key");
        let _ = std::fs::remove_dir_all(d);
    }

    /// First start without a keychain that works: the new key goes in the file, as before, and the window says so.
    #[test]
    fn without_a_keychain_a_new_key_goes_in_the_plain_file_and_it_is_said() {
        let d = folder("nokeyring");
        let chain = Keychain { none: true, ..Default::default() };
        let (key, said) = data_key_in(&chain, &d).unwrap();
        assert!(d.join("secret-key").is_file());
        assert!(said, "the window says the key is in a file");
        assert_eq!(data_key_in(&chain, &d).unwrap(), (key, true));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_key_in_the_plain_file_is_moved_into_the_keychain() {
        let (d, chain) = (folder("move"), Keychain::default());
        let text = STANDARD.encode([9u8; 32]);
        std::fs::write(d.join("secret-key"), format!("{text}\n")).unwrap();
        assert_eq!(data_key_in(&chain, &d).unwrap().0, [9u8; 32]);
        assert!(!d.join("secret-key").exists(), "the plain file goes once the keychain has the key");
        assert_eq!(chain.entries.borrow().values().next().map(String::as_str), Some(text.as_str()));
        assert_eq!(data_key_in(&chain, &d).unwrap().0, [9u8; 32]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A keychain that can't be used or read (no secret service, locked, access denied after an update), with the key
    /// still in its file: the app starts with the file as before, says so, and tries the move again next time.
    #[test]
    fn a_keychain_that_cant_be_used_keeps_the_file_and_starts() {
        let d = folder("unusable");
        std::fs::write(d.join("secret-key"), STANDARD.encode([5u8; 32])).unwrap();
        let chain = Keychain { none: true, ..Default::default() };
        assert_eq!(data_key_in(&chain, &d).unwrap(), ([5u8; 32], true));
        assert!(d.join("secret-key").is_file());
        // locked: it may take the key but gives nothing back
        let chain = Keychain::default();
        chain.locked.set(true);
        assert_eq!(data_key_in(&chain, &d).unwrap(), ([5u8; 32], true));
        assert!(d.join("secret-key").is_file(), "kept, as the keychain gave nothing back");
        // the next start, with the keychain working again: moved, and nothing more to say
        chain.locked.set(false);
        assert_eq!(data_key_in(&chain, &d).unwrap(), ([5u8; 32], false));
        assert!(!d.join("secret-key").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// The move failing at any step (the keychain refuses to keep it, or gives back another key) never removes the file.
    #[test]
    fn a_move_that_fails_at_any_step_keeps_the_file() {
        let d = folder("readback");
        std::fs::write(d.join("secret-key"), STANDARD.encode([6u8; 32])).unwrap();
        let chain = Keychain { wrong: true, ..Default::default() };
        assert_eq!(data_key_in(&chain, &d).unwrap(), ([6u8; 32], true));
        assert!(d.join("secret-key").is_file(), "kept, as the key given back was not the same");
        assert_eq!(data_key_in(&chain, &d).unwrap(), ([6u8; 32], true), "and tried again, still from the file");
        assert!(d.join("secret-key").is_file());
        let chain = Keychain { none: true, ..Default::default() };
        assert_eq!(data_key_in(&chain, &d).unwrap(), ([6u8; 32], true));
        assert!(d.join("secret-key").is_file());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_kept_key_that_cant_be_read_is_never_replaced_with_a_new_one() {
        let (d, chain) = (folder("locked"), Keychain::default());
        let key = data_key_in(&chain, &d).unwrap().0;
        std::fs::write(d.join(brevduva_core::store::FILE), b"").unwrap();
        chain.locked.set(true);
        let e = data_key_in(&chain, &d).expect_err("a new key would make what is sealed unreadable");
        assert!(e.contains("secret-key") && e.contains("Unlock the keychain"), "{e}");
        assert!(!d.join("secret-key").exists());
        chain.locked.set(false);
        assert_eq!(data_key_in(&chain, &d).unwrap().0, key, "once unlocked, the same key");

        // a folder with nothing sealed in it yet may start anew
        std::fs::remove_file(d.join(brevduva_core::store::FILE)).unwrap();
        chain.locked.set(true);
        assert!(data_key_in(&chain, &d).is_ok());
        let _ = std::fs::remove_dir_all(d);
    }
}
