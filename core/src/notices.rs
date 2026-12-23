//! The desktop app's own notices about mail (NCMail's desktop.ts): the new mail to announce as the computer's
//! notifications (`/api/desktop/notifications`), each message once, and the ones read, moved or deleted since handed
//! back so their notification goes. The buttons on a notification (Archive, Mark as read) make the same bulk change
//! the message list makes (`/api/desktop/notifications/act`), so offline they're queued like any other; a reply typed
//! into the notification (`/api/desktop/notifications/reply`) goes the way the composer sends one.
//!
//! New mail is told apart by the message ids, which only grow: each folder announced remembers the highest id it had
//! when last asked, and unread mail of the last three days above it is new. A folder is first counted once its first
//! sync is done (and from when it is switched on), so a new account's mail is not announced. Kept in the `settings`
//! table, as JSON (no schema change): `notify_marks` (folder id → highest message id), `notify_shown` (the messages
//! announced and not yet done), and the notification settings (`/api/desktop/notify`):
//!  - `notify_muted_accounts`: accounts whose new mail is not announced
//!  - `notify_vip_only_accounts`: accounts whose new mail is announced only when it is from a VIP (vips.rs)
//!  - `notify_folders`: folder id → announced or not, where it differs from the default: every Inbox of your own is
//!    announced, other folders (one shared with you, one a filter files into) when you switch them on
//!  - `notify_quiet`: quiet hours, when new mail comes without a banner or a sound (the badge still counts it), unless
//!    it is from a VIP and they still get through ([`is_quiet`]). The system's own Focus / Do Not Disturb is left to
//!    the system (macOS keeps it for every app's notifications)
//!  - `notify_events`: event reminders, on unless switched off
//!  - `notify_reply_delay`: the composer's undo-send delay, which the page tells (it keeps it itself), for replies
//!    from a notification
//!
//! With the split inbox on, only an Inbox's Important mail is announced (screener.rs), a VIP's always.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compose::In;
use crate::store::now_ms;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Refusal, blocking, store};

const MARKS: &str = "notify_marks";
const SHOWN: &str = "notify_shown";
pub(crate) const MUTED: &str = "notify_muted_accounts";
pub(crate) const EVENTS: &str = "notify_events";
const VIP_ONLY: &str = "notify_vip_only_accounts";
const FOLDERS: &str = "notify_folders";
const QUIET: &str = "notify_quiet";
const REPLY_DELAY: &str = "notify_reply_delay";
/// The composer's undo-send delay until the page tells it (its default).
const DEFAULT_REPLY_DELAY: i64 = 10;
/// Mail older than this is never announced (a folder synced afresh, older mail loaded).
const RECENT_MS: i64 = 3 * 86_400_000;
/// At most this many messages are handed out at a time (the app shows five and sums up the rest).
const BATCH: usize = 50;
/// Announced messages remembered, to take their notifications away.
const KEEP_SHOWN: usize = 300;
/// The longest reply typed into a notification.
const MAX_REPLY: usize = 20_000;

/// One new message to announce.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMail {
    pub id: String,
    pub subject: String,
    pub from: String,
    pub account: String,
    pub account_id: String,
    /// The folder it came to, when it isn't the Inbox (a shared folder switched on).
    pub folder: Option<String>,
    /// The account has an Archive folder (the notification offers Archive).
    pub can_archive: bool,
    /// From a VIP.
    pub vip: bool,
    /// In quiet hours: shown without a banner or a sound (only listed), or not at all where the system can't.
    pub quiet: bool,
}

/// What `POST /api/desktop/notifications` answers: messages to announce, and announced ones whose notification goes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notices {
    pub new: Vec<NewMail>,
    pub done: Vec<String>,
}

/// Quiet hours: every evening from `from` to `to` (past midnight when `to` comes first) of the `days` they start on, and
/// all of each of `all_day`. Days are 0 (Sunday) to 6 (Saturday), times "HH:MM" on the computer's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Quiet {
    pub on: bool,
    pub from: String,
    pub to: String,
    pub days: Vec<u8>,
    pub all_day: Vec<u8>,
    /// Mail from VIPs is announced as usual.
    pub vips_through: bool,
}

impl Default for Quiet {
    fn default() -> Quiet {
        Quiet {
            on: false,
            from: "18:00".into(),
            to: "08:00".into(),
            days: (0..7).collect(),
            all_day: vec![0, 6],
            vips_through: true,
        }
    }
}

/// "HH:MM" → minutes after midnight.
fn minutes(s: &str) -> Option<u16> {
    let (h, m) = s.split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Whether it is quiet on `weekday` (0 Sunday … 6 Saturday) at `minute` after midnight. Hours past midnight belong to
/// the day they started on: with 22:00–07:00 on Fridays only, Saturday 03:00 is quiet and Friday 03:00 is not.
pub fn is_quiet(q: &Quiet, weekday: u8, minute: u16) -> bool {
    if !q.on {
        return false;
    }
    if q.all_day.contains(&weekday) {
        return true;
    }
    let (Some(from), Some(to)) = (minutes(&q.from), minutes(&q.to)) else { return false };
    let yesterday = (weekday + 6) % 7;
    match from.cmp(&to) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => q.days.contains(&weekday) && (from..to).contains(&minute),
        std::cmp::Ordering::Greater => {
            (minute >= from && q.days.contains(&weekday)) || (minute < to && q.days.contains(&yesterday))
        }
    }
}

/// The computer's day of the week (0 Sunday) and minute of the day now.
fn local_clock() -> (u8, u16) {
    clock_of(&brevduva_time::local_now())
}

fn clock_of(t: &brevduva_time::ZonedDateTime) -> (u8, u16) {
    (t.weekday().to_sunday_zero_offset() as u8, t.hour() as u16 * 60 + t.minute() as u16)
}

/// The notification settings beside "Show a notification for new mail" (`/api/prefs`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifySettings {
    /// Accounts whose new mail is not announced.
    pub muted_accounts: Vec<String>,
    /// Accounts whose new mail is announced only when it is from a VIP.
    pub vip_only_accounts: Vec<String>,
    /// Folder id → announced or not, where that differs from the default (an Inbox of your own: announced; any
    /// other folder: not).
    pub folders: BTreeMap<String, bool>,
    pub quiet: Quiet,
    /// Reminders for calendar events.
    pub event_reminders: bool,
    /// Seconds a reply from a notification waits before it goes (the composer's undo-send delay).
    pub reply_delay: i64,
}

fn get(c: &rusqlite::Connection, key: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("select value from settings where key = ?1", [key], |r| r.get(0)).optional()
}

