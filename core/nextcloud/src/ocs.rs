//! Other Nextcloud apps as the connected user (NCMail's `nextcloud/integrations.ts` and `contacts.ts`): the OCS API and
//! Talk, and the address books (CardDAV). Calendars and task lists go through the core's CalDAV helpers.

use serde_json::{Value, json};

use crate::link::{Ask, Link, NcError, fail, fetch};
use crate::text::enc;

pub const TALK: &str = "/ocs/v2.php/apps/spreed/api/v4";

/// A call to Nextcloud's OCS API; returns `ocs.data`. Talk's own reason for a refusal is passed on, and a refusal (400,
/// 403, 404) stays one.
pub async fn ocs(l: &Link, method: &str, path: &str, body: Option<&Value>) -> Result<Value, NcError> {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut ask = Ask::new(method).header("OCS-APIRequest", "true").header("accept", "application/json");
    if let Some(b) = body {
        ask = ask.header("content-type", "application/json").body(b.to_string());
    }
    let r = fetch(l, &format!("{}{path}{sep}format=json", l.base), ask).await?;
    let j = r.json();
    if !r.ok() {
        let data_msg = j.as_ref().and_then(|j| j["ocs"]["data"]["message"].as_str()).filter(|s| !s.is_empty());
        let meta_msg = j.as_ref().and_then(|j| j["ocs"]["meta"]["message"].as_str()).filter(|s| !s.is_empty());
        let said =
            data_msg.or(meta_msg).map(str::to_string).unwrap_or_else(|| format!("Nextcloud answered {}", r.status));
        return Err(fail(if [400, 403, 404].contains(&r.status) { r.status } else { 502 }, said));
    }
    Ok(j.map(|j| j["ocs"]["data"].clone()).unwrap_or(Value::Null))
}

/// Nextcloud's capabilities, or None when they can't be had.
pub async fn capabilities(l: &Link) -> Option<Value> {
    ocs(l, "GET", "/ocs/v1.php/cloud/capabilities", None).await.ok()
}

/// What this Talk can do for a meeting, from the capabilities (NCMail's `talkOptions`).
pub fn talk_options(caps: Option<&Value>) -> Value {
    let Some(s) = caps.map(|c| &c["capabilities"]["spreed"]).filter(|s| !s.is_null()) else { return Value::Null };
    let f: Vec<&str> =
        s["features"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let c = &s["config"]["conversations"];
    let length = js_number(&c["description-length"]);
    json!({
        "forcePasswords": c["force-passwords"] == Value::Bool(true),
        "createWithPassword": f.contains(&"conversation-creation-password"),
        "lobby": f.contains(&"webinary-lobby"),
        "eventRooms": f.contains(&"dashboard-event-rooms"),
        "description": num(if f.contains(&"room-description") { if length.is_nan() || length == 0.0 { 500.0 } else { length.max(0.0) } } else { 0.0 }),
    })
}

/// JavaScript's `Number(v)` for a JSON value (NaN for what isn't a number).
pub fn js_number(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { 0.0 } else { t.parse().unwrap_or(f64::NAN) }
        }
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        _ => f64::NAN,
    }
}

/// JavaScript's `String(v)` for a JSON value.
pub fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Array(a) => {
            a.iter().map(|x| if x.is_null() { String::new() } else { js_string(x) }).collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".into(),
        other => other.to_string(),
    }
}

/// `a ?? b ?? c` over JSON values: the first that is neither missing nor null.
pub fn first<'a>(vs: &[&'a Value]) -> &'a Value {
    vs.iter().find(|v| !v.is_null()).copied().unwrap_or(&Value::Null)
}

/// The web link of a Talk conversation. With /index.php in it, as Talk makes its own links: a Nextcloud without pretty
/// addresses (no rewrite rules, common on shared hosting) has no page at /call/{token}, and every Nextcloud has this one.
pub fn talk_link(base: &str, token: &str) -> String {
    let base = base.trim_end_matches('/');
    let base = base.strip_suffix("/index.php").unwrap_or(base);
    format!("{base}/index.php/call/{}", enc(token))
}

