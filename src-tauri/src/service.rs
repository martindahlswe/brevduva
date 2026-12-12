//! The mail service inside the app (phase 2 step 12): the Rust core, in place of 0.12's launcher (legacy/backend.mjs,
//! which started PostgreSQL and NCMail's service with Node). There is no port: the window's page is on the app's own
//! scheme, whose requests the Tauri adapter answers in-process (adapters/tauri), its live updates come over a channel
//! (the `events` command), and the tray and the notifications ask the same routes in-process.
//!
//! On the first start after 0.12 the data folder still has `postgres/`: its data is moved into SQLite first
//! (brevduva-migrate), with the progress in the window, and then the core opens. The launcher's other jobs come along:
//! the data key (the app's keychain entry, else 0.12's plain file, else Electron's safeStorage, else a new one), people's
//! certificates from this computer's certificate store (certstore.rs, now, every ten minutes and when the window comes
//! to the front), and the web build, served by the same routes.
//!
//! `BREVDUVA_BACKEND=node` still starts the old launcher, to compare with.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tauri::{AppHandle, Manager};

use brevduva_tauri_adapter::Adapter;

use crate::{MAIN, Shared, bundled, data_dir, keystore, log, repo_root};

/// The core while it runs, with its routes.
pub struct Running {
    adapter: Adapter,
}

/// The core's routes, once it runs.
pub fn adapter(app: &AppHandle) -> Option<Adapter> {
    app.state::<Shared>().core.lock().unwrap().as_ref().map(|r| r.adapter.clone())
}

/// Whether this start uses the Rust core (the default) or 0.12's launcher.
pub fn rust() -> bool {
    std::env::var("BREVDUVA_BACKEND").map(|b| b != "node").unwrap_or(true)
}

/// A line in the window while it starts (the splash's text).
fn splash(app: &AppHandle, text: &str) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let t = serde_json::to_string(text).unwrap_or_default();
        let _ = w.eval(format!("(document.getElementById('t') || {{}}).textContent = {t}"));
    }
}

/// The key that encrypts stored passwords: the app's own keychain entry (kept since 0.12), else the plain file 0.12
/// and Electron keep when there is no keychain, else Electron's safeStorage (`secret-key.enc`), else a new folder's new
/// key (kept as 0.12 keeps it).
fn data_key(data: &Path) -> Result<[u8; 32], String> {
    let (text, how) = match keystore::get(data) {
        Some(k) => (k, "the app's own keychain entry"),
        None if data.join("secret-key").is_file() => {
            (std::fs::read_to_string(data.join("secret-key")).map_err(|e| format!("could not read the data key: {e}"))?, "secret-key")
        }
        None if data.join("secret-key.enc").is_file() => {
            // Electron's safeStorage (0.11 and before; and on Linux without a keyring the app's own entry can't be kept,
            // so it's read from there each time): read, then kept in the app's own entry where there is one, as 0.12 did
            let (key, how) = brevduva_migrate::safestorage::read_data_key(data).map_err(|e| format!("could not read the data key Electron kept: {e}"))?;
            log(&format!("read the key with {how}"));
            keystore::set(data, &key);
            (key, "secret-key.enc")
        }
        None => {
            let mut k = [0u8; 32];
            rand::RngCore::fill_bytes(&mut rand::rng(), &mut k);
            let text = STANDARD.encode(k);
            std::fs::create_dir_all(data).map_err(|e| format!("could not make the data folder: {e}"))?;
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            use std::io::Write;
            o.open(data.join("secret-key")).and_then(|mut f| f.write_all(text.as_bytes())).map_err(|e| format!("could not keep the data key: {e}"))?;
            (text, "a new key")
        }
    };
    log(&format!("the data key came from {how}"));
    STANDARD
        .decode(text.trim())
        .ok()
        .and_then(|k| <[u8; 32]>::try_from(k).ok())
        .ok_or_else(|| format!("the key in {} is not one Brevduva made", data.display()))
}

/// The PostgreSQL programs (only for moving 0.12's data) and the web build: the app's resources, or the repository's
/// (BREVDUVA_PG_BIN and BREVDUVA_WEB say where else).
fn parts(app: &AppHandle) -> (PathBuf, PathBuf) {
    match bundled(app) {
        Some(res) => (res.join("postgres").join("bin"), res.join("web")),
        None => {
            let root = repo_root();
            let pg = std::env::var_os("BREVDUVA_PG_BIN").map(PathBuf::from).unwrap_or_else(|| root.join("resources").join("postgres").join("bin"));
            (pg, std::env::var_os("BREVDUVA_WEB").map(PathBuf::from).unwrap_or_else(|| root.join("ui").join("dist")))
        }
    }
}

