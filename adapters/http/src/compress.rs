//! Smaller answers and cheap revalidation for the routes: a 200 gets an ETag of its body (SHA-1), a request that
//! already has that body gets a 304 with none, and text over 1 KB goes out brotli- or gzip-compressed when the window takes it (JSON lists shrink about
//! fourfold). The event stream is left alone (it's sent as it happens), and so is an answer that's already encoded.
//! The page's files have their pre-compressed copies instead (web.rs).

use std::io::Write;

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

const THRESHOLD: usize = 1024;

/// @fastify/etag's (its default): the body's SHA-1 in base64, quoted.
fn etag(body: &[u8]) -> String {
    use base64::Engine;
    use sha1::Digest;
    format!("\"{}\"", base64::engine::general_purpose::STANDARD.encode(sha1::Sha1::digest(body)))
}

/// Worth compressing: text, JSON, JavaScript, XML, SVG (as `@fastify/compress` judges by type).
fn compressible(content_type: &str) -> bool {
    let t = content_type.to_ascii_lowercase();
    !t.starts_with("text/event-stream")
        && (t.starts_with("text/") || t.contains("json") || t.contains("javascript") || t.contains("xml"))
}

/// The encoding the window takes that we'd use: brotli first, then gzip (q=0 means no).
fn chosen(accept: &str) -> Option<&'static str> {
    let takes = |want: &str| {
        accept.split(',').any(|part| {
            let mut bits = part.split(';').map(str::trim);
            let name = bits.next().unwrap_or("").to_ascii_lowercase();
            let refused = bits.any(|p| p.strip_prefix("q=").is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0)));
            (name == want || name == "*") && !refused
        })
    };
    ["br", "gzip"].into_iter().find(|e| takes(e))
}

fn encode(enc: &str, body: &[u8]) -> Option<Vec<u8>> {
    match enc {
        "br" => {
            let mut out = Vec::new();
            // quality 4, as @fastify/compress sets it: fast, and most of the gain
            let mut w = brotli::CompressorWriter::new(&mut out, 4096, 4, 22);
            w.write_all(body).ok()?;
            drop(w);
            Some(out)
        }
        _ => {
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
            w.write_all(body).ok()?;
            w.finish().ok()
        }
    }
}

/// The routes' answers, compressed and tagged (see the top).
pub(crate) async fn compress(req: Request, next: Next) -> Response {
    if !crate::web::is_api(req.uri().path())
        || !matches!(
            *req.method(),
            Method::GET | Method::HEAD | Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        )
    {
        return next.run(req).await;
    }
    let accept = req.headers().get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let none_match = req.headers().get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(str::to_string);
    let r = next.run(req).await;
    let ctype = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if r.status() != StatusCode::OK
        || r.headers().contains_key(header::CONTENT_ENCODING)
        || ctype.to_ascii_lowercase().starts_with("text/event-stream")
    {
        return r;
    }
    let (mut parts, body) = r.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let tag = parts
        .headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| etag(&bytes));
    if let Ok(v) = HeaderValue::from_str(&tag) {
        parts.headers.insert(header::ETAG, v);
    }
    let weakless = |t: &str| t.trim().trim_start_matches("W/").to_string();
    if none_match.is_some_and(|m| m.trim() == "*" || m.split(',').any(|t| weakless(t) == weakless(&tag))) {
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.remove(header::CONTENT_TYPE);
        return Response::from_parts(parts, Body::empty());
    }
    if compressible(&ctype) {
        parts.headers.append(header::VARY, HeaderValue::from_static("accept-encoding"));
        if bytes.len() >= THRESHOLD
            && let Some((enc, out)) = chosen(&accept).and_then(|e| encode(e, &bytes).map(|o| (e, o)))
        {
            parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(enc));
            parts.headers.insert(header::CONTENT_LENGTH, HeaderValue::from(out.len()));
            return Response::from_parts(parts, Body::from(out));
        }
    }
    Response::from_parts(parts, Body::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const ETAG_OK: &str = "\"Ai2R8hgEarLmHKwesT1qcY913ys=\"";

    #[test]
    fn fastify_etags_and_what_the_window_takes() {
        // what @fastify/etag gives these bodies (node: createHash("sha1").update(b).digest("base64"))
        assert_eq!(etag(b""), "\"2jmj7l5rSw0yVb/vlWAYkK/YBwk=\"");
        assert_eq!(etag(b"{\"ok\":true}"), ETAG_OK);
        assert_eq!(chosen("gzip, deflate, br"), Some("br"));
        assert_eq!(chosen("gzip"), Some("gzip"));
        assert_eq!(chosen("br;q=0, gzip"), Some("gzip"));
        assert_eq!(chosen("identity"), None);
        assert!(
            compressible("application/json; charset=utf-8")
                && !compressible("text/event-stream")
                && !compressible("image/png")
        );
    }

    #[tokio::test]
    async fn on_the_routes() {
        use axum::{Router, routing::get};
        use tower::ServiceExt;
        let big = "[".to_string() + &"{\"subject\":\"Hello\"},".repeat(100) + "{}]";
        let b2 = big.clone();
        let app = Router::new()
            .route("/api/big", get(move || async move { ([(header::CONTENT_TYPE, "application/json")], b2) }))
            .route("/api/small", get(|| async { ([(header::CONTENT_TYPE, "application/json")], "{\"ok\":true}") }))
            .route("/api/events", get(|| async { ([(header::CONTENT_TYPE, "text/event-stream")], "x".repeat(2000)) }))
            .layer(axum::middleware::from_fn(compress));
        let ask = |path: &str, h: &[(&str, &str)]| {
            let mut r = Request::builder().uri(path);
            for (k, v) in h {
                r = r.header(*k, *v);
            }
            app.clone().oneshot(r.body(Body::empty()).unwrap())
        };
        let r = ask("/api/big", &[("accept-encoding", "gzip, br")]).await.unwrap();
        assert_eq!(r.headers()[header::CONTENT_ENCODING], "br");
        let tag = r.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!(tag, etag(big.as_bytes()));
        let r = ask("/api/big", &[("accept-encoding", "gzip")]).await.unwrap();
        assert_eq!(r.headers()[header::CONTENT_ENCODING], "gzip");
        let r = ask("/api/big", &[("if-none-match", tag.as_str())]).await.unwrap();
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
        assert!(to_bytes(r.into_body(), 10).await.unwrap().is_empty());
        let r = ask("/api/small", &[("accept-encoding", "br")]).await.unwrap();
        assert!(!r.headers().contains_key(header::CONTENT_ENCODING) && r.headers()[header::ETAG] == ETAG_OK);
        let r = ask("/api/events", &[("accept-encoding", "br")]).await.unwrap();
        assert!(!r.headers().contains_key(header::CONTENT_ENCODING) && !r.headers().contains_key(header::ETAG));
    }

    #[test]
    fn both_encodings_round_trip() {
        let text = "{\"messages\":[".to_string() + &"{\"subject\":\"Hello\"},".repeat(200) + "{}]}";
        let br = encode("br", text.as_bytes()).unwrap();
        let mut back = String::new();
        brotli::Decompressor::new(br.as_slice(), 4096).read_to_string(&mut back).unwrap();
        assert_eq!(back, text);
        let gz = encode("gzip", text.as_bytes()).unwrap();
        let mut back = String::new();
        flate2::read::GzDecoder::new(gz.as_slice()).read_to_string(&mut back).unwrap();
        assert_eq!(back, text);
        assert!(br.len() * 4 < text.len());
    }
}
