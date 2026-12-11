//! The mail service inside the app (phase 2 step 12): the Rust core with its HTTP routes on loopback, in place of 0.12's
//! launcher (legacy/backend.mjs, which started PostgreSQL and NCMail's service with Node). The page, the proxy in front
//! of it (proxy.rs), the tray and the notifications talk to it exactly as they talked to NCMail's service.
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

use crate::{MAIN, Shared, bundled, data_dir, keystore, log, repo_root};

/// The core while it runs: how to stop it, and the task serving it.
pub struct Running {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tauri::async_runtime::JoinHandle<()>,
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

/// Moves 0.12's data over if it's there, opens the core and serves it on loopback. Returns its origin.
pub async fn start(app: &AppHandle, token: &str) -> Result<String, String> {
    let data = data_dir(app);
    log(&format!("data folder: {}", data.display()));
    #[cfg(unix)]
    if crate::folder_in_use(&data).is_some() {
        return Err(format!("Brevduva is already open (its database in {} is running). Quit the other Brevduva, then open this one again.", data.display()));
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
                splash(&a, "Moving your settings to the new storage…");
            })
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| {
            log(&format!("moving the data over failed: {e}"));
            format!("Your settings could not be moved to the new storage, and nothing was changed: {e}")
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
    core.start_background();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
    let origin = format!("http://{}", listener.local_addr().map_err(|e| e.to_string())?);
    let router = brevduva_http::router_with_page(core, Some(token.to_string()), Some(web));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let task = tauri::async_runtime::spawn(async move {
        if let Err(e) = brevduva_http::serve(listener, router, async {
            let _ = stopped.await;
        })
        .await
        {
            log(&format!("the mail service stopped: {e}"));
        }
    });
    *app.state::<Shared>().core.lock().unwrap() = Some(Running { stop: Some(stop), task });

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
    log(&format!("the mail service is ready on {origin}"));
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

/// Stops serving (open requests finish), waiting a while at most.
pub fn stop(app: &AppHandle) {
    let running = app.state::<Shared>().core.lock().unwrap().take();
    if let Some(mut r) = running {
        if let Some(s) = r.stop.take() {
            let _ = s.send(());
        }
        tauri::async_runtime::block_on(async {
            if tokio::time::timeout(Duration::from_secs(5), &mut r.task).await.is_err() {
                log("the mail service did not stop in time");
                r.task.abort();
            }
        });
    }
}
