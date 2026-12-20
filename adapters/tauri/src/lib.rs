//! The Tauri adapter: brevduva-core inside the app's window with no port and no token (docs/history/rust-tauri-plan.md, Core
//! API and adapters, 2). The window's page is loaded from a URI scheme of the app's own, [`SCHEME`], and everything it
//! asks there (the routes, the page's files, attachments and pictures it loads by address, uploads) is answered by the
//! HTTP adapter's router, called in-process: the same routes, JSON and checks the conformance runs test, with no socket
//! that another program could reach. Only the event stream can't go that way (a scheme's answer is sent whole), so it
//! comes over a Tauri channel instead ([`Adapter::forward_events`]), and the shell's bridge script gives the page an
//! `EventSource` for `/api/events` that reads it.

use std::path::PathBuf;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{self, HeaderValue, Method, StatusCode, header};
use brevduva_core::Core;
use tokio::sync::broadcast::error::RecvError;
use tower::ServiceExt;

/// The app's own scheme: `brevduva-app://localhost/` on macOS and Linux; WebView2 on Windows has it as
/// `http://brevduva-app.localhost/` ([`origin`]).
pub const SCHEME: &str = "brevduva-app";

/// The header the app's own page and shell send with every request that changes something. A form can't set a header,
/// and another page can't send one here without asking first (a CORS preflight, which the scheme doesn't grant).
pub const APP_HEADER: &str = "x-brevduva-app";

/// The page's origin on this system.
pub fn origin() -> String {
    if cfg!(windows) { format!("http://{SCHEME}.localhost") } else { format!("{SCHEME}://localhost") }
}

/// The core and its routes, for the window.
#[derive(Clone)]
pub struct Adapter {
    core: Core,
    router: Router,
}

impl Adapter {
    /// `web`: the web build the page is served from (None: the routes only).
    pub fn new(core: Core, web: Option<PathBuf>) -> Adapter {
        // no token: nothing outside the app's own webviews can reach the scheme
        let router = brevduva_http::router_with_page(core.clone(), None, web);
        Adapter { core, router }
    }

    pub fn core(&self) -> &Core {
        &self.core
    }

    /// The answer to one request the window made on the scheme.
    pub async fn answer(&self, req: http::Request<Vec<u8>>) -> http::Response<Vec<u8>> {
        let (parts, body) = req.into_parts();
        let path = parts.uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".into());
        if parts.uri.path() == "/api/events" {
            // streamed, so it can't be answered whole: the window reads it through forward_events
            return plain(StatusCode::NOT_FOUND, "The events come over the app's channel");
        }
        if from_elsewhere(&parts.method, &parts.headers) || !from_the_app(&parts.method, &parts.headers) {
            // as the routes refuse a request without the app's token (brevduva-http)
            let mut r =
                http::Response::new(br#"{"error":"This request did not come from the app","code":"desktop"}"#.to_vec());
            *r.status_mut() = StatusCode::FORBIDDEN;
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            return r;
        }
        let mut builder = http::Request::builder().method(parts.method).uri(path);
        for (k, v) in &parts.headers {
            builder = builder.header(k, v);
        }
        let Ok(req) = builder.body(Body::from(body)) else { return plain(StatusCode::BAD_REQUEST, "Bad request") };
        let Ok(res) = self.router.clone().oneshot(req).await;
        let (parts, body) = res.into_parts();
        match to_bytes(body, usize::MAX).await {
            Ok(bytes) => http::Response::from_parts(parts, bytes.to_vec()),
            Err(_) => plain(StatusCode::INTERNAL_SERVER_ERROR, "The answer could not be read"),
        }
    }

    /// A route's JSON, asked for by the app itself (the tray's unread count, the notifications): what the page would get.
    pub async fn json(&self, method: Method, path: &str) -> Option<serde_json::Value> {
        let req = http::Request::builder().method(method).uri(path).header(APP_HEADER, "1").body(Vec::new()).ok()?;
        let res = self.answer(req).await;
        if !res.status().is_success() {
            return None;
        }
        serde_json::from_slice(res.body()).ok()
    }

    /// The core's events to `send`, each as the JSON `/api/events` sends as its `data:`, until `send` fails (the window
    /// is gone). A window that reads slower than the core sends gets `{"lagged":true}` and nothing more, as the stream
    /// closes then: it reconnects and reloads. The handle stops it (a page that loaded again asks anew).
    pub fn forward_events(&self, send: impl Fn(String) -> bool + Send + 'static) -> tokio::task::AbortHandle {
        let mut rx = self.core.events();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(e) => {
                        if !send(serde_json::to_string(&e).expect("events serialise")) {
                            return;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        send("{\"lagged\":true}".into());
                        return;
                    }
                    Err(RecvError::Closed) => return,
                }
            }
        })
        .abort_handle()
    }
}

