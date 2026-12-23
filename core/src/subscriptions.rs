//! Calendars read from a web address: an .ics or webcal:// feed, such as public holidays, a school's terms, a team's
//! fixtures or an on-call rota. Each is kept as a connection of its own (`dav_accounts.subscription`) with one
//! read-only calendar at the feed's address, so the calendar views, colours, showing and hiding, and reminders treat
//! it like any other. Its events are read again at most once an hour (or when asked), and only the events that changed
//! are written. Nothing is ever sent to the feed: no password, no changes.

use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::compose::In;
use crate::contacts::{Col, refuse, text};
use crate::dav::events::{self, Budget};
use crate::store::rusqlite::params;
use crate::{Core, Error, Refusal, store};

/// A feed is read again at most this often (the calendar view asks every minute).
const REFRESH_MS: i64 = 3_600_000;
/// The largest feed read (a year of a busy rota is well under 1 MB).
const MAX_FEED: usize = 20 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Subscriptions at most.
const MAX_SUBSCRIPTIONS: i64 = 50;
/// Colours given to new subscriptions, in turn.
const COLORS: &[&str] = &["#0f9d58", "#f4511e", "#8e24aa", "#039be5", "#e67c73", "#616161"];

/// A feed's address as it is fetched: webcal:// and webcals:// are https://, an address without a scheme is https://,
/// and the part after # is dropped. Only http and https, with a host and no user name or password in it.
pub fn feed_url(input: &str) -> Result<String, Error> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    let s = if let Some(rest) =
        ["webcal://", "webcals://"].iter().find_map(|p| lower.starts_with(p).then(|| &s[p.len()..]))
    {
        format!("https://{rest}")
    } else if !lower.contains("://") {
        format!("https://{s}")
    } else {
        s.to_string()
    };
    let bad = || refuse(Refusal::BadInput, "That is not a calendar address. It starts with https:// or webcal://.");
    let mut u = url::Url::parse(&s).map_err(|_| bad())?;
    if !["http", "https"].contains(&u.scheme()) || u.host_str().is_none_or(str::is_empty) {
        return Err(bad());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(refuse(
            Refusal::BadInput,
            "Calendar addresses with a user name or password in them can't be used. Use the address the calendar gives for sharing.",
        ));
    }
    u.set_fragment(None);
    Ok(u.to_string())
}

