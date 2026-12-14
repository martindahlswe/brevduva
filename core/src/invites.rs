//! Calendar invitations that arrive by mail (NCMail's calendar/auto.ts and caldav.ts). New mail that may hold one is
//! queued (invite_queue) and the invitation put into a calendar as a tentative entry, with the answer left open, so the
//! calendar offers Accept / Tentative / Decline. The calendar is the one chosen for the mail account; with none chosen,
//! the first of your own calendars that can be written to (default_calendar). Your answer in the calendar is carried
//! back to the mail: the first marks it read and moves it from the inbox to Trash (Archive without a Trash).
//!
//! An older kind of link (from NCMail) names a Nextcloud server, user and password of its own instead of a calendar
//! connected under Calendars and contacts; those keep working until another calendar is chosen.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

use crate::compose::In;
use crate::contacts::{Col, dav_refused, refuse};
use crate::dav::client::{self, Creds, DavError, Request};
use crate::dav::events;
use crate::dav::invite::{self, Addr, ics, tnef::MailPeople};
use crate::mail::imap::Session;
use crate::mail::invite as mail_invite;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Event, Refusal, store};

/// Invitations are small; a bigger message is not downloaded just to look for one (it can still be added by hand).
const INVITE_MAX_BYTES: i64 = 10 * 1024 * 1024;
/// About half a day of trying with the usual waits; the message stays, with its Add to calendar button.
const MAX_ATTEMPTS: i64 = 12;
/// Folders whose new mail is not looked at: what you sent or are writing, mail you did not want, Gmail's All Mail.
const SKIP_FOLDERS: [&str; 5] = ["\\Sent", "\\Drafts", "\\Junk", "\\Trash", "\\All"];
const DAY_MS: i64 = 86_400_000;
const NO_CALENDAR: &str = "Choose a calendar for invitations first under Settings > Calendars and contacts > Invitations.";
const NO_NEXTCLOUD: &str = "Connect your Nextcloud first under Settings > Nextcloud.";

