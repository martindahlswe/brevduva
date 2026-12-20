//! People on the user's Nextcloud (1.6): whose account an email address is, their status there (the `user_status` app),
//! and the Talk conversation with them. For "Message in Talk" on a contact and in a person's menu, the status dot, and
//! Share to Talk putting the sender's own conversation first.
//!
//! Who an address is comes from Nextcloud's own autocomplete (what Talk asks when you start a conversation), and only
//! from an exact match on the address: Nextcloud finds a person by their whole address even where it lists no one
//! else (`shareapi_restrict_user_enumeration_full_match_email`, on by default), and says whose it is in
//! `shareWithDisplayNameUnique`. A Nextcloud set to find no one by address gives no match, and nothing is shown.
//! Answers are kept in memory: who an address is for an hour, a status for a minute.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use serde_json::{Value, json};

use super::{TALK, js_string, lock};
use crate::compose::In;
use crate::contacts::refuse;
use crate::nextcloud::link::Link;
use crate::nextcloud::{ocs, text};
use crate::{Core, Error, Refusal};

const WHO_FOR: Duration = Duration::from_secs(60 * 60);
const STATUS_FOR: Duration = Duration::from_secs(60);
/// Addresses asked about at once (a contact list asks for the rows it shows).
pub(crate) const MAX_ASKED: usize = 50;
/// Entries kept before the memory is emptied and starts again.
const MAX_KEPT: usize = 5000;
const NO_ACCOUNT: &str = "That person has no account on your Nextcloud.";

/// What is kept in memory, by the Nextcloud's address and the email address or user.
#[derive(Default)]
pub(crate) struct People {
    who: Mutex<HashMap<String, (Instant, Option<User>)>>,
    status: Mutex<HashMap<String, (Instant, Value)>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct User {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// An address worth asking about: one @, something on each side, no spaces, not absurdly long.
fn plausible(email: &str) -> bool {
    let mut parts = email.split('@');
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if !a.is_empty() && b.contains('.'))
        && email.len() <= 254
        && !email.chars().any(char::is_whitespace)
}

/// The one Nextcloud user among autocomplete's answers whose address is exactly `email` (lowercased); never the user
/// asking (`me`).
pub(crate) fn user_in(found: &Value, email: &str, me: &str) -> Option<User> {
    let mut hits = found.as_array()?.iter().filter(|e| {
        e["source"] == json!("users")
            && e["shareWithDisplayNameUnique"].as_str().is_some_and(|u| u.trim().eq_ignore_ascii_case(email))
            && e["id"].as_str().is_some_and(|id| !id.is_empty() && id != me)
    });
    let hit = hits.next()?;
    if hits.next().is_some() {
        return None; // two accounts with one address: no guessing
    }
    let id = js_string(&hit["id"]);
    let name = hit["label"].as_str().filter(|s| !s.trim().is_empty()).map_or_else(|| id.clone(), str::to_string);
    Some(User { id, name })
}

/// A status as the page shows it: online, away, dnd, busy or offline ("invisible" is shown to others as offline), with
/// the person's own message and emoji, and when the message ends (seconds since 1970).
pub(crate) fn status_of(s: &Value) -> Value {
    let status = match s["status"].as_str().unwrap_or_default() {
        v @ ("online" | "away" | "dnd" | "busy") => v,
        _ => "offline",
    };
    let words = |v: &Value| {
        v.as_str().map(str::trim).filter(|m| !m.is_empty()).map(|m| m.chars().take(200).collect::<String>())
    };
    json!({
        "status": status,
        "message": words(&s["message"]),
        "icon": words(&s["icon"]).map(|i| i.chars().take(8).collect::<String>()),
        "clearAt": s["clearAt"].as_f64().filter(|n| n.is_finite() && *n > 0.0).map(|n| n.trunc() as i64),
    })
}

/// A one-to-one conversation with `user` among Talk's rooms (type 1, named by the other person's user id).
pub(crate) fn direct_room<'a>(rooms: &'a [Value], user: &str) -> Option<&'a Value> {
    rooms.iter().find(|r| {
        r["type"] == json!(1) && r["name"].as_str() == Some(user) && r["token"].is_string() && r["readOnly"] != json!(1)
    })
}