/// The address of a feed's event with `uid`, inside the feed's own (so it's found like any calendar's object).
fn object_url(feed: &str, uid: &str) -> String {
    let h: String = Sha256::digest(uid.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{}{h}.ics", if feed.ends_with('/') { feed.to_string() } else { format!("{feed}/") })
}

fn etag_of(data: &str) -> String {
    Sha256::digest(data.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// The feed's own name for itself (X-WR-CALNAME), when it gives one.
fn feed_name(ics: &str) -> Option<String> {
    let root = crate::dav::ical::parse(ics).ok()?;
    let n = root.text("x-wr-calname").trim().to_string();
    (!n.is_empty()).then(|| n.chars().take(100).collect())
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
}

/// Reads a feed. Redirects are followed, but never from https to http.
async fn fetch(url: &str) -> Result<String, Error> {
    crate::dav::use_ring();
    let host = host_of(url);
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        // a feed's address may be secret: the server it redirects to isn't told it
        .referer(false)
        .redirect(reqwest::redirect::Policy::custom(|a| {
            let downgrade = a.previous().last().is_some_and(|p| p.scheme() == "https") && a.url().scheme() != "https";
            if a.previous().len() >= 5 || downgrade { a.stop() } else { a.follow() }
        }))
        .build()
        .map_err(|e| refuse(Refusal::Unavailable, &e.to_string()))?;
    let mut r = client
        .get(url)
        .header("user-agent", "Brevduva")
        .header("accept", "text/calendar, text/plain;q=0.5, */*;q=0.1")
        .send()
        .await
        .map_err(|e| {
            refuse(
                Refusal::Unavailable,
                &if e.is_timeout() {
                    format!("{host} did not answer in time.")
                } else {
                    format!("Could not reach {host}.")
                },
            )
        })?;
    let status = r.status().as_u16();
    if status == 404 || status == 410 {
        return Err(refuse(Refusal::NotFound, &format!("{host} has no calendar at that address (any more).")));
    }
    if status == 401 || status == 403 {
        return Err(refuse(
            Refusal::Forbidden,
            &format!(
                "{host} wants a sign-in for this calendar. Use the address the calendar gives for sharing or subscribing."
            ),
        ));
    }
    if !(200..300).contains(&status) {
        return Err(refuse(Refusal::Unavailable, &format!("{host} answered {status}.")));
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) =
        r.chunk().await.map_err(|_| refuse(Refusal::Unavailable, &format!("The connection to {host} was lost.")))?
    {
        if buf.len() + chunk.len() > MAX_FEED {
            return Err(refuse(Refusal::TooLarge, "This calendar is too large to subscribe to (over 20 MB)."));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(brevduva_dav::client::text_of(&buf))
}

/// A feed's events as calendar objects: (address, ETag, iCalendar).
fn objects_of(feed: &str, ics: &str) -> Result<Vec<(String, String, String)>, Error> {
    if !ics.trim_start().get(..15).is_some_and(|s| s.eq_ignore_ascii_case("begin:vcalendar")) {
        return Err(refuse(Refusal::BadInput, "There is no calendar at that address (it is not an .ics file)."));
    }
    let objs = events::import_objects(ics, store::new_id).map_err(crate::calendar::ical_refused)?;
    Ok(objs.into_iter().map(|(uid, data)| (object_url(feed, &uid), etag_of(&data), data)).collect())
}

impl Core {
    /// `GET /api/calendar/subscriptions`: the calendars read from a web address.
    pub async fn subscriptions(&self) -> Result<Value, Error> {
        let rows: Vec<Value> = self
            .read(|db| {
                db.prepare(
                    "select c.id, a.name, a.base_url, c.color, c.enabled, c.calendar_synced_at, c.last_error,
                       (select count(*) from dav_objects o where o.collection_id = c.id)
                     from dav_accounts a join dav_collections c on c.dav_account_id = a.id
                     where a.subscription order by a.created_at, a.rowid",
                )?
                .query_map([], |r| {
                    Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "color": r.get::<_, String>(3)?,
                        "enabled": r.get::<_, bool>(4)?, "syncedAt": r.get::<_, Option<i64>>(5)?.map(store::iso), "error": r.get::<_, Option<String>>(6)?,
                        "events": r.get::<_, i64>(7)? }))
                })?
                .collect()
            })
            .await?;
        Ok(Value::Array(rows))
    }

    /// `POST /api/calendar/subscriptions` { url, name? }: subscribes to a feed. It's read once first, so an address
    /// that isn't a calendar is refused at once; its name is the feed's own unless one is given.
    pub async fn add_subscription(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let url = text(&mut i, "url", 2000);
        let name = text(&mut i, "name", 100);
        if input.is_object() && url.is_none() {
            i.issue(&["url"], "Required");
        }
        i.done()?;
        let url = feed_url(&url.unwrap_or_default())?;
        let (u2, count): (String, i64) = (
            url.clone(),
            self.read(|db| db.query_row("select count(*) from dav_accounts where subscription", [], |r| r.get(0)))
                .await?,
        );
        if count >= MAX_SUBSCRIPTIONS {
            return Err(refuse(
                Refusal::Conflict,
                &format!("You can subscribe to at most {MAX_SUBSCRIPTIONS} calendars."),
            ));
        }
        let dup: bool = self
            .read(move |db| {
                db.query_row(
                    "select exists (select 1 from dav_accounts where subscription and base_url = ?1)",
                    [u2],
                    |r| r.get(0),
                )
            })
            .await?;
        if dup {
            return Err(refuse(Refusal::Conflict, "You already subscribe to this calendar."));
        }
        let ics = fetch(&url).await?;
        let (feed, name_of_feed) = (url.clone(), feed_name(&ics));
        let objects = crate::blocking(move || objects_of(&feed, &ics)).await??;
        let name = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .or(name_of_feed)
            .unwrap_or_else(|| host_of(&url));
        let (account, collection, now) = (store::new_id(), store::new_id(), store::now_ms());
        let color = COLORS[(count as usize) % COLORS.len()].to_string();
        let (a2, c2, u2, n2) = (account.clone(), collection.clone(), url.clone(), name.clone());
        self.read(move |db| {
            let tx = db.transaction()?;
            tx.execute(
                "insert into dav_accounts (id, name, base_url, username, password_enc, use_nextcloud, calendar_home, addressbook_home, created_at, subscription)
                 values (?1, ?2, ?3, '', null, 0, '', '', ?4, 1)",
                params![a2, n2, u2, now],
            )?;
            tx.execute(
                "insert into dav_collections (id, dav_account_id, kind, url, name, color, enabled, read_only, components) values (?1, ?2, 'calendar', ?3, ?4, ?5, 1, 1, 'VEVENT')",
                params![c2, a2, u2, n2, color],
            )?;
            tx.commit()
        })
        .await?;
        self.keep_feed(&collection, objects).await?;
        Ok(self
            .subscriptions()
            .await?
            .as_array()
            .and_then(|l| l.iter().find(|s| s["id"] == collection.as_str()).cloned())
            .unwrap_or(Value::Null))
    }

    /// `PATCH /api/calendar/subscriptions/{id}` { name }: renames it (colour and showing go through the calendar).
    pub async fn rename_subscription(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let name = text(&mut i, "name", 100).map(|n| n.trim().to_string());
        if input.is_object() && name.as_deref().is_none_or(str::is_empty) {
            i.issue(&["name"], "Required");
        }
        i.done()?;
        let cal = self.subscription(id).await?;
        let (a, c, n) = (cal.account.id.clone(), cal.id.clone(), name.unwrap_or_default());
        self.read(move |db| {
            db.execute("update dav_accounts set name = ?2 where id = ?1", params![a, n])?;
            db.execute("update dav_collections set name = ?2 where id = ?1", params![c, n])
        })
        .await?;
        Ok(json!({ "ok": true }))
    }

    /// `DELETE /api/calendar/subscriptions/{id}`: unsubscribes; its events go with it.
    pub async fn remove_subscription(&self, id: &str) -> Result<(), Error> {
        let cal = self.subscription(id).await?;
        let a = cal.account.id.clone();
        self.read(move |db| db.execute("delete from dav_accounts where id = ?1 and subscription", [a])).await?;
        Ok(())
    }

    /// `POST /api/calendar/subscriptions/{id}/refresh`: reads the feed again now.
    pub async fn refresh_subscription(&self, id: &str) -> Result<Value, Error> {
        let cal = self.subscription(id).await?;
        let r = self.sync_subscription(&cal, true).await;
        if let Err(e) = &r {
            let (cid, message) = (cal.id.clone(), e.to_string().chars().take(500).collect::<String>());
            let _ = self
                .read(move |db| {
                    db.execute("update dav_collections set last_error = ?2 where id = ?1", params![cid, message])
                })
                .await;
        }
        r?;
        Ok(self
            .subscriptions()
            .await?
            .as_array()
            .and_then(|l| l.iter().find(|s| s["id"] == id).cloned())
            .unwrap_or(Value::Null))
    }

    async fn subscription(&self, id: &str) -> Result<Col, Error> {
        let cal = self.collection(id, Some("calendar")).await?;
        if !cal.account.subscription {
            return Err(refuse(Refusal::NotFound, "That subscription was not found."));
        }
        Ok(cal)
    }

    /// Brings a subscribed calendar up to date: at most once an hour unless `now`.
    pub(crate) async fn sync_subscription(&self, cal: &Col, now: bool) -> Result<(), Error> {
        if !now && cal.calendar_synced_at.is_some_and(|t| store::now_ms() - t < REFRESH_MS) {
            return Ok(());
        }
        let ics = fetch(&cal.url).await?;
        let feed = cal.url.clone();
        let objects = crate::blocking(move || objects_of(&feed, &ics)).await??;
        self.keep_feed(&cal.id, objects).await
    }

    /// Writes what changed in a feed's events, drops those gone, and marks the calendar as up to date.
    async fn keep_feed(&self, cal_id: &str, objects: Vec<(String, String, String)>) -> Result<(), Error> {
        let id = cal_id.to_string();
        let have: std::collections::HashMap<String, String> = self
            .read(move |db| {
                db.prepare("select url, etag from dav_objects where collection_id = ?1")?
                    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let mut there = std::collections::HashSet::new();
        let mut budget = Budget::default();
        for (url, etag, data) in &objects {
            there.insert(url.clone());
            if have.get(url) != Some(etag) {
                self.store_object_by(cal_id, url, etag, data, &mut budget).await?;
            }
        }
        let gone: Vec<String> = have.into_keys().filter(|u| !there.contains(u)).collect();
        let (id, now) = (cal_id.to_string(), store::now_ms());
        self.read(move |db| {
            let tx = db.transaction()?;
            for u in &gone {
                tx.execute("delete from dav_objects where collection_id = ?1 and url = ?2", params![id, u])?;
            }
            tx.execute(
                "update dav_collections set calendar_synced_at = ?2, last_error = null where id = ?1",
                params![id, now],
            )?;
            tx.commit()
        })
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_addresses() {
        assert_eq!(feed_url("webcal://example.com/hol.ics").unwrap(), "https://example.com/hol.ics");
        assert_eq!(feed_url(" WEBCALS://example.com/a?x=1#y ").unwrap(), "https://example.com/a?x=1");
        assert_eq!(feed_url("example.com/cal").unwrap(), "https://example.com/cal");
        assert_eq!(feed_url("http://example.com/cal.ics").unwrap(), "http://example.com/cal.ics");
        assert!(feed_url("ftp://example.com/x").is_err());
        assert!(feed_url("https://me:pw@example.com/x").is_err());
        assert!(feed_url("").is_err());
    }

    const FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Helgdagar\r\nBEGIN:VEVENT\r\nUID:a@x\r\nDTSTART;VALUE=DATE:20261224\r\nSUMMARY:Julafton\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b@x\r\nDTSTART;VALUE=DATE:20261225\r\nSUMMARY:Juldagen\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn a_feed_becomes_one_object_per_event() {
        let o = objects_of("https://example.com/h.ics", FEED).unwrap();
        assert_eq!(o.len(), 2);
        assert!(o[0].0.starts_with("https://example.com/h.ics/") && o[0].0.ends_with(".ics"));
        assert_ne!(o[0].0, o[1].0);
        assert_eq!(o, objects_of("https://example.com/h.ics", FEED).unwrap(), "the same feed gives the same objects");
        assert_eq!(feed_name(FEED).as_deref(), Some("Helgdagar"));
        assert!(objects_of("https://example.com/h.ics", "<html>nope</html>").is_err());
    }

    /// A feed that moved is read where it is now, and that server isn't told the address it came from.
    #[tokio::test]
    async fn a_redirect_does_not_pass_the_feeds_address_on() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (from, to) = (
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
        );
        let url = format!("http://{}/secret-token/h.ics", from.local_addr().unwrap());
        let next = format!("http://{}/h.ics", to.local_addr().unwrap());
        let serve = |l: tokio::net::TcpListener, answer: String| {
            tokio::spawn(async move {
                let (mut tcp, _) = l.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    assert!(tcp.read_buf(&mut head).await.unwrap() > 0);
                }
                tcp.write_all(answer.as_bytes()).await.unwrap();
                String::from_utf8_lossy(&head).into_owned()
            })
        };
        serve(from, format!("HTTP/1.1 302 X\r\nLocation: {next}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        let head =
            serve(to, format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{FEED}", FEED.len()));
        assert_eq!(fetch(&url).await.unwrap(), FEED);
        assert!(!head.await.unwrap().contains("secret-token"));
    }

    /// A subscribed calendar is listed with the calendars (read-only), not with the connections, and goes with Remove.
    #[tokio::test]
    async fn kept_like_a_read_only_calendar() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (account, collection) = (store::new_id(), store::new_id());
        let (a, c) = (account.clone(), collection.clone());
        core.read(move |db| {
            db.execute("insert into dav_accounts (id, name, base_url, created_at, subscription) values (?1, 'Helgdagar', 'https://example.com/h.ics', 0, 1)", [&a])?;
            db.execute("insert into dav_collections (id, dav_account_id, kind, url, name, color, read_only, components) values (?1, ?2, 'calendar', 'https://example.com/h.ics', 'Helgdagar', '#0f9d58', 1, 'VEVENT')", [&c, &a])
        })
        .await
        .unwrap();
        core.keep_feed(&collection, objects_of("https://example.com/h.ics", FEED).unwrap()).await.unwrap();
        let subs = core.subscriptions().await.unwrap();
        assert_eq!(subs[0]["events"], 2);
        assert_eq!(subs[0]["name"], "Helgdagar");
        assert_eq!(core.dav_accounts().await.unwrap(), json!([]), "not a connection");
        let cals = core.calendars().await.unwrap();
        assert_eq!(cals[0]["readOnly"], true);
        assert_eq!(cals[0]["subscription"], true);
        let ev = core.calendar_events("2026-12-20T00:00:00Z", "2026-12-31T00:00:00Z", false).await.unwrap();
        assert_eq!(ev["events"].as_array().map(Vec::len), Some(2));
        // one event gone from the feed goes here too
        let one = FEED.replace(
            "BEGIN:VEVENT\r\nUID:b@x\r\nDTSTART;VALUE=DATE:20261225\r\nSUMMARY:Juldagen\r\nEND:VEVENT\r\n",
            "",
        );
        core.keep_feed(&collection, objects_of("https://example.com/h.ics", &one).unwrap()).await.unwrap();
        assert_eq!(core.subscriptions().await.unwrap()[0]["events"], 1);
        core.rename_subscription(&collection, json!({ "name": "Röda dagar" })).await.unwrap();
        assert_eq!(core.subscriptions().await.unwrap()[0]["name"], "Röda dagar");
        core.remove_subscription(&collection).await.unwrap();
        assert_eq!(core.subscriptions().await.unwrap(), json!([]));
    }
}
