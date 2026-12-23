//! The connection to the user's Nextcloud (phase 2 step 11; NCMail's `nextcloud/*.ts`). It is made with Nextcloud's own
//! login flow (the user approves in Nextcloud and Brevduva receives an app password, never their real one) or with a
//! pasted app password, always to the Nextcloud address under Settings. Through it: Files (browse, attach, save
//! attachments), Talk (meetings, sharing a message), Tasks and Calendar (a message as a task or an event), Contacts
//! (saving a sender, Teams), and the Nextcloud account under Calendars and contacts.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use brevduva_dav::client::{self, Creds};
use serde_json::{Value, json};
use store::rusqlite::{OptionalExtension, params};

use crate::compose::In;
use crate::contacts::{DavAccount, MAX_ACCOUNTS, dav_refused, refuse};
use crate::invites::{Put, discover_calendars, put_ics};
use crate::nextcloud::link::{self, Link, NcError};
use crate::nextcloud::ocs::{self, TALK, first, js_number, js_string, meeting_of, talk_options, truthy};
use crate::nextcloud::{files, text};
use crate::{Core, Error, Refusal, store};

mod meeting_files;
mod people;

pub(crate) const NO_LINK: &str = "Connect your Nextcloud first under Settings > Nextcloud.";
const OTHER_ADDRESS: &str = "That sign-in was for another Nextcloud address. Start again.";
const CHECK_FOR: Duration = Duration::from_secs(60);
const PENDING_FOR: Duration = Duration::from_secs(20 * 60);
const TEAMS_FOR: Duration = Duration::from_secs(60);

/// What is kept in memory about the connections.
#[derive(Default)]
pub(crate) struct Cloud {
    /// What each Nextcloud last said about its saved app password (asked at most once a minute), by its address.
    checked: Mutex<HashMap<String, Checked>>,
    /// Sign-ins started and not yet approved, by their id.
    pending: Mutex<HashMap<String, Pending>>,
    /// Nextcloud Teams, asked at most once a minute, by the Nextcloud's address.
    teams: Mutex<HashMap<String, (Instant, Value)>>,
    /// Who an address is on each Nextcloud, and people's status there (cloud/people.rs).
    people: people::People,
}

struct Checked {
    at: Instant,
    password: String,
    valid: Option<bool>,
    email: String,
}

struct Pending {
    /// The Nextcloud address it was started at: what it hands over is for that one only.
    base: String,
    /// For the main Nextcloud (the address under Settings), or for another one.
    main: bool,
    /// What another one is called when it is new (its own name for itself, "" for the plain "Nextcloud").
    label: String,
    token: String,
    endpoint: String,
    at: Instant,
}

/// A connection to a Nextcloud: the main one is the one at the address under Settings, used by every mail account that
/// isn't set to another one, and where no mail account decides.
#[derive(Clone)]
pub(crate) struct Conn {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) main: bool,
    pub(crate) link: Link,
}

/// What a mail account's Nextcloud is set to when it uses none (`accounts.nextcloud_id`; null is the main one).
pub(crate) const NO_NEXTCLOUD_FOR_ACCOUNT: &str = "none";
const NOT_THERE: &str = "That Nextcloud is no longer connected. Choose another one.";
const ACCOUNT_HAS_NONE: &str =
    "This mail account uses no Nextcloud. Choose one under Settings > the account > Account and servers.";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The address of the calendars and address books of the Nextcloud at `base`.
fn dav_base(base: &str) -> String {
    format!("{}/remote.php/dav/", base.trim_end_matches('/'))
}

/// The host of an address (what a connection is called until it is named).
fn host_of(base: &str) -> String {
    url::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| base.to_string())
}

/// The `nc` (a connection's id) a request names, if any: an empty one is none.
fn nc_in(i: &mut In) -> Option<String> {
    i.string("nc").filter(|s| !s.is_empty())
}

/// A refusal from Nextcloud (or about it) as the core's error.
pub(crate) fn nc_refused(e: NcError) -> Error {
    let why = match e.status {
        400 => Refusal::BadInput,
        403 => Refusal::Forbidden,
        404 => Refusal::NotFound,
        409 => Refusal::Conflict,
        413 => Refusal::TooLarge,
        500 => return Error::Stopped(e.message),
        _ => Refusal::Unavailable,
    };
    Error::Refused(why, e.message)
}

/// zod's `.min(1)` / `.max(n)` on a string (after `.trim()` where asked), counted as JavaScript counts.
fn string_in(i: &mut In, k: &str, trim: bool, min: usize, max: usize, required: bool) -> Option<String> {
    let s = i.string(k);
    match s {
        None => {
            if required && i.get(k).is_none() {
                i.issue(&[k], "Required");
            }
            None
        }
        Some(s) => {
            let s = if trim { s.trim().to_string() } else { s };
            let n = s.encode_utf16().count();
            if n < min {
                i.issue(&[k], &format!("String must contain at least {min} character(s)"));
            } else if n > max {
                i.issue(&[k], &format!("String must contain at most {max} character(s)"));
            }
            Some(s)
        }
    }
}

/// zod's `z.number().int().positive()`.
fn positive_int(i: &mut In, k: &str) -> Option<i64> {
    let n = i.int(k)?;
    if n <= 0 {
        i.issue(&[k], "Number must be greater than 0");
    }
    Some(n)
}

/// A Talk conversation's token as Talk makes them.
fn room_token(t: &str) -> Result<String, Error> {
    if (4..=64).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(t.to_string())
    } else {
        Err(Error::Invalid(vec![crate::Issue { path: vec![], message: "Invalid".into() }]))
    }
}

/// A date as zod's `.datetime({ offset: true })` takes it (seconds required, Z or ±hh:mm).
fn is_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 || !is_date(&s[..10]) || b[10] != b'T' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(u8::is_ascii_digit));
    let two = |at: usize| (b[at] - b'0') * 10 + (b[at + 1] - b'0');
    if !(digits(11..13) && b[13] == b':' && digits(14..16) && b[16] == b':' && digits(17..19))
        || two(11) > 23
        || two(14) > 59
        || two(17) > 59
    {
        return false;
    }
    let mut at = 19;
    if b.get(at) == Some(&b'.') {
        let start = at + 1;
        at = start;
        while b.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == start {
            return false;
        }
    }
    match &b[at..] {
        [b'Z'] => true,
        [b'+' | b'-', ..] if b.len() == at + 6 => {
            digits(at + 1..at + 3)
                && b[at + 3] == b':'
                && digits(at + 4..at + 6)
                && two(at + 1) <= 23
                && two(at + 4) <= 59
        }
        _ => false,
    }
}

/// `YYYY-MM-DD`, a real day.
fn is_date(s: &str) -> bool {
    s.len() == 10 && brevduva_time::ymd(s).is_some() && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-'
}

/// The shape zod's date regex checks (`\d{4}-\d{2}-\d{2}`), not whether the day exists.
fn date_shaped(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// An iCalendar time in UTC (`20260101T100000Z`) of ms since 1970.
fn stamp(ms: i64) -> String {
    brevduva_time::format_utc(ms, "%Y%m%dT%H%M%SZ")
}

/// A date or date-time as JavaScript's `new Date(s)` reads the two forms checked above, in ms since 1970.
fn js_date(s: &str) -> Option<i64> {
    if date_shaped(s) {
        return brevduva_time::ymd(s).map(|d| brevduva_time::utc_wall_ms(d.at(0, 0, 0, 0)));
    }
    brevduva_time::rfc3339_ms(s)
}

/// JavaScript's `\s`.
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// The first `n` UTF-16 units of a text, as `slice(0, n)` cuts it (never inside a character).
fn js_slice(s: &str, n: usize) -> String {
    let mut used = 0;
    s.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= n
        })
        .collect()
}

