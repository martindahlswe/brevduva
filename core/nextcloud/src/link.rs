//! The user's connection to their Nextcloud (NCMail's `nextcloud/link.ts`): made with Nextcloud's Login Flow v2, which
//! hands over an app password (never the real one), or with an app password pasted in. Requests go as that user.

use std::time::Duration;

use base64::Engine;

/// A saved connection: the Nextcloud's address, the user and the app password.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub base: String,
    pub username: String,
    pub password: String,
}

/// What went wrong, as NCMail says it, with the HTTP status it answers with.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct NcError {
    pub status: u16,
    pub message: String,
    /// Nextcloud refused the app password (401): the connection was revoked there.
    pub revoked: bool,
}

pub fn fail(status: u16, message: impl Into<String>) -> NcError {
    NcError { status, message: message.into(), revoked: false }
}

/// An answer: the status, a few headers, and the body (read up to a limit).
#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub status: u16,
    pub content_type: Option<String>,
    pub content_length: Option<u64>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// A request to make; `max` is how much of the answer is read (more is refused as too large, 413).
pub struct Ask<'a> {
    pub method: &'a str,
    pub headers: Vec<(&'a str, String)>,
    pub body: Option<Vec<u8>>,
    pub max: usize,
    pub timeout: Duration,
}

impl<'a> Ask<'a> {
    pub fn new(method: &'a str) -> Self {
        Ask { method, headers: Vec::new(), body: None, max: 8 * 1024 * 1024, timeout: Duration::from_secs(60) }
    }
    pub fn header(mut self, k: &'a str, v: impl Into<String>) -> Self {
        self.headers.push((k, v.into()));
        self
    }
    pub fn body(mut self, b: impl Into<Vec<u8>>) -> Self {
        self.body = Some(b.into());
        self
    }
}

fn client() -> reqwest::Client {
    brevduva_dav::use_ring();
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap_or_default()
}

/// Node's word for why a request failed (`e.cause.code`): ECONNREFUSED and the like, else the error's own words.
pub fn reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "The operation was aborted due to timeout".into();
    }
    let mut s: &dyn std::error::Error = e;
    while let Some(src) = s.source() {
        s = src;
    }
    let t = s.to_string();
    if t.contains("Connection refused") {
        "ECONNREFUSED".into()
    } else if t.contains("dns error") || t.contains("failed to lookup") || t.contains("nodename nor servname") {
        "ENOTFOUND".into()
    } else if t.contains("Connection reset") {
        "ECONNRESET".into()
    } else {
        t
    }
}

fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}")))
}

/// One request, with or without the user's credentials; an unreachable Nextcloud is a 502 in NCMail's words.
pub async fn send(url: &str, auth: Option<(&str, &str)>, ask: Ask<'_>) -> Result<Answer, NcError> {
    let method = reqwest::Method::from_bytes(ask.method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut rb = client().request(method, url).timeout(ask.timeout);
    if let Some((u, p)) = auth {
        rb = rb.header("authorization", basic(u, p));
    }
    for (k, v) in &ask.headers {
        rb = rb.header(*k, v);
    }
    if let Some(b) = ask.body {
        rb = rb.body(b);
    }
    let mut r = rb.send().await.map_err(|e| fail(502, format!("Could not reach Nextcloud ({})", reason(&e))))?;
    let status = r.status().as_u16();
    let header = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
    let content_type = header("content-type");
    let content_length = header("content-length").and_then(|v| v.parse().ok());
    let mut body = Vec::new();
    loop {
        match r.chunk().await {
            Ok(Some(c)) => {
                if body.len() + c.len() > ask.max {
                    return Err(fail(413, "Nextcloud sent more than can be taken here."));
                }
                body.extend_from_slice(&c);
            }
            Ok(None) => break,
            Err(e) => return Err(fail(502, format!("Could not reach Nextcloud ({})", reason(&e)))),
        }
    }
    Ok(Answer { status, content_type, content_length, body })
}

/// A request as the connected user (NCMail's `davFetch`): a 401 means Nextcloud no longer accepts the app password.
pub async fn fetch(l: &Link, url: &str, ask: Ask<'_>) -> Result<Answer, NcError> {
    let a = send(url, Some((&l.username, &l.password)), ask).await?;
    if a.status == 401 {
        return Err(NcError {
            status: 400,
            message: "Nextcloud no longer accepts the saved connection. Connect again under Settings > Nextcloud."
                .into(),
            revoked: true,
        });
    }
    Ok(a)
}

/// Whether Nextcloud still accepts the connection (None: it couldn't be reached) and the user's email address there.
pub async fn check(l: &Link) -> (Option<bool>, Option<String>) {
    let ask = Ask { timeout: Duration::from_secs(8), ..Ask::new("GET") }
        .header("OCS-APIRequest", "true")
        .header("accept", "application/json");
    match send(&format!("{}/ocs/v2.php/cloud/user?format=json", l.base), Some((&l.username, &l.password)), ask).await {
        Ok(a) if a.status == 401 => (Some(false), None),
        Ok(a) if a.ok() => {
            let email = a
                .json()
                .and_then(|j| j["ocs"]["data"]["email"].as_str().map(|e| e.trim().to_lowercase()))
                .unwrap_or_default();
            (Some(true), Some(email))
        }
        _ => (None, None),
    }
}

/// Login Flow v2 started: where the user approves, and what to poll.
#[derive(Debug, Clone)]
pub struct Flow {
    pub login: String,
    pub token: String,
    pub endpoint: String,
}

/// The addresses a sign-in answer names must be the Nextcloud's own: the same scheme, host and port as the address it
/// was asked at. Comparing the host alone would let an https Nextcloud hand out http addresses, and the poll token and
/// the app password would then travel unencrypted.
fn own_addresses(base: &str, urls: &[&str]) -> Result<(), NcError> {
    let Ok(own) = url::Url::parse(base) else { return Err(fail(502, NOT_OWN)) };
    for u in urls {
        let Ok(u) = url::Url::parse(u) else { return Err(fail(502, NOT_OWN)) };
        if u.origin() == own.origin() {
            continue;
        }
        if own.scheme() == "https" && u.scheme() == "http" && u.host_str() == own.host_str() {
            return Err(fail(
                502,
                "Nextcloud answered with an unencrypted (http) address, so the sign-in was stopped. Connect with an app password instead, or ask whoever runs the Nextcloud to make it use https in its sign-in addresses.",
            ));
        }
        return Err(fail(502, NOT_OWN));
    }
    Ok(())
}

const NOT_OWN: &str = "Nextcloud answered with an address that is not its own, so the sign-in was stopped.";

/// Asks Nextcloud for a sign-in; the addresses it answers with must be its own.
pub async fn start_flow(base: &str) -> Result<Flow, NcError> {
    // Nextcloud names the app password after this: "Brevduva" on its approval page and under Devices & sessions
    let ask = Ask { timeout: Duration::from_secs(10), ..Ask::new("POST") }.header("user-agent", "Brevduva");
    let r = send(&format!("{base}/index.php/login/v2"), None, ask).await?;
    if !r.ok() {
        return Err(fail(502, format!("Nextcloud answered {} to the sign-in request", r.status)));
    }
    let j = r.json().ok_or_else(|| fail(500, "Something went wrong on the server"))?;
    let text = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => "undefined".into(),
        other => other.to_string(),
    };
    let (login, endpoint) = (text(&j["login"]), text(&j["poll"]["endpoint"]));
    own_addresses(base, &[&login, &endpoint])?;
    Ok(Flow { login, token: text(&j["poll"]["token"]), endpoint })
}