fn keep<V>(m: &mut HashMap<String, (Instant, V)>, k: String, v: V) {
    if m.len() >= MAX_KEPT {
        m.clear();
    }
    m.insert(k, (Instant::now(), v));
}

impl Core {
    /// Whose account `email` is on this Nextcloud (None: no one's, or Nextcloud doesn't say). Err only when Nextcloud
    /// couldn't be asked, which is not kept.
    pub(crate) async fn nc_user(&self, l: &Link, email: &str) -> Result<Option<User>, Error> {
        let email = email.trim().to_lowercase();
        if !plausible(&email) {
            return Ok(None);
        }
        let key = format!("{}\n{email}", l.base);
        if let Some((at, u)) = lock(&self.cloud.people.who).get(&key)
            && at.elapsed() < WHO_FOR
        {
            return Ok(u.clone());
        }
        let path = format!(
            "/ocs/v2.php/core/autocomplete/get?search={}&itemType=call&itemId=new&shareTypes%5B%5D=0&limit=10",
            text::enc(&email)
        );
        let found = match ocs::ocs(l, "GET", &path, None).await {
            Ok(v) => v,
            Err(e) if [400, 403, 404].contains(&e.status) => Value::Null,
            Err(e) => return Err(self.nc(l, e)),
        };
        let user = user_in(&found, &email, &l.username);
        keep(&mut lock(&self.cloud.people.who), key, user.clone());
        Ok(user)
    }

    /// A user's status (Null: Nextcloud couldn't be asked; offline when they have none or the app is off).
    async fn nc_status(&self, l: &Link, user: &str) -> Value {
        let key = format!("{}\n{user}", l.base);
        if let Some((at, s)) = lock(&self.cloud.people.status).get(&key)
            && at.elapsed() < STATUS_FOR
        {
            return s.clone();
        }
        let s = match ocs::ocs(
            l,
            "GET",
            &format!("/ocs/v2.php/apps/user_status/api/v1/statuses/{}", text::enc(user)),
            None,
        )
        .await
        {
            Ok(v) => status_of(&v),
            Err(e) if [403, 404].contains(&e.status) => status_of(&Value::Null),
            Err(e) => {
                let _ = self.nc(l, e);
                return Value::Null;
            }
        };
        keep(&mut lock(&self.cloud.people.status), key, s.clone());
        s
    }

    /// `GET /api/nextcloud/people?emails=a,b&status=1&nc=`: which of these addresses (at most 50) have an account on
    /// the Nextcloud, their name there and, with `status`, their status. Addresses with none are left out, as are ones
    /// Nextcloud couldn't be asked about.
    pub async fn nextcloud_people(&self, emails: Option<&str>, status: bool, nc: Option<&str>) -> Result<Value, Error> {
        let mut asked: Vec<String> =
            emails.unwrap_or_default().split(',').map(|e| e.trim().to_lowercase()).filter(|e| plausible(e)).collect();
        asked.sort();
        asked.dedup();
        if asked.len() > MAX_ASKED {
            return Err(refuse(Refusal::BadInput, "Ask about at most 50 addresses at once."));
        }
        let l = self.need_link(nc).await?;
        let found = join_all(asked.iter().map(|e| async {
            let user = self.nc_user(&l, e).await.ok().flatten()?;
            let st = if status { Some(self.nc_status(&l, &user.id).await) } else { None };
            Some((e.clone(), user, st))
        }))
        .await;
        let mut people = serde_json::Map::new();
        for (email, user, st) in found.into_iter().flatten() {
            let mut p = json!({ "user": user.id, "name": user.name });
            if let Some(s) = st.filter(|s| !s.is_null()) {
                p["status"] = s;
            }
            people.insert(email, p);
        }
        Ok(json!({ "people": people }))
    }