/// How long the first retry waits; each further one twice as long, at most an hour.
fn retry_ms() -> i64 {
    std::env::var("BREVDUVA_INVITE_RETRY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000)
}

pub(crate) fn poll_ms() -> u64 {
    std::env::var("BREVDUVA_CALENDAR_POLL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000)
}

pub(crate) fn retry_every_ms() -> u64 {
    retry_ms().clamp(1, 60_000) as u64
}

/// Where a mail account's invitations go.
#[derive(Debug, Clone)]
struct Link {
    account_id: String,
    calendar_url: String,
    calendar_name: String,
    auto_import: bool,
    collection_id: Option<String>,
    is_default: bool,
    base_url: String,
    creds: Creds,
    use_connection: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

fn skipped(reason: impl Into<String>, uid: Option<&str>) -> ImportResult {
    ImportResult { action: "skipped", reason: Some(reason.into()), uid: uid.map(str::to_string) }
}

struct ImportRow {
    uid: String,
    /// "" for the whole event, else the occurrences it was for ([`occurrence_key`]).
    recurrence_id: String,
    href: String,
    answer: String,
    message_id: Option<i64>,
}

/// JS encodeURIComponent.
fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Credentials go only to the server they belong to: an address recorded for another server isn't contacted.
fn same_origin(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// A Nextcloud address as typed, without what follows its DAV root.
fn normalize_base(u: &str) -> Result<String, Error> {
    let url = Url::parse(u.trim()).map_err(|_| refuse(Refusal::BadInput, "That is not a valid address. Use something like https://cloud.example.com"))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(refuse(Refusal::BadInput, "The address must start with http:// or https://"));
    }
    let s = url.to_string();
    let s = s.trim_end_matches('/');
    Ok(match s.find("/remote.php/dav") {
        Some(i) => s[..i].to_string(),
        None => s.to_string(),
    })
}

fn home_url(base: &str, username: &str) -> Result<String, Error> {
    Ok(format!("{}/remote.php/dav/calendars/{}/", normalize_base(base)?, encode_component(username)))
}

/// The calendars that can hold `component` (VEVENT: events, VTODO: tasks) of a Nextcloud user.
pub(crate) async fn discover_calendars(base: &str, c: &Creds, component: &str) -> Result<Vec<(String, String)>, Error> {
    let home = home_url(base, &c.username)?;
    let mut req = Request::new("PROPFIND");
    req.headers = vec![("depth", "1".into()), ("content-type", "application/xml".into())];
    req.body = Some(r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:displayname/><d:resourcetype/><c:supported-calendar-component-set/></d:prop></d:propfind>"#.into());
    let r = client::request(c, &home, req).await.map_err(dav_refused)?;
    if r.status == 404 {
        return Err(refuse(Refusal::BadInput, "No calendars found for that user. Check the address and user name."));
    }
    if r.status >= 300 {
        return Err(Error::Refused(Refusal::Unavailable, format!("The calendar server answered {}", r.status)));
    }
    let mut out = Vec::new();
    for x in client::multistatus(&r.body) {
        let Some(rt) = x.prop("resourcetype") else { continue };
        if !rt.children.iter().any(|c| c.name == "calendar") {
            continue;
        }
        let comps: Vec<&str> = x.prop("supported-calendar-component-set").map(|p| p.children.iter().filter(|c| c.name == "comp").map(|c| c.attr_name.as_str()).collect()).unwrap_or_default();
        if !comps.is_empty() && !comps.contains(&component) {
            continue;
        }
        // a calendar the answer places on another server is left out: the password would go along to it
        let Some(url) = client::same_origin(&x.href, &home) else { continue };
        let name = x.prop("displayname").map(|p| p.text.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Calendar".into());
        out.push((url, name));
    }
    Ok(out)
}

/// A calendar object with its ETag (empty when the server sends none).
async fn get_tagged(c: &Creds, url: &str) -> Result<Option<(String, String)>, DavError> {
    let mut req = Request::new("GET");
    req.max_bytes = 4 * 1024 * 1024;
    let r = client::request(c, url, req).await?;
    if r.status == 404 {
        return Ok(None);
    }
    if !r.ok() {
        return Err(client::fail(502, format!("The calendar server answered {}", r.status)));
    }
    Ok(Some((r.body, r.etag.unwrap_or_default())))
}

#[derive(PartialEq)]
pub(crate) enum Put {
    Ok,
    Exists,
    Changed,
}

/// Creates (only if absent) or replaces (only if still the version read, when its ETag is known) a calendar object.
pub(crate) async fn put_ics(c: &Creds, url: &str, ics: &str, create: bool, etag: &str) -> Result<Put, DavError> {
    let mut req = Request::new("PUT");
    req.headers.push(("content-type", "text/calendar; charset=utf-8".into()));
    if create {
        req.headers.push(("if-none-match", "*".into()));
    } else if !etag.is_empty() {
        req.headers.push(("if-match", etag.into()));
    }
    req.body = Some(ics.into());
    let r = client::request(c, url, req).await?;
    if r.status == 412 {
        return Ok(if create { Put::Exists } else { Put::Changed });
    }
    if !r.ok() {
        let mut text = String::new();
        let mut in_tag = false;
        for ch in r.body.chars() {
            match ch {
                '<' => in_tag = true,
                '>' if in_tag => {
                    in_tag = false;
                    text.push(' ');
                }
                _ if !in_tag => text.push(ch),
                _ => {}
            }
        }
        let text: String = text.trim().chars().take(200).collect();
        return Err(client::fail(502, format!("The calendar server refused the event ({}): {text}", r.status)));
    }
    Ok(Put::Ok)
}

/// The occurrences an invitation is for, as kept in calendar_imports.recurrence_id: "" for the whole event (when any of
/// its events has no RECURRENCE-ID), else their RECURRENCE-IDs as written, sorted, comma-separated.
fn occurrence_key(events: &[ics::IcsEvent]) -> String {
    if events.is_empty() || events.iter().any(|e| e.recurrence_id.is_empty()) {
        return String::new();
    }
    let mut ids: Vec<&str> = events.iter().map(|e| e.recurrence_id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.join(",")
}

/// A CalDAV calendar-query for the objects with this UID (RFC 4791 §7.8.5). text-match finds it anywhere in the UID,
/// so the answer is checked for the whole UID.
fn uid_query(uid: &str) -> String {
    let uid = uid.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:prop-filter name="UID"><c:text-match collation="i;octet">{uid}</c:text-match></c:prop-filter></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
    )
}

/// The object in a calendar-query answer whose UID is this one, if any: its address (only inside the calendar).
fn uid_in_answer(body: &str, answered_from: &str, calendar: &str, uid: &str) -> Option<String> {
    let inside = if calendar.ends_with('/') { calendar.to_string() } else { format!("{calendar}/") };
    let inside = Url::parse(&inside).ok()?.to_string();
    client::multistatus(body).into_iter().find_map(|x| {
        let url = client::same_origin(&x.href, answered_from)?;
        let data = x.prop("calendar-data").map(|p| p.text.as_str()).unwrap_or_default();
        (url.starts_with(&inside) && url != inside && events::uid_of(data).is_ok_and(|u| u == uid)).then_some(url)
    })
}

/// The invitations in a message's source (iCalendar, vCalendar 1.0 or Outlook's winmail.dat), each as iCalendar, with
/// who sent it and whether the receiving server (one of the `trusted` authserv-ids) proved that.
fn read_message(raw: &[u8], trusted: &[String]) -> (Vec<String>, String, bool) {
    let parsed = mail_parser::MessageParser::default().parse(raw);
    let list = |a: Option<mail_parser::AddressList<'_>>| -> Vec<Addr> {
        a.map(|l| l.mailboxes().filter_map(|m| m.address().filter(|e| !e.is_empty()).map(|e| Addr { email: e.to_string(), name: m.name().unwrap_or_default().to_string() })).collect())
            .unwrap_or_default()
    };
    let people = match &parsed {
        Some(m) => MailPeople { from: list(m.from()).into_iter().next(), to: list(m.to()), cc: list(m.cc()) },
        None => MailPeople { from: None, to: Vec::new(), cc: Vec::new() },
    };
    let sender = people.from.as_ref().map(|a| a.email.clone()).unwrap_or_default();
    let h = crate::mail::body::parse(raw).headers;
    let mut auth = crate::mail::auth::parse_auth(&h.auth_results, h.received_spf.as_deref(), trusted);
    auth.several_from = h.from_count > 1;
    let domain = sender.split('@').nth(1).unwrap_or_default().to_string();
    let verified = crate::mail::auth::sender_authenticated(&auth, &domain);
    let mut out = Vec::new();
    for a in crate::mail::body::attachments(raw, None).unwrap_or_default() {
        if mail_invite::is_calendar_part(&a.content_type, &a.filename) {
            let text = String::from_utf8_lossy(&a.content).into_owned();
            let ics = if invite::vcal::is_vcalendar1(&text) { invite::vcal::from_vcalendar(&text, people.from.as_ref()) } else { text };
            if !ics.is_empty() {
                out.push(ics);
            }
        } else if mail_invite::is_tnef_part(&a.content_type, &a.filename)
            // not a TNEF stream that can be read: no invitation in it
            && let Ok(ics) = invite::tnef::tnef_to_ics(&a.content, &people)
            && !ics.is_empty()
        {
            out.push(ics);
        }
    }
    (out, sender, verified)
}

/// A failure that trying again won't fix (the message is gone, too big, or the server said no for good).
fn permanent(e: &Error) -> bool {
    matches!(e, Error::Invalid(_) | Error::Refused(Refusal::BadInput | Refusal::NotFound | Refusal::Conflict | Refusal::Forbidden | Refusal::TooLarge | Refusal::Gone, _))
}

fn answer_word(partstat: Option<&str>) -> &'static str {
    match partstat {
        Some("ACCEPTED") => "accepted",
        Some("DECLINED") => "declined",
        Some("TENTATIVE") => "tentative",
        _ => "",
    }
}

impl Core {
    /// The calendar invitations go to when none is chosen: one of your own that is shown and can be written to. A
    /// calendar someone shared with you comes last (Nextcloud names those "…_shared_by_<owner>"), Nextcloud's default
    /// calendar ("personal") first.
    async fn default_calendar(&self) -> Result<Option<String>, Error> {
        self.read(|c| {
            c.query_row(
                "select c.id from dav_collections c join dav_accounts a on a.id = c.dav_account_id
                 where c.kind = 'calendar' and c.enabled and not c.read_only and (c.components = '' or instr(c.components, 'VEVENT') > 0)
                 order by (c.url like '%\\_shared\\_by\\_%' escape '\\'), (rtrim(c.url, '/') like '%/personal') desc, a.use_nextcloud desc,
                   a.created_at, lower(c.name) limit 1",
                [],
                |r| r.get(0),
            )
            .optional()
        })
        .await
    }

    /// A calendar from Calendars and contacts, signed in with its connection (None when there's nothing to sign in with).
    async fn collection_link(&self, account_id: &str, collection_id: &str, auto_import: bool, is_default: bool) -> Result<Option<Link>, Error> {
        let col: Col = match self.collection(collection_id, Some("calendar")).await {
            Ok(c) => c,
            Err(Error::Refused(Refusal::NotFound, _)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let Ok(creds) = self.dav_creds(&col.account).await else { return Ok(None) };
        Ok(Some(Link {
            account_id: account_id.into(),
            calendar_url: col.url,
            calendar_name: col.name,
            auto_import,
            collection_id: Some(col.id),
            is_default,
            base_url: col.account.base_url,
            creds,
            use_connection: false,
        }))
    }

    async fn account_exists(&self, id: &str) -> Result<bool, Error> {
        let i = id.to_string();
        self.read(move |c| c.query_row("select exists (select 1 from accounts where id = ?1)", [i], |r| r.get(0))).await
    }

    async fn get_link(&self, account_id: &str) -> Result<Option<Link>, Error> {
        let a = account_id.to_string();
        type Row = (Option<String>, bool, String, String, bool, String, String, Option<String>);
        let row: Option<Row> = self
            .read(move |c| {
                c.query_row(
                    "select collection_id, auto_import, calendar_href, calendar_name, use_connection, base_url, username, password_enc
                     from calendar_links where account_id = ?1",
                    [a],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
                )
                .optional()
            })
            .await?;
        let Some((collection, auto_import, href, name, use_connection, base_url, username, password_enc)) = row else {
            if !self.account_exists(account_id).await? {
                return Ok(None);
            }
            return match self.default_calendar().await? {
                Some(d) => self.collection_link(account_id, &d, true, true).await,
                None => Ok(None),
            };
        };
        if let Some(c) = collection {
            return self.collection_link(account_id, &c, auto_import, false).await;
        }
        // the Nextcloud connection, looked up now: its address is always the one under Settings
        if use_connection {
            let Some(nl) = self.nc_link().await? else { return Ok(None) };
            // a calendar chosen on a Nextcloud connected before is not given this connection's password
            if !same_origin(&href, &nl.base) {
                return Ok(None);
            }
            return Ok(Some(Link {
                account_id: account_id.into(),
                calendar_url: href,
                calendar_name: name,
                auto_import,
                collection_id: None,
                is_default: false,
                base_url: nl.base,
                creds: Creds { username: nl.username, password: nl.password },
                use_connection: true,
            }));
        }
        // the saved password goes only to the server it was entered for
        if !same_origin(&href, &base_url) {
            return Ok(None);
        }
        let password = match password_enc {
            Some(p) => self.secrets.open(&p)?,
            None => String::new(),
        };
        Ok(Some(Link {
            account_id: account_id.into(),
            calendar_url: href,
            calendar_name: name,
            auto_import,
            collection_id: None,
            is_default: false,
            base_url,
            creds: Creds { username, password },
            use_connection: false,
        }))
    }

    /// The account's sender addresses, and your email address in Nextcloud (an invitation may be sent to that one).
    async fn my_emails(&self, account_id: &str) -> Result<Vec<String>, Error> {
        let a = account_id.to_string();
        let all: Vec<String> = self.read(move |c| c.prepare("select email from identities where account_id = ?1 and email <> ''")?.query_map([a], |r| r.get(0))?.collect()).await?;
        let nc = if self.account_exists(account_id).await? { self.nc_email().await } else { String::new() };
        let mut out: Vec<String> = Vec::new();
        for e in all.into_iter().map(|e| e.to_lowercase()).chain(Some(nc).filter(|n| !n.is_empty())) {
            if !out.contains(&e) {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// Where the calendar keeps an object with this UID, if it has one: its copy here is looked at first (a calendar from
    /// Calendars and contacts, as the .ics import does), then the server is asked. None also when the server can't say.
    async fn href_of_uid(&self, link: &Link, uid: &str) -> Result<Option<String>, Error> {
        if let Some(cid) = link.collection_id.clone() {
            let rows: Vec<(String, Vec<u8>)> = self.read(move |c| c.prepare("select url, sealed from dav_objects where collection_id = ?1")?.query_map([cid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()).await?;
            for (url, sealed) in rows {
                if let Ok(b) = self.secrets.open_for("dav", &sealed, &url)
                    && events::uid_of(&String::from_utf8_lossy(&b)).is_ok_and(|u| u == uid)
                {
                    return Ok(Some(url));
                }
            }
        }
        let mut req = Request::new("REPORT");
        req.headers = vec![("depth", "1".into()), ("content-type", "application/xml; charset=utf-8".into())];
        req.body = Some(uid_query(uid));
        req.max_bytes = 4 * 1024 * 1024;
        match client::request(&link.creds, &link.calendar_url, req).await {
            Ok(r) if r.status == 207 => Ok(uid_in_answer(&r.body, &r.url, &link.calendar_url, uid)),
            _ => Ok(None),
        }
    }

    /// Puts one invitation (a whole .ics) into the calendar. `force` is for the manual button: it also re-adds what you
    /// deleted and accepts changes from anyone. Automatic changes to an event already in the calendar are only applied
    /// when they come from its organizer, proven by the receiving server (RFC 5546).
    #[allow(clippy::too_many_arguments)]
    async fn import_ics(&self, link: &Link, text: &str, mine: &[String], message_id: Option<i64>, force: bool, sender: &str, verified: bool) -> Result<ImportResult, Error> {
        let parsed = ics::parse_ics(text);
        let method = if parsed.method.is_empty() { "PUBLISH".to_string() } else { parsed.method.clone() };
        let Some(ev) = parsed.events.first() else { return Ok(skipped("no event", None)) };
        let uid = Some(ev.uid.as_str());
        let org_of = |e: &ics::IcsEvent| e.organizer.as_ref().map(|o| o.email.clone()).unwrap_or_default();
        if parsed.events.iter().any(|e| e.uid != ev.uid || org_of(e) != org_of(ev)) {
            return Ok(skipped("the invitation mixes different events", uid));
        }
        if !["REQUEST", "PUBLISH", "CANCEL"].contains(&method.as_str()) {
            return Ok(skipped(format!("{} messages are not added", method.to_lowercase()), uid));
        }
        if ev.organizer.as_ref().is_some_and(|o| mine.contains(&o.email)) {
            return Ok(skipped("you organized this", uid));
        }
        let cancel = method == "CANCEL";
        let seq = parsed.events.iter().map(|e| e.sequence).fold(0, i64::max).min(1_000_000);
        // only some occurrences of a series (RECURRENCE-ID): put into the stored series, not in its place
        let rid = occurrence_key(&parsed.events);
        let base = if link.calendar_url.ends_with('/') { link.calendar_url.clone() } else { format!("{}/", link.calendar_url) };
        let named = Url::parse(&base)
            .and_then(|b| b.join(&format!("{}.ics", encode_component(&ev.uid))))
            .map_err(|_| refuse(Refusal::BadInput, "The calendar's address is not valid."))?
            .to_string();
        let (acc, u, r) = (link.account_id.clone(), ev.uid.clone(), rid.clone());
        // what was put in before: for this occurrence (or the series), and for the event at all
        let (prior, any_prior): (Option<i64>, bool) = self
            .read(move |c| {
                let p = c.query_row("select sequence from calendar_imports where account_id = ?1 and uid = ?2 and recurrence_id = ?3", params![acc, u, r], |r| r.get(0)).optional()?;
                let any = c.query_row("select exists (select 1 from calendar_imports where account_id = ?1 and uid = ?2)", params![acc, u], |r| r.get(0))?;
                Ok((p, any))
            })
            .await?;
        if !force && prior.is_some_and(|p| if cancel { seq < p } else { seq <= p }) {
            return Ok(skipped("already added", uid));
        }
        let removed = if rid.is_empty() { prior.is_some() } else { any_prior };
        // the calendar may keep this UID under another name (another app or the server put it there): that one is
        // updated, as a calendar holds one object per UID (RFC 4791 §5.3.2.1)
        let mut url = named.clone();
        let mut tagged = get_tagged(&link.creds, &url).await.map_err(dav_refused)?;
        if tagged.is_none()
            && let Some(other) = self.href_of_uid(link, &ev.uid).await?
            && other != named
        {
            tagged = get_tagged(&link.creds, &other).await.map_err(dav_refused)?;
            if tagged.is_some() {
                url = other;
            }
        }
        if tagged.is_none() && removed && !force {
            return Ok(skipped("you removed it from your calendar", uid));
        }
        if tagged.is_none() && cancel {
            return Ok(skipped("cancelled, and it was never in your calendar", uid));
        }
        let keep = tagged.as_ref().map(|(existing, _)| if rid.is_empty() { ics::my_answer(existing, mine) } else { ics::my_answer_for(existing, mine, &ev.recurrence_id) });
        if let (Some((existing, _)), Some((_, kept_seq)), false) = (&tagged, &keep, force) {
            let org = ics::parse_ics(existing).events.first().map(org_of).unwrap_or_default();
            // the From address alone proves nothing (anyone can write it): the receiving server must have confirmed it
            if org.is_empty() || org_of(ev) != org || sender.to_lowercase() != org || !verified {
                return Ok(skipped("not sent by the organizer; use Add to calendar to apply it", uid));
            }
            // single occurrences: compared each with its own stored version when they are merged
            if rid.is_empty() && if cancel { *kept_seq > seq } else { *kept_seq >= seq } {
                return Ok(skipped("your calendar already has this version", uid));
            }
        }
        let obj = ics::to_calendar_object(text, mine, cancel, keep.as_ref().map(|k| &k.0));
        let obj = match &tagged {
            // a single occurrence that is no newer than what is stored: nothing to merge
            Some((existing, _)) if !rid.is_empty() => match events::merge_occurrences(existing, &obj, cancel, force).map_err(crate::calendar::ical_refused)? {
                Some(o) => o,
                None => return Ok(skipped("your calendar already has this version", uid)),
            },
            // without the series an occurrence is stored on its own, as someone invited to just that one has it
            _ => obj,
        };
        let etag = tagged.as_ref().map(|t| t.1.clone()).unwrap_or_default();
        match put_ics(&link.creds, &url, &obj, tagged.is_none(), &etag).await.map_err(dav_refused)? {
            Put::Exists => return Ok(skipped("already in your calendar", uid)),
            Put::Changed => return Ok(skipped("the calendar entry changed meanwhile", uid)),
            Put::Ok => {}
        }
        let (acc, u, href, now, cid) = (link.account_id.clone(), ev.uid.clone(), url.clone(), store::now_ms(), link.collection_id.clone());
        let status = if cancel { "cancelled" } else { "tentative" };
        self.read(move |c| {
            // a calendar from Calendars and contacts: its copy is read again before it's shown next
            if let Some(cid) = cid {
                c.execute("update dav_collections set calendar_synced_at = null where id = ?1", [cid])?;
            }
            c.execute(
                "insert into calendar_imports (account_id, uid, recurrence_id, sequence, href, status, message_id, imported_at) values (?1, ?2, ?8, ?3, ?4, ?5, ?6, ?7)
                 on conflict (account_id, uid, recurrence_id) do update set sequence = excluded.sequence, href = excluded.href, status = excluded.status,
                   imported_at = excluded.imported_at, message_id = excluded.message_id,
                   answer = case when calendar_imports.answer = 'removed' then '' else calendar_imports.answer end",
                params![acc, u, seq, href, status, message_id, now, rid],
            )
        })
        .await?;
        let action = if cancel {
            "cancelled"
        } else if tagged.is_some() {
            "updated"
        } else {
            "added"
        };
        Ok(ImportResult { action, reason: None, uid: Some(ev.uid.clone()) })
    }

    async fn import_message(&self, link: &Link, raw: &[u8], message_id: Option<i64>, force: bool) -> Result<Vec<ImportResult>, Error> {
        let mine = self.my_emails(&link.account_id).await?;
        let trusted = self.trusted_authserv_ids(&link.account_id).await?;
        let (parts, sender, verified) = read_message(raw, &trusted);
        let mut out = Vec::new();
        for t in parts {
            out.push(self.import_ics(link, &t, &mine, message_id, force, &sender, verified).await?);
        }
        Ok(out)
    }

    /// Looks at the calendar's copy of an event to see how you answered. The first answer marks the invitation read;
    /// any answer also moves it from the inbox to Trash, as Outlook does (Archive where there is no Trash).
    async fn sync_answer(&self, link: &Link, row: &ImportRow, mine: &[String]) -> Result<String, Error> {
        if !same_origin(&row.href, &link.calendar_url) {
            return Ok(row.answer.clone());
        }
        let obj = get_tagged(&link.creds, &row.href).await.map_err(dav_refused)?;
        let answer = match &obj {
            None => "removed".to_string(),
            Some((ics_text, _)) => {
                let rid = row.recurrence_id.split(',').next().unwrap_or_default();
                answer_word(ics::my_answer_for(ics_text, mine, rid).0.partstat.as_deref()).to_string()
            }
        };
        if answer == row.answer {
            return Ok(answer);
        }
        let (acc, uid, rid, a) = (link.account_id.clone(), row.uid.clone(), row.recurrence_id.clone(), answer.clone());
        self.read(move |c| c.execute("update calendar_imports set answer = ?4 where account_id = ?1 and uid = ?2 and recurrence_id = ?3", params![acc, uid, rid, a])).await?;
        if let Some(mid) = row.message_id
            && !answer.is_empty()
            && answer != "removed"
        {
            let m: Option<AnsweredMail> = self
                .read(move |c| {
                    c.query_row(
                        "select m.id, f.special_use, (select id from folders where account_id = f.account_id and special_use = '\\Trash' limit 1),
                           (select id from folders where account_id = f.account_id and special_use = '\\Archive' limit 1) from messages m
                         join folders f on f.id = m.folder_id where m.id = ?1",
                        [mid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()
                })
                .await?;
            if let Some((id, special, trash, archive)) = m {
                let _ = self.bulk(json!({ "action": "read", "messageIds": [id.to_string()] })).await;
                // answered, so out of the inbox, as Outlook does: into Trash (Archive where there is no Trash; never
                // deleted for good), whether accepted, tentative or declined, here or in the calendar
                if let (Some(to), Some("\\Inbox")) = (answered_to(trash, archive), special.as_deref()) {
                    let _ = self.bulk(json!({ "action": "move", "messageIds": [id.to_string()], "targetFolderId": to.to_string() })).await;
                }
            }
            self.publish(Event::Sync { account_id: link.account_id.clone(), folder_id: None });
        }
        Ok(answer)
    }

    /// Invitations imported before the data move find their message again, by where it was on the server (the folder,
    /// unless its UIDVALIDITY changed, and the UID) or its Message-ID, once the sync has mirrored it. After 45 days
    /// nothing looks at them any more.
    pub(crate) async fn rematch_moved_imports(&self) -> Result<(), Error> {
        let old = store::now_ms() - 45 * DAY_MS;
        self.read(move |c| {
            let any: bool = c.query_row("select exists (select 1 from moved_imports)", [], |r| r.get(0))?;
            if !any {
                return Ok(());
            }
            c.execute(
                "update calendar_imports set message_id = coalesce(
                   (select m.id from moved_imports x join folders f on f.account_id = x.account_id and f.path = x.folder_path
                      and (x.uidvalidity is null or f.uidvalidity = x.uidvalidity)
                    join messages m on m.folder_id = f.id and m.uid = x.msg_uid
                    where x.account_id = calendar_imports.account_id and x.uid = calendar_imports.uid and x.recurrence_id = calendar_imports.recurrence_id),
                   (select m.id from moved_imports x join folders f on f.account_id = x.account_id join messages m on m.folder_id = f.id
                    where x.account_id = calendar_imports.account_id and x.uid = calendar_imports.uid and x.recurrence_id = calendar_imports.recurrence_id
                      and x.header is not null and m.message_id = x.header and m.uid >= 0
                    order by m.id limit 1))
                 where message_id is null
                   and exists (select 1 from moved_imports x where x.account_id = calendar_imports.account_id and x.uid = calendar_imports.uid
                                 and x.recurrence_id = calendar_imports.recurrence_id)",
                [],
            )?;
            c.execute(
                "delete from moved_imports where exists (select 1 from calendar_imports i where i.account_id = moved_imports.account_id
                   and i.uid = moved_imports.uid and i.recurrence_id = moved_imports.recurrence_id and (i.message_id is not null or i.imported_at < ?1))
                 or not exists (select 1 from calendar_imports i where i.account_id = moved_imports.account_id and i.uid = moved_imports.uid
                   and i.recurrence_id = moved_imports.recurrence_id)",
                [old],
            )?;
            Ok::<_, store::rusqlite::Error>(())
        })
        .await?;
        Ok(())
    }

    /// Checks every recent invitation put in a calendar for your answer. Run regularly and on demand.
    pub async fn poll_answers(&self, account_id: Option<&str>) -> Result<(), Error> {
        self.rematch_moved_imports().await?;
        let (a, since) = (account_id.map(str::to_string), store::now_ms() - 45 * DAY_MS);
        let rows: Vec<(String, ImportRow)> = self
            .read(move |c| {
                c.prepare(
                    "select account_id, uid, href, answer, message_id, recurrence_id from calendar_imports
                     where status = 'tentative' and answer <> 'removed' and imported_at > ?1 and (?2 is null or account_id = ?2)
                     order by imported_at desc limit 200",
                )?
                .query_map(params![since, a], |r| Ok((r.get(0)?, ImportRow { uid: r.get(1)?, recurrence_id: r.get(5)?, href: r.get(2)?, answer: r.get(3)?, message_id: r.get(4)? })))?
                .collect()
            })
            .await?;
        let mut by_account: Vec<(String, Vec<ImportRow>)> = Vec::new();
        for (acc, r) in rows {
            match by_account.iter_mut().find(|(a, _)| *a == acc) {
                Some((_, list)) => list.push(r),
                None => by_account.push((acc, vec![r])),
            }
        }
        // a few accounts at a time, each on its own, so one slow calendar server only delays its own account
        let mut first_failure = None;
        for chunk in by_account.chunks(4) {
            let mut tasks = Vec::new();
            for (acc, list) in chunk {
                let core = self.clone();
                let (acc, list) = (acc.clone(), list.iter().map(|r| ImportRow { uid: r.uid.clone(), recurrence_id: r.recurrence_id.clone(), href: r.href.clone(), answer: r.answer.clone(), message_id: r.message_id }).collect::<Vec<_>>());
                tasks.push(tokio::spawn(async move {
                    let Some(link) = core.get_link(&acc).await? else { return Ok::<(), Error>(()) };
                    let mine = core.my_emails(&acc).await?;
                    for r in &list {
                        if let Err(e) = core.sync_answer(&link, r, &mine).await {
                            crate::note!("calendar answer check failed: {e}");
                            break;
                        }
                    }
                    Ok(())
                }));
            }
            for t in tasks {
                if let Ok(Err(e)) = t.await
                    && first_failure.is_none()
                {
                    first_failure = Some(e);
                }
            }
        }
        first_failure.map_or(Ok(()), Err)
    }

    /// New mail that may hold an invitation, in one of the account's own folders but those in [`SKIP_FOLDERS`] (a
    /// server-side filter may file an invitation anywhere), from the last two weeks: queued and added from there.
    pub(crate) fn queue_invites(&self, account_id: &str, folder_id: i64, uids: Vec<u32>) {
        if uids.is_empty() {
            return;
        }
        let (core, acc) = (self.clone(), account_id.to_string());
        tokio::spawn(async move {
            let run = async {
                let Some(link) = core.get_link(&acc).await? else { return Ok(()) };
                if !link.auto_import {
                    return Ok(());
                }
                let f: Option<(Option<String>, String)> =
                    core.read(move |c| c.query_row("select special_use, namespace from folders where id = ?1", [folder_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()).await?;
                let Some((special, namespace)) = f else { return Ok(()) };
                if namespace != "personal" || special.as_deref().is_some_and(|s| SKIP_FOLDERS.contains(&s)) {
                    return Ok(());
                }
                let (a, now) = (acc.clone(), store::now_ms());
                let list = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
                let added = core
                    .read(move |c| {
                        c.execute(
                            &format!(
                                "insert into invite_queue (message_id, account_id, attempts, next_at, last_error, created_at)
                                 select id, ?2, 0, ?3, '', ?3 from messages where folder_id = ?1 and uid in ({list}) and date > ?4 order by date desc limit 25
                                 on conflict do nothing"
                            ),
                            params![folder_id, a, now, now - 14 * DAY_MS],
                        )
                    })
                    .await?;
                if added > 0 {
                    core.process_invites(Some(&acc)).await?;
                }
                Ok::<(), Error>(())
            };
            if let Err(e) = run.await {
                crate::note!("invitation import failed: {e}");
            }
        });
    }

    /// Adds the queued invitations that are due (of one account, or all). Each is claimed first, so two runs never take
    /// the same one.
    #[allow(clippy::type_complexity)]
    pub async fn process_invites(&self, account_id: Option<&str>) -> Result<(), Error> {
        let (a, now) = (account_id.map(str::to_string), store::now_ms());
        let claimed: Vec<(i64, String, i64)> = self
            .read(move |c| {
                c.prepare(
                    "update invite_queue set next_at = ?3
                     where message_id in (select message_id from invite_queue where next_at <= ?1 and (?2 is null or account_id = ?2) order by next_at limit 50)
                     returning message_id, account_id, attempts",
                )?
                .query_map(params![now, a, now + 600_000], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        if claimed.is_empty() {
            return Ok(());
        }
        let ids = claimed.iter().map(|c| c.0.to_string()).collect::<Vec<_>>().join(",");
        let msgs: Vec<(i64, u32, String, String, i64)> = self
            .read(move |c| {
                c.prepare(&format!("select m.id, m.uid, f.path, f.account_id, m.size from messages m join folders f on f.id = m.folder_id where m.id in ({ids})"))?
                    .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32, r.get(2)?, r.get(3)?, r.get(4)?)))?
                    .collect()
            })
            .await?;
        let attempts: HashMap<i64, i64> = claimed.iter().map(|c| (c.0, c.2)).collect();
        // by account, then folder
        let mut by_account: Vec<(String, Vec<(String, Vec<(i64, u32, i64)>)>)> = Vec::new();
        for (id, uid, path, acc, size) in msgs {
            let folders = match by_account.iter().position(|(a, _)| *a == acc) {
                Some(i) => &mut by_account[i].1,
                None => {
                    by_account.push((acc, Vec::new()));
                    &mut by_account.last_mut().expect("just pushed").1
                }
            };
            match folders.iter_mut().find(|(p, _)| *p == path) {
                Some((_, l)) => l.push((id, uid, size)),
                None => folders.push((path, vec![(id, uid, size)])),
            }
        }
        for (acc, folders) in by_account {
            let all: Vec<i64> = folders.iter().flat_map(|(_, l)| l.iter().map(|m| m.0)).collect();
            let link = match self.get_link(&acc).await {
                Ok(Some(l)) if l.auto_import => l,
                // switched off, or no calendar any more
                Ok(_) => {
                    for id in all {
                        self.invite_done(id).await?;
                    }
                    continue;
                }
                Err(e) => {
                    for id in all {
                        self.invite_failed(id, attempts[&id], &e.to_string(), false).await?;
                    }
                    continue;
                }
            };
            let mut left: Vec<i64> = all.clone();
            let opened = async {
                let (imap, _) = self.account_servers(&acc).await?;
                Session::open(&imap).await.map_err(|e| Error::Refused(Refusal::Unavailable, e.to_string()))
            }
            .await;
            let mut s = match opened {
                Ok(s) => s,
                Err(e) => {
                    for id in left {
                        self.invite_failed(id, attempts[&id], &e.to_string(), false).await?;
                    }
                    continue;
                }
            };
            let mut broke = None;
            for (path, list) in &folders {
                if let Err(e) = s.examine(path).await {
                    broke = Some(e.to_string());
                    break;
                }
                for &(id, uid, size) in list {
                    let n = attempts[&id];
                    let outcome: Result<(), Error> = async {
                        if size > INVITE_MAX_BYTES {
                            return Err(refuse(Refusal::TooLarge, "The message is too large to hold an invitation."));
                        }
                        let raw = s.fetch_raw(uid).await.map_err(|e| Error::Refused(Refusal::Unavailable, e.to_string()))?;
                        let raw = raw.ok_or_else(|| refuse(Refusal::NotFound, "The message is no longer on the mail server"))?;
                        if raw.len() as i64 > INVITE_MAX_BYTES {
                            return Err(refuse(Refusal::TooLarge, "The message is too large to hold an invitation."));
                        }
                        for r in self.import_message(&link, &raw, Some(id), false).await? {
                            if r.reason.as_deref().is_some_and(|x| x.starts_with("not sent by the organizer")) {
                                crate::note!("a calendar update was not applied automatically ({})", r.reason.unwrap_or_default());
                            }
                        }
                        Ok(())
                    }
                    .await;
                    match outcome {
                        Ok(()) => self.invite_done(id).await?,
                        Err(e) => self.invite_failed(id, n, &e.to_string(), permanent(&e)).await?,
                    }
                    left.retain(|x| *x != id);
                }
            }
            s.logout().await;
            // the mail server: every one left waits
            if let Some(e) = broke {
                for id in left {
                    self.invite_failed(id, attempts[&id], &e, false).await?;
                }
            }
        }
        Ok(())
    }

    async fn invite_done(&self, id: i64) -> Result<(), Error> {
        self.read(move |c| c.execute("delete from invite_queue where message_id = ?1", [id])).await?;
        Ok(())
    }

    async fn invite_failed(&self, id: i64, attempts: i64, error: &str, permanent: bool) -> Result<(), Error> {
        let n = attempts + 1;
        if permanent || n >= MAX_ATTEMPTS {
            crate::note!("could not add an invitation to the calendar; giving up ({error})");
            return self.invite_done(id).await;
        }
        let wait = (retry_ms().saturating_mul(1i64 << (n - 1).min(40))).min(3_600_000);
        let (next, err) = (store::now_ms() + wait, error.chars().take(500).collect::<String>());
        self.read(move |c| c.execute("update invite_queue set attempts = ?2, next_at = ?3, last_error = ?4 where message_id = ?1", params![id, n, next, err])).await?;
        Ok(())
    }

    // ---- routes ----

    /// `GET /api/accounts/:id/calendar`: where the account's invitations go.
    pub async fn invite_calendar(&self, account_id: &str) -> Result<Value, Error> {
        let l = self.get_link(account_id).await?;
        let legacy = l.as_ref().is_some_and(|l| l.collection_id.is_none());
        Ok(json!({
            "linked": l.is_some(),
            "isDefault": l.as_ref().is_some_and(|l| l.is_default),
            "collectionId": l.as_ref().and_then(|l| l.collection_id.clone()),
            "legacy": legacy,
            "baseUrl": l.as_ref().map(|l| l.base_url.clone()).unwrap_or_default(),
            "username": if legacy { l.as_ref().map(|l| l.creds.username.clone()).unwrap_or_default() } else { String::new() },
            "calendarUrl": l.as_ref().map(|l| l.calendar_url.clone()).unwrap_or_default(),
            "calendarName": l.as_ref().map(|l| l.calendar_name.clone()).unwrap_or_default(),
            "autoImport": l.as_ref().is_none_or(|l| l.auto_import),
            "suggestedUrl": self.nextcloud().await?.url,
        }))
    }

    /// `PUT /api/accounts/:id/calendar/collection`: invitations into one of the calendars under Calendars and contacts.
    pub async fn set_invite_collection(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let cid = i.string("collectionId");
        match &cid {
            None if input.is_object() => i.issue(&["collectionId"], "Required"),
            Some(c) if !store::is_id(c) => i.issue(&["collectionId"], "Invalid uuid"),
            _ => {}
        }
        let auto_import = i.bool("autoImport").unwrap_or(true);
        i.done()?;
        if !self.account_exists(account_id).await? {
            return Err(refuse(Refusal::NotFound, "Account not found"));
        }
        let col = match self.collection(&cid.unwrap_or_default(), Some("calendar")).await {
            Ok(c) => c,
            Err(Error::Refused(Refusal::NotFound, _)) => return Err(refuse(Refusal::NotFound, "That calendar was not found.")),
            Err(e) => return Err(e),
        };
        if col.read_only {
            return Err(Error::Refused(Refusal::BadInput, format!("\"{}\" is read-only, so invitations cannot be added to it.", col.name)));
        }
        let (a, now) = (account_id.to_string(), store::now_ms());
        self.read(move |c| {
            c.execute(
                "insert into calendar_links (account_id, base_url, username, password_enc, calendar_href, calendar_name, auto_import, use_connection, collection_id, created_at)
                 values (?1, ?2, '', null, ?3, ?4, ?5, 0, ?6, ?7)
                 on conflict (account_id) do update set base_url = excluded.base_url, username = '', password_enc = null, calendar_href = excluded.calendar_href,
                   calendar_name = excluded.calendar_name, auto_import = excluded.auto_import, use_connection = 0, collection_id = excluded.collection_id",
                params![a, col.account.base_url, col.url, col.name, auto_import, col.id, now],
            )?;
            // invitations put into another calendar aren't followed any more: their answers live there
            c.execute("delete from calendar_imports where account_id = ?1 and substr(href, 1, length(?2)) <> ?2", params![a, col.url])
        })
        .await?;
        Ok(json!({ "ok": true }))
    }

    /// The server, user and password an older Nextcloud link is made with.
    async fn link_creds(&self, account_id: &str, i: &mut In<'_>) -> Result<(String, Creds), Error> {
        let base = i.string("baseUrl").unwrap_or_default();
        let username = i.string("username").unwrap_or_default();
        let password = i.string("password");
        let use_connection = i.bool("useConnection");
        if use_connection == Some(true) {
            // the connection to Nextcloud (Settings > Nextcloud) already holds the credentials
            let Some(nl) = self.nc_link().await? else { return Err(refuse(Refusal::BadInput, NO_NEXTCLOUD)) };
            return Ok((nl.base, Creds { username: nl.username, password: nl.password }));
        }
        if base.is_empty() || username.is_empty() {
            return Err(refuse(Refusal::BadInput, "Enter the Nextcloud address and user name."));
        }
        let base = normalize_base(&base)?;
        let old = if self.account_exists(account_id).await? { self.get_link(account_id).await? } else { None };
        // a stored password is only reused for the server and user it was entered for
        let same = old.as_ref().is_some_and(|o| !o.use_connection && o.creds.username == username && normalize_base(&o.base_url).ok().as_deref() == Some(base.as_str()));
        let password = match password.filter(|p| !p.is_empty()) {
            Some(p) => p,
            None if same => old.map(|o| o.creds.password).unwrap_or_default(),
            None => String::new(),
        };
        if password.is_empty() {
            return Err(refuse(Refusal::BadInput, "Enter the password (an app password if you use two-factor sign-in)."));
        }
        Ok((base, Creds { username, password }))
    }

    /// `POST /api/accounts/:id/calendar/discover`: the calendars of a Nextcloud server.
    pub async fn discover_invite_calendars(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let _ = (i.string("baseUrl"), i.string("username"), i.string("password"), i.bool("useConnection"));
        if !i.issues.is_empty() {
            return Err(Error::Invalid(i.issues));
        }
        let mut i = In::new(&input);
        let (base, c) = self.link_creds(account_id, &mut i).await?;
        let found = discover_calendars(&base, &c, "VEVENT").await?;
        Ok(json!({ "calendars": found.into_iter().map(|(url, name)| json!({ "url": url, "name": name })).collect::<Vec<_>>() }))
    }

    /// `PUT /api/accounts/:id/calendar`: invitations into a calendar on a Nextcloud server (the older kind of link).
    pub async fn set_invite_calendar(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let _ = (i.string("baseUrl"), i.string("username"), i.string("password"), i.bool("useConnection"));
        let url = i.string("calendarUrl");
        match &url {
            None if input.is_object() => i.issue(&["calendarUrl"], "Required"),
            Some(u) if u.is_empty() => i.issue(&["calendarUrl"], "String must contain at least 1 character(s)"),
            _ => {}
        }
        let name = i.string("calendarName").unwrap_or_default();
        let auto_import = i.bool("autoImport").unwrap_or(true);
        if !i.issues.is_empty() {
            return Err(Error::Invalid(i.issues));
        }
        let url = url.unwrap_or_default();
        let mut i = In::new(&input);
        let (base, c) = self.link_creds(account_id, &mut i).await?;
        if !discover_calendars(&base, &c, "VEVENT").await?.iter().any(|(u, _)| *u == url) {
            return Err(refuse(Refusal::BadInput, "That calendar was not found on the server."));
        }
        let conn = input.get("useConnection") == Some(&Value::Bool(true));
        let enc = if conn { None } else { Some(self.secrets.seal(&c.password)?) };
        let (a, now) = (account_id.to_string(), store::now_ms());
        self.read(move |db| {
            db.execute(
                "insert into calendar_links (account_id, base_url, username, password_enc, calendar_href, calendar_name, auto_import, use_connection, created_at)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 on conflict (account_id) do update set base_url = excluded.base_url, username = excluded.username, password_enc = excluded.password_enc,
                   calendar_href = excluded.calendar_href, calendar_name = excluded.calendar_name, auto_import = excluded.auto_import,
                   use_connection = excluded.use_connection, collection_id = null",
                params![a, base, c.username, enc, url, name, auto_import, conn, now],
            )?;
            db.execute("delete from calendar_imports where account_id = ?1 and substr(href, 1, length(?2)) <> ?2", params![a, url])
        })
        .await?;
        Ok(json!({ "ok": true }))
    }

    /// `DELETE /api/accounts/:id/calendar`: stop adding invitations by themselves. The calendar stays (Add to calendar
    /// still uses it); with none chosen, the default one is written down, switched off, so it doesn't start again.
    pub async fn stop_invite_import(&self, account_id: &str) -> Result<(), Error> {
        if !self.account_exists(account_id).await? {
            return Err(refuse(Refusal::NotFound, "Account not found"));
        }
        let a = account_id.to_string();
        let changed = self.read(move |c| c.execute("update calendar_links set auto_import = 0 where account_id = ?1", [a])).await?;
        if changed == 0
            && let Some(d) = self.default_calendar().await?
        {
            let (a, now) = (account_id.to_string(), store::now_ms());
            self.read(move |c| {
                c.execute(
                    "insert into calendar_links (account_id, base_url, username, password_enc, calendar_href, calendar_name, auto_import, use_connection, collection_id, created_at)
                     select ?1, a.base_url, '', null, c.url, c.name, 0, 0, c.id, ?3 from dav_collections c join dav_accounts a on a.id = c.dav_account_id where c.id = ?2
                     on conflict (account_id) do update set auto_import = 0",
                    params![a, d, now],
                )
            })
            .await?;
        }
        let a = account_id.to_string();
        self.read(move |c| c.execute("delete from invite_queue where account_id = ?1", [a])).await?;
        Ok(())
    }

    /// `POST /api/accounts/:id/calendar/sync`.
    pub async fn sync_invite_answers(&self, account_id: &str) -> Result<Value, Error> {
        self.poll_answers(Some(account_id)).await?;
        Ok(json!({ "ok": true }))
    }

    /// The first invitation in a message, with the message's source.
    async fn invite_of(&self, id: &str) -> Result<(crate::reading::Msg, Vec<u8>, Vec<String>), Error> {
        let m = self.load_message(id).await?;
        let raw = self.fetch_raw(&m).await?;
        let (parts, _, _) = read_message(&raw, &[]);
        Ok((m, raw, parts))
    }

    /// `GET /api/messages/:id/invite`: the invitation in a message, and where it stands in your calendar.
    pub async fn message_invite(&self, id: &str) -> Result<Value, Error> {
        let (m, _, parts) = self.invite_of(id).await?;
        let Some(parsed) = parts.iter().map(|p| ics::parse_ics(p)).find(|p| !p.events.is_empty()) else { return Ok(Value::Null) };
        let e = &parsed.events[0];
        let link = self.get_link(&m.account_id).await?;
        let (acc, uid, rid) = (m.account_id.clone(), e.uid.clone(), occurrence_key(&parsed.events));
        // this invitation's own row; for a single occurrence, else the series'
        let imp: Option<(ImportRow, String)> = self
            .read(move |c| {
                c.query_row(
                    "select uid, href, status, answer, message_id, recurrence_id from calendar_imports where account_id = ?1 and uid = ?2 and recurrence_id in (?3, '')
                     order by recurrence_id = ?3 desc limit 1",
                    params![acc, uid, rid],
                    |r| Ok((ImportRow { uid: r.get(0)?, recurrence_id: r.get(5)?, href: r.get(1)?, answer: r.get(3)?, message_id: r.get(4)? }, r.get(2)?)),
                )
                .optional()
            })
            .await?;
        let mut answer = imp.as_ref().map(|i| i.0.answer.clone()).unwrap_or_default();
        if let (Some((row, _)), Some(l)) = (&imp, &link) {
            // the calendar out of reach: what was last known
            if let Ok(mine) = self.my_emails(&m.account_id).await
                && let Ok(a) = self.sync_answer(l, row, &mine).await
            {
                answer = a;
            }
        }
        // a calendar connected here is shown here; an older Nextcloud link opens Nextcloud's Calendar
        let app_url = link.as_ref().filter(|l| l.collection_id.is_none()).map(|l| format!("{}/apps/calendar/", l.base_url));
        Ok(json!({
            "method": if parsed.method.is_empty() { "PUBLISH" } else { parsed.method.as_str() },
            "summary": e.summary,
            "start": e.start,
            "end": e.end,
            "allDay": e.all_day,
            "location": e.location,
            "description": e.description.chars().take(8000).collect::<String>(),
            "organizer": e.organizer,
            "attendees": e.attendees.len(),
            "status": e.status,
            "linked": link.is_some(),
            "calendarName": link.as_ref().map(|l| l.calendar_name.clone()).unwrap_or_default(),
            "imported": imp.as_ref().map(|i| i.1.clone()),
            "answer": answer,
            "inApp": link.as_ref().is_some_and(|l| l.collection_id.is_some()),
            "calendarAppUrl": app_url,
        }))
    }

    /// `POST /api/messages/:id/invite/add`: the Add to calendar button.
    pub async fn add_invite(&self, id: &str) -> Result<Value, Error> {
        let m = self.load_message(id).await?;
        let link = self.get_link(&m.account_id).await?.ok_or_else(|| refuse(Refusal::BadInput, NO_CALENDAR))?;
        let raw = self.fetch_raw(&m).await?;
        let results = self.import_message(&link, &raw, Some(m.id), true).await?;
        Ok(json!({ "results": results }))
    }

    /// What was put in the calendar for an invitation (`rid`: [`occurrence_key`]); for a single occurrence, else the series.
    async fn import_row(&self, account_id: &str, uid: &str, rid: &str) -> Result<Option<ImportRow>, Error> {
        let (a, u, r) = (account_id.to_string(), uid.to_string(), rid.to_string());
        self.read(move |c| {
            c.query_row(
                "select uid, href, answer, message_id, recurrence_id from calendar_imports where account_id = ?1 and uid = ?2 and recurrence_id in (?3, '')
                 order by recurrence_id = ?3 desc limit 1",
                params![a, u, r],
                |r| Ok(ImportRow { uid: r.get(0)?, recurrence_id: r.get(4)?, href: r.get(1)?, answer: r.get(2)?, message_id: r.get(3)? }),
            )
            .optional()
        })
        .await
    }

    /// `POST /api/messages/:id/invite/answer`: answers an invitation from the message. It's added to the calendar first
    /// if it isn't there, then answered there, as an answer given in the calendar.
    pub async fn answer_invite(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let answer = i.string("answer");
        match &answer {
            None if input.is_object() => i.issue(&["answer"], "Required"),
            Some(a) if !["accepted", "tentative", "declined"].contains(&a.as_str()) => i.issue(&["answer"], "Invalid enum value. Expected 'accepted' | 'tentative' | 'declined'"),
            _ => {}
        }
        i.done()?;
        let partstat = answer.unwrap_or_default().to_uppercase();
        let m = self.load_message(id).await?;
        let link = self.get_link(&m.account_id).await?.ok_or_else(|| refuse(Refusal::BadInput, NO_CALENDAR))?;
        let raw = self.fetch_raw(&m).await?;
        let (parts, _, _) = read_message(&raw, &[]);
        let parsed = parts.iter().map(|p| ics::parse_ics(p)).find(|p| !p.events.is_empty()).ok_or_else(|| refuse(Refusal::BadInput, "This message has no invitation to answer."))?;
        let e = &parsed.events[0];
        if parsed.method == "CANCEL" || e.status == "CANCELLED" {
            return Err(refuse(Refusal::BadInput, "This invitation was cancelled, so there is nothing to answer."));
        }
        let fetch = async |imp: &Option<ImportRow>| -> Result<Option<(String, String)>, Error> {
            match imp {
                Some(r) if same_origin(&r.href, &link.calendar_url) => get_tagged(&link.creds, &r.href).await.map_err(dav_refused),
                _ => Ok(None),
            }
        };
        let mut imp = self.import_row(&m.account_id, &e.uid, &occurrence_key(&parsed.events)).await?;
        let mut obj = fetch(&imp).await?;
        if obj.is_none() {
            // not in the calendar yet (or removed from it): added first
            let results = self.import_message(&link, &raw, Some(m.id), true).await?;
            imp = self.import_row(&m.account_id, &e.uid, &occurrence_key(&parsed.events)).await?;
            obj = fetch(&imp).await?;
            if obj.is_none() {
                let why = results.first().and_then(|r| r.reason.clone()).map(|r| format!(": {r}")).unwrap_or_default();
                return Err(Error::Refused(Refusal::BadInput, format!("It could not be added to your calendar{why}.")));
            }
        }
        let (Some(imp), Some((ics_text, etag))) = (imp, obj) else { return Err(refuse(Refusal::BadInput, "It could not be added to your calendar.")) };
        let mut mine = self.my_emails(&m.account_id).await?;
        if link.creds.username.contains('@') {
            mine.push(link.creds.username.to_lowercase());
        }
        let updated = crate::dav::events::set_answer(&ics_text, &mine, &partstat).map_err(crate::calendar::ical_refused)?;
        if put_ics(&link.creds, &imp.href, &updated, false, &etag).await.map_err(dav_refused)? == Put::Changed {
            return Err(refuse(Refusal::Conflict, "The calendar entry changed meanwhile. Try again."));
        }
        if let Some(cid) = link.collection_id.clone() {
            self.read(move |c| c.execute("update dav_collections set calendar_synced_at = null where id = ?1", [cid])).await?;
        }
        // recorded like an answer given in the calendar: the message is marked read and moved from the inbox to Trash
        let row = ImportRow { message_id: Some(m.id), ..imp };
        let answer = self.sync_answer(&link, &row, &mine).await?;
        Ok(json!({ "answer": answer }))
    }
}

/// An answered invitation's mail: its id, its folder's special use, the account's Trash and Archive.
type AnsweredMail = (i64, Option<String>, Option<i64>, Option<i64>);

/// Where an answered invitation's mail goes from the inbox: Trash, else Archive, else nowhere.
fn answered_to(trash: Option<i64>, archive: Option<i64>) -> Option<i64> {
    trash.or(archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answered_invitations_leave_the_inbox() {
        assert_eq!(answered_to(Some(3), Some(4)), Some(3));
        assert_eq!(answered_to(None, Some(4)), Some(4));
        assert_eq!(answered_to(None, None), None);
    }

    #[test]
    fn addresses() {
        assert_eq!(encode_component("a b/ä@x"), "a%20b%2F%C3%A4%40x");
        assert_eq!(normalize_base("https://cloud.example.com/remote.php/dav/x/").unwrap(), "https://cloud.example.com");
        assert_eq!(normalize_base(" https://cloud.example.com/ ").unwrap(), "https://cloud.example.com");
        assert!(normalize_base("cloud.example.com").is_err() && normalize_base("ftp://x").is_err());
        assert!(same_origin("https://a.test/x", "https://a.test:443/y") && !same_origin("https://a.test/", "http://a.test/"));
    }

    #[test]
    fn single_occurrences_are_kept_apart() {
        let ev = |rid: &str| ics::IcsEvent { uid: "u".into(), recurrence_id: rid.into(), ..Default::default() };
        assert_eq!(occurrence_key(&[ev("")]), "");
        assert_eq!(occurrence_key(&[ev(""), ev("20261208T090000Z")]), "");
        assert_eq!(occurrence_key(&[ev("20261215T090000Z"), ev("20261208T090000Z"), ev("20261215T090000Z")]), "20261208T090000Z,20261215T090000Z");
        // an Exchange "this occurrence changed": only that occurrence
        let text = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:ex1\r\nRECURRENCE-ID;TZID=W. Europe Standard Time:20261214T100000\r\n\
            SEQUENCE:1\r\nDTSTART:20261214T120000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(occurrence_key(&ics::parse_ics(text).events), "20261214T100000");
    }

    #[test]
    fn the_uid_under_another_name() {
        let q = uid_query("a<b&c");
        assert!(q.contains(r#"<c:prop-filter name="UID"><c:text-match collation="i;octet">a&lt;b&amp;c</c:text-match>"#), "{q}");
        let cal = |uid: &str| format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nEND:VEVENT\r\nEND:VCALENDAR");
        let answer = |href: &str, uid: &str| format!(r#"<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:getetag>"1"</d:getetag><cal:calendar-data>{}</cal:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#, cal(uid));
        let body = |r: &[String]| format!(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav">{}</d:multistatus>"#, r.concat());
        let from = "https://dav.test/cal/me/work/";
        // text-match finds "abc" inside "xabcx" too: only the whole UID counts
        let b = body(&[answer("/cal/me/work/1.ics", "xabcx"), answer("/cal/me/work/sabre-42.ics", "abc")]);
        assert_eq!(uid_in_answer(&b, from, "https://dav.test/cal/me/work", "abc").as_deref(), Some("https://dav.test/cal/me/work/sabre-42.ics"));
        // never outside the calendar, nor on another server
        let b = body(&[answer("/cal/me/other/x.ics", "abc"), answer("https://evil.test/cal/me/work/x.ics", "abc")]);
        assert_eq!(uid_in_answer(&b, from, from, "abc"), None);
        assert_eq!(uid_in_answer("not xml", from, from, "abc"), None);
    }

    #[tokio::test]
    async fn a_calendar_the_server_places_on_another_server_is_not_offered() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let mut buf = [0u8; 8192];
                let _ = tcp.read(&mut buf).await;
                let cal = |href: &str, name: &str| format!(r#"<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:displayname>{name}</d:displayname><d:resourcetype><d:collection/><c:calendar/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#);
                let body = format!(
                    r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">{}{}</d:multistatus>"#,
                    cal("/remote.php/dav/calendars/me/personal/", "Mine"),
                    cal("https://elsewhere.example.invalid/remote.php/dav/calendars/me/x/", "Elsewhere")
                );
                let answer = format!("HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = tcp.write_all(answer.as_bytes()).await;
            }
        });
        let c = Creds { username: "me".into(), password: "pw".into() };
        let found = discover_calendars(&format!("http://127.0.0.1:{port}"), &c, "VEVENT").await.unwrap();
        assert_eq!(found, [(format!("http://127.0.0.1:{port}/remote.php/dav/calendars/me/personal/"), "Mine".to_string())]);
    }

    #[tokio::test]
    async fn an_invitation_calendar_gets_a_password_only_on_the_server_it_belongs_to() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (now, link_pw, own_pw) = (store::now_ms(), core.secrets.seal("app-pw").unwrap(), core.secrets.seal("own-pw").unwrap());
        core.read(move |c| {
            c.execute_batch(&format!(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values
                   ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', {now}),
                   ('b', 'B', 'b@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', {now}),
                   ('c', 'C', 'c@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', {now});
                 insert into nextcloud_link (id, base_url, username, password_enc) values (1, 'https://new.example.invalid', 'me', '{link_pw}');
                 insert into calendar_links (account_id, calendar_href, use_connection, auto_import, created_at) values
                   ('a', 'https://old.example.invalid/remote.php/dav/calendars/me/personal/', 1, 1, {now}),
                   ('b', 'https://new.example.invalid/remote.php/dav/calendars/me/personal/', 1, 0, {now});
                 insert into calendar_links (account_id, base_url, username, password_enc, calendar_href, created_at) values
                   ('c', 'https://dav.example.invalid', 'me', '{own_pw}', 'https://elsewhere.example.invalid/cal/', {now});"
            ))
        })
        .await
        .unwrap();
        // a calendar on a Nextcloud connected before is not reached with this connection
        assert!(core.get_link("a").await.unwrap().is_none());
        let b = core.get_link("b").await.unwrap().unwrap();
        assert_eq!((b.creds.password.as_str(), b.base_url.as_str()), ("app-pw", "https://new.example.invalid"));
        // nor a saved password with a calendar on another server than the one it was entered for
        assert!(core.get_link("c").await.unwrap().is_none());
        // disconnecting resets the calendars reached through the connection; one with adding switched off stays off
        core.nextcloud_disconnect().await.unwrap();
        let left: Vec<(String, String, bool)> = core
            .read(|c| c.prepare("select account_id, calendar_href, auto_import from calendar_links where use_connection = 1 order by account_id")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .await
            .unwrap();
        assert_eq!(left, [("b".to_string(), String::new(), false)]);
    }

    /// Invitations imported before the data move find their mail again once the sync has it: by folder, UIDVALIDITY
    /// and UID, else by Message-ID; one whose folder was made anew (another UIDVALIDITY) goes by its Message-ID.
    #[tokio::test]
    async fn moved_imports_find_their_mail() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = store::now_ms();
        core.read(move |c| {
            c.execute_batch(&format!(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', {now});
                 insert into folders (id, account_id, path, name, uidvalidity) values (1, 'a', 'INBOX', 'INBOX', 7), (2, 'a', 'Arkiv', 'Arkiv', 9);
                 insert into calendar_imports (account_id, uid, href, status, imported_at) values
                   ('a', 'e1', '/c/e1.ics', 'tentative', {now}), ('a', 'e2', '/c/e2.ics', 'tentative', {now}), ('a', 'e3', '/c/e3.ics', 'tentative', {now});
                 insert into moved_imports (account_id, uid, folder_path, uidvalidity, msg_uid, header) values
                   ('a', 'e1', 'INBOX', 7, 40, '<one@x>'), ('a', 'e2', 'Arkiv', 8, 5, '<two@x>'), ('a', 'e3', 'INBOX', 7, 41, '<three@x>');"
            ))
        })
        .await
        .unwrap();
        // the sync has only the first two so far
        core.read(move |c| {
            c.execute_batch(&format!(
                "insert into messages (id, folder_id, uid, message_id, date) values (100, 1, 40, '<one@x>', {now}), (101, 2, 12, '<two@x>', {now});"
            ))
        })
        .await
        .unwrap();
        core.rematch_moved_imports().await.unwrap();
        let got = |c: &store::rusqlite::Connection| -> Vec<(String, Option<i64>)> {
            c.prepare("select uid, message_id from calendar_imports order by uid").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
        };
        let (m, left): (Vec<(String, Option<i64>)>, i64) =
            core.read(move |c| Ok::<_, store::rusqlite::Error>((got(c), c.query_row("select count(*) from moved_imports", [], |r| r.get(0))?))).await.unwrap();
        assert_eq!(m, vec![("e1".into(), Some(100)), ("e2".into(), Some(101)), ("e3".into(), None)]);
        assert_eq!(left, 1, "the one still waiting for its mail stays");
        // then the third comes, and nothing is left to match
        core.read(move |c| c.execute(&format!("insert into messages (id, folder_id, uid, message_id, date) values (102, 1, 41, '<three@x>', {now})"), [])).await.unwrap();
        core.rematch_moved_imports().await.unwrap();
        let (m, left) = core.read(move |c| Ok::<_, store::rusqlite::Error>((got(c), c.query_row("select count(*) from moved_imports", [], |r| r.get::<_, i64>(0))?))).await.unwrap();
        assert_eq!(m[2], ("e3".into(), Some(102)));
        assert_eq!(left, 0);
    }
}