/// Polls a sign-in: None while the user hasn't approved yet, else the user name and app password.
pub async fn poll_flow(endpoint: &str, token: &str) -> Result<Option<(String, String)>, NcError> {
    let body = format!("token={}", crate::text::enc(token));
    let ask = Ask { timeout: Duration::from_secs(10), ..Ask::new("POST") }
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body);
    let r = send(endpoint, None, ask).await?;
    if r.status == 404 {
        return Ok(None);
    }
    if !r.ok() {
        return Err(fail(502, format!("Nextcloud answered {}", r.status)));
    }
    let j = r.json().ok_or_else(|| fail(500, "Something went wrong on the server"))?;
    let s = |v: &serde_json::Value| v.as_str().map(str::to_string).unwrap_or_default();
    Ok(Some((s(&j["loginName"]), s(&j["appPassword"]))))
}

/// Checks a pasted user name and app password.
pub async fn accepts(base: &str, user: &str, password: &str) -> Result<bool, NcError> {
    let ask = Ask { timeout: Duration::from_secs(10), ..Ask::new("GET") }.header("OCS-APIRequest", "true");
    Ok(send(&format!("{base}/ocs/v2.php/cloud/user?format=json"), Some((user, password)), ask).await?.ok())
}

/// Takes an app password back at Nextcloud (it revokes the one it is called with). Best effort: never fails.
pub async fn revoke(base: &str, user: &str, password: &str) {
    if base.is_empty() || user.is_empty() || password.is_empty() {
        return;
    }
    let ask = Ask { timeout: Duration::from_secs(8), ..Ask::new("DELETE") }.header("OCS-APIRequest", "true");
    let _ = send(&format!("{base}/ocs/v2.php/core/apppassword"), Some((user, password)), ask).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_answer_must_name_the_nextclouds_own_scheme_host_and_port() {
        let base = "https://cloud.example.com/nc";
        assert!(
            own_addresses(
                base,
                &[
                    "https://cloud.example.com/nc/index.php/login/v2/flow/abc",
                    "https://cloud.example.com:443/nc/index.php/login/v2/poll"
                ]
            )
            .is_ok()
        );
        let http = own_addresses(
            base,
            &["https://cloud.example.com/login", "http://cloud.example.com/nc/index.php/login/v2/poll"],
        )
        .unwrap_err();
        assert!(http.message.contains("unencrypted"), "{}", http.message);
        assert!(own_addresses(base, &["http://cloud.example.com/login", "https://cloud.example.com/poll"]).is_err());
        assert_eq!(
            own_addresses(base, &["https://cloud.example.com:8443/login", "https://cloud.example.com/poll"])
                .unwrap_err()
                .message,
            NOT_OWN
        );
        assert_eq!(
            own_addresses(base, &["https://elsewhere.example/login", "https://cloud.example.com/poll"])
                .unwrap_err()
                .message,
            NOT_OWN
        );
        assert_eq!(own_addresses(base, &["undefined", "https://cloud.example.com/poll"]).unwrap_err().message, NOT_OWN);
        // a Nextcloud at home over plain http answers with its own plain http addresses
        assert!(
            own_addresses(
                "http://192.168.1.5:8080",
                &["http://192.168.1.5:8080/login", "http://192.168.1.5:8080/poll"]
            )
            .is_ok()
        );
    }
}