    /// The one-to-one Talk conversation with `user`: Talk gives the one there is, or starts it.
    pub(crate) async fn talk_direct_token(&self, l: &Link, user: &User) -> Result<String, Error> {
        let room =
            self.ocs(l, "POST", &format!("{TALK}/room"), Some(json!({ "roomType": 1, "invite": user.id }))).await?;
        match room["token"].as_str() {
            Some(t) if super::room_token(t).is_ok() => Ok(t.to_string()),
            _ => Err(refuse(Refusal::Unavailable, "Nextcloud Talk did not start the conversation.")),
        }
    }

    /// `POST /api/nextcloud/talk/direct` `{ email, nc? }`: the Talk conversation with the person at `email`, started if
    /// there is none yet; `{ token, url, name }` for opening it.
    pub async fn talk_direct(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let email = i.string("email");
        if email.as_deref().is_none_or(|e| e.trim().is_empty()) {
            i.issue(&["email"], "Required");
        }
        let nc = super::nc_in(&mut i);
        i.done()?;
        let l = self.need_link(nc.as_deref()).await?;
        let Some(user) = self.nc_user(&l, email.as_deref().unwrap_or_default()).await? else {
            return Err(refuse(Refusal::BadInput, NO_ACCOUNT));
        };
        let token = self.talk_direct_token(&l, &user).await?;
        let url = crate::nextcloud::ocs::talk_link(&l.base, &token);
        Ok(json!({ "token": token, "url": url, "name": user.name }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_someones_only_on_an_exact_match() {
        let found = json!([
            { "id": "anna", "label": "Anna Lindqvist", "source": "users", "shareWithDisplayNameUnique": "Anna.Lindqvist@example.com" },
            { "id": "annab", "label": "Anna B", "source": "users", "shareWithDisplayNameUnique": "anna.b@example.com" },
            { "id": "group1", "label": "Anna's group", "source": "groups", "shareWithDisplayNameUnique": "anna.lindqvist@example.com" },
        ]);
        assert_eq!(
            user_in(&found, "anna.lindqvist@example.com", "me"),
            Some(User { id: "anna".into(), name: "Anna Lindqvist".into() })
        );
        assert_eq!(user_in(&found, "anna@example.com", "me"), None);
        // never oneself, and no guess between two accounts with the same address
        assert_eq!(user_in(&found, "anna.lindqvist@example.com", "anna"), None);
        let twice = json!([
            { "id": "a1", "label": "A", "source": "users", "shareWithDisplayNameUnique": "a@example.com" },
            { "id": "a2", "label": "A", "source": "users", "shareWithDisplayNameUnique": "a@example.com" },
        ]);
        assert_eq!(user_in(&twice, "a@example.com", "me"), None);
        // a Nextcloud that shows user ids instead of addresses gives no match
        assert_eq!(
            user_in(
                &json!([{ "id": "anna", "label": "Anna", "source": "users", "shareWithDisplayNameUnique": "anna" }]),
                "anna@example.com",
                "me"
            ),
            None
        );
        assert_eq!(user_in(&Value::Null, "a@example.com", "me"), None);
    }

    #[test]
    fn statuses_are_one_of_five() {
        assert_eq!(
            status_of(&json!({ "status": "dnd", "message": " In a meeting ", "icon": "📅", "clearAt": 1766062800 })),
            json!({ "status": "dnd", "message": "In a meeting", "icon": "📅", "clearAt": 1766062800 })
        );
        assert_eq!(status_of(&json!({ "status": "invisible", "message": "" }))["status"], "offline");
        assert_eq!(status_of(&json!({ "status": "something-new" }))["status"], "offline");
        assert_eq!(
            status_of(&Value::Null),
            json!({ "status": "offline", "message": null, "icon": null, "clearAt": null })
        );
    }

    #[test]
    fn the_direct_conversation_is_found_by_the_other_users_id() {
        let rooms = vec![
            json!({ "token": "grp12345", "type": 2, "name": "anna" }),
            json!({ "token": "dir12345", "type": 1, "name": "anna", "displayName": "Anna Lindqvist" }),
        ];
        assert_eq!(direct_room(&rooms, "anna").unwrap()["token"], "dir12345");
        assert!(direct_room(&rooms, "johan").is_none());
    }

    /// A Nextcloud of autocomplete, user_status and Talk's rooms: Anna (dnd) and Johan (no status), a one-to-one room
    /// with Anna and a group; a room Talk starts is kept. Returns its address and what it was asked (method and path).
    async fn nextcloud() -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let asked = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let rooms = std::sync::Arc::new(Mutex::new(vec![
            json!({ "token": "grp12345", "type": 2, "name": "general", "displayName": "General", "readOnly": 0, "lastActivity": 300 }),
            json!({ "token": "anna1234", "type": 1, "name": "anna", "displayName": "Anna Lindqvist", "readOnly": 0, "lastActivity": 100 }),
        ]));
        let log = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let (log, rooms) = (log.clone(), rooms.clone());
                tokio::spawn(async move {
                    let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
                    let head_end = loop {
                        let n = tcp.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                    let len: usize = head
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").map(str::to_string))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    while buf.len() < head_end + len {
                        let n = tcp.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body: Value = serde_json::from_slice(&buf[head_end..]).unwrap_or(Value::Null);
                    let mut first = head.lines().next().unwrap_or_default().split(' ');
                    let (method, target) =
                        (first.next().unwrap_or_default().to_string(), first.next().unwrap_or_default().to_string());
                    let path = target.split('?').next().unwrap_or_default().to_string();
                    log.lock().unwrap().push(format!("{method} {path}"));
                    let users = [
                        ("anna", "Anna Lindqvist", "anna.lindqvist@example.test"),
                        ("johan", "Johan Berg", "johan.berg@example.test"),
                    ];
                    let (status, data) = match (method.as_str(), path.as_str()) {
                        ("GET", "/ocs/v2.php/core/autocomplete/get") => {
                            let search = target
                                .split("search=")
                                .nth(1)
                                .unwrap_or_default()
                                .split('&')
                                .next()
                                .unwrap_or_default()
                                .replace("%40", "@");
                            let hits: Vec<Value> = users.iter().filter(|u| u.2.contains(&search)).map(|u| json!({ "id": u.0, "label": u.1, "source": "users", "shareWithDisplayNameUnique": u.2 })).collect();
                            (200, json!(hits))
                        }
                        ("GET", "/ocs/v2.php/apps/user_status/api/v1/statuses/anna") => (
                            200,
                            json!({ "userId": "anna", "status": "dnd", "message": "In a meeting", "icon": "📅", "clearAt": null }),
                        ),
                        ("GET", p) if p.starts_with("/ocs/v2.php/apps/user_status/") => {
                            (404, json!({ "message": "No status for the requested userId" }))
                        }
                        ("GET", "/ocs/v2.php/apps/spreed/api/v4/room") => (200, json!(*rooms.lock().unwrap())),
                        ("POST", "/ocs/v2.php/apps/spreed/api/v4/room") => {
                            let mut rs = rooms.lock().unwrap();
                            let user = body["invite"].as_str().unwrap_or_default().to_string();
                            match rs.iter().find(|r| r["type"] == json!(1) && r["name"] == json!(user)) {
                                Some(r) => (200, r.clone()),
                                None => {
                                    let r = json!({ "token": format!("{user}9999"), "type": 1, "name": user, "displayName": user, "readOnly": 0, "lastActivity": 0 });
                                    rs.push(r.clone());
                                    (201, r)
                                }
                            }
                        }
                        ("POST", p) if p.starts_with("/ocs/v2.php/apps/spreed/api/v1/chat/") => {
                            (201, json!({ "id": 77 }))
                        }
                        _ => (404, Value::Null),
                    };
                    let out = json!({ "ocs": { "meta": { "status": if status < 300 { "ok" } else { "failure" }, "statuscode": status }, "data": data } }).to_string();
                    let reason = if status < 300 { "OK" } else { "Not Found" };
                    let answer = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    let _ = tcp.write_all(answer.as_bytes()).await;
                });
            }
        });
        (base, asked)
    }

