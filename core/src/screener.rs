//! The split inbox and the Screener (as HEY's and Gmail's tabs). Each message has a kind, kept when it is mirrored
//! (`messages.category`, from its headers: core/mail/src/category.rs): from a person, a newsletter or a notification.
//! With the split inbox on (`split_inbox` in the settings, off unless switched on), the Inbox shows it as tabs:
//!  - Important: mail from people you know
//!  - Newsletters, Notifications: by kind
//!  - the Screener: mail from a person who never wrote to you before, one row per sender, until you decide: Yes (a
//!    known sender from then on), Newsletter (their mail is a newsletter from then on) or No (their mail goes to Junk:
//!    what is in the Inbox now, by the usual bulk move, and new mail by a filter on the server where filters can be
//!    changed, and by the sync otherwise). Every decision can be undone.
//!
//! A sender is known when you wrote to them (they are in a Sent folder's To or Cc: the `contacts` the sync keeps), they
//! are in an address book, you starred or answered mail from them, they are you, or you said Yes. Decisions are by
//! address, the same for every account. No is refused for a sender known by what you did (or a VIP), and a No is
//! forgotten when its sender becomes one ([`Core::forgive_known`]). Your own mail, and replies in a conversation you took part in, are always
//! from a person: settled when the mail is stored ([`settle`]). Mail mirrored before kinds were kept has none (it counts
//! as from a person you know); the newest of each Inbox is fetched again bit by bit by the sync ([`backfill_batch`]).
//!
//! Anyone can write a known address into From. Mail whose sender the account's own server could not confirm
//! (senders.rs) keeps its tab but loses what knowing the sender gives it: the list marks it "Not verified", the reader
//! says the sender could not be confirmed, it is not announced as Important mail, it joins no conversations together
//! (threads.rs), and it is never settled as from a person by its From address or the conversation it names. It is not
//! sent to the Screener: decisions there are by address, so they can't settle a doubt about one message (Yes is already
//! the sender's decision, and No is refused for someone you know), and it would wait there with no way out.

use serde::Serialize;
use serde_json::{Value, json};

use crate::compose::In;
use crate::mail::category::Category;
use crate::mail::imap::Session;
use crate::sieve::script::{Action, Condition, Config, Rule};
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Event, Refusal, store};

/// The setting that turns the split inbox on ("1").
pub(crate) const SPLIT_INBOX: &str = "split_inbox";
/// Of each Inbox, the newest this many messages get a kind when they had none.
const BACKFILL_WINDOW: i64 = 2000;
/// At most this many of them per sync of the Inbox.
const BACKFILL_BATCH: i64 = 200;
/// The Screener lists at most this many senders.
const MAX_SENDERS: i64 = 200;
/// How long a decision waits for the server's filters to follow, before it answers (they go on in the background).
const FILTER_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The lower-case address of the sender of `m`, as SQL. (As the index of starred and answered mail has it.)
fn sender(m: &str) -> String {
    format!("lower({m}.from_addr)")
}

/// SQL that is true when the lower-case address `a` (an SQL expression) is a known sender. Each part is a list worked
/// out once per query, so it costs a lookup per row.
pub(crate) fn known_sql(a: &str) -> String {
    format!("({a} in (select address from screener where decision = 'yes') or {})", known_by_you_sql(a))
}

/// SQL that is true when the lower-case address `a` is known by what you did, whatever the Screener says: you wrote to
/// them, they are in an address book, you starred or answered their mail, or they are you. Mail from them is never
/// sent to Junk by a No (nor is a VIP's).
///
/// Only what is yours counts: an address book you own and can write (not one shared with you, nor one the server makes
/// up from everyone's profiles), and mail in your own folders (not a folder someone shares with you, whose flags may be
/// theirs). Someone else could otherwise put any sender there and so cancel your No, as the `contacts` list
/// leaves shared folders out (sync.rs).
pub(crate) fn known_by_you_sql(a: &str) -> String {
    format!(
        "({a} in (select email from contacts where to_count > 0)
          or {a} in (select lower(email) from identities union select lower(email) from accounts)
          or {a} in (select lower(j.value) from dav_contacts k join dav_collections dc on dc.id = k.collection_id, json_each(k.emails) j
                      where dc.enabled and not dc.read_only and not dc.shared)
          or {a} in (select lower(km.from_addr) from messages km join folders kf on kf.id = km.folder_id
                      where kf.namespace = 'personal' and (km.flagged or instr(km.flags, 'Answered') > 0)))"
    )
}

/// SQL for the kind of the message `m`: its own, unless you filed its sender as a newsletter; none counts as from a
/// person.
pub fn kind_sql(m: &str) -> String {
    let a = sender(m);
    format!(
        "(case when {a} in (select address from screener where decision = 'newsletter') then 'newsletter' else coalesce({m}.category, 'people') end)"
    )
}

/// SQL that is true when the message `m` waits in the Screener: from a person, unknown, not decided about, not a VIP.
pub fn screened_sql(m: &str) -> String {
    let a = sender(m);
    format!(
        "(coalesce({m}.category, '') = 'people' and instr({m}.from_addr, '@') > 0 and {a} not in (select address from screener) and not {} and not {})",
        known_sql(&a),
        crate::vips::vip_sql(&a)
    )
}

/// One of the split inbox's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Important,
    Newsletters,
    Notifications,
    Screener,
}

impl Tab {
    /// The tab a list's `category=` names.
    pub fn parse(s: &str) -> Option<Tab> {
        match s {
            "important" => Some(Tab::Important),
            "newsletters" => Some(Tab::Newsletters),
            "notifications" => Some(Tab::Notifications),
            "screener" => Some(Tab::Screener),
            _ => None,
        }
    }
}

/// SQL that is true when the message `m` is in the tab. A VIP's mail is always Important (vips.rs).
pub fn tab_sql(m: &str, tab: Tab) -> String {
    let vip = crate::vips::from_vip_sql(m);
    match tab {
        Tab::Important => format!("({vip} or ({} = 'people' and not {}))", kind_sql(m), screened_sql(m)),
        Tab::Newsletters => format!("({} = 'newsletter' and not {vip})", kind_sql(m)),
        Tab::Notifications => format!("({} = 'notification' and not {vip})", kind_sql(m)),
        Tab::Screener => screened_sql(m),
    }
}

/// Of the messages `ids` of `account`, the ones a person wrote after all, whatever their headers say: your own (in Sent
/// or Drafts, or from one of your addresses) and replies in a conversation you took part in (one with a message in
/// Sent). Marks them; returns how many changed. Mail whose sender could not be confirmed is only settled in Sent or
/// Drafts: anyone can write your address into From, or name your conversation in References.
pub(crate) fn settle(c: &rusqlite::Connection, account: &str, ids: &[i64]) -> rusqlite::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    c.execute(
        "update messages set category = 'people'
          where id in (select value from json_each(?2)) and category is not null and category <> 'people'
            and (folder_id in (select id from folders where account_id = ?1 and special_use in ('\\Sent', '\\Drafts'))
              or (not unverified and lower(from_addr) in (select lower(email) from identities where account_id = ?1 union select lower(email) from accounts where id = ?1))
              or (not unverified and thread_id in (select s.thread_id from messages s join folders sf on sf.id = s.folder_id
                                where sf.account_id = ?1 and sf.special_use = '\\Sent' and s.thread_id is not null)))",
        params![account, serde_json::to_string(ids).unwrap_or_default()],
    )
}

/// The next messages of the folder `fid` (an Inbox) to fetch the kind of: those without one among its newest
/// [`BACKFILL_WINDOW`], newest first, at most [`BACKFILL_BATCH`].
pub(crate) fn backfill_batch(c: &rusqlite::Connection, fid: i64) -> rusqlite::Result<Vec<u32>> {
    c.prepare(
        "select uid from (select uid, category, date, id from messages where folder_id = ?1 and uid > 0 order by date desc, id desc limit ?2)
          where category is null order by date desc, id desc limit ?3",
    )?
    .query_map(params![fid, BACKFILL_WINDOW, BACKFILL_BATCH], |r| r.get(0))?
    .collect()
}