fn put(c: &rusqlite::Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute(
        "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn json_of<T: serde::de::DeserializeOwned + Default>(c: &rusqlite::Connection, key: &str) -> rusqlite::Result<T> {
    Ok(get(c, key)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

fn sql(e: rusqlite::Error) -> Error {
    Error::Store(store::StoreError::from(e))
}

/// A folder whose new mail is announced, as the notices see it.
struct Watched {
    id: i64,
    account_id: String,
    account: String,
    /// Its name, when it isn't an Inbox of your own.
    name: Option<String>,
    synced: bool,
    top: i64,
    can_archive: bool,
}

/// Works out what to announce and what's done, and moves the marks on (one transaction). `clock`: the day of the
/// week and the minute of the day, for the quiet hours.
fn notices(c: &mut rusqlite::Connection, now: i64, clock: (u8, u16)) -> rusqlite::Result<Notices> {
    let tx = c.transaction()?;
    let wanted: bool =
        tx.query_row("select notify_new_mail from prefs where id = 1", [], |r| r.get(0)).optional()?.unwrap_or(true);
    let muted: HashSet<String> = json_of::<Vec<String>>(&tx, MUTED)?.into_iter().collect();
    let vip_only: HashSet<String> = json_of::<Vec<String>>(&tx, VIP_ONLY)?.into_iter().collect();
    let chosen: HashMap<String, bool> = json_of(&tx, FOLDERS)?;
    let quiet: Quiet = json_of(&tx, QUIET)?;
    let quiet_now = is_quiet(&quiet, clock.0, clock.1);
    let mut marks: HashMap<String, i64> = json_of(&tx, MARKS)?;
    let mut shown: Vec<String> = json_of(&tx, SHOWN)?;
    // with the split inbox, only an Inbox's Important mail is announced; a refused sender's new mail is moved to Junk, never
    // (and not mail whose sender could not be confirmed: its From address is no reason to announce it, senders.rs)
    let important = if crate::screener::split_on(&tx)? {
        format!(
            "and {} and not {}",
            crate::screener::tab_sql("m", crate::screener::Tab::Important),
            crate::messages::UNVERIFIED_SQL
        )
    } else {
        String::new()
    };
    let switched_on: Vec<&String> = chosen.iter().filter(|(_, on)| **on).map(|(id, _)| id).collect();
    let folders: Vec<Watched> = tx
        .prepare(
            "select f.id, f.account_id, a.name, f.special_use = '\\Inbox' and f.namespace = 'personal', f.name, f.last_synced_at is not null,
                    coalesce((select max(id) from messages where folder_id = f.id), 0),
                    f.namespace = 'personal' and exists (select 1 from folders x where x.account_id = f.account_id and x.special_use = '\\Archive')
               from folders f join accounts a on a.id = f.account_id
              where (f.special_use = '\\Inbox' and f.namespace = 'personal') or cast(f.id as text) in (select value from json_each(?1))
              order by f.id",
        )?
        .query_map([serde_json::to_string(&switched_on).unwrap_or_default()], |r| {
            let inbox: bool = r.get(3)?;
            Ok(Watched {
                id: r.get(0)?,
                account_id: r.get(1)?,
                account: r.get(2)?,
                name: if inbox { None } else { Some(r.get(4)?) },
                synced: r.get(5)?,
                top: r.get(6)?,
                can_archive: r.get(7)?,
            })
        })?
        .filter(|f| !matches!(f, Ok(f) if chosen.get(&f.id.to_string()) == Some(&false)))
        .collect::<Result<_, _>>()?;

    let vip = crate::vips::from_vip_sql("m");
    let mut new = Vec::new();
    let mut next_marks = HashMap::new();
    for f in &folders {
        let key = f.id.to_string();
        let Some(&mark) = marks.get(&key) else {
            // first seen: counted from here, once its first sync is done
            if f.synced {
                next_marks.insert(key, f.top);
            }
            continue;
        };
        next_marks.insert(key, f.top.max(mark));
        if !wanted || muted.contains(&f.account_id) || f.top <= mark || new.len() >= BATCH {
            continue;
        }
        let only_important = if f.name.is_none() { important.as_str() } else { "" };
        let only_vips = if vip_only.contains(&f.account_id) { format!("and {vip}") } else { String::new() };
        let rows: Vec<(i64, String, String, String, bool)> = tx
            // a muted conversation's new mail is archived by the sync and never announced
            .prepare(&format!(
                "select m.id, m.subject, m.from_name, m.from_addr, {vip} from messages m
                  where m.folder_id = ?1 and m.id > ?2 and not m.seen and m.date > ?3 and not {} {only_important} {only_vips}
                    and not exists (select 1 from screener s where s.address = lower(m.from_addr) and s.decision = 'no' and m.id > s.decided_id)
                  order by m.id limit ?4",
                crate::mute::muted_sql("m")
            ))?
            .query_map(params![f.id, mark, now - RECENT_MS, (BATCH - new.len()) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<Result<_, _>>()?;
        for (id, subject, name, addr, from_vip) in rows {
            new.push(NewMail {
                id: id.to_string(),
                subject: crate::messages::shown_subject(subject),
                from: crate::messages::shown(if name.is_empty() { addr } else { name }),
                account: f.account.clone(),
                account_id: f.account_id.clone(),
                folder: f.name.clone(),
                can_archive: f.can_archive,
                vip: from_vip,
                quiet: quiet_now && !(from_vip && quiet.vips_through),
            });
        }
    }
    marks = next_marks;

    // announced before, and since read, moved out of the folders announced, deleted, or no longer wanted
    let watched: HashSet<i64> = folders.iter().map(|f| f.id).collect();
    let mut done = Vec::new();
    let mut still = Vec::new();
    for id in shown.drain(..) {
        let n = id.parse::<i64>().unwrap_or(-1);
        let unread: Option<(i64, String)> = tx
            .query_row(
                "select m.folder_id, f.account_id from messages m join folders f on f.id = m.folder_id where m.id = ?1 and not m.seen",
                [n],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match unread {
            Some((folder, account)) if wanted && watched.contains(&folder) && !muted.contains(&account) => {
                still.push(id)
            }
            _ => done.push(id),
        }
    }
    still.extend(new.iter().map(|m| m.id.clone()));
    let from = still.len().saturating_sub(KEEP_SHOWN);
    put(&tx, SHOWN, &serde_json::to_string(&still[from..]).unwrap_or_default())?;
    put(&tx, MARKS, &serde_json::to_string(&marks).unwrap_or_default())?;
    tx.commit()?;
    Ok(Notices { new, done })
}

impl Core {
    /// `POST /api/desktop/notifications`: the new mail to announce (each message once), and the announced messages
    /// read, moved or deleted since (or of accounts and folders no longer announced), whose notification goes.
    pub async fn desktop_notifications(&self) -> Result<Notices, Error> {
        let store = self.store.clone();
        blocking(move || store.with(|c| notices(c, now_ms(), local_clock()))).await?.map_err(sql)
    }

    /// `POST /api/desktop/notifications/act` `{ id, action: "archive" | "read" }`: a notification's button, as the
    /// message list does it (queued when offline).
    pub async fn notification_action(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let id = i.string("id").unwrap_or_default();
        let action = i.string("action").unwrap_or_default();
        if action != "archive" && action != "read" {
            i.issue(&["action"], "Invalid enum value. Expected 'archive' | 'read'");
        }
        i.done()?;
        let n = id.parse::<i64>().unwrap_or(-1);
        let store = self.store.clone();
        let found: Option<(i64, Option<i64>)> = blocking(move || {
            store.with(|c| {
                c.query_row(
                    "select m.folder_id, (select x.id from folders x where x.account_id = f.account_id and x.special_use = '\\Archive' order by x.id limit 1)
                       from messages m join folders f on f.id = m.folder_id where m.id = ?1",
                    [n],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
        })
        .await?
        .map_err(sql)?;
        let Some((folder, archive)) = found else {
            return Err(Error::Refused(Refusal::NotFound, "That message could not be found.".into()));
        };
        let body = if action == "read" {
            json!({ "action": "read", "messageIds": [id], "folderId": folder.to_string() })
        } else {
            let Some(archive) = archive else {
                return Err(Error::Refused(Refusal::BadInput, "This account has no Archive folder.".into()));
            };
            if archive == folder {
                return Ok(json!({ "affected": 0 }));
            }
            json!({ "action": "move", "messageIds": [id], "folderId": folder.to_string(), "targetFolderId": archive.to_string() })
        };
        Ok(serde_json::to_value(self.bulk(body).await?).unwrap_or_default())
    }

    /// `GET /api/desktop/notify`: the notification settings.
    pub async fn notify_settings(&self) -> Result<NotifySettings, Error> {
        let store = self.store.clone();
        blocking(move || store.with(|c| read_settings(c))).await?.map_err(sql)
    }

    /// `PATCH /api/desktop/notify` `{ mutedAccounts?, vipOnlyAccounts?, folders?, quiet?, eventReminders?, replyDelay? }`:
    /// changes only what is sent. `folders` is the whole map of choices; `quiet` may be only the fields that change.
    pub async fn set_notify_settings(&self, input: Value) -> Result<NotifySettings, Error> {
        let mut i = In::new(&input);
        let muted = i.get("mutedAccounts").is_some().then(|| i.strings("mutedAccounts"));
        let vip_only = i.get("vipOnlyAccounts").is_some().then(|| i.strings("vipOnlyAccounts"));
        let events = i.bool("eventReminders");
        let delay = i.int("replyDelay");
        if delay.is_some_and(|d| !(0..=60).contains(&d)) {
            i.issue(&["replyDelay"], "Number must be between 0 and 60");
        }
        let folders = match i.get("folders") {
            None => None,
            Some(Value::Object(o)) => {
                let mut out = BTreeMap::new();
                for (k, v) in o {
                    match (k.parse::<i64>(), v) {
                        (Ok(_), Value::Bool(b)) => {
                            out.insert(k.clone(), *b);
                        }
                        _ => i.issue(&["folders", k], "Expected a folder id and a boolean"),
                    }
                }
                Some(out)
            }
            Some(_) => {
                i.issue(&["folders"], "Expected object");
                None
            }
        };
        let quiet_patch = match i.get("quiet") {
            None => None,
            Some(Value::Object(o)) => Some(o.clone()),
            Some(_) => {
                i.issue(&["quiet"], "Expected object");
                None
            }
        };
        i.done()?;
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| -> rusqlite::Result<Result<NotifySettings, Error>> {
                if let Some(patch) = quiet_patch {
                    let mut q = serde_json::to_value(json_of::<Quiet>(c, QUIET)?).unwrap_or_default();
                    if let Value::Object(o) = &mut q {
                        o.extend(patch);
                    }
                    let q = match serde_json::from_value::<Quiet>(q) {
                        Ok(q)
                            if minutes(&q.from).is_some()
                                && minutes(&q.to).is_some()
                                && q.days.iter().chain(&q.all_day).all(|d| *d < 7) =>
                        {
                            q
                        }
                        _ => {
                            return Ok(Err(Error::Refused(
                                Refusal::BadInput,
                                "Quiet hours need times as HH:MM and days from 0 (Sunday) to 6.".into(),
                            )));
                        }
                    };
                    let tidy = |d: &[u8]| {
                        d.iter().copied().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>()
                    };
                    let q = Quiet { days: tidy(&q.days), all_day: tidy(&q.all_day), ..q };
                    put(c, QUIET, &serde_json::to_string(&q).unwrap_or_default())?;
                }
                let tidy = |m: Vec<String>| -> String {
                    let m: Vec<String> = m
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    serde_json::to_string(&m).unwrap_or_default()
                };
                if let Some(m) = muted {
                    put(c, MUTED, &tidy(m))?;
                }
                if let Some(m) = vip_only {
                    put(c, VIP_ONLY, &tidy(m))?;
                }
                if let Some(f) = folders {
                    put(c, FOLDERS, &serde_json::to_string(&f).unwrap_or_default())?;
                }
                if let Some(e) = events {
                    put(c, EVENTS, if e { "true" } else { "false" })?;
                }
                if let Some(d) = delay {
                    put(c, REPLY_DELAY, &d.to_string())?;
                }
                Ok(Ok(read_settings(c)?))
            })
        })
        .await?
        .map_err(sql)?
    }
}

fn read_settings(c: &rusqlite::Connection) -> rusqlite::Result<NotifySettings> {
    Ok(NotifySettings {
        muted_accounts: json_of(c, MUTED)?,
        vip_only_accounts: json_of(c, VIP_ONLY)?,
        folders: json_of(c, FOLDERS)?,
        quiet: json_of(c, QUIET)?,
        event_reminders: get(c, EVENTS)?.as_deref() != Some("false"),
        reply_delay: reply_delay(c)?,
    })
}

fn reply_delay(c: &rusqlite::Connection) -> rusqlite::Result<i64> {
    Ok(get(c, REPLY_DELAY)?
        .and_then(|s| s.parse().ok())
        .filter(|d| (0..=60).contains(d))
        .unwrap_or(DEFAULT_REPLY_DELAY))
}

/// What a quick reply needs of the message it answers, when its body can't be read (offline): the mirror's headers.
struct Answered {
    account_id: String,
    folder_id: i64,
    from_name: String,
    from_addr: String,
    subject: String,
    date: i64,
    message_id: Option<String>,
    references: Vec<String>,
    /// Every address it went to or was delivered to, lower case: which of yours it came to.
    to: Vec<String>,
    /// Its To recipients (name, address): whom your own sent mail is answered to.
    sent_to: Vec<(String, String)>,
    /// Its body structure says it is encrypted.
    encrypted: bool,
}

/// The addresses of a mirrored or parsed address list ([{name, address}], or plain strings).
fn addresses(json: &str) -> Vec<(String, String)> {
    serde_json::from_str::<Vec<Value>>(json)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| {
            let address = v["address"].as_str().or(v.as_str())?;
            (!address.is_empty()).then(|| (v["name"].as_str().unwrap_or("").to_string(), address.to_string()))
        })
        .collect()
}

/// Whom a quick reply goes to, as the composer's Reply: your own sent mail continues with its To recipients (other
/// than yourself); other mail goes to every Reply-To address, else to the sender.
fn reply_targets(
    a: &Answered,
    sent_by_me: bool,
    reply_to: &[(String, String)],
    mine: &[String],
) -> Vec<(String, String)> {
    let sender = || vec![(a.from_name.clone(), a.from_addr.clone())];
    if sent_by_me {
        let mut out: Vec<(String, String)> = Vec::new();
        for (n, addr) in &a.sent_to {
            let l = addr.to_lowercase();
            if !mine.contains(&l) && !out.iter().any(|(_, o)| o.eq_ignore_ascii_case(addr)) {
                out.push((n.clone(), addr.clone()));
            }
        }
        return if out.is_empty() { sender() } else { out };
    }
    if reply_to.is_empty() {
        return sender();
    }
    reply_to
        .iter()
        .map(|(n, addr)| {
            (
                if n.is_empty() && addr.eq_ignore_ascii_case(&a.from_addr) { a.from_name.clone() } else { n.clone() },
                addr.clone(),
            )
        })
        .collect()
}

/// An identity of the account, to answer from, with its signature.
struct Identity {
    id: String,
    email: String,
    default: bool,
    signature_html: String,
    signature_text: String,
    signature_is_html: bool,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The reply as the composer would write it: what was typed, the identity's signature under it, then the message quoted
/// ("On …, Ann wrote:"), as rich text when the message was, as plain text otherwise. `quoted`: the message's sanitised
/// HTML (rich) or its text (plain), when it could be read. Returns (html, text): one of them.
fn reply_body(
    typed: &str,
    me: &Identity,
    who: &str,
    when: &str,
    quoted: Option<(Option<&str>, &str)>,
) -> (Option<String>, String) {
    let rich = quoted.is_none_or(|(html, _)| html.is_some());
    let said = format!("On {when}, {who} wrote:");
    if rich {
        let sig = if !me.signature_html.trim().is_empty() {
            me.signature_html.clone()
        } else if !me.signature_text.trim().is_empty() {
            crate::mail::compose::text_to_html(&me.signature_text)
        } else {
            String::new()
        };
        let sig = if sig.is_empty() {
            String::new()
        } else {
            format!(
                "<div data-signature=\"{}\">{sig}</div>",
                if me.signature_is_html && !me.signature_html.trim().is_empty() { "html" } else { "true" }
            )
        };
        let quote = match quoted {
            Some((Some(h), _)) => format!("<p>{}</p><blockquote>{h}</blockquote>", esc(&said)),
            _ => String::new(),
        };
        (Some(format!("{}{sig}{quote}", crate::mail::compose::text_to_html(typed))), String::new())
    } else {
        let sig = if !me.signature_text.trim().is_empty() {
            me.signature_text.trim().to_string()
        } else if !me.signature_html.trim().is_empty() {
            crate::mail::compose::plain_text(
                &format!("<div data-signature=\"true\">{}</div>", me.signature_html),
                &me.signature_html,
                "",
            )
            .trim()
            .trim_start_matches("--")
            .trim()
            .to_string()
        } else {
            String::new()
        };
        let mut text = typed.trim_end().to_string();
        if !sig.is_empty() {
            text += &format!("\n\n-- \n{sig}");
        }
        if let Some((_, t)) = quoted {
            let lines: Vec<String> =
                t.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
            text += &format!("\n\n{said}\n{}", lines.join("\n"));
        }
        (None, text)
    }
}

impl Core {
    /// The account's folders other than its Inbox whose new mail is announced (switched on, and notifications on for
    /// the account): the background cycle syncs them, so their mail is announced without waiting for the window to open
    /// them or for NOTIFY, which may not cover them (a server without it, or a folder shared with you).
    pub(crate) async fn announced_folders(&self, account_id: &str) -> Result<Vec<String>, Error> {
        let a = account_id.to_string();
        self.read(move |c| {
            let wanted: bool = c
                .query_row("select notify_new_mail from prefs where id = 1", [], |r| r.get(0))
                .optional()?
                .unwrap_or(true);
            let muted: Vec<String> = json_of(c, MUTED)?;
            if !wanted || muted.contains(&a) {
                return Ok(Vec::new());
            }
            let chosen: HashMap<String, bool> = json_of(c, FOLDERS)?;
            let on: Vec<&String> = chosen.iter().filter(|(_, on)| **on).map(|(id, _)| id).collect();
            c.prepare(
                "select id from folders where account_id = ?1 and selectable and unavailable_at is null
                   and not (special_use = '\\Inbox' and namespace = 'personal')
                   and cast(id as text) in (select value from json_each(?2)) order by id",
            )?
            .query_map(params![a, serde_json::to_string(&on).unwrap_or_default()], |r| {
                Ok(r.get::<_, i64>(0)?.to_string())
            })?
            .collect()
        })
        .await
    }

    /// `POST /api/desktop/notifications/reply` `{ id, text }`: a reply typed into a new-mail notification, sent as the
    /// composer sends one: to the sender (or every Reply-To address; your own sent mail to its recipients), from the
    /// address the mail came to, with the signature and the message quoted, after the undo-send delay (the outbox, so it
    /// can be undone there). The message is then read. An encrypted conversation (whether it could be read or not), and
    /// a reply the composer would encrypt by itself (the account's "encrypt automatically"), are not answered
    /// unencrypted: those are refused, to be answered in the app, and the message stays unread.
    pub async fn quick_reply(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let id = i.string("id").unwrap_or_default();
        let typed = i.string("text").unwrap_or_default();
        if typed.trim().is_empty() {
            i.issue(&["text"], "Write a reply first");
        } else if typed.chars().count() > MAX_REPLY {
            i.issue(&["text"], &format!("String must contain at most {MAX_REPLY} character(s)"));
        }
        i.done()?;
        let n = id.parse::<i64>().unwrap_or(-1);
        let a: Option<Answered> = self
            .read(move |c| {
                c.query_row(
                    "select f.account_id, m.folder_id, m.from_name, m.from_addr, m.subject, m.date, m.message_id, m.refs, m.to_addrs, m.cc_addrs, m.encrypted
                       from messages m join folders f on f.id = m.folder_id where m.id = ?1",
                    [n],
                    |r| {
                        let sent_to = addresses(&r.get::<_, String>(8)?);
                        let mut to: Vec<String> = sent_to.iter().map(|(_, a)| a.to_lowercase()).collect();
                        to.extend(addresses(&r.get::<_, String>(9)?).into_iter().map(|(_, a)| a.to_lowercase()));
                        Ok(Answered {
                            account_id: r.get(0)?,
                            folder_id: r.get(1)?,
                            from_name: r.get(2)?,
                            from_addr: r.get(3)?,
                            subject: r.get(4)?,
                            date: r.get(5)?,
                            message_id: r.get(6)?,
                            references: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                            to,
                            sent_to,
                            encrypted: r.get(10)?,
                        })
                    },
                )
                .optional()
            })
            .await?;
        let Some(mut a) = a else {
            return Err(Error::Refused(Refusal::NotFound, "That message could not be found.".into()));
        };
        let encrypted = || {
            Error::Refused(
                Refusal::BadInput,
                "This conversation is encrypted: answer it in Brevduva, so your reply is encrypted too.".into(),
            )
        };
        // the whole message: its Reply-To, where it was delivered, and what to quote; offline, the mirror's headers do
        let mut reply_to: Vec<(String, String)> = Vec::new();
        let mut quoted: Option<(Option<String>, String)> = None;
        match self.message(&id).await {
            Ok(v) => {
                // encrypted in any way (read, or not: no key, failed) is never answered unencrypted
                if !v.security["encryption"].is_null() {
                    return Err(encrypted());
                }
                reply_to = v
                    .reply_to
                    .iter()
                    .filter(|r| !r.address.is_empty())
                    .map(|r| (r.name.clone(), r.address.clone()))
                    .collect();
                a.references = v.references.clone();
                a.message_id = v.message_id.clone().or(a.message_id);
                a.to.extend(v.delivered_to.iter().map(|d| d.to_lowercase()));
                a.sent_to = addresses(&v.to.to_string());
                quoted = Some((v.html.clone(), v.text.clone()));
            }
            // unread (offline): what the mirror saw of its structure
            Err(_) if a.encrypted => return Err(encrypted()),
            Err(_) => {}
        }
        let account = a.account_id.clone();
        let (ids, mine, delay) = self
            .read(move |c| {
                let ids: Vec<Identity> = c
                    .prepare("select id, lower(email), is_default, signature_html, signature_text, signature_is_html from identities where account_id = ?1")?
                    .query_map([account], |r| {
                        Ok(Identity { id: r.get(0)?, email: r.get(1)?, default: r.get(2)?, signature_html: r.get(3)?, signature_text: r.get(4)?, signature_is_html: r.get(5)? })
                    })?
                    .collect::<Result<_, _>>()?;
                let mine: Vec<String> = c.prepare("select lower(email) from identities")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok((ids, mine, reply_delay(c)?))
            })
            .await?;
        // as the reader's Reply: from the address that sent it (your own mail), else the one it came to, else the
        // account's default
        let from = a.from_addr.to_lowercase();
        let own = ids.iter().find(|i| i.email == from);
        let Some(me) = own
            .or_else(|| ids.iter().find(|i| a.to.contains(&i.email)))
            .or_else(|| ids.iter().find(|i| i.default))
            .or(ids.first())
        else {
            return Err(Error::Refused(Refusal::BadInput, "This account has no address to send from.".into()));
        };
        let who = if a.from_name.is_empty() { a.from_addr.clone() } else { a.from_name.clone() };
        let when = brevduva_time::moment(a.date)
            .map(|_| brevduva_time::format_local(a.date, "%-d %b %Y at %H:%M"))
            .unwrap_or_default();
        let (html, text) =
            reply_body(&typed, me, &who, &when, quoted.as_ref().map(|(h, t)| (h.as_deref(), t.as_str())));
        let targets = reply_targets(&a, own.is_some(), &reply_to, &mine);
        // the composer encrypts a reply by itself when the account says so and every recipient has a key: a reply
        // from a notification, which can't, is answered in the app instead
        if self.encryption_settings(&a.account_id).await?.auto_encrypt {
            let list = targets.iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>().join(",");
            if !self.security(&a.account_id, Some(&me.id), Some(&list)).await?["suggest"].is_null() {
                return Err(Error::Refused(
                    Refusal::BadInput,
                    "Your mail to them is encrypted automatically: answer it in Brevduva, so this reply is encrypted too.".into(),
                ));
            }
        }
        let to: Vec<String> = targets
            .into_iter()
            .map(|(name, address)| {
                crate::mail::compose::format_recipient(&crate::mail::compose::Recipient { name, address })
            })
            .collect();
        let subject = if a.subject.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("re:")) {
            a.subject.clone()
        } else {
            format!("Re: {}", a.subject)
        };
        let mut references = a.references.clone();
        if let Some(m) = &a.message_id
            && !references.contains(m)
        {
            references.push(m.clone());
        }
        let mut body = json!({ "identityId": me.id, "to": to, "subject": subject, "references": references, "delaySeconds": delay });
        if let Some(m) = &a.message_id {
            body["inReplyTo"] = m.clone().into();
        }
        match html {
            Some(h) => body["html"] = h.into(),
            None => body["text"] = text.into(),
        }
        let sent = self.send(&a.account_id, body).await?;
        // answered: read, and its notification goes with the next check
        if let Err(e) =
            self.bulk(json!({ "action": "read", "messageIds": [id], "folderId": a.folder_id.to_string() })).await
        {
            crate::note!("could not mark the answered message read: {e}");
        }
        Ok(sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_is_a_weekday_from_sunday_and_a_minute_of_the_day() {
        let z = brevduva_time::TimeZone::get("Europe/Stockholm").unwrap();
        let at = |ms: i64| clock_of(&brevduva_time::moment(ms).unwrap().to_zoned_datetime(z.clone()));
        assert_eq!(at(1_765_533_600_000), (5, 11 * 60)); // Friday 12 December 2025, 11:00 there
        assert_eq!(at(1_765_670_340_000), (0, 59)); // Sunday 14 December, 00:59 there
        let (day, minute) = local_clock();
        assert!(day < 7 && minute < 24 * 60);
    }

    /// An account with an Inbox (synced or not) and an Archive.
    fn setup(c: &rusqlite::Connection) {
        c.execute_batch(
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a1', 'Work', 'me@example.com', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
             insert into folders (id, account_id, path, name, special_use) values (10, 'a1', 'INBOX', 'Inbox', '\\Inbox');
             insert into folders (id, account_id, path, name, special_use) values (11, 'a1', 'Archive', 'Archive', '\\Archive');",
        )
        .unwrap();
    }

    fn mail(c: &rusqlite::Connection, id: i64, folder: i64, date: i64, seen: bool) {
        c.execute(
            "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen) values (?1, ?2, ?1, 'Hi', '', 'ann@example.com', ?3, ?4)",
            params![id, folder, date, seen],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn new_mail_once_then_done_when_read() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        let ids = |n: &Notices| n.new.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        core.store.with(|c| {
            setup(c);
            mail(c, 1, 10, now, false);
        });
        // the first sync isn't done: nothing, and not counted yet
        let n = core.desktop_notifications().await.unwrap();
        assert!(n.new.is_empty() && n.done.is_empty());
        core.store.with(|c| c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap());
        // first counted: what's there isn't new
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| {
            mail(c, 2, 10, now, false);
            mail(c, 3, 10, now, true); // read elsewhere already
            mail(c, 4, 10, now - 10 * 86_400_000, false); // old mail loaded
            mail(c, 5, 11, now, false); // not the Inbox
        });
        let n = core.desktop_notifications().await.unwrap();
        assert_eq!(ids(&n), vec!["2"]);
        assert_eq!(n.new[0].from, "ann@example.com");
        assert_eq!(n.new[0].account, "Work");
        assert!(n.new[0].can_archive);
        // once only
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // read: its notification goes
        core.store.with(|c| c.execute("update messages set seen = 1 where id = 2", []).unwrap());
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["2"]);
        assert!(core.desktop_notifications().await.unwrap().done.is_empty());
    }

    #[tokio::test]
    async fn a_muted_conversation_is_not_announced() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| {
            mail(c, 1, 10, now, false);
            mail(c, 2, 10, now, false);
            c.execute_batch(
                "update messages set thread_id = 7 where id = 1;
                 update messages set thread_id = 8 where id = 2;
                 insert into thread_keys (account_id, msgid, thread_id) values ('a1', '<start@x>', 7), ('a1', '<other@x>', 8);
                 insert into muted_keys (account_id, msgid, muted_at) values ('a1', '<start@x>', 0);",
            )
            .unwrap();
        });
        let n = core.desktop_notifications().await.unwrap();
        assert_eq!(n.new.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["2"]);
    }

    #[tokio::test]
    async fn a_muted_account_is_not_announced_and_its_notices_go() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        core.desktop_notifications().await.unwrap();
        core.store.with(|c| mail(c, 1, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new.len(), 1);
        let s = core.set_notify_settings(json!({ "mutedAccounts": ["a1"] })).await.unwrap();
        assert_eq!((s.muted_accounts, s.event_reminders), (vec!["a1".to_string()], true));
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["1"]);
        core.store.with(|c| mail(c, 2, 10, now, false));
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // back on: only mail from then on
        let s = core.set_notify_settings(json!({ "mutedAccounts": [], "eventReminders": false })).await.unwrap();
        assert_eq!((s.muted_accounts, s.event_reminders), (vec![], false));
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| mail(c, 3, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new[0].id, "3");
        assert!(core.notification_action(json!({ "id": "3", "action": "delete" })).await.is_err());
        assert!(matches!(
            core.notification_action(json!({ "id": "99", "action": "read" })).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
    }

    #[tokio::test]
    async fn switched_off_announces_nothing_and_takes_them_away() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        core.desktop_notifications().await.unwrap();
        core.store.with(|c| mail(c, 1, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new.len(), 1);
        core.set_prefs(crate::settings::PrefsPatch { notify_new_mail: Some(false), ..Default::default() })
            .await
            .unwrap();
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["1"]);
        core.store.with(|c| mail(c, 2, 10, now, false));
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        // back on: only mail from then on
        core.set_prefs(crate::settings::PrefsPatch { notify_new_mail: Some(true), ..Default::default() })
            .await
            .unwrap();
        assert!(core.desktop_notifications().await.unwrap().new.is_empty());
        core.store.with(|c| mail(c, 3, 10, now, false));
        assert_eq!(core.desktop_notifications().await.unwrap().new[0].id, "3");
        // moved out of the Inbox: its notification goes
        core.store.with(|c| c.execute("update messages set folder_id = 11 where id = 3", []).unwrap());
        assert_eq!(core.desktop_notifications().await.unwrap().done, vec!["3"]);
    }

    #[tokio::test]
    async fn with_the_split_inbox_only_important_mail_is_announced() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        core.store.with(|c| {
            setup(c);
            c.execute("update folders set last_synced_at = 1 where id = 10", []).unwrap();
        });
        core.desktop_notifications().await.unwrap();
        let from = |c: &rusqlite::Connection, id: i64, addr: &str, kind: &str| {
            mail(c, id, 10, now, false);
            c.execute("update messages set from_addr = ?2, category = ?3 where id = ?1", params![id, addr, kind])
                .unwrap();
        };
        core.store.with(|c| {
            c.execute("insert into contacts (account_id, email, to_count) values ('a1', 'bo@example.com', 2)", [])
                .unwrap();
            from(c, 1, "bo@example.com", "people"); // known
            from(c, 2, "new@example.com", "people"); // in the Screener
            from(c, 3, "news@shop.test", "newsletter");
            from(c, 4, "noreply@shop.test", "notification");
            from(c, 5, "old@example.com", "people");
            c.execute("insert into screener (address, decision, decided_at) values ('old@example.com', 'no', 0)", [])
                .unwrap();
        });
        // off: everything but a refused sender's mail (on its way to Junk)
        let ids = |n: Notices| n.new.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(core.desktop_notifications().await.unwrap()), ["1", "2", "3", "4"]);
        core.set_split_inbox(json!({ "splitInbox": true })).await.unwrap();
        core.store.with(|c| {
            from(c, 6, "bo@example.com", "people");
            from(c, 7, "new@example.com", "people");
            from(c, 8, "news@shop.test", "newsletter");
        });
        assert_eq!(ids(core.desktop_notifications().await.unwrap()), ["6"]);
    }

    #[test]
    fn an_inboxs_newest_message_is_found_by_an_index() {
        let c = crate::followups::tests::db();
        let plan: Vec<String> = c
            .prepare("explain query plan select max(id) from messages where folder_id = 1")
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(plan, ["SEARCH messages USING COVERING INDEX messages_folder_id (folder_id=?)"]);
    }

    #[test]
    fn quiet_hours_by_the_day_they_start_on() {
        let q = Quiet {
            on: true,
            from: "18:00".into(),
            to: "08:00".into(),
            days: vec![1, 2, 3, 4, 5],
            all_day: vec![],
            vips_through: true,
        };
        let (sun, mon, fri, sat) = (0, 1, 5, 6);
        let at = |h: u16, m: u16| h * 60 + m;
        // a weekday evening, and on past midnight into the next morning
        assert!(is_quiet(&q, mon, at(18, 0)));
        assert!(is_quiet(&q, mon, at(23, 59)));
        assert!(is_quiet(&q, 2, at(0, 0)));
        assert!(is_quiet(&q, 2, at(7, 59)));
        assert!(!is_quiet(&q, 2, at(8, 0)));
        assert!(!is_quiet(&q, mon, at(17, 59)));
        // Friday evening goes on into Saturday morning; Sunday evening isn't one, so Monday morning isn't quiet
        assert!(is_quiet(&q, sat, at(3, 0)));
        assert!(!is_quiet(&q, sat, at(18, 30)));
        assert!(!is_quiet(&q, sun, at(20, 0)));
        assert!(!is_quiet(&q, mon, at(3, 0)));
        assert!(is_quiet(&q, fri, at(22, 0)));
        // whole days (weekends)
        let weekend = Quiet { all_day: vec![sat, sun], days: (0..7).collect(), ..q.clone() };
        assert!(is_quiet(&weekend, sat, at(12, 0)) && is_quiet(&weekend, sun, at(12, 0)));
        assert!(is_quiet(&weekend, mon, at(3, 0)) && !is_quiet(&weekend, mon, at(12, 0)));
        // hours within a day, and none at all
        let day = Quiet { from: "12:00".into(), to: "13:30".into(), days: vec![mon], ..q.clone() };
        assert!(is_quiet(&day, mon, at(12, 0)) && is_quiet(&day, mon, at(13, 29)));
        assert!(!is_quiet(&day, mon, at(13, 30)) && !is_quiet(&day, 2, at(12, 30)));
        assert!(!is_quiet(&Quiet { to: "18:00".into(), ..q.clone() }, mon, at(18, 0)));
        assert!(!is_quiet(&Quiet { on: false, ..weekend }, sat, at(12, 0)));
        assert_eq!(
            (minutes("8:05"), minutes("23:59"), minutes("24:00"), minutes("12:5"), minutes("ab:cd")),
            (Some(485), Some(1439), None, None, None)
        );
    }

    /// The setup's account, synced and counted, with a folder shared with you (12) and another account (a2).
    async fn counted(core: &Core) {
        core.store.with(|c| {
            setup(c);
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a2', 'Home', 'me@home.test', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
                 insert into folders (id, account_id, path, name, special_use) values (20, 'a2', 'INBOX', 'Inbox', '\\Inbox');
                 insert into folders (id, account_id, path, name, namespace) values (12, 'a1', 'Shared/Team', 'Team', 'other');
                 update folders set last_synced_at = 1;",
            )
            .unwrap();
        });
        core.desktop_notifications().await.unwrap();
    }

    fn ids(n: &Notices) -> Vec<&str> {
        n.new.iter().map(|m| m.id.as_str()).collect()
    }

    #[tokio::test]
    async fn any_folder_can_be_announced_and_an_inbox_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        counted(&core).await;
        core.store.with(|c| {
            mail(c, 1, 12, now, false); // the shared folder: not announced unless switched on
            mail(c, 2, 20, now, false);
        });
        assert_eq!(ids(&core.desktop_notifications().await.unwrap()), ["2"]);
        // switched on: counted from then (what is there isn't new), then announced with its name
        let s = core.set_notify_settings(json!({ "folders": { "12": true, "20": false } })).await.unwrap();
        assert_eq!(s.folders, BTreeMap::from([("12".to_string(), true), ("20".to_string(), false)]));
        let n = core.desktop_notifications().await.unwrap();
        assert!(n.new.is_empty());
        assert_eq!(n.done, ["2"]); // the Inbox switched off: its notice goes
        core.store.with(|c| {
            mail(c, 3, 12, now, false);
            mail(c, 4, 20, now, false);
            mail(c, 5, 10, now, false);
        });
        let n = core.desktop_notifications().await.unwrap();
        assert_eq!(ids(&n), ["5", "3"]);
        assert_eq!((n.new[0].folder.as_deref(), n.new[0].can_archive), (None, true));
        assert_eq!((n.new[1].folder.as_deref(), n.new[1].can_archive), (Some("Team"), false));
        // switched off again: its notices go too
        core.set_notify_settings(json!({ "folders": {} })).await.unwrap();
        assert_eq!(core.desktop_notifications().await.unwrap().done, ["3"]);
        assert!(core.set_notify_settings(json!({ "folders": { "Inbox": true } })).await.is_err());
        assert!(core.set_notify_settings(json!({ "folders": { "12": "yes" } })).await.is_err());
    }

    /// The background cycle syncs the folders switched on (other than an Inbox), unless the account is muted.
    #[tokio::test]
    async fn folders_switched_on_are_synced_in_the_background() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        counted(&core).await;
        assert!(core.announced_folders("a1").await.unwrap().is_empty());
        core.set_notify_settings(json!({ "folders": { "12": true, "11": false, "10": true, "20": true } }))
            .await
            .unwrap();
        assert_eq!(core.announced_folders("a1").await.unwrap(), ["12"]);
        assert!(core.announced_folders("a2").await.unwrap().is_empty());
        core.set_notify_settings(json!({ "mutedAccounts": ["a1"] })).await.unwrap();
        assert!(core.announced_folders("a1").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn only_from_vips_for_one_account() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        counted(&core).await;
        core.add_vips(json!({ "addresses": ["vip@example.com"] })).await.unwrap();
        let s = core.set_notify_settings(json!({ "vipOnlyAccounts": ["a1", "a1", ""] })).await.unwrap();
        assert_eq!(s.vip_only_accounts, ["a1"]);
        core.store.with(|c| {
            mail(c, 1, 10, now, false);
            mail(c, 2, 10, now, false);
            c.execute("update messages set from_addr = 'VIP@example.com' where id = 2", []).unwrap();
            mail(c, 3, 20, now, false); // the other account: everything
        });
        let n = core.desktop_notifications().await.unwrap();
        assert_eq!(ids(&n), ["2", "3"]);
        assert_eq!((n.new[0].vip, n.new[1].vip), (true, false));
    }

    #[tokio::test]
    async fn in_quiet_hours_mail_is_quiet_unless_a_vip_gets_through() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = now_ms();
        counted(&core).await;
        core.add_vips(json!({ "addresses": ["vip@example.com"] })).await.unwrap();
        let s = core
            .set_notify_settings(json!({ "quiet": { "on": true, "from": "22:00", "to": "07:00", "days": [5, 1, 5] } }))
            .await
            .unwrap();
        assert_eq!(
            s.quiet,
            Quiet {
                on: true,
                from: "22:00".into(),
                to: "07:00".into(),
                days: vec![1, 5],
                all_day: vec![0, 6],
                vips_through: true
            }
        );
        let add = |id: i64, from: &str| {
            core.store.with(|c| {
                mail(c, id, 10, now, false);
                c.execute("update messages set from_addr = ?2 where id = ?1", params![id, from]).unwrap();
            })
        };
        let quiet = |n: Notices| n.new.into_iter().map(|m| (m.id, m.quiet)).collect::<Vec<_>>();
        add(1, "ann@example.com");
        add(2, "vip@example.com");
        // Saturday 06:00 (Friday night's hours, and a whole quiet day)
        let check = |clock: (u8, u16)| core.store.with(|c| notices(c, now, clock).unwrap());
        assert_eq!(quiet(check((6, 360))), [("1".to_string(), true), ("2".to_string(), false)]);
        core.set_notify_settings(json!({ "quiet": { "vipsThrough": false } })).await.unwrap();
        add(3, "vip@example.com");
        assert_eq!(quiet(check((2, 23 * 60))), [("3".to_string(), false)]); // Tuesday evening isn't quiet
        add(4, "vip@example.com");
        assert_eq!(quiet(check((1, 23 * 60))), [("4".to_string(), true)]);
        assert!(core.set_notify_settings(json!({ "quiet": { "from": "25:00" } })).await.is_err());
        assert!(core.set_notify_settings(json!({ "quiet": { "days": [7] } })).await.is_err());
        assert!(core.set_notify_settings(json!({ "quiet": true })).await.is_err());
        assert!(!core.notify_settings().await.unwrap().quiet.vips_through);
    }

    #[test]
    fn a_quick_reply_is_written_as_the_composer_writes_one() {
        let me = Identity {
            id: String::new(),
            email: "me@example.com".into(),
            default: true,
            signature_html: "<p>Anna <b>A</b></p>".into(),
            signature_text: "Anna A".into(),
            signature_is_html: false,
        };
        let (html, _) =
            reply_body("Yes!\n\nSee you", &me, "Bo", "1 May 2026 at 10:00", Some((Some("<p>Lunch?</p>"), "Lunch?")));
        assert_eq!(
            html.unwrap(),
            "<p>Yes!</p><p>See you</p><div data-signature=\"true\"><p>Anna <b>A</b></p></div><p>On 1 May 2026 at 10:00, Bo wrote:</p><blockquote><p>Lunch?</p></blockquote>"
        );
        // a plain-text message is answered in plain text
        let (html, text) = reply_body("Yes!", &me, "Bo <b>", "1 May", Some((None, "Lunch?\n\nOr not")));
        assert!(html.is_none());
        assert_eq!(text, "Yes!\n\n-- \nAnna A\n\nOn 1 May, Bo <b> wrote:\n> Lunch?\n>\n> Or not");
        // offline (nothing to quote): rich text, signature only
        let bare = Identity { signature_html: String::new(), signature_text: String::new(), ..me };
        assert_eq!(reply_body("ok", &bare, "Bo", "", None).0.unwrap(), "<p>ok</p>");
    }

    /// An account whose server isn't there (offline), with an Inbox.
    async fn offline_account() -> (Core, String, tempfile::TempDir) {
        use crate::accounts::{AccountInput, ServerInput};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let server = |port: i64| ServerInput {
            host: "127.0.0.1".into(),
            port,
            security: "none".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let a = core
            .add_account(AccountInput {
                name: "Work".into(),
                sender_name: Some("Me".into()),
                email: "me@example.com".into(),
                imap: server(1),
                smtp: server(1),
                sync_months: None,
            })
            .await
            .unwrap();
        core.store.with(|c| c.execute("insert into folders (id, account_id, path, name, special_use) values (10, ?1, 'INBOX', 'Inbox', '\\Inbox')", [&a.id]).unwrap());
        (core, a.id, dir)
    }

    async fn waiting_to(core: &Core) -> Vec<String> {
        let w = serde_json::to_value(core.outbox().await.unwrap()).unwrap();
        w.as_array().unwrap().iter().map(|m| m["to"].to_string()).collect()
    }

    #[tokio::test]
    async fn a_quick_reply_never_answers_encrypted_mail_unencrypted() {
        let (core, _, _dir) = offline_account().await;
        // offline, the body can't be read: the mirror says it is encrypted
        core.store.with(|c| {
            c.execute(
                "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen, to_addrs, encrypted)
                 values (1, 10, 1, '...', 'Bo', 'bo@example.com', 0, 0, '[{\"name\":\"\",\"address\":\"me@example.com\"}]', 1)",
                [],
            )
            .unwrap()
        });
        let r = core.quick_reply(json!({ "id": "1", "text": "Yes" })).await;
        assert!(matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m.contains("encrypted")), "{r:?}");
        assert!(waiting_to(&core).await.is_empty());
        let seen: bool =
            core.store.with(|c| c.query_row("select seen from messages where id = 1", [], |r| r.get(0)).unwrap());
        assert!(!seen, "a refused reply leaves it unread");
    }

    #[tokio::test]
    async fn a_quick_reply_goes_where_the_composers_reply_goes() {
        let (core, account, _dir) = offline_account().await;
        core.store.with(|c| {
            // your own sent mail: to its recipients, not to yourself
            c.execute(
                "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen, to_addrs, cc_addrs)
                 values (1, 10, 1, 'Plans', 'Me', 'me@example.com', 0, 0,
                         '[{\"name\":\"Bo\",\"address\":\"bo@example.com\"},{\"name\":\"\",\"address\":\"Me@example.com\"}]',
                         '[{\"name\":\"\",\"address\":\"cy@example.com\"}]')",
                [],
            )
            .unwrap();
            c.execute("insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen) values (2, 10, 2, 'Hi', 'Ann', 'ann@example.com', 0, 0)", [])
                .unwrap();
        });
        core.quick_reply(json!({ "id": "1", "text": "Yes" })).await.unwrap();
        assert_eq!(waiting_to(&core).await, vec![json!(["bo@example.com"]).to_string()]);
        // every Reply-To address (the body read from the cache)
        let raw = b"From: Ann <ann@example.com>\r\nTo: me@example.com\r\nReply-To: Team <team@example.com>, boss@example.com\r\nSubject: Hi\r\nMessage-ID: <h@example.com>\r\n\r\nHello\r\n";
        let body = crate::mail::body::parse(raw);
        core.store_body(2, crate::reading::Cached { body, safe: None }).await.unwrap();
        core.quick_reply(json!({ "id": "2", "text": "Yes" })).await.unwrap();
        let to = waiting_to(&core).await;
        assert!(to.contains(&json!(["team@example.com", "boss@example.com"]).to_string()), "{to:?}");
        // "encrypt automatically" and a recipient with a key: answered in the app
        core.set_encryption(&account, json!({ "autoEncrypt": true })).await.unwrap();
        let bo = crate::secure::pgp::pgp_generate("Bo", &["bo@example.com".into()], "bos passphrase").unwrap();
        let file = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bo.key.public_data.as_bytes());
        core.import_keys(&account, json!({ "files": [{ "name": "bo.asc", "contentBase64": file }] })).await.unwrap();
        core.store.with(|c| c.execute("update messages set seen = 0 where id = 1", []).unwrap());
        let r = core.quick_reply(json!({ "id": "1", "text": "Again" })).await;
        assert!(
            matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m.contains("encrypted automatically")),
            "{r:?}"
        );
        assert_eq!(waiting_to(&core).await.len(), 2);
    }

    #[tokio::test]
    async fn a_quick_reply_waits_in_the_outbox_and_the_message_is_read() {
        use crate::accounts::{AccountInput, ServerInput};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        // a server that isn't there: the message is answered from the mirror's headers, and the reply waits
        let server = |port: i64| ServerInput {
            host: "127.0.0.1".into(),
            port,
            security: "none".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let a = core
            .add_account(AccountInput {
                name: "Work".into(),
                sender_name: Some("Me".into()),
                email: "me@example.com".into(),
                imap: server(1),
                smtp: server(1),
                sync_months: None,
            })
            .await
            .unwrap();
        core.store.with(|c| {
            c.execute("insert into folders (id, account_id, path, name, special_use) values (10, ?1, 'INBOX', 'Inbox', '\\Inbox')", [&a.id]).unwrap();
            c.execute(
                "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen, message_id, refs, to_addrs)
                 values (1, 10, 1, 'Lunch?', 'Bo', 'bo@example.com', 0, 0, '<m1@example.com>', '[\"<m0@example.com>\"]', '[{\"name\":\"\",\"address\":\"me@example.com\"}]')",
                [],
            )
            .unwrap();
        });
        assert_eq!(core.notify_settings().await.unwrap().reply_delay, 10);
        core.set_notify_settings(json!({ "replyDelay": 30 })).await.unwrap();
        assert!(core.set_notify_settings(json!({ "replyDelay": 61 })).await.is_err());
        assert!(core.quick_reply(json!({ "id": "1", "text": "  " })).await.is_err());
        assert!(matches!(
            core.quick_reply(json!({ "id": "9", "text": "Yes" })).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
        let r = core.quick_reply(json!({ "id": "1", "text": "Yes, at noon" })).await.unwrap();
        assert_eq!(r["queued"], true);
        let waiting = core.outbox().await.unwrap();
        let w = serde_json::to_value(&waiting).unwrap();
        assert_eq!(w[0]["subject"], "Re: Lunch?");
        assert!(w[0]["to"].to_string().contains("bo@example.com"), "{w}");
        let wait = brevduva_time::rfc3339_ms(w[0]["sendAt"].as_str().unwrap()).unwrap() - now_ms();
        assert!((20_000..=31_000).contains(&wait), "{wait}");
        let seen: bool =
            core.store.with(|c| c.query_row("select seen from messages where id = 1", [], |r| r.get(0)).unwrap());
        assert!(seen);
    }
}