/// A Talk conversation as the meeting panel shows it (NCMail's `meetingOf`).
pub fn meeting_of(l: &Link, r: &Value) -> Value {
    let token = js_string(&r["token"]);
    let lobby_timer = js_number(&r["lobbyTimer"]);
    json!({
        "token": token,
        "name": js_string(first(&[&r["displayName"], &r["name"], &r["token"]])),
        "url": talk_link(&l.base, &token),
        "public": r["type"] == json!(3),
        "hasPassword": truthy(&r["hasPassword"]),
        "lobby": r["lobbyState"] == json!(1),
        "lobbyTimer": if lobby_timer.is_nan() || lobby_timer == 0.0 { json!(0) } else { num(lobby_timer) },
        "canModerate": r["participantType"] == json!(1) || r["participantType"] == json!(2),
        "canDelete": truthy(&r["canDeleteConversation"]),
        "eventRoom": r["objectType"] == json!("event"),
    })
}

/// JavaScript truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// A number as JSON writes it: whole numbers without a fraction, NaN as null.
pub fn num(f: f64) -> Value {
    if f.is_nan() || f.is_infinite() {
        Value::Null
    } else if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 {
        json!(f as i64)
    } else {
        json!(f)
    }
}

/// The user's address books in Nextcloud Contacts.
pub async fn address_books(l: &Link) -> Result<Vec<String>, NcError> {
    let home = format!("{}/remote.php/dav/addressbooks/users/{}/", l.base, enc(&l.username));
    let body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#;
    let r =
        fetch(l, &home, Ask::new("PROPFIND").header("depth", "1").header("content-type", "application/xml").body(body))
            .await?;
    if r.status >= 300 {
        return Err(fail(502, format!("Nextcloud answered {} for the address books", r.status)));
    }
    // an address book the answer places on another server is left out: the password would go along to it
    Ok(brevduva_dav::client::multistatus(&r.text())
        .into_iter()
        .filter(|x| x.prop("resourcetype").is_some_and(|p| p.children.iter().any(|c| c.name == "addressbook")))
        .filter_map(|x| brevduva_dav::client::same_origin(&x.href, &home))
        .collect())
}

/// Where a card with this UID goes in an address book: the UID percent-encoded, so one with a slash, ? or # in it
/// stays one name in the book.
fn card_url(book: &str, uid: &str) -> Option<String> {
    let dir = if book.ends_with('/') { book.to_string() } else { format!("{book}/") };
    url::Url::parse(&dir).and_then(|u| u.join(&format!("{}.vcf", enc(uid)))).ok().map(|u| u.to_string())
}

/// Puts a new contact card into an address book; returns where it went.
pub async fn put_card(l: &Link, book: &str, uid: &str, vcf: &str) -> Result<String, NcError> {
    let url = card_url(book, uid).ok_or_else(|| fail(500, "Something went wrong on the server"))?;
    let ask = Ask::new("PUT")
        .header("content-type", "text/vcard; charset=utf-8")
        .header("if-none-match", "*")
        .body(vcf.as_bytes().to_vec());
    let r = fetch(l, &url, ask).await?;
    if !r.ok() {
        return Err(fail(502, format!("Nextcloud refused the contact ({})", r.status)));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talk_links_go_through_index_php() {
        assert_eq!(
            talk_link("https://cloud.example.org", "abcd1234"),
            "https://cloud.example.org/index.php/call/abcd1234"
        );
        assert_eq!(talk_link("https://example.org/nc/", "abcd1234"), "https://example.org/nc/index.php/call/abcd1234");
        assert_eq!(
            talk_link("https://example.org/nc/index.php", "abcd1234"),
            "https://example.org/nc/index.php/call/abcd1234"
        );
        let l = Link { base: "https://cloud.example.org".into(), username: "u".into(), password: "p".into() };
        assert_eq!(
            meeting_of(&l, &json!({ "token": "abcd1234" }))["url"],
            "https://cloud.example.org/index.php/call/abcd1234"
        );
    }

    #[test]
    fn a_card_stays_in_its_book() {
        let book = "https://nc.example.test/remote.php/dav/addressbooks/users/me/contacts";
        assert_eq!(
            card_url(book, "abc").as_deref(),
            Some("https://nc.example.test/remote.php/dav/addressbooks/users/me/contacts/abc.vcf")
        );
        assert_eq!(
            card_url(book, "../../x?y#z").as_deref(),
            Some("https://nc.example.test/remote.php/dav/addressbooks/users/me/contacts/..%2F..%2Fx%3Fy%23z.vcf")
        );
    }
}