/// A request that would change something, sent by a page that isn't the app's own: its Origin names another page, or
/// is "null" (a sandboxed frame, a data: page). The app's own requests carry the app's origin, or no Origin at all
/// (WebKit on macOS sends none to a custom scheme, nor does the shell when it asks the routes itself); there, JSON
/// bodies having to say they are JSON (brevduva-http) is what keeps other pages out.
fn from_elsewhere(method: &Method, headers: &http::HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    headers.get_all(header::ORIGIN).iter().any(|o| o.as_bytes() != origin().as_bytes())
}

/// A request that changes something is the app's own when it is JSON (which another page can't send without asking first)
/// or carries [`APP_HEADER`]. This matters where the Origin is missing: WebKit on macOS sends none to a custom scheme, so
/// without it a form (an upload is multipart/form-data) or a POST with no body could come from a page that isn't the app's.
fn from_the_app(method: &Method, headers: &http::HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|t| t.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    json || headers.contains_key(APP_HEADER)
}

fn plain(status: StatusCode, text: &str) -> http::Response<Vec<u8>> {
    let mut r = http::Response::new(text.as_bytes().to_vec());
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_routes_and_the_page_without_a_token() {
        let d = tempfile::tempdir().unwrap();
        let web = d.path().join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), "<!doctype html><title>Brevduva</title>").unwrap();
        let core = Core::open(&d.path().join("data"), [7; 32]).await.unwrap();
        let a = Adapter::new(core.clone(), Some(web));
        let ask = |uri: &str| http::Request::builder().uri(format!("{}{uri}", origin())).body(Vec::new()).unwrap();
        let r = a.answer(ask("/api/health")).await;
        assert_eq!(r.status(), StatusCode::OK, "{}", String::from_utf8_lossy(r.body()));
        assert!(a.json(Method::GET, "/api/health").await.unwrap()["version"].is_string());
        // what the app's notifications ask for (notify.rs)
        let n = a.json(Method::POST, "/api/desktop/notifications").await.unwrap();
        assert!(n["new"].is_array() && n["done"].is_array(), "{n}");
        let r = a.json(Method::POST, "/api/desktop/reminders").await.unwrap();
        assert!(r["due"].is_array() && r["missed"].is_array(), "{r}");
        assert_eq!(a.json(Method::GET, "/api/desktop/notify").await.unwrap()["eventReminders"], true);
        let page = a.answer(ask("/inbox?x=1")).await;
        assert!(String::from_utf8_lossy(page.body()).contains("<title>Brevduva</title>"));
        assert_eq!(a.answer(ask("/api/events")).await.status(), StatusCode::NOT_FOUND);
        // a JSON body comes through
        let post = http::Request::builder()
            .method("PATCH")
            .uri(format!("{}/api/prefs", origin()))
            .header("content-type", "application/json")
            .body(br#"{"notifyNewMail":false}"#.to_vec())
            .unwrap();
        let r = a.answer(post).await;
        assert!(r.status().is_success(), "{} {}", r.status(), String::from_utf8_lossy(r.body()));

        // with the app's own origin too; another page's (or a sandboxed frame's "null") changes nothing
        let patch = |origin: &str, value: bool| {
            http::Request::builder()
                .method("PATCH")
                .uri(format!("{}/api/prefs", super::origin()))
                .header("origin", origin)
                .header("content-type", "application/json")
                .body(format!(r#"{{"notifyNewMail":{value}}}"#).into_bytes())
                .unwrap()
        };
        let r = a.answer(patch(&origin(), true)).await;
        assert!(r.status().is_success(), "{} {}", r.status(), String::from_utf8_lossy(r.body()));
        let other = if cfg!(windows) { "brevduva-app://localhost" } else { "http://brevduva-app.localhost" };
        for o in ["null", "https://example.com", "tauri://localhost", other] {
            let r = a.answer(patch(o, false)).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{o}");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(r.body()).unwrap()["error"],
                "This request did not come from the app"
            );
        }
        assert_eq!(a.json(Method::GET, "/api/prefs").await.unwrap()["notifyNewMail"], true);
        // a GET changes nothing, so it is answered as before
        let get = http::Request::builder()
            .uri(format!("{}/api/health", origin()))
            .header("origin", "null")
            .body(Vec::new())
            .unwrap();
        assert_eq!(a.answer(get).await.status(), StatusCode::OK);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        a.forward_events(move |s| tx.send(s).is_ok());
        tokio::task::yield_now().await;
        core.publish(brevduva_core::Event::Outbox { account_id: "1".into() });
        let got = rx.recv().await.unwrap();
        assert!(got.contains("\"outbox\""), "{got}");
    }

    /// With no Origin (as WebKit on macOS sends), a request that isn't JSON changes something only with the app's
    /// header: a form's upload, or a POST with no body, from a page that isn't the app's is refused.
    #[tokio::test]
    async fn without_an_origin_only_json_or_the_apps_header_changes_anything() {
        let d = tempfile::tempdir().unwrap();
        let core = Core::open(&d.path().join("data"), [7; 32]).await.unwrap();
        let a = Adapter::new(core, None);
        let upload = |with_header: bool| {
            let body = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--XX--\r\n";
            let mut b = http::Request::builder()
                .method("POST")
                .uri(format!("{}/api/uploads", origin()))
                .header("content-type", "multipart/form-data; boundary=XX");
            if with_header {
                b = b.header(APP_HEADER, "1");
            }
            b.body(body.to_vec()).unwrap()
        };
        let r = a.answer(upload(false)).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{}", String::from_utf8_lossy(r.body()));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(r.body()).unwrap()["error"],
            "This request did not come from the app"
        );
        let r = a.answer(upload(true)).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{}", String::from_utf8_lossy(r.body()));
        let made: serde_json::Value = serde_json::from_slice(r.body()).unwrap();
        assert_eq!(made["filename"], "a.txt");
        // a form's other kinds, and a POST with no body
        for ct in [Some("application/x-www-form-urlencoded"), Some("text/plain"), None] {
            let mut b = http::Request::builder().method("POST").uri(format!("{}/api/desktop/notifications", origin()));
            if let Some(ct) = ct {
                b = b.header("content-type", ct);
            }
            assert_eq!(a.answer(b.body(Vec::new()).unwrap()).await.status(), StatusCode::FORBIDDEN, "{ct:?}");
        }
        // the shell's own requests carry the header
        assert!(a.json(Method::POST, "/api/desktop/notifications").await.is_some());
        // JSON needs no header; reading needs none either
        let json = http::Request::builder()
            .method("PATCH")
            .uri(format!("{}/api/prefs", origin()))
            .header("content-type", "application/json; charset=utf-8")
            .body(br#"{"notifyNewMail":false}"#.to_vec())
            .unwrap();
        assert!(a.answer(json).await.status().is_success());
        let get = http::Request::builder().uri(format!("{}/api/health", origin())).body(Vec::new()).unwrap();
        assert_eq!(a.answer(get).await.status(), StatusCode::OK);
    }
}
