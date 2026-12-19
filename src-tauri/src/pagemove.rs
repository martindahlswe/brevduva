//! What the page remembered (theme, layout, last folder, reader settings: its localStorage), moved once to the app's own
//! scheme (1.0, adapters/tauri). Until 1.0 the page was on the loopback proxy at http://127.0.0.1:<port> (config.json
//! "port", Electron's too), and a webview keeps localStorage per origin, so the new origin starts with none of it. Only a
//! page on the old origin can read the old entries: on the first start with the scheme, a reader page is served on that
//! port for a moment (`read_old`), loaded in the window, and it hands the entries to the app (`page_memory`). The window
//! then opens the import page on the scheme (`IMPORT_PATH`), which puts them in place where the page has no value of
//! its own and goes on to the page. config.json "pageMemory": "moved" says it was done.
//!
//! Electron's entries come along: the window's import script (pagestore.rs) still puts them into the old origin first,
//! as 0.12 did, so a folder that comes straight from 0.11 moves them in the same step.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Manager, Url};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{MAIN, log, read_config, write_config};

/// The import page's path on the app's scheme.
pub const IMPORT_PATH: &str = "/__brevduva/import";

type Entries = Vec<(String, String)>;

/// The reader's entries, on their way from `page_memory` to `read_old`.
static WAITING: Mutex<Option<tokio::sync::oneshot::Sender<Entries>>> = Mutex::new(None);
/// The import page, once, for the scheme's first load.
static IMPORT: Mutex<Option<String>> = Mutex::new(None);

const READER: &str = r#"<!doctype html><meta charset="utf-8"><title>Brevduva</title><script>
  const entries = [];
  try { for (let i = 0; i < localStorage.length; i++) { const k = localStorage.key(i); entries.push([k, localStorage.getItem(k)]); } } catch (e) {}
  window.__TAURI_INTERNALS__.invoke("page_memory", { entries });
</script>"#;

/// The entries the page has on the old origin, when this start should move them (once, and only where an older version
/// had a port). None when there is nothing to move or the page didn't answer.
pub async fn read_old(app: &AppHandle) -> Option<Vec<(String, String)>> {
    let config = read_config(app);
    if config["pageMemory"] == "moved" {
        return None;
    }
    let Some(port) = config["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else {
        write_config(app, "pageMemory", json!("moved"));
        return None;
    };
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => l,
        Err(e) => {
            log(&format!("could not read what the page remembered (port {port}: {e})"));
            failed(app);
            return None;
        }
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    *WAITING.lock().unwrap() = Some(tx);
    let server = tauri::async_runtime::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncache-control: no-store\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    READER.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(READER.as_bytes()).await;
            });
        }
    });
    let origin = format!("http://127.0.0.1:{port}");
    *app.state::<crate::Shared>().origin.lock().unwrap() = Some(origin.clone());
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.navigate(Url::parse(&format!("{origin}/")).ok()?);
    }
    let got = tokio::time::timeout(Duration::from_secs(10), rx).await;
    server.abort();
    WAITING.lock().unwrap().take();
    match got {
        Ok(Ok(entries)) => {
            log(&format!("{} things the page remembered, moved to the app's own scheme", entries.len()));
            Some(entries)
        }
        _ => {
            log("the page didn't say what it remembered in time");
            failed(app);
            None
        }
    }
}

/// Starts that try to read the old entries before giving up: each failed try costs a start up to 10 seconds.
const TRIES: u64 = 3;

/// A try failed: tried again next start, or no more (config.json "pageMemoryTries" counts them).
fn failed(app: &AppHandle) {
    let (tries, give_up) = after_failure(read_config(app)["pageMemoryTries"].as_u64());
    if give_up {
        log(&format!("gave up moving what the page remembered after {tries} tries"));
        write_config(app, "pageMemory", json!("moved"));
    } else {
        log("trying again next start");
        write_config(app, "pageMemoryTries", json!(tries));
    }
}

/// The tries so far, with this failed one, and whether that is enough.
fn after_failure(before: Option<u64>) -> (u64, bool) {
    let tries = before.unwrap_or(0) + 1;
    (tries, tries >= TRIES)
}

/// The reader page's answer.
#[tauri::command]
pub fn page_memory(entries: Vec<(String, String)>) {
    if let Some(tx) = WAITING.lock().unwrap().take() {
        let _ = tx.send(entries);
    }
}

/// Where the window goes on the scheme: the import page first when there are entries to put in place.
pub fn first_page(app: &AppHandle, origin: &str, entries: Option<Vec<(String, String)>>) -> String {
    let Some(entries) = entries else { return format!("{origin}/") };
    let data = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into()).replace("</", "<\\/");
    *IMPORT.lock().unwrap() = Some(format!(
        r#"<!doctype html><meta charset="utf-8"><title>Brevduva</title><script>
  try {{
    for (const [k, v] of {data}) if (localStorage.getItem(k) === null) localStorage.setItem(k, v);
    localStorage.setItem("brevduva:moved-to-scheme", new Date().toISOString());
  }} catch (e) {{ console.error("could not bring over what the page remembered", e); }}
  location.replace("/");
</script>"#
    ));
    write_config(app, "pageMemory", json!("moved"));
    format!("{origin}{IMPORT_PATH}")
}

/// The import page, the one time it's asked for (afterwards the path goes to the page, which starts as usual).
pub fn import_page() -> Option<String> {
    IMPORT.lock().unwrap().take()
}

#[cfg(test)]
mod tests {
    /// A move that never works stops being tried after a few starts, rather than slowing every start.
    #[test]
    fn gives_up_after_a_few_tries() {
        assert_eq!(super::after_failure(None), (1, false));
        assert_eq!(super::after_failure(Some(1)), (2, false));
        assert_eq!(super::after_failure(Some(2)), (3, true));
        assert_eq!(super::after_failure(Some(7)), (8, true));
    }
}
