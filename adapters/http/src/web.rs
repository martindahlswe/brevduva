//! The page itself (the web build, `ui/dist`) from the same origin as the routes: hashed assets cached for a year,
//! everything else revalidated, the `.br`/`.gz` copies the build writes sent when the window takes them, a missing file
//! a 404 and any other path the page (it routes on its own). And the headers on every answer: no sniffing, the referrer
//! only to itself, the page's content security policy, and API answers revalidated and for this origin's pages only.

use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The page's policy, with no Nextcloud allowed to frame the desktop app.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https: http:; font-src 'self' data:; connect-src 'self'; frame-src 'self' blob: data:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'";

/// `%xx` decoded (the path is decoded before deciding what it is); None for a broken one.
fn decoded(path: &str) -> Option<String> {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A request for the routes, not the page: `/api` and under it, or a path that can't be read.
pub fn is_api(path: &str) -> bool {
    match decoded(path) {
        Some(p) => p == "/api" || p.starts_with("/api/"),
        None => true,
    }
}

/// The headers on every answer (see the top of this file).
pub(crate) async fn headers(req: Request, next: Next) -> Response {
    let api = is_api(req.uri().path());
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    let markup = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| {
        let t = t.to_ascii_lowercase();
        t.contains("html") || t.contains("xml")
    });
    if !api || (markup && !h.contains_key(header::CONTENT_SECURITY_POLICY)) {
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    }
    if api {
        h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-cache"));
        h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    }
    r
}

/// What a file is served as, by its name.
fn content_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// The file under `root` that `path` names, if it is one (nothing outside `root`, no hidden files).
fn file_in(root: &Path, path: &str) -> Option<PathBuf> {
    let rel = decoded(path)?;
    let mut out = root.to_path_buf();
    for c in Path::new(rel.trim_start_matches('/')).components() {
        match c {
            Component::Normal(s) if !s.to_string_lossy().starts_with('.') && !s.to_string_lossy().contains('\\') => {
                out.push(s)
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    out.is_file().then_some(out)
}

/// One file, its pre-compressed copy when the window takes it.
async fn send(file: &Path, rel: &str, req_headers: &HeaderMap, head: bool) -> Response {
    let accepts =
        req_headers.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let mut chosen = (file.to_path_buf(), None);
    for (enc, ext) in [("br", "br"), ("gzip", "gz")] {
        let copy = PathBuf::from(format!("{}.{ext}", file.display()));
        if accepts.split(',').any(|a| a.trim().split(';').next() == Some(enc)) && copy.is_file() {
            chosen = (copy, Some(enc));
            break;
        }
    }
    let path = chosen.0.clone();
    let bytes = match tokio::task::spawn_blocking(move || std::fs::read(path)).await {
        Ok(Ok(b)) => b,
        _ => {
            return (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], "Not found")
                .into_response();
        }
    };
    let cache = if rel.contains("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let mut r = Response::builder()
        .header(header::CONTENT_TYPE, content_type(&file.to_string_lossy()))
        .header(header::CACHE_CONTROL, cache)
        .header(header::VARY, "accept-encoding")
        .header(header::CONTENT_LENGTH, bytes.len());
    if let Some(enc) = chosen.1 {
        r = r.header(header::CONTENT_ENCODING, enc);
    }
    r.body(if head { Body::empty() } else { Body::from(bytes) })
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// What isn't a route: the page's files, or the page.
pub(crate) async fn page(root: PathBuf, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if is_api(&path) {
        return crate::error(StatusCode::NOT_FOUND, "Not found", None);
    }
    let head = req.method() == Method::HEAD;
    if req.method() != Method::GET && !head {
        return (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], "Not found")
            .into_response();
    }
    let rel = if path == "/" { "/index.html".to_string() } else { path.clone() };
    if let Some(f) = file_in(&root, &rel) {
        return send(&f, &rel, req.headers(), head).await;
    }
    // a missing file is a 404, not the page
    let last = path.rsplit('/').next().unwrap_or("");
    if last.rsplit_once('.').is_some_and(|(_, e)| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric())) {
        return (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], "Not found")
            .into_response();
    }
    send(&root.join("index.html"), "/index.html", req.headers(), head).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_a_route_and_what_a_file() {
        assert!(is_api("/api") && is_api("/api/accounts") && is_api("/%61pi/x") && is_api("/%zz"));
        assert!(!is_api("/apis") && !is_api("/") && !is_api("/assets/a.js"));
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("assets")).unwrap();
        std::fs::write(d.path().join("assets/a.js"), "x").unwrap();
        std::fs::write(d.path().join(".hidden"), "x").unwrap();
        assert!(file_in(d.path(), "/assets/a.js").is_some());
        assert!(file_in(d.path(), "/assets/../assets/a.js").is_none());
        assert!(file_in(d.path(), "/%2e%2e/etc/passwd").is_none());
        assert!(file_in(d.path(), "/.hidden").is_none());
        assert!(file_in(d.path(), "/assets").is_none(), "a folder isn't a file");
        assert_eq!(content_type("x/Calendar-1.CSS"), "text/css; charset=utf-8");
    }
}