/// Keeps the kinds fetched for messages of the folder `fid` that had none (and settles them, as new mail is).
pub(crate) fn set_categories(
    c: &mut rusqlite::Connection,
    fid: i64,
    found: &[(u32, Category)],
) -> rusqlite::Result<usize> {
    let tx = c.transaction()?;
    let account: String = tx.query_row("select account_id from folders where id = ?1", [fid], |r| r.get(0))?;
    let mut ids = Vec::new();
    {
        let mut q = tx.prepare(
            "update messages set category = ?3 where folder_id = ?1 and uid = ?2 and category is null returning id",
        )?;
        for (uid, cat) in found {
            if let Some(id) = q.query_row(params![fid, uid, cat.as_str()], |r| r.get::<_, i64>(0)).optional()? {
                ids.push(id);
            }
        }
    }
    settle(&tx, &account, &ids)?;
    tx.commit()?;
    Ok(ids.len())
}

/// Of the messages `found` of the folder `fid` (each with when the server received it, its INTERNALDATE, when it said),
/// those from a sender you said No to that came after you did: the ones to move to Junk. Only for an Inbox.
/// "Came after" is told by when the server received it (the Date header is the sender's to set, and can be backdated),
/// and the message must also have been mirrored after the decision (by its id). A message moved into the Inbox, such
/// as one taken out of Junk on a phone, gets a new id here but keeps when it was received: it stays. A sender you have
/// come to know (or made a VIP) since is not sent to Junk either.
pub(crate) fn new_from_refused(
    c: &rusqlite::Connection,
    fid: i64,
    found: &[(i64, Option<i64>)],
) -> rusqlite::Result<Vec<i64>> {
    let a = sender("m");
    c.prepare(&format!(
        "select m.id from messages m join folders f on f.id = m.folder_id join screener s on s.address = lower(m.from_addr)
           join json_each(?2) n on json_extract(n.value, '$[0]') = m.id
          where m.folder_id = ?1 and f.special_use = '\\Inbox' and s.decision = 'no' and m.id > s.decided_id
            and coalesce(json_extract(n.value, '$[1]') > s.decided_at, 1)
            and not {} and not {}",
        known_by_you_sql(&a),
        crate::vips::vip_sql(&a)
    ))?
    .query_map(params![fid, serde_json::to_string(found).unwrap_or_default()], |r| r.get(0))?
    .collect()
}

/// The senders you said No to whom you have come to know since (or made a VIP): their No is to be forgotten.
pub(crate) fn refused_but_known(c: &rusqlite::Connection) -> rusqlite::Result<Vec<String>> {
    c.prepare(&format!(
        "select s.address from screener s where s.decision = 'no' and ({} or {})",
        known_by_you_sql("s.address"),
        crate::vips::vip_sql("s.address")
    ))?
    .query_map([], |r| r.get(0))?
    .collect()
}

/// What a change of the Screener's filters is for.
enum Follow {
    /// A decision: a No (`refuse`) or not.
    Decided { refuse: bool },
    /// The decision was forgotten; these accounts had its rule.
    Forgotten(Vec<String>),
}

/// A change to one account's filters: add a sender's rule (filing into the Junk folder given), or take it out.
#[derive(Debug, Clone)]
enum Edit {
    Add(String, String),
    Remove(String),
}

impl Edit {
    fn apply(self, cfg: &mut Config) -> bool {
        match self {
            Edit::Add(address, junk) => add_refusal(cfg, &address, &junk),
            Edit::Remove(address) => remove_refusal(cfg, &address),
        }
    }
}

/// The filter rule's id for a sender you said No to (at most 40 characters, as the filters allow).
fn rule_id(address: &str) -> String {
    // FNV-1a: the same address gives the same id on every computer
    let h = address.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("screener-{h:016x}")
}

/// Whether a filter rule is the sender's Screener rule: by its id, or (read back from the script alone, where rules
/// get ids by their place) by what it is: named "Screener: …" and testing that the sender is exactly this address.
fn is_refusal(r: &Rule, address: &str) -> bool {
    r.id == rule_id(address)
        || (r.name.starts_with("Screener:")
            && matches!(r.conditions.as_slice(), [c] if c.field == "from" && c.op == "address-is" && c.value.eq_ignore_ascii_case(address)))
}

/// Adds the rule that files the sender's mail into `junk` (first, so no other rule files it elsewhere). False when it
/// is there already, or the filters are full.
pub(crate) fn add_refusal(cfg: &mut Config, address: &str, junk: &str) -> bool {
    let id = rule_id(address);
    if cfg.rules.iter().any(|r| is_refusal(r, address))
        || cfg.rules.len() >= 50
        || address.chars().count() > 200
        || junk.encode_utf16().count() > 200
    {
        return false;
    }
    let name: String = format!("Screener: {address}").chars().take(80).collect();
    cfg.rules.insert(
        0,
        Rule {
            id,
            name,
            enabled: true,
            matching: "all".into(),
            // the sender's address exactly (any case): not a header that merely contains it (jumbo@x.test)
            conditions: vec![Condition::new("from", "address-is", address)],
            actions: vec![
                Action { kind: "move".into(), value: junk.into() },
                Action { kind: "stop".into(), value: String::new() },
            ],
        },
    );
    true
}

/// Takes the sender's rule out again. False when there was none.
pub(crate) fn remove_refusal(cfg: &mut Config, address: &str) -> bool {
    let before = cfg.rules.len();
    cfg.rules.retain(|r| !is_refusal(r, address));
    cfg.rules.len() != before
}

/// The unread mail in each tab, and the senders waiting in the Screener.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub important: i64,
    pub newsletters: i64,
    pub notifications: i64,
    pub screener: i64,
}

/// A sender waiting in the Screener.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Waiting {
    pub address: String,
    pub name: String,
    /// Their newest message here: its subject, date and id.
    pub subject: String,
    pub date: String,
    pub message_id: String,
    pub account_id: String,
    pub folder_id: String,
    /// Their messages here, and how many are unread.
    pub count: i64,
    pub unread: i64,
}

/// `GET /api/screener`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screener {
    pub split_inbox: bool,
    pub counts: Counts,
    pub senders: Vec<Waiting>,
}

/// What a decision did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decided {
    pub address: String,
    pub decision: String,
    /// Messages moved to Junk (No), and the Undo tokens of those moves (`POST /api/undo/{token}`), one per account.
    pub moved: usize,
    pub undo: Vec<String>,
    /// For No: whether a filter on the mail server now files their new mail into Junk ("added"), the filters could not
    /// be changed ("none": the app moves it when it syncs), or they are still being changed ("pending").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<&'static str>,
    /// For No: the accounts whose mail from them could not be moved to Junk (it stays in their Inbox). Left out when
    /// every move went.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
}

/// Why a No is refused: the sender is someone you know.
pub const KNOWN_SENDER: &str = "You know this sender (a contact, a VIP, someone you wrote to or one of your own addresses), so their mail is not sent to Junk.";

/// An account with mail from a sender you decided about: the account, its Junk folder's id and path, and the messages
/// from them in its Inbox (each with its folder).
type Found = (String, Option<(i64, String)>, Vec<(i64, i64)>);

/// The Inbox folders a view covers, as SQL on `f` (one account's, or every account's).
fn scope(account: Option<&str>) -> (String, String) {
    match account {
        Some(a) => ("f.special_use = '\\Inbox' and f.account_id = ?1".into(), a.to_string()),
        None => ("f.special_use = '\\Inbox' and ?1 = ?1".into(), String::new()),
    }
}

fn counts(c: &rusqlite::Connection, account: Option<&str>) -> rusqlite::Result<Counts> {
    let (scope, a) = scope(account);
    c.query_row(
        &format!(
            "select coalesce(sum(not m.seen and {}), 0), coalesce(sum(not m.seen and {}), 0),
                    coalesce(sum(not m.seen and {}), 0), count(distinct case when {} then lower(m.from_addr) end)
               from messages m join folders f on f.id = m.folder_id where {scope}",
            tab_sql("m", Tab::Important),
            tab_sql("m", Tab::Newsletters),
            tab_sql("m", Tab::Notifications),
            screened_sql("m"),
        ),
        [a],
        |r| Ok(Counts { important: r.get(0)?, newsletters: r.get(1)?, notifications: r.get(2)?, screener: r.get(3)? }),
    )
}

