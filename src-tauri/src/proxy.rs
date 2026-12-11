//! The loopback proxy between the window and NCMail's service.
//!
//! Electron added the service's token to every request the window made (`webRequest.onBeforeSendHeaders`). A system
//! webview (WKWebView, WebView2, WebKitGTK) has no such hook, so the window talks to this proxy instead, and the proxy
//! adds the token on the way through. Only the window may use the proxy: its first request is
//! `/__brevduva/auth?k=<secret>`, which sets an HttpOnly, SameSite=Strict cookie, and every other request without that
//! cookie is refused. Bodies stream in both directions, so uploads and the server-sent event stream work.
//!
//! Only for BREVDUVA_BACKEND=node now: the Rust core's page is on the app's own scheme, with no port at all
//! (adapters/tauri, service.rs).

use std::sync::Arc;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode, Uri},
    response::{IntoResponse, Response},
    Router,
};
use futures_util::TryStreamExt;
use tokio::net::TcpListener;

const COOKIE: &str = "brevduva_spike";
pub const AUTH_PATH: &str = "/__brevduva/auth";

struct Proxy {
    /// The service, e.g. http://127.0.0.1:51228
    upstream: String,
    /// The service's token (X-Brevduva-Desktop)
    token: String,
    /// The proxy's own secret: in the cookie the window carries
    secret: String,
    client: reqwest::Client,
}

/// Starts the proxy on loopback, on `port` if it's free (0, or taken: any free port), and returns its origin
/// (http://127.0.0.1:<port>).
pub async fn start(upstream: String, token: String, secret: String, port: u16) -> std::io::Result<String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none()) // the window follows redirects itself
        .build()
        .expect("an HTTP client");
    let state = Arc::new(Proxy { upstream, token, secret, client });
    let app = Router::new().fallback(forward).with_state(state);
    let listener = match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(("127.0.0.1", 0)).await?,
    };
    let origin = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            eprintln!("[proxy] stopped: {e}");
        }
    });
    Ok(origin)
}

/// Compares in constant time, so the secret can't be guessed a byte at a time from response times.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn has_cookie(headers: &HeaderMap, secret: &str) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .any(|(k, v)| k == COOKIE && same(v, secret))
}

/// The first request: hands the window its cookie, then sends it to the app.
fn authorize(p: &Proxy, uri: &Uri) -> Response {
    let key = uri
        .query()
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("k="))
        .unwrap_or("");
    if !same(key, &p.secret) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let cookie = format!("{COOKIE}={}; HttpOnly; SameSite=Strict; Path=/", p.secret);
    // Not a redirect: the window came here from the splash page (tauri://), so WebKit treats a redirect's next request
    // as cross-site and leaves a SameSite=Strict cookie off it. A page that moves on by itself is same-site.
    Response::builder()
        .status(StatusCode::OK)
        .header(header::SET_COOKIE, cookie)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from("<!doctype html><meta charset=utf-8><script>location.replace('/')</script>"))
        .unwrap()
}

/// Headers that belong to one connection, not to the request: never passed on.
fn hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding" | "te" | "trailer" | "upgrade" | "host"
    )
}

async fn forward(State(p): State<Arc<Proxy>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if parts.uri.path() == AUTH_PATH {
        return authorize(&p, &parts.uri);
    }
    if !has_cookie(&parts.headers, &p.secret) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }

    // Development builds: a download the way the service answers "Download" on an attachment, for automated checks
    // without a mail account (src-tauri/checks/).
    #[cfg(debug_assertions)]
    if parts.uri.path() == "/__brevduva/test-download" {
        return Response::builder()
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CONTENT_DISPOSITION, "attachment; filename=\"brevduva-spike-download.txt\"")
            .body(Body::from("Saved by the Tauri spike's download handler.\n"))
            .unwrap();
    }

    let path = parts.uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let mut headers = HeaderMap::new();
    for (name, value) in parts.headers.iter() {
        if hop_by_hop(name) {
            continue;
        }
        // the service checks that changes come from its own origin: to it, they do
        if name == header::ORIGIN || name == header::REFERER {
            if let Some(v) = value.to_str().ok().map(|v| v.replacen(&origin_of(&parts.headers), &p.upstream, 1)) {
                if let Ok(v) = HeaderValue::from_str(&v) {
                    headers.append(name.clone(), v);
                }
            }
            continue;
        }
        headers.append(name.clone(), value.clone());
    }
    headers.insert("x-brevduva-desktop", HeaderValue::from_str(&p.token).expect("a token in plain ASCII"));

    let upstream = p
        .client
        .request(parts.method, format!("{}{}", p.upstream, path))
        .headers(headers)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await;
    let res = match upstream {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("the mail service did not answer: {e}")).into_response(),
    };

    let mut out = Response::builder().status(res.status());
    for (name, value) in res.headers().iter() {
        if !hop_by_hop(name) {
            out = out.header(name, value);
        }
    }
    let stream = res.bytes_stream().map_err(std::io::Error::other);
    out.body(Body::from_stream(stream)).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// The origin the window used, from its Host header (http://127.0.0.1:<proxy port>).
fn origin_of(headers: &HeaderMap) -> String {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    format!("http://{host}")
}