/// Moves 0.12's data over if it's there and opens the core. Returns the page's origin (the app's own scheme).
pub async fn start(app: &AppHandle) -> Result<String, String> {
    let data = data_dir(app);
    log(&format!("data folder: {}", data.display()));
    #[cfg(unix)]
    if crate::folder_in_use(&data).is_some() {
        return Err(crate::lang::trf("Brevduva is already open (its database in {0} is running). Quit the other Brevduva, then open this one again.", &[&data.display().to_string()]));
    }
    let (pg_bin, web) = parts(app);
    if !web.join("index.html").is_file() {
        return Err(format!("{} is missing: build the page first (pnpm --dir ui build)", web.join("index.html").display()));
    }
    let d = data.clone();
    let key = tauri::async_runtime::spawn_blocking(move || data_key(&d)).await.map_err(|e| e.to_string())??;

    // 0.12's database, kept by the move for going back, removed once it's 90 days old
    match brevduva_migrate::remove_kept(&data, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)) {
        Ok(gone) => gone.iter().for_each(|p| log(&format!("removed the old database kept since the move: {}", p.display()))),
        Err(e) => log(&format!("could not remove the old database kept since the move: {e}")),
    }
    // 0.12's data, moved over once (in the window: "Moving your settings to the new storage…")
    if brevduva_migrate::state(&data) != brevduva_migrate::State::Nothing {
        let (d, a) = (data.clone(), app.clone());
        let moved = tauri::async_runtime::spawn_blocking(move || {
            brevduva_migrate::run(&d, &pg_bin, &|step| {
                log(&format!("moving data: {step}"));
                splash(&a, crate::lang::tr("Moving your settings to the new storage…"));
            })
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| {
            log(&format!("moving the data over failed: {e}"));
            crate::lang::trf("Your settings could not be moved to the new storage, and nothing was changed: {0}", &[&e.to_string()])
        })?;
        if let Some(r) = moved {
            let rows: Vec<String> = r.copied.iter().filter(|(_, n)| *n > 0).map(|(t, n)| format!("{t} {n}")).collect();
            log(&format!("moved the data over: {}", rows.join(", ")));
            for n in &r.notes {
                log(n);
            }
        } else if brevduva_migrate::state(&data) == brevduva_migrate::State::Both {
            log("postgres/ is there beside storage that didn't come from it: both left as they are");
        }
        splash(app, "");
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

    let core = brevduva_core::Core::open(&data, key).await.map_err(|e| format!("could not open the mail storage: {e}"))?;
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
            r.headers_mut().insert(tauri::http::header::CONTENT_TYPE, tauri::http::HeaderValue::from_static("text/html; charset=utf-8"));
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
pub async fn events(app: AppHandle, webview: tauri::Webview, channel: tauri::ipc::Channel<String>) -> Result<(), String> {
    static STREAMS: std::sync::Mutex<Option<std::collections::HashMap<String, tokio::task::AbortHandle>>> = std::sync::Mutex::new(None);
    let a = adapter(&app).ok_or("Brevduva is starting")?;
    let handle = a.forward_events(move |data| channel.send(data).is_ok());
    let mut streams = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = streams.get_or_insert_with(Default::default).insert(webview.label().to_string(), handle) {
        old.abort();
    }
    Ok(())
}

/// Stops the core: the window's requests get 503 from now on.
pub fn stop(app: &AppHandle) {
    app.state::<Shared>().core.lock().unwrap().take();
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
        let disposition = res.headers().get(tauri::http::header::CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        if !res.status().is_success() || !disposition.to_ascii_lowercase().starts_with("attachment") {
            let why = serde_json::from_slice::<serde_json::Value>(res.body()).ok().and_then(|v| v["error"].as_str().map(str::to_owned)).unwrap_or_else(|| res.status().to_string());
            log(&format!("could not download {}: {why}", url.path()));
            let _ = app.run_on_main_thread(move || {
                rfd::MessageDialog::new().set_title(crate::lang::tr("Download")).set_description(crate::lang::trf("Brevduva could not download this: {0}", &[&why.to_string()])).show();
            });
            return;
        }
        let name = file_name(&disposition);
        let body = res.into_body();
        #[cfg(any(debug_assertions, feature = "bench"))]
        if let Some(dir) = std::env::var_os("BREVDUVA_SPIKE_DOWNLOADS") {
            let to = PathBuf::from(dir).join(&name);
            match std::fs::write(&to, &body) {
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
                match std::fs::write(&to, &body) {
                    Ok(()) => log(&format!("downloaded {name} to {}", to.display())),
                    Err(e) => {
                        log(&format!("could not save {name}: {e}"));
                        rfd::MessageDialog::new().set_title(crate::lang::tr("Download")).set_description(crate::lang::trf("Brevduva could not save {0}: {1}", &[&name, &e.to_string()])).show();
                    }
                }
            }
        });
    });
}

/// The file name in a Content-Disposition (the routes write both forms: filename*=UTF-8''… wins), without folders.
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
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string();
    if name.is_empty() || name == "." || name == ".." { "download".into() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_from_the_routes() {
        assert_eq!(file_name("attachment; filename=\"r_sum_.pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf"), "résumé.pdf");
        assert_eq!(file_name("attachment; filename=\"Hello.eml\""), "Hello.eml");
        assert_eq!(file_name("attachment; filename*=UTF-8''..%2F..%2Fetc%2Fpasswd"), "passwd");
        assert_eq!(file_name("attachment"), "download");
        let u = |s: &str| tauri::Url::parse(s).unwrap();
        assert!(is_download(&u("brevduva-app://localhost/api/messages/1/attachments/0")));
        assert!(!is_download(&u("brevduva-app://localhost/api/messages/1/attachments/0?inline=1")));
        assert!(!is_download(&u("brevduva-app://localhost/inbox")));
    }
}