fn waiting(c: &rusqlite::Connection, account: Option<&str>) -> rusqlite::Result<Vec<Waiting>> {
    let (scope, a) = scope(account);
    c.prepare(&format!(
        "select a, from_name, subject, date, id, account_id, folder_id, n, unread from (
           select lower(m.from_addr) a, m.from_name, m.subject, m.date, m.id, f.account_id, m.folder_id,
                  row_number() over (partition by lower(m.from_addr) order by m.date desc, m.id desc) rn,
                  count(*) over (partition by lower(m.from_addr)) n, sum(not m.seen) over (partition by lower(m.from_addr)) unread
             from messages m join folders f on f.id = m.folder_id where {scope} and {})
          where rn = 1 order by date desc, id desc limit {MAX_SENDERS}",
        screened_sql("m")
    ))?
    .query_map([a], |r| {
        Ok(Waiting {
            address: r.get(0)?,
            name: crate::messages::shown(r.get(1)?),
            subject: crate::messages::shown_subject(r.get(2)?),
            date: store::iso(r.get(3)?),
            message_id: r.get::<_, i64>(4)?.to_string(),
            account_id: r.get(5)?,
            folder_id: r.get::<_, i64>(6)?.to_string(),
            count: r.get(7)?,
            unread: r.get(8)?,
        })
    })?
    .collect()
}

/// Whether the split inbox is on.
pub(crate) fn split_on(c: &rusqlite::Connection) -> rusqlite::Result<bool> {
    Ok(c.query_row("select value from settings where key = ?1", [SPLIT_INBOX], |r| r.get::<_, String>(0))
        .optional()?
        .as_deref()
        == Some("1"))
}

/// A decision's address as kept: trimmed, lower case; None when it isn't an address.
pub(crate) fn address_of(s: &str) -> Option<String> {
    let a = s.trim().to_lowercase();
    let ok = a.len() <= 320
        && a.split_once('@').is_some_and(|(l, d)| !l.is_empty() && !d.is_empty() && !d.contains('@'))
        && !a.chars().any(char::is_whitespace);
    ok.then_some(a)
}

impl Core {
    /// `GET /api/screener?accountId=`: whether the split inbox is on, its counts, and the senders waiting in the
    /// Screener, for one account's Inbox or (without `accountId`) every Inbox.
    pub async fn screener(&self, account: Option<&str>) -> Result<Screener, Error> {
        let account = account.filter(|a| !a.is_empty()).map(str::to_string);
        self.read(move |c| {
            Ok(Screener {
                split_inbox: split_on(c)?,
                counts: counts(c, account.as_deref())?,
                senders: waiting(c, account.as_deref())?,
            })
        })
        .await
    }

    /// `PATCH /api/screener` `{ splitInbox }`: turns the split inbox on or off.
    pub async fn set_split_inbox(&self, input: Value) -> Result<Screener, Error> {
        let mut i = In::new(&input);
        let on = i.bool("splitInbox");
        if on.is_none() && i.issues.is_empty() {
            i.issue(&["splitInbox"], "Required");
        }
        i.done()?;
        self.set_setting(SPLIT_INBOX, on.filter(|o| *o).map(|_| "1")).await?;
        self.screener(None).await
    }