/// Names in the order of JavaScript's `localeCompare(b, undefined, { numeric: true, sensitivity: "base" })`: case and
/// accents don't count, and runs of digits compare as numbers.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (a, b) = (store::base_fold(a), store::base_fold(b));
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                match m.len().cmp(&n.len()).then_with(|| m.cmp(n)) {
                    Ordering::Equal => {}
                    o => return o,
                }
            }
            (Some(c), Some(d)) => {
                match c.cmp(&d) {
                    Ordering::Equal => {}
                    o => return o,
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Whether `url` is the Nextcloud at `base` or an address inside it (same scheme, host and port, and under its path):
/// the connection's password is only ever sent there.
pub(crate) fn under_link(url: &str, base: &str) -> bool {
    let (Ok(u), Ok(b)) = (url::Url::parse(url), url::Url::parse(base)) else { return false };
    let root = b.path().trim_end_matches('/');
    u.origin() == b.origin() && (u.path() == root || u.path().starts_with(&format!("{root}/")))
}

/// A sign-in that went through: the user, and for another Nextcloud than the main one its connection's id (the page
/// goes on to name it and choose its mail accounts; the main one's answer stays as it always was).
fn connected(user: &str, conn: &str, main: bool) -> Value {
    if main {
        json!({ "connected": true, "user": user })
    } else {
        json!({ "connected": true, "user": user, "id": conn })
    }
}

impl Core {
    /// The connections, the main one first, then in the order they were made.
    pub(crate) async fn nc_conns(&self) -> Result<Vec<Conn>, Error> {
        let main = self.nc_base().await?;
        type Row = (String, String, String, String, String);
        let rows: Vec<Row> = self
            .read(|c| {
                c.prepare("select id, base_url, username, password_enc, label from nextcloud_links order by created_at, rowid")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                    .collect()
            })
            .await?;
        let mut out = Vec::new();
        for (id, base, username, enc, label) in rows {
            let is_main = !main.is_empty() && base.trim_end_matches('/') == main;
            out.push(Conn {
                id,
                label,
                main: is_main,
                link: Link { base, username, password: self.secrets.open(&enc)? },
            });
        }
        out.sort_by_key(|c| !c.main);
        Ok(out)
    }

    /// The main connection (the one at the address under Settings), if it is made.
    pub(crate) async fn nc_link(&self) -> Result<Option<Link>, Error> {
        Ok(self.nc_conns().await?.into_iter().find(|c| c.main).map(|c| c.link))
    }

    /// The connection a request names (`nc`, its id), or the main one when it names none.
    async fn need_link(&self, nc: Option<&str>) -> Result<Link, Error> {
        let conns = self.nc_conns().await?;
        match nc {
            Some(id) => conns
                .into_iter()
                .find(|c| c.id == id)
                .map(|c| c.link)
                .ok_or_else(|| refuse(Refusal::NotFound, NOT_THERE)),
            None => {
                conns.into_iter().find(|c| c.main).map(|c| c.link).ok_or_else(|| refuse(Refusal::BadInput, NO_LINK))
            }
        }
    }

    /// What a mail account's Nextcloud is set to: None for the main one, `none`, or a connection's id.
    pub(crate) async fn account_nc(&self, account_id: &str) -> Result<Option<String>, Error> {
        let a = account_id.to_string();
        Ok(self
            .read(move |c| {
                c.query_row("select nextcloud_id from accounts where id = ?1", [a], |r| r.get::<_, Option<String>>(0))
                    .optional()
            })
            .await?
            .flatten())
    }

    /// The Nextcloud a mail account uses: the one it is set to, or the main one (also when the one it was set to is gone);
    /// None when it is set to none or there is none.
    pub(crate) async fn link_for_account(&self, account_id: &str) -> Result<Option<Link>, Error> {
        Ok(self.conn_for_account(account_id).await?.map(|c| c.link))
    }

    /// The connection a mail account uses, as `link_for_account` finds it.
    pub(crate) async fn conn_for_account(&self, account_id: &str) -> Result<Option<Conn>, Error> {
        let set = self.account_nc(account_id).await?;
        if set.as_deref() == Some(NO_NEXTCLOUD_FOR_ACCOUNT) {
            return Ok(None);
        }
        let conns = self.nc_conns().await?;
        let chosen = set.and_then(|id| conns.iter().find(|c| c.id == id).cloned());
        Ok(chosen.or_else(|| conns.into_iter().find(|c| c.main)))
    }

    /// The connection a request names, else the one of the mail account it is about.
    async fn link_for(&self, nc: Option<&str>, account_id: &str) -> Result<Link, Error> {
        if nc.is_some() {
            return self.need_link(nc).await;
        }
        match self.link_for_account(account_id).await? {
            Some(l) => Ok(l),
            None if self.account_nc(account_id).await?.as_deref() == Some(NO_NEXTCLOUD_FOR_ACCOUNT) => {
                Err(refuse(Refusal::BadInput, ACCOUNT_HAS_NONE))
            }
            None => Err(refuse(Refusal::BadInput, NO_LINK)),
        }
    }

    /// The connection whose Nextcloud `url` is on (the one whose password may be sent there).
    pub(crate) async fn conn_at(&self, url: &str) -> Result<Option<Conn>, Error> {
        Ok(self.nc_conns().await?.into_iter().find(|c| under_link(url, &c.link.base)))
    }

    /// A refusal from Nextcloud; when it no longer takes the app password, Settings shows that at once.
    fn nc(&self, l: &Link, e: NcError) -> Error {
        if e.revoked {
            let mut c = lock(&self.cloud.checked);
            let email = c.get(&l.base).map(|c| c.email.clone()).unwrap_or_default();
            c.insert(
                l.base.clone(),
                Checked { at: Instant::now(), password: l.password.clone(), valid: Some(false), email },
            );
        }
        nc_refused(e)
    }

    /// Whether Nextcloud still takes the saved app password (None: it couldn't be reached), and the user's email address
    /// there. Asked at most once a minute.
    async fn check_link(&self, l: &Link) -> (Option<bool>, String) {
        let before = {
            let c = lock(&self.cloud.checked);
            match c.get(&l.base).filter(|c| c.password == l.password) {
                Some(c) if c.at.elapsed() < CHECK_FOR => return (c.valid, c.email.clone()),
                Some(c) => c.email.clone(),
                None => String::new(),
            }
        };
        let (valid, email) = link::check(l).await;
        let email = email.unwrap_or(before);
        lock(&self.cloud.checked).insert(
            l.base.clone(),
            Checked { at: Instant::now(), password: l.password.clone(), valid, email: email.clone() },
        );
        (valid, email)
    }

    /// The user's email addresses in each Nextcloud (the ones known).
    pub(crate) async fn nc_emails(&self) -> Vec<String> {
        let Ok(conns) = self.nc_conns().await else { return Vec::new() };
        let checks = conns.iter().map(|c| self.check_link(&c.link));
        futures_util::future::join_all(checks).await.into_iter().map(|(_, e)| e).filter(|e| !e.is_empty()).collect()
    }

    /// The Nextcloud address under Settings ("" when none).
    async fn nc_base(&self) -> Result<String, Error> {
        Ok(self.nextcloud().await?.url)
    }

    /// `GET /api/nextcloud`: the main Nextcloud as before (`available` … `baseUrl`), every connection, and the mail
    /// accounts set to one other than the main one (`accounts`: account id → connection id or "none").
    pub async fn nextcloud_status(&self) -> Result<Value, Error> {
        let base = self.nc_base().await?;
        let conns = self.nc_conns().await?;
        let checks = futures_util::future::join_all(conns.iter().map(|c| self.check_link(&c.link))).await;
        let list: Vec<Value> = conns
            .iter()
            .zip(&checks)
            .map(|(c, (valid, email))| {
                json!({ "id": c.id, "label": c.label, "baseUrl": c.link.base.trim_end_matches('/'), "host": host_of(&c.link.base), "user": c.link.username,
                    "email": email, "valid": valid, "main": c.main })
            })
            .collect();
        let main = conns.iter().zip(&checks).find(|(c, _)| c.main);
        let valid = main.map_or(Value::Null, |(_, (v, _))| json!(v));
        let accounts: Vec<(String, String)> = self
            .read(|c| {
                c.prepare("select id, nextcloud_id from accounts where nextcloud_id is not null")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let accounts: serde_json::Map<String, Value> =
            accounts.into_iter().map(|(a, n)| (a, Value::String(n))).collect();
        Ok(json!({
            "available": !base.is_empty(), "connected": main.is_some(), "valid": valid, "user": main.map(|(c, _)| c.link.username.clone()).unwrap_or_default(),
            "baseUrl": base, "connections": list, "accounts": accounts,
        }))
    }

    /// `POST /api/nextcloud/connect`: start Nextcloud's login flow; the user approves at `loginUrl`. With no `url` and no
    /// `id`, for the main Nextcloud (the address under Settings); with `id`, again for that connection; with `url`, for
    /// another Nextcloud, found at that address first.
    pub async fn nextcloud_connect(&self, input: Value) -> Result<Value, Error> {
        let (base, main, label) = self.connect_target(input).await?;
        let f = link::start_flow(&base).await.map_err(nc_refused)?;
        let id = store::new_id();
        let mut p = lock(&self.cloud.pending);
        p.retain(|_, v| v.at.elapsed() <= PENDING_FOR);
        p.insert(id.clone(), Pending { base, main, label, token: f.token, endpoint: f.endpoint, at: Instant::now() });
        Ok(json!({ "id": id, "loginUrl": f.login }))
    }

    /// Which Nextcloud a sign-in is for: its address, whether it is the main one, and what a new one is called.
    async fn connect_target(&self, input: Value) -> Result<(String, bool, String), Error> {
        let mut i = In::new(&input);
        let url = i.string("url").filter(|s| !s.trim().is_empty());
        let id = i.string("id").filter(|s| !s.is_empty());
        i.done()?;
        let main = self.nc_base().await?;
        if let Some(id) = id {
            let c = self
                .nc_conns()
                .await?
                .into_iter()
                .find(|c| c.id == id)
                .ok_or_else(|| refuse(Refusal::NotFound, NOT_THERE))?;
            return Ok((c.link.base.trim_end_matches('/').to_string(), c.main, String::new()));
        }
        let Some(url) = url else {
            if main.is_empty() {
                return Err(refuse(Refusal::BadInput, "No Nextcloud is configured (NEXTCLOUD_URL)."));
            }
            return Ok((main, true, String::new()));
        };
        if main.is_empty() {
            return Err(refuse(Refusal::BadInput, "Connect your main Nextcloud first."));
        }
        let bad = |e: crate::nextcloud::BadAddress| Error::Refused(Refusal::BadInput, e.0);
        let base = crate::nextcloud::address(url.trim()).map_err(bad)?;
        if base == main {
            return Err(refuse(Refusal::Conflict, "That is your main Nextcloud."));
        }
        let name = crate::nextcloud::probe(&base).await.map_err(bad)?;
        let label = if name == "Nextcloud" { host_of(&base) } else { name };
        Ok((base, false, label))
    }

    /// `POST /api/nextcloud/connect/poll`: whether the user has approved yet.
    pub async fn nextcloud_poll(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let id = i.string("id");
        if id.is_none() && i.issues.is_empty() {
            i.issue(&["id"], "Required");
        }
        i.done()?;
        let id = id.unwrap_or_default();
        let Some((base, main, label, token, endpoint)) = lock(&self.cloud.pending)
            .get(&id)
            .map(|p| (p.base.clone(), p.main, p.label.clone(), p.token.clone(), p.endpoint.clone()))
        else {
            return Err(refuse(Refusal::NotFound, "That sign-in has expired. Start again."));
        };
        // the main Nextcloud's address changed since: what this sign-in hands over is not for the one under Settings now
        if main && self.nc_base().await? != base {
            lock(&self.cloud.pending).remove(&id);
            return Err(refuse(Refusal::NotFound, OTHER_ADDRESS));
        }
        match link::poll_flow(&endpoint, &token).await.map_err(nc_refused)? {
            None => Ok(json!({ "connected": false })),
            Some((user, password)) => {
                // gone meanwhile (disconnected, or the address changed) or kept only for its own address: the app
                // password is taken back at the Nextcloud that gave it
                let current = lock(&self.cloud.pending).remove(&id).is_some();
                let saved = if current { self.save_link(&base, &user, &password, main, &label).await? } else { None };
                let Some(conn) = saved else {
                    link::revoke(&base, &user, &password).await;
                    return Err(refuse(Refusal::NotFound, OTHER_ADDRESS));
                };
                Ok(connected(&user, &conn, main))
            }
        }
    }

    /// `POST /api/nextcloud/connect-password`: a user name and app password (for a Nextcloud without the login flow);
    /// `url` and `id` as for `connect`.
    pub async fn nextcloud_connect_password(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let username = string_in(&mut i, "username", false, 1, usize::MAX, true);
        let password = string_in(&mut i, "password", false, 1, usize::MAX, true);
        // only what was given: a null would be refused as not a text
        let mut target = serde_json::Map::new();
        for k in ["url", "id"] {
            if let Some(v) = i.string(k) {
                target.insert(k.into(), Value::String(v));
            }
        }
        i.done()?;
        let (username, password) = (username.unwrap_or_default(), password.unwrap_or_default());
        let (base, main, label) = self.connect_target(Value::Object(target)).await?;
        if !link::accepts(&base, &username, &password).await.map_err(nc_refused)? {
            return Err(refuse(Refusal::BadInput, "Nextcloud did not accept that user name and password."));
        }
        let Some(conn) = self.save_link(&base, &username, &password, main, &label).await? else {
            return Err(refuse(Refusal::Conflict, OTHER_ADDRESS));
        };
        Ok(connected(&username, &conn, main))
    }

    /// Keeps the connection made at `base`, then connects its calendars and contacts (in the background: that never
    /// fails the save); returns its id. The main one only while `base` is still the Nextcloud address under Settings,
    /// another one only while it isn't (checked as it is written, so a change of address at the same moment can't pair it
    /// with another Nextcloud); None when that no longer holds. Connecting again to one already there keeps its id, name
    /// and the mail accounts set to it.
    async fn save_link(
        &self,
        base: &str,
        username: &str,
        password: &str,
        main: bool,
        label: &str,
    ) -> Result<Option<String>, Error> {
        let (b, u, enc, l, now) =
            (base.to_string(), username.to_string(), self.secrets.seal(password)?, label.to_string(), store::now_ms());
        let id = store::new_id();
        let saved = self
            .read(move |c| {
                let is_main = if main { "=" } else { "is not" };
                c.execute(
                    &format!(
                        "insert into nextcloud_links (id, base_url, username, password_enc, label, created_at)
                         select ?1, ?2, ?3, ?4, ?5, ?6 where (select rtrim(value, '/') from settings where key = ?7) {is_main} ?2
                         on conflict (base_url) do update set username = excluded.username, password_enc = excluded.password_enc"
                    ),
                    params![id, b, u, enc, l, now, crate::settings::NEXTCLOUD_URL],
                )?;
                if c.changes() == 0 {
                    return Ok(None);
                }
                c.query_row("select id from nextcloud_links where base_url = ?1", [&b], |r| r.get::<_, String>(0)).optional()
            })
            .await?;
        let Some(conn) = saved else { return Ok(None) };
        lock(&self.cloud.checked).remove(base);
        lock(&self.cloud.teams).remove(base);
        let (core, c2) = (self.clone(), conn.clone());
        tokio::spawn(async move {
            if let Err(e) = core.connect_nextcloud_dav(Some(&c2)).await {
                crate::note!("connecting Nextcloud calendars and contacts failed: {e}");
            }
        });
        Ok(Some(conn))
    }

    /// `DELETE /api/nextcloud?nc=`: forget a connection (the main one when none is named) and the calendars and address
    /// books that sign in with it, and take its app password back at Nextcloud (best effort). The mail accounts set to it
    /// use the main one again. When the main one goes and there are others, the first of them becomes the main one.
    pub async fn nextcloud_disconnect(&self, nc: Option<&str>) -> Result<(), Error> {
        let conns = self.nc_conns().await?;
        let gone = match nc {
            Some(id) => {
                Some(conns.iter().find(|c| c.id == id).cloned().ok_or_else(|| refuse(Refusal::NotFound, NOT_THERE))?)
            }
            None => conns.iter().find(|c| c.main).cloned(),
        };
        let Some(gone) = gone else {
            // no main connection: still forget sign-ins waiting for one
            lock(&self.cloud.pending).retain(|_, p| !p.main);
            return Ok(());
        };
        self.drop_conn(&gone).await?;
        if gone.main
            && let Some(next) = conns.iter().find(|c| c.id != gone.id)
        {
            self.set_setting(crate::settings::NEXTCLOUD_URL, Some(next.link.base.trim_end_matches('/'))).await?;
        }
        Ok(())
    }

    /// The connection at `old`, the Nextcloud address under Settings until now, is forgotten as Disconnect does: no other
    /// one takes its place (the new address does, which may be that of another connection).
    pub(crate) async fn nextcloud_disconnect_old_main(&self, old: &str) -> Result<(), Error> {
        lock(&self.cloud.pending).retain(|_, p| !p.main);
        match self.nc_conns().await?.into_iter().find(|c| c.link.base.trim_end_matches('/') == old) {
            Some(c) => self.drop_conn(&c).await,
            None => Ok(()),
        }
    }

    async fn drop_conn(&self, gone: &Conn) -> Result<(), Error> {
        let base = gone.link.base.clone();
        let others: Vec<Conn> = self.nc_conns().await?.into_iter().filter(|c| c.id != gone.id).collect();
        lock(&self.cloud.checked).remove(&base);
        lock(&self.cloud.teams).remove(&base);
        // a sign-in still waiting for approval would hand over a connection that was just forgotten
        lock(&self.cloud.pending).retain(|_, p| p.base.trim_end_matches('/') != base.trim_end_matches('/'));
        let dav: Vec<String> = self
            .read(|c| {
                c.prepare("select id, base_url from dav_accounts where use_nextcloud = 1")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<(String, String)>, _>>()
            })
            .await?
            .into_iter()
            // (not those of another connection whose address lies inside this one's)
            .filter(|(_, url)| {
                under_link(url, &base)
                    && !others.iter().any(|c| under_link(&c.link.base, &base) && under_link(url, &c.link.base))
            })
            .map(|(id, _)| id)
            .collect();
        let invites: Vec<String> = self
            .read(|c| {
                c.prepare("select account_id, calendar_href from calendar_links where use_connection = 1")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<(String, String)>, _>>()
            })
            .await?
            .into_iter()
            .filter(|(_, href)| {
                href.is_empty() || under_link(href, &base) || !others.iter().any(|c| under_link(href, &c.link.base))
            })
            .map(|(a, _)| a)
            .collect();
        let (id, dav, invites) = (gone.id.clone(), json!(dav).to_string(), json!(invites).to_string());
        self.read(move |c| {
            c.execute("delete from nextcloud_links where id = ?1", [&id])?;
            c.execute("update accounts set nextcloud_id = null where nextcloud_id = ?1", [&id])?;
            c.execute("delete from dav_accounts where use_nextcloud = 1 and id in (select value from json_each(?1))", [&dav])?;
            // an invitation calendar reached through the connection was on this Nextcloud: back to the default calendar,
            // or, where adding invitations was switched off, to none (so it stays off)
            c.execute("delete from calendar_links where use_connection = 1 and auto_import = 1 and account_id in (select value from json_each(?1))", [&invites])?;
            c.execute("update calendar_links set calendar_href = '', calendar_name = '' where use_connection = 1 and account_id in (select value from json_each(?1))", [&invites])
        })
        .await?;
        link::revoke(&gone.link.base, &gone.link.username, &gone.link.password).await;
        Ok(())
    }

    /// `PATCH /api/nextcloud/connections/:id` `{ label?, main? }`: a new name (its calendars and address books under
    /// Calendars and contacts get it too), or make it the main one (its address becomes the one under Settings).
    pub async fn nextcloud_change(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let label = string_in(&mut i, "label", true, 0, 100, false);
        let main = i.bool("main");
        i.done()?;
        let c = self
            .nc_conns()
            .await?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| refuse(Refusal::NotFound, NOT_THERE))?;
        if let Some(label) = label {
            let (id, dav, name) = (
                c.id.clone(),
                dav_base(&c.link.base),
                if label.is_empty() { "Nextcloud".to_string() } else { label.clone() },
            );
            self.read(move |db| {
                db.execute("update nextcloud_links set label = ?2 where id = ?1", params![id, label])?;
                db.execute(
                    "update dav_accounts set name = ?2 where use_nextcloud = 1 and base_url = ?1",
                    params![dav, name],
                )
            })
            .await?;
        }
        if main == Some(true) && !c.main {
            self.set_setting(crate::settings::NEXTCLOUD_URL, Some(c.link.base.trim_end_matches('/'))).await?;
        }
        self.nextcloud_status().await
    }

    /// `PUT /api/nextcloud/accounts/:accountId` `{ nextcloud }`: the Nextcloud a mail account uses for Files, Talk and the
    /// like: a connection's id, "none", or null for the main one.
    pub async fn set_account_nextcloud(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let to = i.string("nextcloud").filter(|s| !s.is_empty());
        i.done()?;
        if !self.account_exists(account_id).await? {
            return Err(refuse(Refusal::NotFound, "No such account"));
        }
        let to = match to {
            Some(t) if t == NO_NEXTCLOUD_FOR_ACCOUNT => Some(t),
            Some(t) => match self.nc_conns().await?.into_iter().find(|c| c.id == t) {
                Some(c) if c.main => None,
                Some(c) => Some(c.id),
                None => return Err(refuse(Refusal::NotFound, NOT_THERE)),
            },
            None => None,
        };
        let a = account_id.to_string();
        self.read(move |c| c.execute("update accounts set nextcloud_id = ?2 where id = ?1", params![a, to])).await?;
        self.nextcloud_status().await
    }

    /// Connects the calendars and address books of a Nextcloud (a connection's id; the main one when None) through its
    /// connection (done by itself when it is connected). Does nothing when there is no such connection or it is
    /// connected already; returns the new account's id.
    pub(crate) async fn connect_nextcloud_dav(&self, nc: Option<&str>) -> Result<Option<String>, Error> {
        let conns = self.nc_conns().await?;
        let Some(conn) = (match nc {
            Some(id) => conns.iter().find(|c| c.id == id),
            None => conns.iter().find(|c| c.main),
        })
        .cloned() else {
            return Ok(None);
        };
        let l = conn.link.clone();
        // one left from a Nextcloud connected before is of no use (it is never given a connection's password)
        let stale: Vec<String> = self
            .read(|c| {
                c.prepare("select id, base_url from dav_accounts where use_nextcloud = 1")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<(String, String)>, _>>()
            })
            .await?
            .into_iter()
            .filter(|(_, url)| !conns.iter().any(|c| under_link(url, &c.link.base)))
            .map(|(id, _)| id)
            .collect();
        for id in stale {
            self.read(move |c| c.execute("delete from dav_accounts where id = ?1 and use_nextcloud = 1", [id])).await?;
        }
        let base = dav_base(&l.base);
        let b2 = base.clone();
        let there: bool = self
            .read(move |c| {
                c.query_row(
                    "select exists (select 1 from dav_accounts where use_nextcloud = 1 and base_url = ?1)",
                    [b2],
                    |r| r.get(0),
                )
            })
            .await?;
        if there {
            return Ok(None);
        }
        let c = Creds { username: l.username.clone(), password: l.password.clone() };
        let found = client::discover(&c, &base).await.map_err(dav_refused)?;
        let a = DavAccount {
            id: store::new_id(),
            name: if conn.label.is_empty() { "Nextcloud".into() } else { conn.label.clone() },
            base_url: base,
            username: c.username.clone(),
            password_enc: None,
            use_nextcloud: true,
            calendar_home: found.calendar_home,
            addressbook_home: found.addressbook_home,
            subscription: false,
        };
        let (a2, now, lb) = (a.clone(), store::now_ms(), l.base.clone());
        // only while the connection it was found with is still there: the discovery can take a while, and the Nextcloud
        // may have been disconnected or changed meanwhile
        let made = self
            .read(move |c| {
                c.execute(
                    "insert into dav_accounts (id, name, base_url, username, password_enc, use_nextcloud, calendar_home, addressbook_home, created_at)
                     select ?1, ?2, ?3, ?4, null, 1, ?5, ?6, ?7
                     where not exists (select 1 from dav_accounts where use_nextcloud = 1 and base_url = ?3) and (select count(*) from dav_accounts) < ?8
                       and exists (select 1 from nextcloud_links where base_url = ?9 and username = ?4)",
                    params![a2.id, a2.name, a2.base_url, a2.username, a2.calendar_home, a2.addressbook_home, now, MAX_ACCOUNTS, lb],
                )
            })
            .await?;
        if made == 0 {
            return Ok(None);
        }
        let stored = self.store_collections(&a, &c).await;
        let still = self.nc_conns().await?.iter().any(|n| n.link.base == l.base && n.link.username == l.username);
        if stored.is_err() || !still {
            let id = a.id.clone();
            self.read(move |c| c.execute("delete from dav_accounts where id = ?1", [id])).await?;
            stored?;
            return Ok(None);
        }
        if let Err(e) = self.sync_contacts(&a, false).await {
            crate::note!("copying contacts failed: {e}");
        }
        Ok(Some(a.id))
    }

    // ---- Files ----

    /// `GET /api/nextcloud/files?path=&nc=`: a folder, folders first, then by name.
    pub async fn nextcloud_files(&self, path: Option<&str>, nc: Option<&str>) -> Result<Value, Error> {
        let l = self.need_link(nc).await?;
        let path = format!("/{}", files::clean_path(path.unwrap_or("/")).map_err(nc_refused)?.join("/"));
        let mut items = files::list(&l, &path).await.map_err(|e| self.nc(&l, e))?;
        items.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| natural_cmp(&a.name, &b.name)));
        let items: Vec<Value> = items
            .into_iter()
            .map(|f| json!({ "name": f.name, "path": f.path, "dir": f.dir, "size": ocs::num(f.size), "modified": f.modified, "type": f.content_type }))
            .collect();
        Ok(json!({ "path": path, "items": items }))
    }

    /// `POST /api/nextcloud/files/attach`: files from Nextcloud into the message being written, as ordinary uploads.
    pub async fn nextcloud_attach(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let paths = i.strings("paths");
        let nc = nc_in(&mut i);
        match i.get("paths") {
            None if i.issues.is_empty() => i.issue(&["paths"], "Required"),
            Some(Value::Array(_)) if paths.is_empty() => {
                i.issue(&["paths"], "Array must contain at least 1 element(s)")
            }
            Some(Value::Array(a)) if a.len() > 20 => i.issue(&["paths"], "Array must contain at most 20 element(s)"),
            _ => {}
        }
        i.done()?;
        let l = self.need_link(nc.as_deref()).await?;
        let mut out = Vec::new();
        for p in paths {
            let f = files::get(&l, &p).await.map_err(|e| self.nc(&l, e))?;
            out.push(
                serde_json::to_value(self.stage_upload(&f.name, &f.content_type, f.content).await?).unwrap_or_default(),
            );
        }
        Ok(Value::Array(out))
    }

    /// `POST /api/messages/:id/attachments/:idx/save-to-nextcloud`: an attachment (or "all" of them) into a folder,
    /// never replacing a file that's there.
    pub async fn save_to_nextcloud(&self, id: &str, idx: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let folder = i.string("folder").unwrap_or_else(|| "/".into());
        let nc = nc_in(&mut i);
        i.done()?;
        let m = self.load_message(id).await?;
        let l = self.link_for(nc.as_deref(), &m.account_id).await?;
        let which = if idx == "all" {
            None
        } else {
            let n = js_number(&Value::String(idx.into()));
            if n.is_nan() || n < 0.0 || n.fract() != 0.0 {
                return Err(refuse(Refusal::NotFound, "No such attachment"));
            }
            Some(n as usize)
        };
        let found = self.message_attachments(id, which).await?;
        if which.is_some() && found.is_empty() {
            return Err(refuse(Refusal::NotFound, "No such attachment"));
        }
        let mut saved = Vec::new();
        for a in found {
            saved.push(
                files::put(&l, &folder, &a.filename, &a.content, &a.content_type).await.map_err(|e| self.nc(&l, e))?,
            );
        }
        Ok(json!({ "saved": saved }))
    }

    // ---- what this Nextcloud offers, Talk ----

    async fn ocs(&self, l: &Link, method: &str, path: &str, body: Option<Value>) -> Result<Value, Error> {
        ocs::ocs(l, method, path, body.as_ref()).await.map_err(|e| self.nc(l, e))
    }

    fn creds(l: &Link) -> Creds {
        Creds { username: l.username.clone(), password: l.password.clone() }
    }

    /// `GET /api/nextcloud/integrations?nc=`: which of Tasks, Calendar and Talk this Nextcloud has.
    pub async fn nextcloud_integrations(&self, nc: Option<&str>) -> Result<Value, Error> {
        let l = match nc {
            Some(_) => Some(self.need_link(nc).await?),
            None => self.nc_link().await?,
        };
        let Some(l) = l else {
            return Ok(
                json!({ "connected": false, "tasks": false, "calendar": false, "talk": false, "talkOptions": null }),
            );
        };
        let c = Self::creds(&l);
        let (caps, events, tasks) = tokio::join!(
            ocs::capabilities(&l),
            discover_calendars(&l.base, &c, "VEVENT"),
            discover_calendars(&l.base, &c, "VTODO")
        );
        let talk = caps.as_ref().is_some_and(|c| truthy(&c["capabilities"]["spreed"]));
        Ok(json!({
            "connected": true,
            "tasks": tasks.is_ok_and(|t| !t.is_empty()),
            "calendar": events.is_ok_and(|e| !e.is_empty()),
            "talk": talk,
            "talkOptions": talk_options(caps.as_ref()),
        }))
    }

    /// `GET /api/nextcloud/calendars?kind=`: the calendars (or with "tasks", the task lists).
    pub async fn nextcloud_calendars(&self, kind: Option<&str>, nc: Option<&str>) -> Result<Value, Error> {
        let l = self.need_link(nc).await?;
        let comp = if kind == Some("tasks") { "VTODO" } else { "VEVENT" };
        let found = discover_calendars(&l.base, &Self::creds(&l), comp).await?;
        Ok(Value::Array(found.into_iter().map(|(url, name)| json!({ "url": url, "name": name })).collect()))
    }

    async fn rooms(&self, l: &Link) -> Result<Vec<Value>, Error> {
        Ok(match self.ocs(l, "GET", &format!("{TALK}/room"), None).await? {
            Value::Array(a) => a,
            Value::Null => Vec::new(),
            _ => return Err(Error::Stopped("Talk's rooms are not a list".into())),
        })
    }

    /// `GET /api/nextcloud/talk/rooms?email=`: the conversations a message can be shared to, latest first. With
    /// `email` (the sender), the one-to-one conversation with that person comes first, marked `direct`; when they have
    /// an account on the Nextcloud but no conversation with the user yet, an entry with an empty token stands for it
    /// (sharing to it starts it: `message_talk` with `email`).
    pub async fn talk_rooms(&self, nc: Option<&str>, email: Option<&str>) -> Result<Value, Error> {
        let l = self.need_link(nc).await?;
        let mut rooms: Vec<Value> = self
            .rooms(&l)
            .await?
            .into_iter()
            .filter(|r| !truthy(&r["readOnly"]) && r["type"] != json!(4) && truthy(&r["token"]))
            .collect();
        let last = |r: &Value| if r["lastActivity"].is_null() { 0.0 } else { js_number(&r["lastActivity"]) };
        rooms.sort_by(|a, b| last(b).partial_cmp(&last(a)).unwrap_or(std::cmp::Ordering::Equal));
        let entry = |r: &Value| json!({ "token": js_string(&r["token"]), "name": js_string(first(&[&r["displayName"], &r["name"], &r["token"]])) });
        let mut out: Vec<Value> = rooms.iter().map(entry).collect();
        // the sender's own conversation first (never a reason to fail: without it the list is as before)
        let user = match email.filter(|e| !e.trim().is_empty()) {
            Some(e) => self.nc_user(&l, e).await.ok().flatten(),
            None => None,
        };
        if let Some(u) = user {
            let at = people::direct_room(&rooms, &u.id).and_then(|r| rooms.iter().position(|x| std::ptr::eq(x, r)));
            let mut first = match at {
                Some(i) => out.remove(i),
                None => json!({ "token": "", "name": u.name }),
            };
            first["direct"] = json!(true);
            out.insert(0, first);
        }
        Ok(Value::Array(out))
    }

    /// `POST /api/nextcloud/talk/meeting`: a new Talk conversation for a meeting. Public lets guests join from its link.
    /// Password, lobby and description are set right after where Talk can't take them at once; if one of those fails the
    /// conversation goes again, so a failed meeting leaves nothing behind.
    pub async fn talk_meeting(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let name = string_in(&mut i, "name", true, 1, 255, true);
        let public = i.bool("public").unwrap_or(true);
        let password = string_in(&mut i, "password", false, 0, 200, false).unwrap_or_default();
        let lobby = i.bool("lobby").unwrap_or(false);
        let start = positive_int(&mut i, "start");
        let end = positive_int(&mut i, "end");
        let description = string_in(&mut i, "description", false, 0, 2000, false).unwrap_or_default();
        let nc = nc_in(&mut i);
        i.done()?;
        let name = name.unwrap_or_default();
        let l = self.need_link(nc.as_deref()).await?;
        let o = talk_options(ocs::capabilities(&l).await.as_ref());
        let password = if public { password } else { String::new() };
        if o["forcePasswords"] == json!(true) && public && password.is_empty() {
            return Err(refuse(
                Refusal::BadInput,
                "This Nextcloud needs a password on conversations anyone with the link can join.",
            ));
        }
        if lobby && start.is_none() {
            return Err(refuse(Refusal::BadInput, "The lobby needs the meeting's start."));
        }
        let event = o["eventRooms"] == json!(true) && matches!((start, end), (Some(s), Some(e)) if e > s);
        let mut body = json!({ "roomType": if public { 3 } else { 2 }, "roomName": name });
        let with_password = o["createWithPassword"] == json!(true);
        if !password.is_empty() && with_password {
            body["password"] = json!(password);
        }
        if event {
            body["objectType"] = json!("event");
            body["objectId"] = json!(format!("{}#{}", start.unwrap_or_default(), end.unwrap_or_default()));
        }
        let room = self.ocs(&l, "POST", &format!("{TALK}/room"), Some(body)).await?;
        let token = if room["token"].is_null() { String::new() } else { js_string(&room["token"]) };
        if room_token(&token).is_err() {
            return Err(refuse(Refusal::Unavailable, "Nextcloud Talk did not make the conversation."));
        }
        let at = format!("{TALK}/room/{token}");
        let has_lobby = o["lobby"] == json!(true);
        let set = async {
            if !password.is_empty() && !with_password {
                self.ocs(&l, "PUT", &format!("{at}/password"), Some(json!({ "password": password }))).await?;
            }
            if lobby && has_lobby {
                self.ocs(&l, "PUT", &format!("{at}/webinar/lobby"), Some(json!({ "state": 1, "timer": start })))
                    .await?;
            }
            Ok::<_, Error>(())
        };
        if let Err(e) = set.await {
            let _ = self.ocs(&l, "DELETE", &at, None).await;
            return Err(e);
        }
        let max = o["description"].as_f64().unwrap_or(0.0);
        if !description.trim().is_empty() && max > 0.0 {
            let d = js_slice(description.trim(), max as usize);
            let _ = self.ocs(&l, "PUT", &format!("{at}/description"), Some(json!({ "description": d }))).await;
        }
        let shown = if room["displayName"].is_null() { name } else { js_string(&room["displayName"]) };
        Ok(
            json!({ "token": token, "name": shown, "url": ocs::talk_link(&l.base, &token), "public": public, "hasPassword": !password.is_empty(), "lobby": lobby && has_lobby }),
        )
    }

    /// `GET /api/nextcloud/talk/meeting/:token`: a meeting's settings as Talk has them (never its password).
    pub async fn talk_meeting_get(&self, token: &str, nc: Option<&str>) -> Result<Value, Error> {
        let token = room_token(token)?;
        let l = self.need_link(nc).await?;
        let r = self.ocs(&l, "GET", &format!("{TALK}/room/{token}"), None).await?;
        Ok(meeting_of(&l, &r))
    }

    /// `PATCH /api/nextcloud/talk/meeting/:token`: name, who can join, password ("" takes it away), lobby and when it opens.
    pub async fn talk_meeting_change(&self, token: &str, input: Value, nc: Option<&str>) -> Result<Value, Error> {
        let token = room_token(token)?;
        let mut i = In::new(&input);
        let name = string_in(&mut i, "name", true, 1, 255, false);
        let public = i.bool("public");
        let password = string_in(&mut i, "password", false, 0, 200, false);
        let lobby = i.bool("lobby");
        let start = positive_int(&mut i, "start");
        i.done()?;
        let l = self.need_link(nc).await?;
        let at = format!("{TALK}/room/{token}");
        let now = meeting_of(&l, &self.ocs(&l, "GET", &at, None).await?);
        if now["canModerate"] != json!(true) {
            return Err(refuse(Refusal::Forbidden, "Only a moderator of this conversation can change it."));
        }
        let now_public = now["public"] == json!(true);
        // Talk keeps an event room's name with its event and refuses to rename it, so a renamed event leaves it be
        if let Some(n) = name.filter(|n| now["name"].as_str() != Some(n.as_str()) && now["eventRoom"] != json!(true)) {
            self.ocs(&l, "PUT", &at, Some(json!({ "roomName": n }))).await?;
        }
        if public == Some(true) && !now_public {
            let body = password.as_ref().filter(|p| !p.is_empty()).map(|p| json!({ "password": p }));
            self.ocs(&l, "POST", &format!("{at}/public"), body).await?;
        }
        if public == Some(false) && now_public {
            self.ocs(&l, "DELETE", &format!("{at}/public"), None).await?;
        }
        if let Some(p) = &password
            && public.unwrap_or(now_public)
        {
            self.ocs(&l, "PUT", &format!("{at}/password"), Some(json!({ "password": p }))).await?;
        }
        let on = lobby.unwrap_or(now["lobby"] == json!(true));
        if lobby.is_some() || (on && start.is_some()) {
            let timer = start.or_else(|| now["lobbyTimer"].as_i64().filter(|t| *t != 0));
            let mut body = json!({ "state": if on { 1 } else { 0 } });
            if on && let Some(t) = timer.filter(|t| *t != 0) {
                body["timer"] = json!(t);
            }
            self.ocs(&l, "PUT", &format!("{at}/webinar/lobby"), Some(body)).await?;
        }
        Ok(meeting_of(&l, &self.ocs(&l, "GET", &at, None).await?))
    }

    /// `DELETE /api/nextcloud/talk/meeting/:token`
    pub async fn talk_meeting_delete(&self, token: &str, nc: Option<&str>) -> Result<Value, Error> {
        let token = room_token(token)?;
        let l = self.need_link(nc).await?;
        let at = format!("{TALK}/room/{token}");
        if meeting_of(&l, &self.ocs(&l, "GET", &at, None).await?)["canDelete"] != json!(true) {
            return Err(refuse(Refusal::Forbidden, "You cannot delete this conversation."));
        }
        self.ocs(&l, "DELETE", &at, None).await?;
        Ok(json!({ "ok": true }))
    }

    // ---- a message as a task, an event, or in a Talk conversation ----

    /// A calendar address must be one of the user's own calendars (never an address from the request reaching elsewhere).
    async fn own_calendar(&self, l: &Link, url: &str, comp: &str) -> Result<(String, String), Error> {
        discover_calendars(&l.base, &Self::creds(l), comp).await?.into_iter().find(|(u, _)| u == url).ok_or_else(|| {
            refuse(
                Refusal::BadInput,
                if comp == "VTODO" { "Choose one of your task lists." } else { "Choose one of your calendars." },
            )
        })
    }

    fn message_link(l: &Link, id: i64) -> String {
        format!("{}/index.php/apps/ncmail/?message={id}", l.base.strip_suffix('/').unwrap_or(&l.base))
    }

    /// What a task made from message `id` carries besides its title (the Tasks view, `POST /api/tasks` with
    /// `messageId`): `note` with the message's sender, date and subject, and with Nextcloud connected the link back to
    /// the message (which the Tasks view opens).
    pub(crate) async fn task_from_message(&self, id: &str, note: &str) -> Result<(String, Option<String>), Error> {
        let m = self.load_message(id).await?;
        let link = self.link_for_account(&m.account_id).await.ok().flatten().map(|l| Self::message_link(&l, m.id));
        let mut text = Self::describe(&m, link.as_deref().unwrap_or(""), note);
        if link.is_none() {
            text = text.lines().filter(|l| !l.starts_with("Open in Mail: ")).collect::<Vec<_>>().join("\n");
        }
        Ok((text, link))
    }

    /// The note of a task or event made from a message. The sender's name and the subject are the sender's words: a
    /// control character in them (a line break from an encoded word) is a blank here, so each stays on its own line.
    fn describe(m: &crate::reading::Msg, link: &str, note: &str) -> String {
        let one_line = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
        let (name, addr, subject) = (one_line(&m.from_name), one_line(&m.from_addr), one_line(&m.subject));
        let from = if name.is_empty() { addr } else { format!("{name} <{addr}>") };
        let date = brevduva_time::format_utc(m.date, "%a, %d %b %Y %H:%M:%S GMT");
        let subject = if subject.is_empty() { "(no subject)" } else { &subject };
        [
            note.trim().to_string(),
            format!("From: {from}"),
            format!("Date: {date}"),
            format!("Subject: {subject}"),
            format!("Open in Mail: {link}"),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
    }

    async fn put_new(&self, l: &Link, cal: &str, uid: &str, ics: &str) -> Result<(), Error> {
        let dir = if cal.ends_with('/') { cal.to_string() } else { format!("{cal}/") };
        let url = format!("{dir}{}.ics", text::enc(uid));
        match put_ics(&Self::creds(l), &url, ics, true, "").await.map_err(dav_refused)? {
            Put::Ok | Put::Exists | Put::Changed => Ok(()),
        }
    }

    /// `POST /api/messages/:id/task`: the message as a task in one of the user's task lists, linking back to it.
    pub async fn message_task(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let list = url_in(&mut i, "list");
        let title = string_in(&mut i, "title", true, 1, 500, true);
        let due = i.string("due");
        if due.as_deref().is_some_and(|d| !date_shaped(d)) {
            i.issue(&["due"], "Invalid");
        }
        let note = string_in(&mut i, "note", false, 0, 5000, false).unwrap_or_default();
        let nc = nc_in(&mut i);
        i.done()?;
        let m = self.load_message(id).await?;
        let l = self.link_for(nc.as_deref(), &m.account_id).await?;
        let (cal, cal_name) = self.own_calendar(&l, &list.unwrap_or_default(), "VTODO").await?;
        let uid = format!("{}@ncmail", store::new_id());
        let link = Self::message_link(&l, m.id);
        let now = stamp(brevduva_time::now_ms());
        let mut props = vec![
            ("UID".to_string(), uid.clone()),
            ("DTSTAMP".into(), now.clone()),
            ("CREATED".into(), now),
            ("SUMMARY".into(), text::esc_text(&title.unwrap_or_default())),
            ("DESCRIPTION".into(), text::esc_text(&Self::describe(&m, &link, &note))),
            ("URL".into(), link),
            ("STATUS".into(), "NEEDS-ACTION".into()),
        ];
        if let Some(d) = due {
            props.push(("DUE;VALUE=DATE".into(), d.replace('-', "")));
        }
        self.put_new(&l, &cal, &uid, &text::ics("VTODO", &props)).await?;
        Ok(json!({ "ok": true, "list": cal_name }))
    }

    /// `POST /api/messages/:id/event`: the message as an event in one of the user's calendars, linking back to it.
    pub async fn message_event(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let cal_url = url_in(&mut i, "calendar");
        let title = string_in(&mut i, "title", true, 1, 500, true);
        let note = string_in(&mut i, "note", false, 0, 5000, false).unwrap_or_default();
        let location = string_in(&mut i, "location", false, 0, 500, false).unwrap_or_default();
        let all_day = i.bool("allDay").unwrap_or(false);
        let when_in = |i: &mut In, k: &str| match i.get(k) {
            Some(Value::String(s)) if is_datetime(s) || date_shaped(s) => Some(s.clone()),
            _ => {
                i.issue(&[k], "Invalid input");
                None
            }
        };
        let start = when_in(&mut i, "start");
        let end = when_in(&mut i, "end");
        let nc = nc_in(&mut i);
        i.done()?;
        let (start, end) = (start.unwrap_or_default(), end.unwrap_or_default());
        let m = self.load_message(id).await?;
        let l = self.link_for(nc.as_deref(), &m.account_id).await?;
        let (cal, cal_name) = self.own_calendar(&l, &cal_url.unwrap_or_default(), "VEVENT").await?;
        let uid = format!("{}@ncmail", store::new_id());
        let link = Self::message_link(&l, m.id);
        let ends_first = || refuse(Refusal::BadInput, "The event ends before it starts.");
        let when: Vec<(String, String)> = if all_day {
            let (s, e) = (&start[..10], &end[..10]);
            let after = brevduva_time::ymd(e).and_then(|d| d.tomorrow().ok());
            if e < s {
                return Err(ends_first());
            }
            let Some(after) = after else { return Err(ends_first()) };
            vec![
                ("DTSTART;VALUE=DATE".into(), s.replace('-', "")),
                ("DTEND;VALUE=DATE".into(), after.strftime("%Y%m%d").to_string()),
            ]
        } else {
            match (js_date(&start), js_date(&end)) {
                (Some(s), Some(e)) if e > s => vec![("DTSTART".into(), stamp(s)), ("DTEND".into(), stamp(e))],
                _ => return Err(ends_first()),
            }
        };
        let mut props = vec![("UID".to_string(), uid.clone()), ("DTSTAMP".into(), stamp(brevduva_time::now_ms()))];
        props.extend(when);
        props.push(("SUMMARY".into(), text::esc_text(&title.unwrap_or_default())));
        props.push(("DESCRIPTION".into(), text::esc_text(&Self::describe(&m, &link, &note))));
        props.push(("URL".into(), link));
        if !location.trim().is_empty() {
            props.push(("LOCATION".into(), text::esc_text(location.trim())));
        }
        self.put_new(&l, &cal, &uid, &text::ics("VEVENT", &props)).await?;
        Ok(json!({ "ok": true, "calendar": cal_name }))
    }

    /// `POST /api/messages/:id/talk`: the message (who, subject, the start of its text) into a Talk conversation.
    pub async fn message_talk(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let token = i.string("token");
        // or, for the sender's own conversation when there is none yet, their address: Talk starts it
        let email = i.string("email").filter(|e| !e.trim().is_empty());
        match &token {
            None if email.is_some() => {}
            None if i.get("token").is_none() => i.issue(&["token"], "Required"),
            Some(t) if room_token(t).is_err() => i.issue(&["token"], "Invalid"),
            _ => {}
        }
        let note = string_in(&mut i, "note", false, 0, 2000, false).unwrap_or_default();
        let include_text = i.bool("includeText").unwrap_or(true);
        let nc = nc_in(&mut i);
        i.done()?;
        let m = self.load_message(id).await?;
        let l = self.link_for(nc.as_deref(), &m.account_id).await?;
        let token = match (token, email) {
            (Some(t), _) => t,
            (None, Some(e)) => match self.nc_user(&l, &e).await? {
                Some(u) => self.talk_direct_token(&l, &u).await?,
                None => return Err(refuse(Refusal::BadInput, "That person has no account on your Nextcloud.")),
            },
            (None, None) => String::new(),
        };
        let rooms = self.rooms(&l).await?;
        let Some(room) =
            rooms.iter().find(|r| !r["token"].is_null() && js_string(&r["token"]) == token && !truthy(&r["readOnly"]))
        else {
            return Err(refuse(Refusal::BadInput, "Choose one of your conversations."));
        };
        let from =
            if m.from_name.is_empty() { m.from_addr.clone() } else { format!("{} <{}>", m.from_name, m.from_addr) };
        let body = if include_text { self.excerpt(m.id).await } else { String::new() };
        let subject = if m.subject.is_empty() { "(no subject)" } else { &m.subject };
        let quoted = if body.is_empty() {
            String::new()
        } else {
            format!("> {}{}", text::no_mentions(&body), if body.encode_utf16().count() >= 400 { "…" } else { "" })
        };
        let message = [note.trim().to_string(), text::no_mentions(&format!("Mail from {from}: {subject}")), quoted]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let message = js_slice(&message, 32000);
        let posted = self
            .ocs(
                &l,
                "POST",
                &format!("/ocs/v2.php/apps/spreed/api/v1/chat/{}", text::enc(&token)),
                Some(json!({ "message": message })),
            )
            .await?;
        let anchor = match posted["id"].as_f64() {
            Some(n) if n.fract() == 0.0 => format!("#message_{}", ocs::num(n)),
            _ => String::new(),
        };
        let url = format!("{}{anchor}", ocs::talk_link(&l.base, &token));
        let conversation = if room["displayName"].is_null() { token.clone() } else { js_string(&room["displayName"]) };
        Ok(json!({ "ok": true, "conversation": conversation, "url": url }))
    }

    /// The start of a message's text as kept for reading (nothing when its body isn't kept).
    async fn excerpt(&self, id: i64) -> String {
        let Ok(Some(b)) = self.cached_body(id).await else { return String::new() };
        let words: Vec<&str> = b.body.text.split(js_space).filter(|w| !w.is_empty()).collect();
        js_slice(&words.join(" "), 400)
    }

    // ---- Contacts ----

    /// Whether the address is in one of the address books (as copied under Calendars and contacts).
    async fn is_contact(&self, email: &str) -> Result<bool, Error> {
        let e = email.to_string();
        self.read(move |c| {
            c.query_row(
                "select exists (select 1 from dav_contacts k, json_each(k.emails) j where j.value = ?1)",
                [e],
                |r| r.get(0),
            )
        })
        .await
    }

    /// `GET /api/nextcloud/contacts/known?email=`
    pub async fn nextcloud_contact_known(&self, email: Option<&str>) -> Result<Value, Error> {
        let email = email.unwrap_or_default();
        if self.nc_conns().await?.is_empty() || email.is_empty() {
            return Ok(json!({ "connected": false, "known": false }));
        }
        Ok(json!({ "connected": true, "known": self.is_contact(&email.to_lowercase()).await? }))
    }

    /// `POST /api/nextcloud/contacts`: save a sender (or anyone) to the user's address book in Nextcloud (`nc`; the main
    /// one when none is named).
    pub async fn nextcloud_add_contact(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let name = i.string("name").unwrap_or_default();
        let email = i.string("email");
        match &email {
            None if i.get("email").is_none() => i.issue(&["email"], "Required"),
            Some(e) if !crate::accounts::valid_email(e) => i.issue(&["email"], "Invalid email"),
            _ => {}
        }
        let nc = nc_in(&mut i);
        i.done()?;
        let l = self.need_link(nc.as_deref()).await?;
        let email = email.unwrap_or_default().to_lowercase();
        if self.is_contact(&email).await? {
            return Ok(json!({ "added": false, "reason": "already a contact" }));
        }
        let books = ocs::address_books(&l).await.map_err(|e| self.nc(&l, e))?;
        let book = books
            .iter()
            .find(|b| b.trim_end_matches('/').ends_with("/contacts") && b.matches("/contacts").count() > 0)
            .or(books.first())
            .cloned();
        let Some(book) = book else {
            return Err(refuse(Refusal::Unavailable, "You have no address book in Nextcloud Contacts."));
        };
        let uid = store::new_id();
        let name = match name.trim() {
            "" => email.split('@').next().unwrap_or_default().to_string(),
            n => n.to_string(),
        };
        let parts: Vec<&str> = name.split(js_space).collect();
        let (family, given) = if parts.len() > 1 {
            (parts[parts.len() - 1].to_string(), parts[..parts.len() - 1].join(" "))
        } else {
            (name.clone(), String::new())
        };
        let esc = text::esc_text;
        let vcf = [
            "BEGIN:VCARD".to_string(),
            "VERSION:3.0".into(),
            format!("UID:{uid}"),
            format!("FN:{}", esc(&name)),
            format!("N:{};{};;;", esc(&family), esc(&given)),
            format!("EMAIL;TYPE=INTERNET:{email}"),
            "PRODID:-//Mail//EN".into(),
            "END:VCARD".into(),
            String::new(),
        ]
        .join("\r\n");
        let url = ocs::put_card(&l, &book, &uid, &vcf).await.map_err(|e| self.nc(&l, e))?;
        // shown in suggestions at once (the next copy of the address book replaces it with what Nextcloud has)
        let emails = json!([email]).to_string();
        self.read(move |c| {
            c.execute(
                "insert or ignore into dav_contacts (collection_id, href, name, emails, org)
                 select c.id, ?2, ?3, ?4, '' from dav_collections c join dav_accounts a on a.id = c.dav_account_id
                 where a.use_nextcloud = 1 and c.kind = 'addressbook' and rtrim(c.url, '/') = rtrim(?1, '/')",
                params![book, url, name, emails],
            )
        })
        .await?;
        Ok(json!({ "added": true }))
    }

    /// `GET /api/addressbook/teams`: the Nextcloud Teams the user is a member of, with their members, from every
    /// connected Nextcloud.
    pub async fn teams(&self) -> Result<Value, Error> {
        let mut available = false;
        let mut all: Vec<Value> = Vec::new();
        for c in self.nc_conns().await? {
            let v = self.teams_of(&c.link).await?;
            available |= v["available"] == json!(true);
            all.extend(v["teams"].as_array().cloned().unwrap_or_default());
        }
        all.sort_by(|a, b| {
            store::text_order(a["name"].as_str().unwrap_or_default(), b["name"].as_str().unwrap_or_default())
        });
        Ok(json!({ "available": available, "teams": all }))
    }

    /// The Teams of one Nextcloud.
    async fn teams_of(&self, l: &Link) -> Result<Value, Error> {
        let l = l.clone();
        let unavailable = json!({ "available": false, "teams": [] });
        if let Some((at, v)) = lock(&self.cloud.teams).get(&l.base)
            && at.elapsed() < TEAMS_FOR
        {
            return Ok(v.clone());
        }
        let Some(list) = self.teams_ocs(&l, "/circles?limit=200").await? else {
            lock(&self.cloud.teams).insert(l.base.clone(), (Instant::now(), unavailable.clone()));
            return Ok(unavailable);
        };
        let bits = |v: &Value| {
            let n = js_number(v);
            if n.is_finite() { (n.trunc() as i64) as i32 } else { 0 }
        };
        // the teams one is a member of (not the hidden ones Nextcloud makes for each user and group)
        let visible: Vec<Value> = list
            .into_iter()
            .filter(|t| {
                let status = &t["initiator"]["status"];
                t["id"].is_string()
                    && bits(&t["config"]) & (1 | 2 | 4 | 1024 | 2048) == 0
                    && (status.is_null() || status == "Member")
            })
            .take(100)
            .collect();
        let mut raw: Vec<Vec<Value>> = Vec::new();
        for t in &visible {
            let id = t["id"].as_str().unwrap_or_default();
            raw.push(self.teams_ocs(&l, &format!("/circles/{}/members", text::enc(id))).await?.unwrap_or_default());
        }
        let user_ids: Vec<String> = {
            let mut v: Vec<String> =
                raw.iter().flatten().filter(|m| m["userType"] == json!(1)).map(|m| js_string(&m["userId"])).collect();
            v.sort();
            v.dedup();
            v
        };
        let email_of: HashMap<String, String> = if user_ids.is_empty() {
            HashMap::new()
        } else {
            let ids = json!(user_ids).to_string();
            self.read(move |c| {
                c.prepare(
                    "select k.uid, json_extract(k.emails, '$[0]') from dav_contacts k join dav_collections c on c.id = k.collection_id
                     join dav_accounts a on a.id = c.dav_account_id
                     where a.use_nextcloud = 1 and k.uid in (select value from json_each(?1)) and json_array_length(k.emails) > 0
                     order by c.read_only",
                )?
                .query_map([ids], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect()
            })
            .await?
        };
        let kind_of = |m: &Value| -> &'static str {
            let t = js_number(&m["userType"]);
            if t == 16.0 && js_number(&m["basedOn"]["source"]) == 2.0 {
                return "group";
            }
            match t as i64 {
                _ if t.fract() != 0.0 || t.is_nan() => "other",
                1 => "user",
                2 => "group",
                4 => "email",
                8 => "contact",
                16 => "team",
                _ => "other",
            }
        };
        let or = |a: &Value, b: &Value, c: &str| {
            if truthy(a) {
                js_string(a)
            } else if truthy(b) {
                js_string(b)
            } else {
                c.to_string()
            }
        };
        let mut teams: Vec<(String, Value)> = visible
            .iter()
            .zip(raw)
            .map(|(t, members)| {
                let mut ms: Vec<(String, Value)> = members
                    .iter()
                    .filter(|m| !m.is_null() && (m["status"].is_null() || m["status"] == "Member"))
                    .map(|m| {
                        let kind = kind_of(m);
                        let id = if m["userId"].is_null() { String::new() } else { js_string(&m["userId"]) };
                        let email = match kind {
                            "user" => email_of.get(&id).cloned().unwrap_or_default(),
                            "email" | "contact" if id.contains('@') => id.to_lowercase(),
                            _ => String::new(),
                        };
                        let name = if truthy(&m["displayName"]) { js_string(&m["displayName"]) } else { id };
                        (name.clone(), json!({ "name": name, "email": email, "kind": kind }))
                    })
                    .collect();
                ms.sort_by(|a, b| store::text_order(&a.0, &b.0));
                let name = or(&t["displayName"], &t["name"], "Team");
                let description = t["description"].as_str().unwrap_or_default();
                (name.clone(), json!({ "id": js_string(&t["id"]), "name": name, "description": description, "members": ms.into_iter().map(|m| m.1).collect::<Vec<_>>() }))
            })
            .collect();
        teams.sort_by(|a, b| store::text_order(&a.0, &b.0));
        let value = json!({ "available": true, "teams": teams.into_iter().map(|t| t.1).collect::<Vec<_>>() });
        lock(&self.cloud.teams).insert(l.base.clone(), (Instant::now(), value.clone()));
        Ok(value)
    }

    /// A Teams (circles) OCS call: None when Teams isn't there (or answers oddly).
    async fn teams_ocs(&self, l: &Link, path: &str) -> Result<Option<Vec<Value>>, Error> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let url = format!("{}/ocs/v2.php/apps/circles{path}{sep}format=json", l.base.trim_end_matches('/'));
        let ask = link::Ask::new("GET").header("OCS-APIRequest", "true").header("accept", "application/json");
        let r = link::fetch(l, &url, ask).await.map_err(|e| self.nc(l, e))?;
        if !r.ok() {
            return Ok(None);
        }
        Ok(r.json().and_then(|j| j["ocs"]["data"].as_array().cloned()))
    }
}

/// zod's `.url()`: an address JavaScript's URL parser takes.
fn url_in(i: &mut In, k: &str) -> Option<String> {
    let s = i.string(k);
    match &s {
        None if i.get(k).is_none() => i.issue(&[k], "Required"),
        Some(u) if url::Url::parse(u.trim()).is_err() => i.issue(&[k], "Invalid url"),
        _ => {}
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Nextcloud's DAV service that names one principal and empty homes, waiting `delay` before its first answer.
    async fn slow_nextcloud(delay: Duration) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut first = true;
            while let Ok((mut tcp, _)) = listener.accept().await {
                let wait = std::mem::take(&mut first).then_some(delay);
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
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    while buf.len() < head_end + len {
                        let n = tcp.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    if let Some(d) = wait {
                        tokio::time::sleep(d).await;
                    }
                    let asked = String::from_utf8_lossy(&buf[head_end..]).into_owned();
                    let ok = |props: &str| {
                        format!(
                            r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:card="urn:ietf:params:xml:ns:carddav"><d:response><d:href>/remote.php/dav/</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#
                        )
                    };
                    let body = if asked.contains("current-user-principal") {
                        ok(
                            "<d:current-user-principal><d:href>/remote.php/dav/principals/users/me/</d:href></d:current-user-principal>",
                        )
                    } else if asked.contains("calendar-home-set") {
                        ok(
                            "<c:calendar-home-set><d:href>/remote.php/dav/calendars/me/</d:href></c:calendar-home-set><card:addressbook-home-set><d:href>/remote.php/dav/addressbooks/users/me/</d:href></card:addressbook-home-set>",
                        )
                    } else {
                        r#"<d:multistatus xmlns:d="DAV:"></d:multistatus>"#.to_string()
                    };
                    let status = if head.starts_with("propfind ") { "207 Multi-Status" } else { "200 OK" };
                    let answer = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tcp.write_all(answer.as_bytes()).await;
                });
            }
        });
        port
    }

    async fn linked(core: &Core, base: &str) {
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
    }

    /// A second Nextcloud, named, beside the main one.
    async fn other(core: &Core, id: &str, base: &str) {
        let (i, b, enc) = (id.to_string(), base.to_string(), core.secrets.seal("other-pw").unwrap());
        core.read(move |c| c.execute("insert into nextcloud_links (id, base_url, username, password_enc, label, created_at) values (?1, ?2, 'you', ?3, 'Other', 1)", params![i, b, enc]))
            .await
            .unwrap();
    }

    async fn mail_account(core: &Core, id: &str) {
        let id = id.to_string();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values (?1, 'M', 'me@x.org', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0)",
                [id],
            )
        })
        .await
        .unwrap();
    }

    async fn base_for(core: &Core, account: &str) -> Option<String> {
        core.link_for_account(account).await.unwrap().map(|l| l.base)
    }

    #[tokio::test]
    async fn each_mail_account_uses_its_own_nextcloud_or_the_main_one() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (main, second) = ("https://main.example.invalid", "https://second.example.invalid");
        linked(&core, main).await;
        other(&core, "n2", second).await;
        mail_account(&core, "m").await;
        // the main one first, then the others
        let ids: Vec<String> = core.nc_conns().await.unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, [main, "n2"]);
        // not set: the main one
        assert_eq!(base_for(&core, "m").await.as_deref(), Some(main));
        core.set_account_nextcloud("m", json!({ "nextcloud": "n2" })).await.unwrap();
        assert_eq!(base_for(&core, "m").await.as_deref(), Some(second));
        core.set_account_nextcloud("m", json!({ "nextcloud": "none" })).await.unwrap();
        assert_eq!(base_for(&core, "m").await, None);
        // the main one is kept as "not set", so it follows when another becomes main
        core.set_account_nextcloud("m", json!({ "nextcloud": main })).await.unwrap();
        assert_eq!(core.account_nc("m").await.unwrap(), None);
        assert!(core.set_account_nextcloud("m", json!({ "nextcloud": "gone" })).await.is_err());
        // a connection that goes takes the accounts using it back to the main one
        core.set_account_nextcloud("m", json!({ "nextcloud": "n2" })).await.unwrap();
        core.nextcloud_disconnect(Some("n2")).await.unwrap();
        assert_eq!(core.account_nc("m").await.unwrap(), None);
        assert_eq!(base_for(&core, "m").await.as_deref(), Some(main));
    }

    #[tokio::test]
    async fn when_the_main_nextcloud_goes_the_next_one_becomes_main() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (main, second) = ("https://main.example.invalid", "https://second.example.invalid");
        linked(&core, main).await;
        other(&core, "n2", second).await;
        core.nextcloud_disconnect(None).await.unwrap();
        let conns = core.nc_conns().await.unwrap();
        assert_eq!(conns.len(), 1);
        assert!(conns[0].main && conns[0].link.base == second);
        assert_eq!(core.nc_link().await.unwrap().map(|l| l.base).as_deref(), Some(second));
        // "Make main" moves the address the other way
        other(&core, "n3", main).await;
        core.nextcloud_change("n3", json!({ "main": true })).await.unwrap();
        assert_eq!(core.nc_link().await.unwrap().map(|l| l.base).as_deref(), Some(main));
        // and a name is kept, an empty one dropped
        core.nextcloud_change("n2", json!({ "label": "  Work  " })).await.unwrap();
        let label = |cs: Vec<Conn>| cs.into_iter().find(|c| c.id == "n2").unwrap().label;
        assert_eq!(label(core.nc_conns().await.unwrap()), "Work");
    }

    #[tokio::test]
    async fn an_app_password_for_the_main_nextcloud_needs_no_address() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        // just a user name and password: it gets as far as asking which Nextcloud (none is set up here), not refused as input
        let e = core.nextcloud_connect_password(json!({ "username": "anna", "password": "pw" })).await.unwrap_err();
        assert!(
            matches!(&e, Error::Refused(Refusal::BadInput, m) if m.contains("No Nextcloud is configured")),
            "{e:?}"
        );
    }

    #[tokio::test]
    async fn a_second_nextcloud_is_never_saved_over_the_main_one() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let main = "https://main.example.invalid";
        linked(&core, main).await;
        // a sign-in for "another" Nextcloud at the main one's address changes nothing
        assert!(core.save_link(main, "else", "pw", false, "").await.unwrap().is_none());
        let user = core.nc_link().await.unwrap().unwrap().username;
        assert_eq!(user, "me");
        // nor is a main sign-in kept for an address that is no longer the main one
        assert!(core.save_link("https://old.example.invalid", "me", "pw", true, "").await.unwrap().is_none());
        assert_eq!(core.nc_conns().await.unwrap().len(), 1);
    }

    /// A Nextcloud on this computer that answers every request, and what it was asked: "METHOD path user:password".
    async fn answering_nextcloud() -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        use base64::Engine;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let mut buf = Vec::new();
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    if tcp.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let login = head
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().starts_with("authorization: basic ").then(|| l[21..].trim()))
                    .and_then(|l| base64::engine::general_purpose::STANDARD.decode(l).ok())
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                let first: Vec<&str> = head.split(' ').take(2).collect();
                lock(&log).push(format!("{} {login}", first.join(" ")));
                let out =
                    r#"{"installed":true,"maintenance":false,"productname":"Nextcloud","versionstring":"33.0.0"}"#;
                let _ = tcp
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                            out.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
        (base, seen)
    }

    /// Another address under Settings ends the connection to the Nextcloud there until now (its app password is taken
    /// back at that Nextcloud), whether the new address is a new one or another connection's; that one stays as it was.
    #[tokio::test]
    async fn a_new_nextcloud_address_ends_the_old_main_connection_only() {
        for to_second in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let core = Core::open(dir.path(), [7; 32]).await.unwrap();
            let (old, old_seen) = answering_nextcloud().await;
            let (second, second_seen) = answering_nextcloud().await;
            let (new, _) = answering_nextcloud().await;
            linked(&core, &old).await;
            other(&core, "n2", &second).await;
            mail_account(&core, "m").await;
            core.set_account_nextcloud("m", json!({ "nextcloud": "n2" })).await.unwrap();
            let bases = [dav_base(&old), dav_base(&second)];
            core.read(move |c| {
                for b in &bases {
                    c.execute("insert into dav_accounts (id, name, base_url, use_nextcloud, created_at) values (?1, 'N', ?1, 1, 0)", [b])?;
                }
                Ok(())
            })
            .await
            .unwrap();
            // the same address again, and one that can't be reached, change nothing
            core.set_nextcloud(&old).await.unwrap();
            assert!(core.set_nextcloud("http://127.0.0.1:9").await.is_err());
            assert_eq!(core.nc_link().await.unwrap().map(|l| l.base).as_deref(), Some(old.as_str()));
            assert!(!lock(&old_seen).iter().any(|l| l.starts_with("DELETE")));

            core.set_nextcloud(if to_second { &second } else { &new }).await.unwrap();
            let left: Vec<_> =
                core.nc_conns().await.unwrap().into_iter().map(|c| (c.id, c.main, c.link.password)).collect();
            assert_eq!(left, [("n2".to_string(), to_second, "other-pw".to_string())]);
            assert_eq!(nextcloud_accounts(&core).await, [dav_base(&second)]);
            assert_eq!(base_for(&core, "m").await.as_deref(), Some(second.as_str()));
            let revoked = |s: &Mutex<Vec<String>>| {
                lock(s).iter().filter(|l| l.starts_with("DELETE")).cloned().collect::<Vec<_>>()
            };
            assert_eq!(revoked(&old_seen), ["DELETE /ocs/v2.php/core/apppassword me:app-pw"]);
            assert!(revoked(&second_seen).is_empty());
        }
    }

    async fn nextcloud_accounts(core: &Core) -> Vec<String> {
        core.read(|c| {
            c.prepare("select base_url from dav_accounts where use_nextcloud = 1")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn calendars_still_being_connected_when_nextcloud_is_disconnected_are_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let base = format!("http://127.0.0.1:{}", slow_nextcloud(Duration::from_millis(500)).await);
        linked(&core, &base).await;
        let c = core.clone();
        let connecting = tokio::spawn(async move { c.connect_nextcloud_dav(None).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        core.nextcloud_disconnect(None).await.unwrap();
        assert!(connecting.await.unwrap().unwrap().is_none());
        assert!(nextcloud_accounts(&core).await.is_empty());
        // connected and left alone, it is kept
        linked(&core, &base).await;
        assert!(core.connect_nextcloud_dav(None).await.unwrap().is_some());
        assert_eq!(nextcloud_accounts(&core).await, [format!("{base}/remote.php/dav/")]);
    }

    #[tokio::test]
    async fn the_nextcloud_password_goes_only_to_an_account_on_that_nextcloud() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        linked(&core, "https://cloud.example.invalid/nc").await;
        let at = |base_url: &str| DavAccount {
            id: store::new_id(),
            name: "Nextcloud".into(),
            base_url: base_url.into(),
            username: "me".into(),
            password_enc: None,
            use_nextcloud: true,
            calendar_home: String::new(),
            addressbook_home: String::new(),
            subscription: false,
        };
        assert_eq!(
            core.dav_creds(&at("https://cloud.example.invalid/nc/remote.php/dav/")).await.unwrap().password,
            "app-pw"
        );
        assert_eq!(core.dav_creds(&at("https://cloud.example.invalid/nc")).await.unwrap().password, "app-pw");
        for other in [
            "https://old.example.invalid/nc/remote.php/dav/",
            "http://cloud.example.invalid/nc/remote.php/dav/",
            "https://cloud.example.invalid:8443/nc/remote.php/dav/",
            "https://cloud.example.invalid/ncx/remote.php/dav/",
            "https://cloud.example.invalid/remote.php/dav/",
        ] {
            assert!(matches!(core.dav_creds(&at(other)).await, Err(Error::Refused(Refusal::BadInput, _))), "{other}");
        }
        // one left from another Nextcloud is dropped when this one's calendars are connected
        core.read(|c| c.execute("insert into dav_accounts (id, name, base_url, use_nextcloud, created_at) values ('old', 'N', 'https://old.example.invalid/remote.php/dav/', 1, 0)", [])).await.unwrap();
        let _ = core.connect_nextcloud_dav(None).await;
        assert!(!nextcloud_accounts(&core).await.iter().any(|u| u.contains("old.example.invalid")));
    }

    #[tokio::test]
    async fn a_sign_in_hands_over_its_app_password_only_for_the_address_it_was_started_at() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.set_setting(crate::settings::NEXTCLOUD_URL, Some("https://a.example.com")).await.unwrap();
        let pending = |base: &str| Pending {
            base: base.into(),
            main: true,
            label: String::new(),
            token: "t".into(),
            endpoint: "http://127.0.0.1:9/poll".into(),
            at: Instant::now(),
        };
        lock(&core.cloud.pending).insert("one".into(), pending("https://a.example.com"));
        core.set_setting(crate::settings::NEXTCLOUD_URL, Some("https://b.example.com")).await.unwrap();
        let e = core.nextcloud_poll(json!({ "id": "one" })).await.unwrap_err();
        assert!(matches!(&e, Error::Refused(Refusal::NotFound, m) if m == OTHER_ADDRESS), "{e:?}");
        assert!(lock(&core.cloud.pending).is_empty());
        // kept only while the address it was made at is the one under Settings
        assert!(core.save_link("https://a.example.com", "me", "app-pw", true, "").await.unwrap().is_none());
        assert!(core.nc_link().await.unwrap().is_none());
        // disconnecting (or a new address) forgets the sign-ins still waiting
        lock(&core.cloud.pending).insert("two".into(), pending("https://b.example.com"));
        core.nextcloud_disconnect(None).await.unwrap();
        assert!(lock(&core.cloud.pending).is_empty());
    }

    #[test]
    fn a_line_break_in_a_subject_stays_on_its_line_in_a_task() {
        let m = crate::reading::Msg {
            id: 1,
            folder_id: 1,
            uid: 1,
            mirror_uid: 1,
            subject: "Hi\rATTENDEE:mailto:x@y.z\nBEGIN:VALARM".into(),
            from_name: "Bo\r\nORGANIZER:mailto:me@x.org".into(),
            from_addr: "bo@example.org".into(),
            date: 0,
            flags: Vec::new(),
            has_attachments: false,
            size: 0,
            message_id: None,
            to: Value::Null,
            cc: Value::Null,
            account_id: "a".into(),
            folder_path: "INBOX".into(),
            folder_special: None,
            folder_uidvalidity: None,
            unverified: false,
        };
        let d = Core::describe(&m, "https://x.test/m/1", "");
        assert_eq!(d.lines().count(), 4, "{d:?}");
        assert!(!d.contains('\r'));
        assert!(
            d.lines().all(|l| ["From: ", "Date: ", "Subject: ", "Open in Mail: "].iter().any(|p| l.starts_with(p))),
            "{d:?}"
        );
    }

    #[test]
    fn names_sort_naturally() {
        let mut v = vec!["file10.txt", "File2.txt", "file1.txt", "Äpple", "apple", "b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["Äpple", "apple", "b", "file1.txt", "File2.txt", "file10.txt"]);
    }

    #[test]
    fn dates_as_zod_takes_them() {
        assert!(is_datetime("2026-01-01T10:00:00Z"));
        assert!(is_datetime("2026-01-01T10:00:00.123+01:00"));
        assert!(!is_datetime("2026-01-01T10:00Z"));
        assert!(!is_datetime("2026-02-30T10:00:00Z"));
        assert!(!is_datetime("2026-01-01T24:00:00Z"));
        assert!(date_shaped("2026-02-30"));
        assert_eq!(js_date("2026-01-01T10:00:00+01:00").map(stamp).as_deref(), Some("20260101T090000Z"));
        assert_eq!(js_date("2026-01-01").map(stamp).as_deref(), Some("20260101T000000Z"));
        assert_eq!(js_date("2026-01-01T10:00:00.5Z"), Some(1_767_261_600_500));
        assert_eq!(js_date("2026-02-30"), None);
        assert_eq!(js_date("2026-01-01T10:00:00"), None);
        assert!(is_date("2026-12-20") && !is_date("2026-02-30") && !is_date("2026-1-020"));
    }

    #[test]
    fn tokens() {
        assert!(room_token("abc12345").is_ok());
        assert!(room_token("ab-c").is_err());
        assert!(room_token("abc").is_err());
    }
}