    async fn core_linked_to(base: &str) -> (tempfile::TempDir, Core) {
        use crate::store::rusqlite::params;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.set_setting(crate::settings::NEXTCLOUD_URL, Some(base)).await.unwrap();
        let (b, enc) = (base.to_string(), core.secrets.seal("app-pw").unwrap());
        core.read(move |c| {
            c.execute(
                "insert into nextcloud_links (id, base_url, username, password_enc) values (?1, ?1, 'me', ?2)",
                params![b, enc],
            )
        })
        .await
        .unwrap();
        (dir, core)
    }

    #[tokio::test]
    async fn people_their_status_and_their_talk_conversation() {
        let (base, asked) = nextcloud().await;
        let (_dir, core) = core_linked_to(&base).await;
        let r = core
            .nextcloud_people(
                Some("Anna.Lindqvist@example.test, johan.berg@example.test,nobody@example.test,x"),
                true,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            r["people"]["anna.lindqvist@example.test"],
            json!({ "user": "anna", "name": "Anna Lindqvist", "status": { "status": "dnd", "message": "In a meeting", "icon": "📅", "clearAt": null } })
        );
        assert_eq!(r["people"]["johan.berg@example.test"]["status"]["status"], "offline");
        assert!(r["people"].get("nobody@example.test").is_none());
        // asked again within the hour (and the minute): from memory
        let before = asked.lock().unwrap().len();
        core.nextcloud_people(Some("anna.lindqvist@example.test"), true, None).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), before);

        // Share to Talk: the sender's own conversation first, then the rest latest first
        let rooms = core.talk_rooms(None, Some("anna.lindqvist@example.test")).await.unwrap();
        assert_eq!(
            rooms,
            json!([{ "token": "anna1234", "name": "Anna Lindqvist", "direct": true }, { "token": "grp12345", "name": "General" }])
        );
        // none with Johan yet: an entry without a token stands for it
        let rooms = core.talk_rooms(None, Some("johan.berg@example.test")).await.unwrap();
        assert_eq!(rooms[0], json!({ "token": "", "name": "Johan Berg", "direct": true }));
        // someone with no account there, or no sender: as before
        let plain =
            json!([{ "token": "grp12345", "name": "General" }, { "token": "anna1234", "name": "Anna Lindqvist" }]);
        assert_eq!(core.talk_rooms(None, Some("nobody@example.test")).await.unwrap(), plain);
        assert_eq!(core.talk_rooms(None, None).await.unwrap(), plain);

        // Message in Talk: the conversation there is, or a new one
        let d = core.talk_direct(json!({ "email": "anna.lindqvist@example.test" })).await.unwrap();
        assert_eq!(
            d,
            json!({ "token": "anna1234", "url": format!("{base}/index.php/call/anna1234"), "name": "Anna Lindqvist" })
        );
        let d = core.talk_direct(json!({ "email": "johan.berg@example.test" })).await.unwrap();
        assert_eq!(d["token"], "johan9999");
        assert!(core.talk_direct(json!({ "email": "nobody@example.test" })).await.is_err());
        assert!(core.talk_direct(json!({})).await.is_err());
        let too_many = (0..51).map(|i| format!("p{i}@example.test")).collect::<Vec<_>>().join(",");
        assert!(core.nextcloud_people(Some(&too_many), false, None).await.is_err());
    }

    #[test]
    fn only_addresses_are_asked_about() {
        assert!(plausible("a@example.com"));
        assert!(!plausible("a@b"));
        assert!(!plausible("a b@example.com"));
        assert!(!plausible("@example.com"));
        assert!(!plausible("a@b@example.com"));
    }
}