    /// `POST /api/screener` `{ address, decision: "yes" | "no" | "newsletter" }`: decides about a sender (again).
    pub async fn decide(&self, input: Value) -> Result<Decided, Error> {
        let mut i = In::new(&input);
        let raw = i.string("address").unwrap_or_default();
        let decision = i.string("decision").unwrap_or_default();
        let address = address_of(&raw);
        if address.is_none() {
            i.issue(&["address"], "Invalid email");
        }
        if !["yes", "no", "newsletter"].contains(&decision.as_str()) {
            i.issue(&["decision"], "Invalid enum value. Expected 'yes' | 'no' | 'newsletter'");
        }
        i.done()?;
        let address = address.unwrap_or_default();
        let (a, d, now) = (address.clone(), decision.clone(), store::now_ms());
        let found: Option<Vec<Found>> = self
            .read(move |c| {
                let tx = c.transaction()?;
                // No to someone you know would send mail you want to Junk: refused (Yes and Newsletter are harmless)
                if d == "no" && tx.query_row(&format!("select {} or {}", known_by_you_sql("?1"), crate::vips::vip_sql("?1")), [&a], |r| r.get::<_, bool>(0))? {
                    return Ok(None);
                }
                tx.execute(
                    "insert into screener (address, decision, decided_at, decided_id) values (?1, ?2, ?3, (select coalesce(max(id), 0) from messages))
                     on conflict (address) do update set decision = excluded.decision, decided_at = excluded.decided_at, decided_id = excluded.decided_id",
                    params![a, d, now],
                )?;
                let accounts: Vec<String> = tx
                    .prepare("select distinct f.account_id from messages m join folders f on f.id = m.folder_id where f.special_use = '\\Inbox' and lower(m.from_addr) = ?1")?
                    .query_map([&a], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let mut out = Vec::new();
                for acc in accounts {
                    let junk = tx
                        .query_row("select id, path from folders where account_id = ?1 and special_use = '\\Junk' order by id limit 1", [&acc], |r| Ok((r.get(0)?, r.get(1)?)))
                        .optional()?;
                    let ids: Vec<(i64, i64)> = tx
                        .prepare(
                            "select m.id, m.folder_id from messages m join folders f on f.id = m.folder_id
                              where f.account_id = ?1 and f.special_use = '\\Inbox' and lower(m.from_addr) = ?2 limit 5000",
                        )?
                        .query_map(params![acc, a], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    out.push((acc, junk, ids));
                }
                tx.commit()?;
                Ok(Some(out))
            })
            .await?;
        let Some(found) = found else { return Err(Error::Refused(Refusal::Conflict, KNOWN_SENDER.into())) };
        let mut out = Decided {
            address: address.clone(),
            decision: decision.clone(),
            moved: 0,
            undo: Vec::new(),
            filter: None,
            failed: Vec::new(),
        };
        if decision == "no" {
            // each account on its own: one that fails keeps the others' moves, and their Undo
            for (acc, junk, ids) in &found {
                let Some((junk, _)) = junk else { continue };
                if ids.is_empty() {
                    continue;
                }
                let list: Vec<String> = ids.iter().map(|(id, _)| id.to_string()).collect();
                match self
                    .bulk(json!({ "action": "move", "messageIds": list, "targetFolderId": junk.to_string() }))
                    .await
                {
                    Ok(moved) => {
                        out.moved += moved.affected;
                        if moved.queued == Some(true) {
                            // the server can't be reached: moved here, and on the server later; Undo takes the queued
                            // move back (changes.rs)
                            out.undo.extend(self.remember_queued_undo(acc, ids.clone(), *junk));
                        } else {
                            out.undo.extend(moved.undo.flatten());
                        }
                    }
                    Err(e) => {
                        crate::note!("could not move mail of a refused sender to Junk on {acc}: {e}");
                        out.failed.push(acc.clone());
                    }
                }
            }
            let targets: Vec<(String, String)> =
                found.iter().filter_map(|(acc, junk, _)| junk.as_ref().map(|j| (acc.clone(), j.1.clone()))).collect();
            out.filter = Some(self.filters_follow(address.clone(), targets, true).await);
        } else {
            // a No before this: its filters go
            self.filters_follow(address.clone(), Vec::new(), false).await;
        }
        for (acc, _, _) in found {
            self.publish(Event::Sync { account_id: acc, folder_id: None });
        }
        Ok(out)
    }

    /// `DELETE /api/screener/{address}`: forgets the decision about a sender (and a No's filters). Their mail moved to
    /// Junk stays there (the decision's Undo moves it back).
    pub async fn undecide(&self, address: &str) -> Result<Value, Error> {
        let me = self.clone();
        self.undecide_with(address, move |acc, edit| {
            let me = me.clone();
            async move { me.change_filters(&acc, move |cfg| edit.apply(cfg)).await }
        })
        .await
    }

    /// [`Core::undecide`], the filters changed by `change`.
    async fn undecide_with<F, Fut>(&self, address: &str, change: F) -> Result<Value, Error>
    where
        F: Fn(String, Edit) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<bool, Error>> + Send,
    {
        let Some(a) = address_of(address) else { return Err(Error::Refused(Refusal::NotFound, "Not found".into())) };
        let key = a.clone();
        // the accounts that have the No's rule go with the row: read in the same step, so their rules can go too
        let removed: Option<String> = self
            .read(move |c| {
                c.query_row("delete from screener where address = ?1 returning sieve_accounts", [key], |r| r.get(0))
                    .optional()
            })
            .await?;
        let had: Vec<String> = removed.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        if !had.is_empty() {
            self.filters_follow_with(a.clone(), Vec::new(), Follow::Forgotten(had), change).await;
        }
        let accounts: Vec<String> =
            self.read(|c| c.prepare("select id from accounts")?.query_map([], |r| r.get(0))?.collect()).await?;
        for acc in accounts {
            self.publish(Event::Sync { account_id: acc, folder_id: None });
        }
        Ok(json!({ "address": a, "removed": removed.is_some() }))
    }

    /// Brings the filters in line with a decision: for a No (`refuse`), a rule filing the sender's mail into Junk on
    /// each of `targets` (account, its Junk folder's path); otherwise the rules made for an earlier No go. Waits at
    /// most [`FILTER_WAIT`]; the rest goes on in the background. "added", "none" or "pending".
    async fn filters_follow(&self, address: String, targets: Vec<(String, String)>, refuse: bool) -> &'static str {
        let me = self.clone();
        let change = move |acc: String, edit: Edit| {
            let me = me.clone();
            async move { me.change_filters(&acc, move |cfg| edit.apply(cfg)).await }
        };
        self.filters_follow_with(address, targets, Follow::Decided { refuse }, change).await
    }

    /// [`Core::filters_follow`], the filters changed by `change`. One sender's filters change one at a time, and each
    /// change follows the decision as it is when its turn comes: a No still adding its rule when a Yes comes leaves
    /// the Yes to take it out again, and a change for a decision made since is left to that decision's own.
    async fn filters_follow_with<F, Fut>(
        &self,
        address: String,
        targets: Vec<(String, String)>,
        follow: Follow,
        change: F,
    ) -> &'static str
    where
        F: Fn(String, Edit) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<bool, Error>> + Send,
    {
        let me = self.clone();
        let task = tokio::spawn(async move {
            let _turn = me.locks.hold(format!("screener:{address}")).await;
            let a = address.clone();
            let now: Option<(String, Vec<String>)> = me
                .read(move |c| {
                    c.query_row("select decision, sieve_accounts from screener where address = ?1", [a], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()
                })
                .await
                .unwrap_or_default()
                .map(|(d, s)| (d, serde_json::from_str(&s).unwrap_or_default()));
            let (refuse, before) = match (follow, now) {
                // forgotten: the rules it had go, but not one a No made since holds
                (Follow::Forgotten(had), now) => {
                    let held = now.filter(|(d, _)| d == "no").map(|(_, s)| s).unwrap_or_default();
                    for acc in had.iter().filter(|a| !held.contains(a)) {
                        if change(acc.clone(), Edit::Remove(address.clone())).await.is_err() {
                            crate::note!("could not remove the Screener's filter rule for {address} on {acc}");
                        }
                    }
                    return "none";
                }
                (Follow::Decided { refuse }, Some((d, before))) if (d == "no") == refuse => (refuse, before),
                // decided otherwise since, or forgotten: that change follows it
                (Follow::Decided { .. }, _) => return "none",
            };
            let mut have: Vec<String> = Vec::new();
            if refuse {
                for (acc, junk) in &targets {
                    if before.contains(acc)
                        || matches!(change(acc.clone(), Edit::Add(address.clone(), junk.clone())).await, Ok(true))
                    {
                        have.push(acc.clone());
                    }
                }
                let rest: Vec<String> = before.iter().filter(|b| !have.contains(b)).cloned().collect();
                have.extend(rest);
            } else {
                // the decision changed: every rule made for it goes (one that can't be reached now stays)
                for acc in &before {
                    if change(acc.clone(), Edit::Remove(address.clone())).await.is_err() {
                        have.push(acc.clone());
                    }
                }
            }
            let (a, h) = (address.clone(), serde_json::to_string(&have).unwrap_or_default());
            let kept = me
                .read(move |c| c.execute("update screener set sieve_accounts = ?2 where address = ?1", params![a, h]))
                .await;
            if refuse && matches!(kept, Ok(0)) {
                // forgotten (Undo) while the rules were being added: the forgetting read no rules to take out, so
                // the ones added here go now, or the server would file the sender's mail into Junk for good
                for acc in &have {
                    if change(acc.clone(), Edit::Remove(address.clone())).await.is_err() {
                        crate::note!("could not remove the Screener's filter rule for {address} on {acc}");
                    }
                }
                return "none";
            }
            if have.is_empty() { "none" } else { "added" }
        });
        match tokio::time::timeout(FILTER_WAIT, task).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => "none",
            Err(_) => "pending",
        }
    }

    /// Fetches the kind of the next batch of the Inbox `fid`'s mail that has none (selected in `s`). How many got one;
    /// a failure only waits for the next sync.
    pub(crate) async fn backfill_categories(&self, s: &mut Session, fid: i64) -> Result<usize, Error> {
        let uids = self
            .read(move |c| {
                let inbox: bool = c.query_row(
                    "select coalesce(special_use, '') = '\\Inbox' from folders where id = ?1",
                    [fid],
                    |r| r.get(0),
                )?;
                if inbox { backfill_batch(c, fid) } else { Ok(Vec::new()) }
            })
            .await?;
        if uids.is_empty() {
            return Ok(0);
        }
        let found = match s.fetch_categories(&uids).await {
            Ok(f) => f,
            Err(e) => {
                crate::note!("could not fetch the kind of older Inbox mail: {e}");
                return Ok(0);
            }
        };
        self.read(move |c| set_categories(c, fid, &found)).await
    }

    /// After new mail came into a folder: what came from a sender you said No to goes to Junk (Inbox only; a filter on
    /// the server usually got there first). `came`: each new message's UID, and when the server received it.
    pub(crate) async fn screen_new_mail(&self, account_id: &str, fid: i64, came: &[(u32, Option<i64>)]) {
        let came = serde_json::to_string(came).unwrap_or_default();
        let found = self
            .read(move |c| {
                let ids: Vec<(i64, Option<i64>)> = c
                    .prepare(
                        "select m.id, json_extract(n.value, '$[1]') from json_each(?2) n join messages m on m.folder_id = ?1 and m.uid = json_extract(n.value, '$[0]')",
                    )?
                    .query_map(params![fid, came], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let refused = new_from_refused(c, fid, &ids)?;
                let junk: Option<i64> = c
                    .query_row("select j.id from folders f join folders j on j.account_id = f.account_id and j.special_use = '\\Junk' where f.id = ?1 order by j.id limit 1", [fid], |r| r.get(0))
                    .optional()?;
                Ok((refused, junk))
            })
            .await;
        let (ids, junk) = match found {
            Ok((ids, Some(junk))) if !ids.is_empty() => (ids, junk),
            Ok(_) => return,
            Err(e) => {
                crate::note!("could not check for refused senders: {e}");
                return;
            }
        };
        // its own connection, after the sync that found it has let go of the folder
        tokio::spawn(self.junk_later(account_id.to_string(), ids, junk));
    }

    /// Forgets the No about each sender you have come to know since (you wrote to them, added them to an address
    /// book, starred or answered their mail, or made them a VIP), and the No's filter rules with it: their mail comes
    /// to the Inbox again. After a sync, and after you do something that makes a sender known.
    pub(crate) async fn forgive_known(&self) {
        let found = match self.read(|c| refused_but_known(c)).await {
            Ok(f) => f,
            Err(e) => {
                crate::note!("could not check for refused senders you know: {e}");
                return;
            }
        };
        for a in found {
            if let Err(e) = self.undecide(&a).await {
                crate::note!("could not forget the Screener's No about {a}: {e}");
            }
        }
    }

    /// [`Core::forgive_known`] in the background (so a sync or a change doesn't wait for the filters).
    pub(crate) fn forgive_known_later(&self) {
        let core = self.clone();
        tokio::spawn(async move { core.forgive_known().await });
    }

    /// (Boxed: moving syncs, and a sync may move.)
    fn junk_later(
        &self,
        account: String,
        ids: Vec<i64>,
        junk: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let core = self.clone();
        Box::pin(async move {
            let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
            if let Err(e) =
                core.bulk(json!({ "action": "move", "messageIds": ids, "targetFolderId": junk.to_string() })).await
            {
                crate::note!("could not move mail of a refused sender to Junk: {e}");
            }
            core.publish(Event::Sync { account_id: account, folder_id: None });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::followups::tests::{add, db};

    fn ids_where(c: &rusqlite::Connection, cond: &str) -> Vec<i64> {
        c.prepare(&format!("select m.id from messages m where m.folder_id = 1 and {cond} order by m.id"))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
    fn kind(c: &rusqlite::Connection, id: i64, k: &str) {
        c.execute("update messages set category = ?2 where id = ?1", params![id, k]).unwrap();
    }

    #[test]
    fn a_sender_is_known_by_what_you_did() {
        let c = db();
        let names = [
            "new@y.test",
            "wrote-to@y.test",
            "book@y.test",
            "starred@y.test",
            "answered@y.test",
            "yes@y.test",
            "me@x.test",
        ];
        let ids: Vec<i64> = names
            .iter()
            .enumerate()
            .map(|(i, a)| add(&c, 1, i as i64 + 1, &format!("<m{i}@y.test>"), "", &[], a, 1_000))
            .collect();
        for &id in &ids {
            kind(&c, id, "people");
        }
        c.execute_batch(
            "insert into contacts (account_id, email, to_count, from_count) values ('a', 'wrote-to@y.test', 1, 0), ('a', 'new@y.test', 0, 3);
             insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://d.test', 0);
             insert into dav_collections (id, dav_account_id, url, kind, name, enabled) values ('b', 'd', 'https://d.test/b', 'addressbook', 'B', 1);
             insert into dav_contacts (collection_id, href, emails) values ('b', '1.vcf', '[\"Book@Y.test\"]');
             insert into screener (address, decision, decided_at) values ('yes@y.test', 'yes', 0);",
        )
        .unwrap();
        c.execute("update messages set flagged = 1 where from_addr = 'starred@y.test'", []).unwrap();
        // answered in another folder: the sender is known everywhere
        let other = add(&c, 2, 50, "<a@y.test>", "", &[], "answered@y.test", 1_000);
        c.execute("update messages set flags = '[\"\\\\Answered\"]' where id = ?1", [other]).unwrap();
        c.execute("update messages set flags = '[]' where id <> ?1", [other]).unwrap();
        assert_eq!(ids_where(&c, &screened_sql("m")), vec![ids[0]]);
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Screener)), vec![ids[0]]);
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), ids[1..].to_vec());
        // the starred and answered senders are found in the small index of such mail
        let plan: String = c
            .prepare(&format!("explain query plan select 1 where {}", known_by_you_sql("'x'")))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(plan.contains("messages_kept_from"), "{plan}");
    }

    #[test]
    fn a_shared_book_or_folder_does_not_make_a_sender_known() {
        let c = db();
        let names = ["shared-book@y.test", "server-book@y.test", "shared-flag@y.test", "own-book@y.test"];
        let ids: Vec<i64> = names
            .iter()
            .enumerate()
            .map(|(i, a)| add(&c, 1, i as i64 + 1, &format!("<m{i}@y.test>"), "", &[], a, 1_000))
            .collect();
        for &id in &ids {
            kind(&c, id, "people");
        }
        // a book Bo shared with you (that you can write), the server's book of everyone's profiles (read-only), your own
        // book; and a folder Bo shares with you, where his flags show
        c.execute_batch(
            "insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://d.test', 0);
             insert into dav_collections (id, dav_account_id, url, kind, name, enabled, shared) values ('s', 'd', 'https://d.test/s', 'addressbook', 'S', 1, 1);
             insert into dav_collections (id, dav_account_id, url, kind, name, enabled, read_only) values ('r', 'd', 'https://d.test/r', 'addressbook', 'R', 1, 1);
             insert into dav_collections (id, dav_account_id, url, kind, name, enabled) values ('o', 'd', 'https://d.test/o', 'addressbook', 'O', 1);
             insert into dav_contacts (collection_id, href, emails) values ('s', '1.vcf', '[\"shared-book@y.test\"]');
             insert into dav_contacts (collection_id, href, emails) values ('r', '1.vcf', '[\"server-book@y.test\"]');
             insert into dav_contacts (collection_id, href, emails) values ('o', '1.vcf', '[\"own-book@y.test\"]');
             insert into folders (id, account_id, path, name, namespace) values (9, 'a', 'Shared/bo/Team', 'Team', 'shared');",
        )
        .unwrap();
        let theirs = add(&c, 9, 1, "<t@y.test>", "", &[], "shared-flag@y.test", 1_000);
        c.execute("update messages set flagged = 1, flags = '[\"\\\\Answered\"]' where id = ?1", [theirs]).unwrap();
        // they still wait in the Screener; only your own book's card makes its sender known
        assert_eq!(ids_where(&c, &screened_sql("m")), ids[..3].to_vec());
        // and a No for them is kept, not forgiven
        for a in names {
            c.execute("insert into screener (address, decision, decided_at) values (?1, 'no', 0)", [a]).unwrap();
        }
        assert_eq!(refused_but_known(&c).unwrap(), vec!["own-book@y.test".to_string()]);
    }

    #[test]
    fn tabs_by_kind_and_decision() {
        let c = db();
        let person = add(&c, 1, 1, "<p@y.test>", "", &[], "bo@y.test", 1_000);
        let news = add(&c, 1, 2, "<n@y.test>", "", &[], "news@shop.test", 1_000);
        let note = add(&c, 1, 3, "<o@y.test>", "", &[], "noreply@shop.test", 1_000);
        let old = add(&c, 1, 4, "<q@y.test>", "", &[], "eva@y.test", 1_000); // mirrored before kinds: none
        kind(&c, person, "people");
        kind(&c, news, "newsletter");
        kind(&c, note, "notification");
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Screener)), vec![person]);
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), vec![old]);
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Newsletters)), vec![news]);
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Notifications)), vec![note]);
        // Newsletter: their mail is a newsletter from then on
        c.execute("insert into screener (address, decision, decided_at) values ('bo@y.test', 'newsletter', 0)", [])
            .unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Newsletters)), vec![person, news]);
        assert!(ids_where(&c, &tab_sql("m", Tab::Screener)).is_empty());
        // No: out of the Screener (what is still in the Inbox, moved back by hand, counts as important)
        c.execute("update screener set decision = 'no'", []).unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), vec![person, old]);
        // Yes, and undone: back in the Screener
        c.execute("update screener set decision = 'yes'", []).unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), vec![person, old]);
        c.execute("delete from screener", []).unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Screener)), vec![person]);
        // the counts: unread per tab, and senders waiting
        let n = counts(&c, Some("a")).unwrap();
        assert_eq!(n, Counts { important: 1, newsletters: 1, notifications: 1, screener: 1 });
        add(&c, 1, 5, "<p2@y.test>", "", &[], "Bo@y.test", 2_000);
        c.execute("update messages set category = 'people', subject = 'Again' where uid = 5", []).unwrap();
        assert_eq!(counts(&c, None).unwrap().screener, 1);
        let w = waiting(&c, None).unwrap();
        assert_eq!(
            (w.len(), w[0].address.as_str(), w[0].subject.as_str(), w[0].count, w[0].unread),
            (1, "bo@y.test", "Again", 2, 2)
        );
    }

    #[test]
    fn a_vips_mail_is_always_important() {
        let c = db();
        let person = add(&c, 1, 1, "<p@y.test>", "", &[], "Bo@y.test", 1_000); // unknown: would wait in the Screener
        let news = add(&c, 1, 2, "<n@y.test>", "", &[], "bo@y.test", 1_000);
        let note = add(&c, 1, 3, "<o@y.test>", "", &[], "bo@y.test", 1_000);
        kind(&c, person, "people");
        kind(&c, news, "newsletter");
        kind(&c, note, "notification");
        c.execute("insert into screener (address, decision, decided_at) values ('bo@y.test', 'newsletter', 0)", [])
            .unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Newsletters)), vec![person, news, note]);
        c.execute("delete from screener", []).unwrap();
        c.execute(
            "insert into settings (key, value) values ('vips', '[{\"address\":\"bo@y.test\",\"name\":\"Bo\"}]')",
            [],
        )
        .unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), vec![person, news, note]);
        for tab in [Tab::Screener, Tab::Newsletters, Tab::Notifications] {
            assert!(ids_where(&c, &tab_sql("m", tab)).is_empty(), "{tab:?}");
        }
        // a Newsletter decision doesn't take it out either
        c.execute("insert into screener (address, decision, decided_at) values ('bo@y.test', 'newsletter', 0)", [])
            .unwrap();
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), vec![person, news, note]);
        assert_eq!(
            counts(&c, Some("a")).unwrap(),
            Counts { important: 3, newsletters: 0, notifications: 0, screener: 0 }
        );
    }

    #[test]
    fn your_own_mail_and_your_conversations_are_from_people() {
        let c = db();
        // a list message that answers one you sent, a list message in another conversation, and your own copy
        add(&c, 2, 1, "<me1@x.test>", "", &[], "me@x.test", 1_000);
        let reply = add(&c, 1, 1, "<l1@list.test>", "<me1@x.test>", &[], "list@list.test", 2_000);
        let other = add(&c, 1, 2, "<l2@list.test>", "", &[], "list@list.test", 2_000);
        let mine = add(&c, 1, 3, "<me2@x.test>", "", &[], "Me@X.test", 2_000);
        for id in [reply, other, mine] {
            kind(&c, id, "newsletter");
        }
        assert_eq!(settle(&c, "a", &[reply, other, mine]).unwrap(), 2);
        let kinds: Vec<String> = [reply, other, mine]
            .iter()
            .map(|id| c.query_row("select category from messages where id = ?1", [id], |r| r.get(0)).unwrap())
            .collect();
        assert_eq!(kinds, ["people", "newsletter", "people"]);
    }

    #[test]
    fn unconfirmed_mail_is_not_settled_by_its_from_or_conversation() {
        let c = db();
        add(&c, 2, 1, "<me1@x.test>", "", &[], "me@x.test", 1_000);
        let reply = add(&c, 1, 1, "<l1@list.test>", "<me1@x.test>", &[], "list@list.test", 2_000);
        let mine = add(&c, 1, 2, "<me2@x.test>", "", &[], "me@x.test", 2_000);
        for id in [reply, mine] {
            kind(&c, id, "notification");
        }
        c.execute("update messages set unverified = 1 where id in (?1, ?2)", [reply, mine]).unwrap();
        assert_eq!(settle(&c, "a", &[reply, mine]).unwrap(), 0);
    }

    #[test]
    fn unconfirmed_mail_from_someone_you_know_is_marked_and_not_announced() {
        let c = db();
        c.execute(
            "insert into contacts (account_id, email, to_count, from_count) values ('a', 'ann@y.test', 1, 0)",
            [],
        )
        .unwrap();
        let ok = add(&c, 1, 1, "<a1@y.test>", "", &[], "ann@y.test", 1_000);
        let forged = add(&c, 1, 2, "<a2@y.test>", "", &[], "ann@y.test", 1_000);
        let list = add(&c, 1, 3, "<l1@y.test>", "", &[], "list@y.test", 1_000);
        kind(&c, list, "newsletter");
        for id in [ok, forged] {
            kind(&c, id, "people");
        }
        c.execute("update messages set unverified = 1 where id in (?1, ?2)", [forged, list]).unwrap();
        // it keeps its tab (the Screener decides by address, which can't settle a doubt about one message)
        assert_eq!(ids_where(&c, &tab_sql("m", Tab::Important)), vec![ok, forged]);
        assert!(ids_where(&c, &tab_sql("m", Tab::Screener)).is_empty());
        // but it is marked as not verified (mail from a person only), and not announced as Important mail
        assert_eq!(ids_where(&c, crate::messages::UNVERIFIED_SQL), vec![forged]);
        let announced =
            ids_where(&c, &format!("{} and not {}", tab_sql("m", Tab::Important), crate::messages::UNVERIFIED_SQL));
        assert_eq!(announced, vec![ok]);
    }

    #[test]
    fn the_backfill_takes_the_newest_without_a_kind_a_batch_at_a_time() {
        let mut c = db();
        for uid in 1..=2100 {
            add(&c, 1, uid, &format!("<b{uid}@y.test>"), "", &[], "bo@y.test", uid * 10);
        }
        c.execute("update messages set category = 'people' where uid in (2100, 2099)", []).unwrap();
        let first = backfill_batch(&c, 1).unwrap();
        assert_eq!(first.len(), 200);
        assert_eq!((first[0], first[199]), (2098, 1899));
        let found: Vec<(u32, Category)> = first.iter().map(|u| (*u, Category::Newsletter)).collect();
        assert_eq!(set_categories(&mut c, 1, &found).unwrap(), 200);
        assert_eq!(backfill_batch(&c, 1).unwrap()[0], 1898);
        // only the newest 2000: the oldest 100 are left
        c.execute("update messages set category = 'people' where uid > 100", []).unwrap();
        assert!(backfill_batch(&c, 1).unwrap().is_empty());
        // a kind is never overwritten
        assert_eq!(set_categories(&mut c, 1, &[(2100, Category::Notification)]).unwrap(), 0);
    }

    #[test]
    fn new_mail_from_a_refused_sender_goes_to_junk() {
        let c = db();
        let before = add(&c, 1, 1, "<s1@y.test>", "", &[], "spam@y.test", 1_000);
        c.execute(
            "insert into screener (address, decision, decided_at, decided_id) values ('spam@y.test', 'no', 2_000, ?1), ('ok@y.test', 'yes', 2_000, ?1)",
            [before],
        )
        .unwrap();
        let after = add(&c, 1, 2, "<s2@y.test>", "", &[], "Spam@Y.test", 3_000);
        let fine = add(&c, 1, 3, "<s3@y.test>", "", &[], "ok@y.test", 3_000);
        // arrived after the No, but dated before it: the Date header is the sender's to write
        let backdated = add(&c, 1, 4, "<s5@y.test>", "", &[], "spam@y.test", 500);
        // the server didn't say when it received it: told by the id alone
        let undated = add(&c, 1, 6, "<s6@y.test>", "", &[], "spam@y.test", 3_000);
        let came = [
            (before, Some(1_000)),
            (after, Some(3_000)),
            (fine, Some(3_000)),
            (backdated, Some(3_000)),
            (undated, None),
        ];
        assert_eq!(new_from_refused(&c, 1, &came).unwrap(), vec![after, backdated, undated]);
        // only the Inbox
        let sent = add(&c, 2, 1, "<s4@y.test>", "", &[], "spam@y.test", 3_000);
        assert!(new_from_refused(&c, 2, &[(sent, Some(3_000))]).unwrap().is_empty());
    }

    #[test]
    fn mail_moved_back_into_the_inbox_is_not_new() {
        let c = db();
        c.execute(
            "insert into screener (address, decision, decided_at, decided_id) values ('spam@y.test', 'no', 2_000, 0)",
            [],
        )
        .unwrap();
        // taken out of Junk on a phone: a new UID (so a new id here), but received before the No
        let rescued = add(&c, 1, 7, "<old@y.test>", "", &[], "spam@y.test", 1_000);
        let new = add(&c, 1, 8, "<new@y.test>", "", &[], "spam@y.test", 3_000);
        assert_eq!(new_from_refused(&c, 1, &[(rescued, Some(1_500)), (new, Some(2_500))]).unwrap(), vec![new]);
    }

    #[test]
    fn a_sender_you_came_to_know_is_not_sent_to_junk() {
        let c = db();
        c.execute(
            "insert into screener (address, decision, decided_at, decided_id) values ('bo@y.test', 'no', 2_000, 0), ('vip@y.test', 'no', 2_000, 0), ('spam@y.test', 'no', 2_000, 0)",
            [],
        )
        .unwrap();
        let bo = add(&c, 1, 1, "<b@y.test>", "", &[], "bo@y.test", 3_000);
        let vip = add(&c, 1, 2, "<v@y.test>", "", &[], "vip@y.test", 3_000);
        let spam = add(&c, 1, 3, "<s@y.test>", "", &[], "spam@y.test", 3_000);
        let came = [(bo, Some(3_000)), (vip, Some(3_000)), (spam, Some(3_000))];
        assert_eq!(new_from_refused(&c, 1, &came).unwrap(), vec![bo, vip, spam]);
        assert!(refused_but_known(&c).unwrap().is_empty());
        // you wrote to Bo since, and made the other a VIP
        c.execute_batch(
            "insert into contacts (account_id, email, to_count, from_count) values ('a', 'bo@y.test', 1, 0);
             insert into settings (key, value) values ('vips', '[{\"address\":\"vip@y.test\",\"name\":\"V\"}]');",
        )
        .unwrap();
        assert_eq!(new_from_refused(&c, 1, &came).unwrap(), vec![spam]);
        assert_eq!(refused_but_known(&c).unwrap(), vec!["bo@y.test".to_string(), "vip@y.test".to_string()]);
    }

    #[test]
    fn a_refusal_is_one_filter_rule_first() {
        let mut cfg = Config::default();
        cfg.rules.push(Rule {
            id: "r1".into(),
            name: "Lists".into(),
            enabled: true,
            matching: "all".into(),
            conditions: vec![Condition::new("list-id", "contains", "rust")],
            actions: vec![Action { kind: "move".into(), value: "Lists".into() }],
        });
        assert!(add_refusal(&mut cfg, "spam@y.test", "Junk"));
        assert!(!add_refusal(&mut cfg, "spam@y.test", "Junk"));
        assert_eq!(cfg.rules[0].conditions[0].value, "spam@y.test");
        assert_eq!(cfg.rules[0].conditions[0].op, "address-is");
        assert_eq!(cfg.rules[0].actions[0].value, "Junk");
        assert!(cfg.rules[0].id.len() <= 40);
        // the rules survive the trip through the script
        let text = crate::sieve::script::build_script(&cfg, &[]);
        assert!(text.contains("fileinto :create \"Junk\""), "{text}");
        // the address exactly: "jumbo@y.test" or "spam@y.test.evil" is not the sender said No to
        assert!(text.contains("if address :is :all \"from\" \"spam@y.test\" {"), "{text}");
        assert!(!text.contains("header :contains \"from\""), "{text}");
        assert_eq!(crate::sieve::script::read_config(Some(&text)).unwrap(), cfg);
        // read back from the script alone (the settings comment gone), the rule has an id by its place: still found
        let bare: String =
            text.split("\r\n").filter(|l| !l.starts_with("# ncmail:config:")).collect::<Vec<_>>().join("\r\n");
        let mut read = crate::sieve::script::read_config(Some(&bare)).unwrap();
        assert_eq!(read.rules[0].id, "rule-1");
        assert!(!add_refusal(&mut read, "Spam@y.test", "Junk"));
        assert!(remove_refusal(&mut read, "spam@y.test"));
        assert_eq!(read.rules.len(), 1);
        // a filter of your own that tests the same address is not the Screener's
        read.rules.push(Rule {
            id: "r2".into(),
            name: "Bo".into(),
            enabled: true,
            matching: "all".into(),
            conditions: vec![Condition::new("from", "address-is", "spam@y.test")],
            actions: vec![],
        });
        assert!(!remove_refusal(&mut read, "spam@y.test"));
        assert!(remove_refusal(&mut cfg, "spam@y.test"));
        assert!(!remove_refusal(&mut cfg, "spam@y.test"));
        assert_eq!(cfg.rules.len(), 1);
    }

    #[tokio::test]
    async fn decisions_through_the_core() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert!(!core.screener(None).await.unwrap().split_inbox);
        assert!(core.set_split_inbox(json!({ "splitInbox": true })).await.unwrap().split_inbox);
        assert!(core.set_split_inbox(json!({})).await.is_err());
        assert!(matches!(core.decide(json!({ "address": "nobody", "decision": "yes" })).await, Err(Error::Invalid(_))));
        assert!(matches!(
            core.decide(json!({ "address": "a@b.test", "decision": "maybe" })).await,
            Err(Error::Invalid(_))
        ));
        let d = core.decide(json!({ "address": " Ann@B.test ", "decision": "newsletter" })).await.unwrap();
        assert_eq!((d.address.as_str(), d.decision.as_str(), d.moved, d.filter), ("ann@b.test", "newsletter", 0, None));
        // a No with no mail of theirs anywhere: nothing to move, no account's filters to change
        let d = core.decide(json!({ "address": "ann@b.test", "decision": "no" })).await.unwrap();
        assert_eq!((d.moved, d.filter), (0, Some("none")));
        let n: String = core.read(|c| c.query_row("select decision from screener", [], |r| r.get(0))).await.unwrap();
        assert_eq!(n, "no");
        assert_eq!(core.undecide("ann@b.test").await.unwrap()["removed"], true);
        assert_eq!(core.undecide("ann@b.test").await.unwrap()["removed"], false);
    }

    /// An account `id` (address `email`) whose password can be read, with an Inbox and a Junk folder.
    async fn account(core: &Core, id: &'static str, email: &'static str, inbox: i64, junk: i64) {
        let sealed = core.secrets.seal("pw").unwrap();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values (?1, 'A', ?2, '127.0.0.1', 1, 'none', 'u', ?3, '127.0.0.1', 1, 'none', 'u', ?3, 0)",
                params![id, email, sealed],
            )?;
            c.execute(
                "insert into folders (id, account_id, path, name, special_use) values (?1, ?3, 'INBOX', 'Inbox', '\\Inbox'), (?2, ?3, 'Junk', 'Junk', '\\Junk')",
                params![inbox, junk, id],
            )
        })
        .await
        .unwrap();
    }

    async fn mail(core: &Core, folder: i64, uid: i64, from: &'static str) -> i64 {
        core.read(move |c| {
            c.execute(
                "insert into messages (folder_id, uid, message_id, from_addr, date, category) values (?1, ?2, '<' || ?2 || '@y.test>', ?3, 1000, 'people')",
                params![folder, uid, from],
            )?;
            Ok(c.last_insert_rowid())
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn no_is_refused_for_people_you_know() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        account(&core, "a", "me@x.test", 1, 2).await;
        core.read(|c| {
            c.execute_batch(
                "insert into contacts (account_id, email, to_count, from_count) values ('a', 'wrote-to@y.test', 1, 0);
                 insert into dav_accounts (id, name, base_url, created_at) values ('d', 'D', 'https://d.test', 0);
                 insert into dav_collections (id, dav_account_id, url, kind, name, enabled) values ('b', 'd', 'https://d.test/b', 'addressbook', 'B', 1);
                 insert into dav_contacts (collection_id, href, emails) values ('b', '1.vcf', '[\"Book@Y.test\"]');
                 insert into settings (key, value) values ('vips', '[{\"address\":\"vip@y.test\",\"name\":\"V\"}]');",
            )
        })
        .await
        .unwrap();
        let starred = mail(&core, 1, 1, "starred@y.test").await;
        core.read(move |c| c.execute("update messages set flagged = 1 where id = ?1", [starred])).await.unwrap();
        for who in ["wrote-to@y.test", "book@y.test", "VIP@y.test", "starred@y.test", "Me@X.test"] {
            match core.decide(json!({ "address": who, "decision": "no" })).await {
                Err(Error::Refused(Refusal::Conflict, m)) => assert_eq!(m, KNOWN_SENDER),
                other => panic!("{who}: {other:?}"),
            }
        }
        let n: i64 = core.read(|c| c.query_row("select count(*) from screener", [], |r| r.get(0))).await.unwrap();
        assert_eq!(n, 0, "nothing decided");
        // Yes and Newsletter are harmless; and one you said Yes to can still be told No
        assert_eq!(
            core.decide(json!({ "address": "book@y.test", "decision": "newsletter" })).await.unwrap().decision,
            "newsletter"
        );
        core.decide(json!({ "address": "new@y.test", "decision": "yes" })).await.unwrap();
        assert_eq!(core.decide(json!({ "address": "new@y.test", "decision": "no" })).await.unwrap().decision, "no");
    }

    #[tokio::test]
    async fn a_refused_sender_you_come_to_know_is_forgiven() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.read(|c| c.execute("insert into screener (address, decision, decided_at) values ('bo@y.test', 'no', 0), ('spam@y.test', 'no', 0)", [])).await.unwrap();
        core.forgive_known().await;
        let left = |core: Core| async move {
            core.read(|c| {
                c.prepare("select address from screener order by address")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .await
            .unwrap()
        };
        assert_eq!(left(core.clone()).await, ["bo@y.test", "spam@y.test"]);
        // you wrote to Bo (the sync of Sent found it): their No goes, and its filter rules with it
        account(&core, "a", "me@x.test", 1, 2).await;
        core.read(|c| {
            c.execute(
                "insert into contacts (account_id, email, to_count, from_count) values ('a', 'bo@y.test', 1, 0)",
                [],
            )
        })
        .await
        .unwrap();
        core.forgive_known().await;
        assert_eq!(left(core.clone()).await, ["spam@y.test"]);
    }

    /// Filters kept in memory, one account's at a time; adding a rule takes `slow`.
    #[allow(clippy::type_complexity)]
    fn fake_filters(
        slow: std::time::Duration,
    ) -> (
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Config>>>,
        impl Fn(String, Edit) -> std::pin::Pin<Box<dyn Future<Output = Result<bool, Error>> + Send>>
        + Send
        + Sync
        + Clone
        + 'static,
    ) {
        let all = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<String, Config>::new()));
        let held = all.clone();
        let change = move |acc: String, edit: Edit| {
            let all = held.clone();
            Box::pin(async move {
                if matches!(edit, Edit::Add(..)) {
                    tokio::time::sleep(slow).await;
                }
                Ok(edit.apply(all.lock().unwrap().entry(acc).or_default()))
            }) as std::pin::Pin<Box<dyn Future<Output = Result<bool, Error>> + Send>>
        };
        (all, change)
    }

    async fn sieve_accounts(core: &Core, address: &'static str) -> Option<String> {
        core.read(move |c| {
            c.query_row("select sieve_accounts from screener where address = ?1", [address], |r| r.get(0)).optional()
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn forgetting_a_no_takes_its_filter_rule_out() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (filters, change) = fake_filters(std::time::Duration::ZERO);
        core.read(|c| {
            c.execute("insert into screener (address, decision, decided_at) values ('spam@y.test', 'no', 0)", [])
        })
        .await
        .unwrap();
        let targets = vec![("a".to_string(), "Junk".to_string())];
        assert_eq!(
            core.filters_follow_with("spam@y.test".into(), targets, Follow::Decided { refuse: true }, change.clone())
                .await,
            "added"
        );
        assert_eq!(filters.lock().unwrap()["a"].rules.len(), 1);
        assert_eq!(core.undecide_with("spam@y.test", change).await.unwrap()["removed"], true);
        assert!(filters.lock().unwrap()["a"].rules.is_empty());
        assert_eq!(sieve_accounts(&core, "spam@y.test").await, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_yes_right_after_a_slow_no_leaves_no_rule() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (filters, change) = fake_filters(std::time::Duration::from_millis(300));
        core.read(|c| {
            c.execute("insert into screener (address, decision, decided_at) values ('spam@y.test', 'no', 0)", [])
        })
        .await
        .unwrap();
        let targets = vec![("a".to_string(), "Junk".to_string())];
        let (c2, ch2) = (core.clone(), change.clone());
        let no = tokio::spawn(async move {
            c2.filters_follow_with("spam@y.test".into(), targets, Follow::Decided { refuse: true }, ch2).await
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // Yes while the No is still adding its rule
        core.read(|c| c.execute("update screener set decision = 'yes' where address = 'spam@y.test'", []))
            .await
            .unwrap();
        core.filters_follow_with("spam@y.test".into(), Vec::new(), Follow::Decided { refuse: false }, change).await;
        no.await.unwrap();
        assert!(filters.lock().unwrap()["a"].rules.is_empty());
        assert_eq!(sieve_accounts(&core, "spam@y.test").await.as_deref(), Some("[]"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_undo_right_after_a_slow_no_leaves_no_rule() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (filters, change) = fake_filters(std::time::Duration::from_millis(300));
        core.read(|c| {
            c.execute("insert into screener (address, decision, decided_at) values ('spam@y.test', 'no', 0)", [])
        })
        .await
        .unwrap();
        let targets = vec![("a".to_string(), "Junk".to_string()), ("b".to_string(), "Junk".to_string())];
        let (c2, ch2) = (core.clone(), change.clone());
        let no = tokio::spawn(async move {
            c2.filters_follow_with("spam@y.test".into(), targets, Follow::Decided { refuse: true }, ch2).await
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // Undo while the No is still adding its rules: the row goes before the No could say which accounts have them
        assert_eq!(core.undecide_with("spam@y.test", change).await.unwrap()["removed"], true);
        assert_eq!(no.await.unwrap(), "none");
        for acc in ["a", "b"] {
            assert!(filters.lock().unwrap()[acc].rules.is_empty(), "{acc}");
        }
        assert_eq!(sieve_accounts(&core, "spam@y.test").await, None);
    }

    #[tokio::test]
    async fn a_no_keeps_each_accounts_undo_and_a_queued_move_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        account(&core, "a", "me@x.test", 1, 2).await;
        account(&core, "b", "me@z.test", 3, 4).await;
        // b's password can't be read: its move fails (as a server that refuses would)
        core.read(|c| c.execute("update accounts set imap_password_enc = 'p' where id = 'b'", [])).await.unwrap();
        let (m1, m2) = (mail(&core, 1, 11, "spam@y.test").await, mail(&core, 1, 12, "spam@y.test").await);
        let m3 = mail(&core, 3, 13, "spam@y.test").await;
        // a's server can't be reached: its move waits in the queue
        core.mark_down("a");
        let d = core.decide(json!({ "address": "spam@y.test", "decision": "no" })).await.unwrap();
        assert_eq!((d.moved, d.undo.len(), d.failed.as_slice()), (2, 1, ["b".to_string()].as_slice()));
        let at = |id: i64| {
            let core = core.clone();
            async move {
                core.read(move |c| {
                    c.query_row("select folder_id, uid from messages where id = ?1", [id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                    })
                })
                .await
                .unwrap()
            }
        };
        assert_eq!(at(m1).await, (2, -m1));
        assert_eq!(at(m3).await, (3, 13), "b's mail stays in its Inbox");
        // moved on before the Undo: left where it is
        core.read(move |c| c.execute("update messages set folder_id = 1 where id = ?1", [m2])).await.unwrap();
        // the Undo takes the queued move back: here, and the server never hears of it
        assert_eq!(core.undo(&d.undo[0]).await.unwrap()["restored"], 1);
        assert_eq!(at(m1).await, (1, 11));
        let queued: i64 = core
            .read(move |c| {
                c.query_row("select count(*) from pending_changes where message_id = ?1", [m1], |r| r.get(0))
            })
            .await
            .unwrap();
        assert_eq!(queued, 0);
        assert!(matches!(core.undo(&d.undo[0]).await, Err(Error::Refused(Refusal::Gone, _))));
    }
}
