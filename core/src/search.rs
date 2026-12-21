//! Search (NCMail's search.ts), over all of an account's mail:
//!  - The mirror: a substring match over subject, sender and recipients (`search_text`), plus the local index of
//!    message text when the account has it on (bodyindex). Operators narrow it: `from:ada has:attachment "quarterly
//!    report" -newsletter after:2026-01-01 in:sent is:unread label:work`.
//!  - Older mail not mirrored yet: the query also runs on the server (in the background, the newest matches come into
//!    the mirror, and an event tells the page to ask again), so results look and behave like any other mail.
//!  - Server text (`text=1`): the server's SEARCH TEXT (headers and body) in the folders in scope.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, watch};

use crate::mail::imap::Term;
use crate::store::rusqlite::{self, params, params_from_iter, types::Value};
use crate::threads::READABLE;
use crate::{Core, Error, Event, Refusal, store};

pub const MAX_SEARCH_TERMS: usize = 30;
pub const MAX_SEARCH_CHARS: usize = 1000;
const PULL_PER_FOLDER: usize = 40;
/// At most this many older messages are added by one search.
const PULL_TOTAL: usize = 100;
const PULL_BUDGET: Duration = Duration::from_secs(10);
const PULL_KEEP: Duration = Duration::from_secs(60);
const TEXT_BUDGET: Duration = Duration::from_secs(20);
const TEXT_RESULT_CAP: i64 = 300;

static TERM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(-?)(?:([a-z]+):)?(?:"([^"]*)"|(\S+))"#).expect("a valid pattern"));

const SPECIAL_WORDS: &[(&str, &str)] = &[
    ("inbox", "\\Inbox"),
    ("sent", "\\Sent"),
    ("drafts", "\\Drafts"),
    ("draft", "\\Drafts"),
    ("trash", "\\Trash"),
    ("junk", "\\Junk"),
    ("spam", "\\Junk"),
    ("archive", "\\Archive"),
];

fn special(word: &str) -> Option<&'static str> {
    let w = word.to_lowercase();
    SPECIAL_WORDS.iter().find(|(k, _)| *k == w).map(|(_, v)| *v)
}

/// A label's keyword part ("Big client" → "big-client"), as NCMail makes it.
pub(crate) fn slug(v: &str) -> String {
    let mut out = String::new();
    for c in v.to_lowercase().chars().flat_map(decompose) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !is_mark(c) && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// NFKD for the letters people type (enough for the slug: accents dropped, the base letter kept).
fn decompose(c: char) -> Vec<char> {
    let base = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ů' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        'ř' => 'r',
        _ => return vec![c],
    };
    vec![base]
}

fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Refuses a query with too many terms or characters (400 with a message the search box shows).
pub fn check_query(q: &str) -> Result<(), Error> {
    let fail = |m: String| Err(Error::Refused(Refusal::BadInput, m));
    if utf16_len(q) > MAX_SEARCH_CHARS {
        return fail(format!("The search is too long (at most {MAX_SEARCH_CHARS} characters)."));
    }
    if TERM_RE.find_iter(q).count() > MAX_SEARCH_TERMS {
        return fail(format!("The search has too many words or operators (at most {MAX_SEARCH_TERMS})."));
    }
    Ok(())
}

/// `search_text` holds `text` (the `like` pattern `p` made of it): through the trigram index where it can serve
/// (three characters or more, and no character LIKE treats specially, as the index can't take an ESCAPE clause), else
/// row by row. Both compare lowercased text, so they find the same rows.
fn header_like(text: &str, p: &str, a: &str) -> String {
    let lower = text.to_lowercase();
    if lower.chars().count() >= 3 && !lower.contains(['\\', '%', '_']) {
        format!("{a}.id in (select rowid from messages_trigram where search_text like {p})")
    } else {
        format!("{a}.search_text like {p} escape '\\'")
    }
}

fn like(s: &str) -> String {
    let mut out = String::from("%");
    for c in s.to_lowercase().chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Words of a search term for the text index, each a prefix ("invo" finds "invoice"); a phrase keeps them in order.
fn fts_query(text: &str, phrase: bool) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"*", w.to_lowercase()))
        .collect();
    (!words.is_empty()).then(|| words.join(if phrase { " + " } else { " AND " }))
}

fn date_ms(s: &str) -> Option<i64> {
    static DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").expect("a valid pattern"));
    if !DAY.is_match(s) {
        return None;
    }
    brevduva_time::ymd(s).map(|d| brevduva_time::utc_wall_ms(d.at(0, 0, 0, 0)))
}

/// A query turned into SQL conditions (on `m`, messages, and `f`, their folder).
#[derive(Debug, Default)]
pub struct Parsed {
    pub conds: Vec<String>,
    pub free_terms: Vec<String>,
    pub has_in: bool,
    pub notes: Vec<String>,
}

/// Turns `from:ada has:attachment "quarterly report" -newsletter after:2026-01-01` into SQL conditions, adding their
/// values to `params` (`?N` is `params[N - 1]`). With `skip_free`, positive free text is left to the server.
pub fn parse_query(q: &str, params: &mut Vec<Value>, skip_free: bool) -> Parsed {
    let mut out = Parsed::default();
    for m in TERM_RE.captures_iter(q) {
        let neg = &m[1] == "-";
        let op = m.get(2).map(|o| o.as_str().to_lowercase());
        let quoted = m.get(3).is_some();
        let raw = m.get(3).or(m.get(4)).map_or("", |v| v.as_str()).trim().to_string();
        if raw.is_empty() && op.is_none() {
            continue;
        }
        let mut add = |v: Value| {
            params.push(v);
            format!("?{}", params.len())
        };
        let wrap = |sql: String, out: &mut Parsed| out.conds.push(if neg { format!("not ({sql})") } else { sql });
        let free = |text: &str, phrase: bool, out: &mut Parsed, add: &mut dyn FnMut(Value) -> String| {
            if text.is_empty() {
                return;
            }
            if !neg {
                out.free_terms.push(text.to_string());
                if skip_free {
                    return; // the server answers positive free text in text mode
                }
            }
            // a header substring, or a hit in the local text index (rows only exist when the account's index is on)
            let p = add(Value::Text(like(text)));
            let sql = match fts_query(text, phrase) {
                Some(fts) => format!(
                    "m.id in (select id from messages x where {} union select rowid from message_text where message_text match {})",
                    header_like(text, &p, "x"),
                    add(Value::Text(fts))
                ),
                None => header_like(text, &p, "m"),
            };
            out.conds.push(if neg { format!("not ({sql})") } else { sql });
        };
        match op.as_deref() {
            None => free(&raw, quoted, &mut out, &mut add),
            Some("from") => {
                let p = add(Value::Text(like(&raw)));
                let who =
                    format!("(ulower(m.from_name) like {p} escape '\\' or ulower(m.from_addr) like {p} escape '\\')");
                wrap(if neg { who } else { format!("({} and {who})", header_like(&raw, &p, "m")) }, &mut out);
            }
            Some(o @ ("to" | "cc")) => {
                let p = add(Value::Text(like(&raw)));
                wrap(format!("ulower(m.{o}_addrs) like {p} escape '\\'"), &mut out);
            }
            Some("subject") => {
                let p = add(Value::Text(like(&raw)));
                wrap(format!("ulower(m.subject) like {p} escape '\\'"), &mut out);
            }
            Some("has") => {
                if raw.to_lowercase().starts_with("attach") {
                    wrap("m.has_attachments".into(), &mut out);
                } else {
                    out.notes.push(format!("Unknown has:{raw}"));
                }
            }
            Some("is") => match raw.to_lowercase().as_str() {
                "unread" => wrap("not m.seen".into(), &mut out),
                "read" => wrap("m.seen".into(), &mut out),
                "starred" | "flagged" => wrap("m.flagged".into(), &mut out),
                "answered" | "replied" => {
                    wrap("exists (select 1 from json_each(m.flags) where value = '\\Answered')".into(), &mut out)
                }
                _ => out.notes.push(format!("Unknown is:{raw}")),
            },
            Some("label" | "tag") => {
                let s = slug(&raw);
                if s.is_empty() {
                    out.notes.push("label: needs a label name".into());
                } else {
                    let p = add(Value::Text(format!("{}{s}", crate::messages::LABEL_PREFIX)));
                    wrap(format!("exists (select 1 from json_each(m.flags) where value = {p})"), &mut out);
                }
            }
            Some(o @ ("before" | "after")) => match date_ms(&raw) {
                Some(ms) => {
                    let p = add(Value::Integer(ms));
                    wrap(format!("m.date {} {p}", if o == "before" { "<" } else { ">=" }), &mut out);
                }
                None => out.notes.push(format!("{o}: needs a date like 2026-01-31")),
            },
            Some("in" | "folder") => {
                out.has_in = true;
                let p = add(Value::Text(like(&raw)));
                let sql = match special(&raw) {
                    Some(sp) => format!(
                        "(f.special_use = {} or ulower(f.name) like {p} escape '\\')",
                        add(Value::Text(sp.into()))
                    ),
                    None => format!("(ulower(f.name) like {p} escape '\\' or ulower(f.path) like {p} escape '\\')"),
                };
                wrap(sql, &mut out);
            }
            // not an operator we know: search for the literal text
            Some(_) => {
                let whole = m[0].strip_prefix('-').unwrap_or(&m[0]).to_string();
                free(&whole, false, &mut out, &mut add);
            }
        }
    }
    out
}

/// The operators [`parse_query`] knows.
const OPERATORS: &[&str] =
    &["from", "to", "cc", "subject", "has", "is", "label", "tag", "before", "after", "in", "folder"];

/// A query someone else wrote (the smart search turns a question into one, smart.rs), checked term by term against
/// [`parse_query`]: a term with an operator it doesn't know, or a value it can't use (`has:pdf`, `before:friday`), is
/// dropped. Gives the query of the terms kept ("" when none, or when what's left is too long) and those dropped.
pub fn clean_query(q: &str) -> (String, Vec<String>) {
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    for m in TERM_RE.captures_iter(q) {
        let whole = m[0].to_string();
        let op = m.get(2).map(|o| o.as_str().to_lowercase());
        let raw = m.get(3).or(m.get(4)).map_or("", |v| v.as_str()).trim();
        let known = op.as_deref().is_none_or(|o| OPERATORS.contains(&o));
        if raw.is_empty() {
            if op.is_some() {
                dropped.push(whole);
            }
            continue;
        }
        if !known || !parse_query(&whole, &mut Vec::new(), false).notes.is_empty() {
            dropped.push(whole);
            continue;
        }
        kept.push(whole);
    }
    let q = kept.join(" ");
    if check_query(&q).is_err() {
        return (String::new(), dropped);
    }
    (q, dropped)
}

/// What the server is asked, for the older-mail pull.
#[derive(Debug, Default)]
struct Crit {
    base: Vec<(String, Term)>,
    not: Option<Term>,
    before: Option<brevduva_time::Date>,
    free: Vec<String>,
    in_folders: Vec<String>,
}

fn imap_criteria(q: &str) -> Crit {
    let mut out = Crit::default();
    let day = |raw: &str| date_ms(raw).and_then(brevduva_time::utc_date);
    for m in TERM_RE.captures_iter(q) {
        let neg = &m[1] == "-";
        let op = m.get(2).map(|o| o.as_str().to_lowercase());
        let raw = m.get(3).or(m.get(4)).map_or("", |v| v.as_str()).trim().to_string();
        if raw.is_empty() && op.is_none() {
            continue;
        }
        let put = |k: &str, t: Term, out: &mut Crit| {
            if neg {
                out.not.get_or_insert(t);
            } else if !out.base.iter().any(|(n, _)| n == k) {
                out.base.push((k.to_string(), t));
            }
        };
        match op.as_deref() {
            None => {
                if !neg {
                    out.free.push(raw)
                }
            }
            Some("from") => put("from", Term::From(raw), &mut out),
            Some("to") => put("to", Term::To(raw), &mut out),
            Some("cc") => put("cc", Term::Cc(raw), &mut out),
            Some("subject") => put("subject", Term::Subject(raw), &mut out),
            Some("has") => {}
            Some("is") => match raw.to_lowercase().as_str() {
                "unread" => put("seen", Term::Seen(false), &mut out),
                "read" => put("seen", Term::Seen(true), &mut out),
                "starred" | "flagged" => put("flagged", Term::Flagged, &mut out),
                "answered" | "replied" => put("answered", Term::Answered, &mut out),
                _ => {}
            },
            Some("label" | "tag") => {
                let s = slug(&raw);
                if !s.is_empty() {
                    put("keyword", Term::Keyword(format!("{}{s}", crate::messages::LABEL_PREFIX)), &mut out);
                }
            }
            Some("before") => {
                if let (Some(d), false) = (day(&raw), neg) {
                    out.before = Some(d);
                }
            }
            Some("after") => {
                if let (Some(d), false) = (day(&raw), neg) {
                    out.base.retain(|(n, _)| n != "since");
                    out.base.push(("since".into(), Term::Since(d)));
                }
            }
            Some("in" | "folder") => out.in_folders.push(raw.to_lowercase()),
            Some(_) => {
                if !neg {
                    out.free.push(m[0].to_string())
                }
            }
        }
    }
    out
}

/// One older-mail pull: waiting, running, or finished a moment ago.
struct Pull {
    state: Mutex<PullState>,
    settled: watch::Receiver<bool>,
}

#[derive(Default, Clone)]
struct PullState {
    done: bool,
    dropped: bool,
    notes: Vec<String>,
    partial: bool,
    at: Option<Instant>,
}

type PullsByKey = HashMap<String, Arc<Pull>>;

/// The searches' shared state: pulls by search, each account's newest search, a few pulls at a time.
pub(crate) struct Searches {
    /// pulls by search key, and each account's newest search key
    pulls: Mutex<(PullsByKey, HashMap<String, String>)>,
    accounts: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    turns: Arc<Semaphore>,
}

impl Default for Searches {
    fn default() -> Self {
        let n = std::env::var("BREVDUVA_MAX_OLDER_SEARCHES")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|n| *n > 0)
            .unwrap_or(4);
        Searches { pulls: Mutex::default(), accounts: Mutex::default(), turns: Arc::new(Semaphore::new(n)) }
    }
}

/// The search's query string.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    pub q: Option<String>,
    pub scope: Option<String>,
    pub folder_id: Option<String>,
    pub text: Option<String>,
    pub limit: Option<String>,
    pub before_date: Option<String>,
    pub before_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub id: String,
    pub uid: String,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub date: String,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub has_attachments: bool,
    pub size: i64,
    pub folder_id: String,
    pub folder_name: String,
    /// As a folder list's rows ([`crate::messages::Item::to_list`]): who it was sent to, left out when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to_list: Vec<crate::messages::Recipient>,
    #[serde(skip_serializing_if = "is_zero")]
    pub to_more: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HitNext {
    pub date: String,
    pub id: String,
}

/// How much of the account the text index covers, as the search answer gives it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum IndexInfo {
    Off { enabled: bool, indexed: i64, total: i64 },
    On { enabled: bool, total: i64, indexed: i64 },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum SearchAnswer {
    Empty { items: Vec<Hit>, next: Option<HitNext>, total: i64, partial: bool, notes: Vec<String> },
    Full(Box<SearchResult>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchResult {
    pub items: Vec<Hit>,
    pub next: Option<HitNext>,
    pub total: i64,
    pub capped: bool,
    pub partial: bool,
    pub notes: Vec<String>,
    pub pulling: bool,
    pub index: IndexInfo,
}

/// Forgets a search the page stopped waiting for (a newer one replaced it), unless it finished.
pub struct Abandon {
    core: Core,
    account: String,
    key: String,
    pub finished: bool,
}

impl Abandon {
    /// Nothing to forget yet ([`Core::search`] fills it in when it starts a pull).
    pub fn new(core: &Core) -> Abandon {
        Abandon { core: core.clone(), account: String::new(), key: String::new(), finished: true }
    }
}

impl Drop for Abandon {
    fn drop(&mut self) {
        if !self.finished {
            self.core.abandon_pull(&self.account, &self.key);
        }
    }
}

impl Core {
    fn start_pull(&self, account: &str, key: &str, q: &str, only_folder: Option<String>, bodies: bool) -> Arc<Pull> {
        let mut g = self.searches.pulls.lock().unwrap_or_else(|p| p.into_inner());
        g.1.insert(account.to_string(), key.to_string());
        g.0.retain(|_, p| {
            let s = p.state.lock().unwrap_or_else(|e| e.into_inner());
            !(s.done && s.at.is_some_and(|t| t.elapsed() > PULL_KEEP))
        });
        if let Some(p) = g.0.get(key)
            && !p.state.lock().unwrap_or_else(|e| e.into_inner()).dropped
        {
            return p.clone();
        }
        let (tx, rx) = watch::channel(false);
        let pull = Arc::new(Pull {
            state: Mutex::new(PullState { at: Some(Instant::now()), ..Default::default() }),
            settled: rx,
        });
        g.0.insert(key.to_string(), pull.clone());
        drop(g);
        let lane = self
            .searches
            .accounts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(account.to_string())
            .or_default()
            .clone();
        let (core, account, key, q, pull2) =
            (self.clone(), account.to_string(), key.to_string(), q.to_string(), pull.clone());
        tokio::spawn(async move {
            let _lane = lane.lock().await; // one pull at a time per account
            let stale = || core.searches.pulls.lock().unwrap_or_else(|p| p.into_inner()).1.get(&account) != Some(&key);
            let mut dropped = stale();
            if !dropped {
                let turn = core.searches.turns.clone().acquire_owned().await;
                dropped = stale();
                if !dropped {
                    match core.pull_older(&account, &q, only_folder.as_deref(), bodies, &stale).await {
                        Ok(r) if r.stopped => dropped = true,
                        Ok(r) => {
                            let mut s = pull2.state.lock().unwrap_or_else(|e| e.into_inner());
                            if r.capped {
                                s.notes.push(format!(
                                    "Older mail matches too. The newest {PULL_TOTAL} were added to your results: narrow the search (a sender, a date) to see the rest."
                                ));
                            }
                            if r.partial {
                                s.partial = true;
                                s.notes.push("Searched part of the older mail on the server before the time limit. Narrow the search with in: or a date.".into());
                            }
                        }
                        Err(e) => pull2.state.lock().unwrap_or_else(|e| e.into_inner()).notes.push(format!(
                            "Could not search older mail on the server ({e}). Results cover the mail already loaded."
                        )),
                    }
                }
                drop(turn);
            }
            {
                let mut s = pull2.state.lock().unwrap_or_else(|e| e.into_inner());
                if dropped {
                    s.dropped = true;
                } else {
                    s.done = true;
                    s.at = Some(Instant::now());
                }
            }
            if dropped {
                let mut g = core.searches.pulls.lock().unwrap_or_else(|p| p.into_inner());
                if g.0.get(&key).is_some_and(|p| Arc::ptr_eq(p, &pull2)) {
                    g.0.remove(&key);
                }
            } else {
                core.publish(Event::Search { account_id: account.clone(), q, folder_id: only_folder, text: bodies });
            }
            let _ = tx.send(true);
        });
        pull
    }

    fn abandon_pull(&self, account: &str, key: &str) {
        let mut g = self.searches.pulls.lock().unwrap_or_else(|p| p.into_inner());
        if g.1.get(account).map(String::as_str) == Some(key) {
            g.1.remove(account);
        }
    }

    /// Older mail on the server that matches, brought into the mirror (the newest first, within limits).
    async fn pull_older(
        &self,
        account: &str,
        q: &str,
        only_folder: Option<&str>,
        bodies: bool,
        stale: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<PullResult, Error> {
        let mut res = PullResult::default();
        let crit = imap_criteria(q);
        let (acct, only) = (account.to_string(), only_folder.and_then(|f| f.parse::<i64>().ok()));
        if only_folder.is_some() && only.is_none() {
            return Ok(res);
        }
        type F = (i64, String, String, Option<String>, i64, i64, Option<i64>);
        let mut folders: Vec<F> = self
            .read(move |c| {
                let mut q = c.prepare(
                    "select id, path, name, special_use, window_start, unsynced_older, uidvalidity from folders
                     where account_id = ?1 and selectable and window_start is not null and (?2 is null or id = ?2)",
                )?;
                q.query_map(params![acct, only], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                })?
                .collect()
            })
            .await?;
        folders.retain(|(_, path, name, sp, _, _, _)| {
            if !crit.in_folders.is_empty() {
                return crit.in_folders.iter().any(|w| {
                    special(w).is_some_and(|s| sp.as_deref() == Some(s))
                        || name.to_lowercase().contains(w)
                        || path.to_lowercase().contains(w)
                });
            }
            only_folder.is_some() || !matches!(sp.as_deref(), Some("\\Trash" | "\\Junk"))
        });
        let has_base = !crit.base.is_empty() || crit.not.is_some() || crit.before.is_some();
        if folders.is_empty() || (!has_base && crit.free.is_empty()) {
            return Ok(res);
        }
        let (imap, _) = self.account_servers(account).await?;
        let started = Instant::now();
        let mut s = self.imap_session(&imap).await.map_err(|e| Error::Refused(Refusal::Unavailable, e.to_string()))?;
        folders.sort_by_key(|f| std::cmp::Reverse(f.5));
        let result: Result<(), Error> = async {
            for (fid, path, _, _, window_start, _, kept) in &folders {
                if stale() {
                    res.stopped = true;
                    break;
                }
                if res.pulled >= PULL_TOTAL {
                    res.capped = true;
                    break;
                }
                if started.elapsed() > PULL_BUDGET {
                    res.partial = true;
                    break;
                }
                // the server's UIDs are compared with the mirror's: not in a folder renumbered since (its sync redoes it)
                if s.examine_kept(path, crate::sync::kept_uidvalidity(*kept)).await.is_err() {
                    continue;
                }
                // unmirrored mail is older than the window; a before: in the query can only narrow that
                let wb = brevduva_time::utc_date(*window_start).unwrap_or_else(|| brevduva_time::utc_now().date());
                let before = crit.before.filter(|d| *d < wb).unwrap_or(wb);
                let mut terms: Vec<Term> = crit.base.iter().map(|(_, t)| t.clone()).collect();
                if let Some(n) = &crit.not {
                    terms.push(Term::Not(Box::new(n.clone())));
                }
                terms.push(Term::Before(before));
                let mut hits: Option<Vec<u32>> = None;
                let words: Vec<Option<&String>> = if crit.free.is_empty() { vec![None] } else { crit.free.iter().take(4).map(Some).collect() };
                for term in words {
                    let mut all = terms.clone();
                    if let Some(t) = term {
                        // plain words match what the local search does (subject, sender, recipients); the text only when asked
                        all.push(if bodies {
                            Term::Text(t.clone())
                        } else {
                            Term::Or(vec![Term::Subject(t.clone()), Term::From(t.clone()), Term::To(t.clone()), Term::Cc(t.clone())])
                        });
                    }
                    let Some(key) = Term::key(&all) else { break };
                    let found: HashSet<u32> = s.uid_search_utf8(key).await.map_err(crate::sync::refused)?.into_iter().collect();
                    let next: Vec<u32> = match hits {
                        Some(h) => h.into_iter().filter(|u| found.contains(u)).collect(),
                        None => found.into_iter().collect(),
                    };
                    let empty = next.is_empty();
                    hits = Some(next);
                    if empty || stale() {
                        break;
                    }
                }
                let Some(hits) = hits.filter(|h| !h.is_empty()) else { continue };
                if stale() {
                    continue;
                }
                let (f, ws) = (*fid, *window_start);
                let have: HashSet<u32> = self
                    .read(move |c| crate::sync::mirrored_uids(c, f, ws))
                    .await?;
                let mut fresh: Vec<u32> = hits.into_iter().filter(|u| !have.contains(u)).collect();
                fresh.sort_unstable_by(|a, b| b.cmp(a));
                if fresh.len() > PULL_PER_FOLDER {
                    res.capped = true;
                }
                fresh.truncate(PULL_PER_FOLDER.min(PULL_TOTAL - res.pulled));
                if fresh.is_empty() {
                    continue;
                }
                let added = self.import(&mut s, f, &fresh).await?;
                res.pulled += added;
                let n = added as i64;
                self.read(move |c| {
                    c.execute(
                        "update folders set unsynced_older = max(unsynced_older - ?2, 0),
                           window_start = case when unsynced_older - ?2 <= 0 then null else window_start end where id = ?1",
                        params![f, n],
                    )
                })
                .await?;
            }
            Ok(())
        }
        .await;
        self.imap_done(&imap, s).await;
        result?;
        if stale() {
            res.stopped = true; // replaced before the last folder was done: not remembered as complete
        }
        Ok(res)
    }

    /// Searches an account's mail. `abandon` (when given) learns when the answer is ready; dropping it before means
    /// the page stopped waiting.
    pub async fn search(
        &self,
        account_id: &str,
        q: SearchQuery,
        abandon: Option<&mut Abandon>,
    ) -> Result<SearchAnswer, Error> {
        let text = q.q.as_deref().unwrap_or("").trim().to_string();
        if text.is_empty() {
            return Ok(SearchAnswer::Empty { items: vec![], next: None, total: 0, partial: false, notes: vec![] });
        }
        check_query(&text)?;
        let limit = q.limit.as_deref().and_then(|l| l.parse::<f64>().ok()).map_or(50, |l| l as i64).min(200);
        let bodies = q.text.as_deref() == Some("1");
        let mut params: Vec<Value> = vec![Value::Text(account_id.to_string())];
        let parsed = parse_query(&text, &mut params, bodies);
        let mut wh: Vec<String> = vec!["f.account_id = ?1".into(), READABLE.into()];
        wh.extend(parsed.conds.iter().cloned());
        // with a term the trigram index finds, the rows it found come first: SQLite would rather walk the folder's
        // index (all of it, in a big folder) and test each row, so `+` keeps it off that index (header_like)
        let folder = if parsed.conds.iter().any(|c| !c.starts_with("not (") && c.contains("messages_trigram")) {
            "+m.folder_id"
        } else {
            "m.folder_id"
        };
        let in_folder = q.scope.as_deref() == Some("folder") && q.folder_id.is_some();
        if in_folder {
            params.push(Value::Integer(q.folder_id.as_deref().and_then(|f| f.parse().ok()).unwrap_or(-1)));
            wh.push(format!("{folder} = ?{}", params.len()));
        } else if !parsed.has_in {
            wh.push("(f.special_use is null or f.special_use not in ('\\Trash', '\\Junk'))".into());
        }

        // older mail that isn't mirrored: searched on the server in the background (the mirror answers now); the
        // server's text search waits for it, as it asks the server anyway
        let mut partial = false;
        let mut notes = parsed.notes.clone();
        let use_server = bodies && !parsed.free_terms.is_empty();
        let mut pull = None;
        if q.before_date.is_none() {
            let only = if q.scope.as_deref() == Some("folder") { q.folder_id.clone() } else { None };
            let key = serde_json::to_string(&(account_id, &text, &only, bodies)).expect("a key");
            let p = self.start_pull(account_id, &key, &text, only, bodies);
            if let Some(a) = abandon {
                *a = Abandon { core: self.clone(), account: account_id.to_string(), key, finished: false };
            }
            if use_server {
                let mut rx = p.settled.clone();
                let _ = rx.wait_for(|d| *d).await;
            }
            pull = Some(p);
        }
        let mut server_paging = false;
        if use_server {
            let (acct, fid) = (
                account_id.to_string(),
                if in_folder { q.folder_id.as_deref().and_then(|f| f.parse::<i64>().ok()) } else { None },
            );
            let scope: Vec<(i64, String, Option<i64>)> = self
                .read(move |c| {
                    let mut st = c.prepare(&format!(
                        "select f.id, f.path, f.uidvalidity from folders f where f.account_id = ?1 and f.selectable and {READABLE} and {}",
                        if in_folder { "f.id = ?2" } else { "(?2 is null) and (f.special_use is null or f.special_use not in ('\\Trash','\\Junk'))" }
                    ))?;
                    st.query_map(params![acct, fid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
                })
                .await?;
            let (imap, _) = self.account_servers(account_id).await?;
            let started = Instant::now();
            let mut s =
                self.imap_session(&imap).await.map_err(|e| Error::Refused(Refusal::Unavailable, e.to_string()))?;
            let mut pairs: Vec<String> = Vec::new();
            let r: Result<(), Error> = async {
                for (fid, path, kept) in &scope {
                    if started.elapsed() > TEXT_BUDGET {
                        partial = true;
                        break;
                    }
                    // hits are UIDs looked up in the mirror: a renumbered folder is left out until its sync is done
                    match s.examine_kept(path, crate::sync::kept_uidvalidity(*kept)).await {
                        Err(crate::mail::imap::ImapError::UidsChanged(_)) => {
                            self.sync_soon(*fid);
                            partial = true;
                            continue;
                        }
                        r => r.map_err(crate::sync::refused)?,
                    };
                    let mut hits: Option<Vec<u32>> = None;
                    for term in parsed.free_terms.iter().take(4) {
                        let Some(key) = Term::key(&[Term::Text(term.clone())]) else { continue };
                        let found: HashSet<u32> =
                            s.uid_search_utf8(key).await.map_err(crate::sync::refused)?.into_iter().collect();
                        let next: Vec<u32> = match hits {
                            Some(h) => h.into_iter().filter(|u| found.contains(u)).collect(),
                            None => found.into_iter().collect(),
                        };
                        let empty = next.is_empty();
                        hits = Some(next);
                        if empty {
                            break;
                        }
                    }
                    pairs.extend(hits.unwrap_or_default().into_iter().map(|u| format!("{fid}:{u}")));
                }
                Ok(())
            }
            .await;
            self.imap_done(&imap, s).await;
            r?;
            if partial {
                notes.push(
                    "Searched part of the mailbox before the time limit. Narrow it with in: or this-folder scope."
                        .into(),
                );
            }
            params.push(Value::Text(serde_json::to_string(&pairs).expect("pairs serialise")));
            wh.push(format!("(m.folder_id || ':' || m.uid) in (select value from json_each(?{}))", params.len()));
            server_paging = true;
        }

        // a pull that finished before the query below is in these results, with its notes; one still running is said to be
        let (mut pulling, mut pull_notes) = (false, Vec::new());
        if let Some(p) = &pull {
            let s = p.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
            pulling = !s.done && !s.dropped;
            if s.done {
                pull_notes = s.notes;
                partial |= s.partial;
            }
        }
        let at = parsed.notes.len();
        notes.splice(at..at, pull_notes);

        let base = format!("from messages m join folders f on f.id = {folder} where {}", wh.join(" and "));
        let (count_sql, count_params) = (format!("select count(*) from (select 1 {base} limit 1001)"), params.clone());
        let mut page_wh = wh.clone();
        let mut page_params = params.clone();
        if !server_paging && let (Some(d), Some(i)) = (&q.before_date, &q.before_id) {
            let bad = || Error::Refused(Refusal::BadInput, "Invalid cursor".into());
            let d = brevduva_time::rfc3339_ms(d).ok_or_else(bad)?;
            page_params.push(Value::Integer(d));
            page_params.push(Value::Integer(i.parse().map_err(|_| bad())?));
            page_wh.push(format!("(m.date, m.id) < (?{}, ?{})", page_params.len() - 1, page_params.len()));
        }
        page_params.push(Value::Integer(if server_paging { TEXT_RESULT_CAP } else { limit + 1 }));
        let page_sql = format!(
            "select m.id, m.uid, m.subject, m.from_name, m.from_addr, m.date, m.flags, m.has_attachments, m.size, m.to_addrs, m.cc_addrs, f.id as fid, f.name as fname
             from messages m join folders f on f.id = {folder} where {} order by m.date desc, m.id desc limit ?{}",
            page_wh.join(" and "),
            page_params.len()
        );
        let (total, rows) = self
            .read(move |c| {
                let total: i64 = c.query_row(&count_sql, params_from_iter(count_params), |r| r.get(0))?;
                let mut st = c.prepare(&page_sql)?;
                let rows = st
                    .query_map(params_from_iter(page_params), |r| {
                        let flags: Vec<String> =
                            serde_json::from_str(&r.get::<_, String>("flags")?).unwrap_or_default();
                        let (sent_to, sent_to_more) = crate::messages::sent_to(
                            &r.get::<_, String>("to_addrs")?,
                            &r.get::<_, String>("cc_addrs")?,
                        );
                        Ok(Hit {
                            id: r.get::<_, i64>("id")?.to_string(),
                            uid: r.get::<_, i64>("uid")?.to_string(),
                            subject: r.get("subject")?,
                            from_name: r.get("from_name")?,
                            from_addr: r.get("from_addr")?,
                            date: store::iso(r.get("date")?),
                            seen: flags.iter().any(|f| f == "\\Seen"),
                            flagged: flags.iter().any(|f| f == "\\Flagged"),
                            answered: flags.iter().any(|f| f == "\\Answered"),
                            has_attachments: r.get("has_attachments")?,
                            size: r.get("size")?,
                            folder_id: r.get::<_, i64>("fid")?.to_string(),
                            folder_name: r.get("fname")?,
                            to_list: sent_to,
                            to_more: sent_to_more,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((total, rows))
            })
            .await?;
        let next = (!server_paging && rows.len() as i64 > limit && limit >= 1).then(|| {
            let last = &rows[limit as usize - 1];
            HitNext { date: last.date.clone(), id: last.id.clone() }
        });
        let items = if server_paging { rows } else { rows.into_iter().take(limit.max(0) as usize).collect() };
        let index = self.index_info(account_id).await?;
        Ok(SearchAnswer::Full(Box::new(SearchResult {
            items,
            next,
            total,
            capped: total > 1000,
            partial,
            notes,
            pulling,
            index,
        })))
    }
}

#[derive(Default)]
struct PullResult {
    pulled: usize,
    capped: bool,
    partial: bool,
    stopped: bool,
}

#[cfg(test)]
mod tests {

    #[test]
    fn days_in_queries_are_utc_midnights() {
        assert_eq!(super::date_ms("2026-03-01"), Some(1_772_323_200_000));
        assert_eq!(super::date_ms("2026-02-29"), None);
        assert_eq!(super::date_ms("2026-3-1"), None);
    }
    #[test]
    fn a_query_from_elsewhere_keeps_only_what_the_parser_knows() {
        use super::clean_query;
        let c = |q: &str| clean_query(q);
        assert_eq!(
            c("from:johan has:attachment pdf before:2026-12-24"),
            ("from:johan has:attachment pdf before:2026-12-24".into(), vec![])
        );
        assert_eq!(
            c(r#"in:sent "quarterly report" -newsletter is:unread label:work"#).0,
            r#"in:sent "quarterly report" -newsletter is:unread label:work"#
        );
        assert_eq!(
            c("from:anna has:pdf before:friday sender:bo budget"),
            ("from:anna budget".into(), vec!["has:pdf".into(), "before:friday".into(), "sender:bo".into()])
        );
        assert_eq!(
            c("is:important before:"),
            ("before:".into(), vec!["is:important".into()]),
            "an operator without a value is the word itself"
        );
        assert_eq!(c(""), (String::new(), vec![]));
        let many = (0..40).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        assert_eq!(c(&many).0, "", "too many terms for the search");
    }

    #[tokio::test]
    async fn the_trigram_index_finds_what_a_scan_finds() {
        use super::{header_like, like};
        let dir = tempfile::tempdir().unwrap();
        let core = crate::Core::open(dir.path(), [7; 32]).await.unwrap();
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX');
                 insert into messages (id, folder_id, uid, date, search_text) values
                   (1, 1, 1, 0, 'invoice #4242 anna svensson'), (2, 1, 2, 0, 'räksmörgås på fredag åsa'),
                   (3, 1, 3, 0, '50% off_today \\ sale'), (4, 1, 4, 0, 'meeting notes 14242'), (5, 1, 5, 0, 'ab');",
            )
        })
        .await
        .unwrap();
        let find = |text: &'static str, indexed: bool| {
            let sql =
                if indexed { header_like(text, "?1", "m") } else { "m.search_text like ?1 escape '\\'".to_string() };
            let p = like(text);
            core.read(move |c| {
                let mut q = c.prepare(&format!("select id from messages m where {sql} order by id"))?;
                q.query_map([p], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()
            })
        };
        for t in ["4242", "ANNA", "smörgås", "åsa", "50%", "off_", "ab", "zebrafinch", "notes 1", "\\"] {
            assert_eq!(find(t, true).await.unwrap(), find(t, false).await.unwrap(), "{t}");
        }
        assert_eq!(find("4242", true).await.unwrap(), vec![1, 4]);
        // the triggers: a changed and a removed row are what the index finds after
        core.read(|c| {
            c.execute_batch(
                "update messages set search_text = 'paid in full' where id = 1; delete from messages where id = 4;",
            )
        })
        .await
        .unwrap();
        assert_eq!(find("4242", true).await.unwrap(), Vec::<i64>::new());
        assert_eq!(find("paid in", true).await.unwrap(), vec![1]);
    }

    use super::*;

    #[test]
    fn queries() {
        let mut p = vec![Value::Text("acct".into())];
        let q = parse_query(
            r#"from:Åsa has:attachment "kvartals rapport" -nyhetsbrev after:2026-01-01 in:sent is:bogus label:"Big client""#,
            &mut p,
            false,
        );
        assert_eq!(q.free_terms, vec!["kvartals rapport"]);
        assert!(q.has_in);
        assert_eq!(q.notes, vec!["Unknown is:bogus"]);
        assert_eq!(q.conds.len(), 7);
        assert!(q.conds[3].starts_with("not (m.id in"));
        assert!(p.contains(&Value::Text("%åsa%".into())));
        assert!(p.contains(&Value::Text("\"kvartals\"* + \"rapport\"*".into())));
        assert!(p.contains(&Value::Text("$ncl_big-client".into())));
        assert!(p.contains(&Value::Text("\\Sent".into())));
        assert_eq!(like("50%_a\\b"), "%50\\%\\_a\\\\b%");
        assert_eq!(slug("Café & Co!"), "cafe-co");
        assert!(check_query(&"a ".repeat(31)).is_err() && check_query(&"a ".repeat(30)).is_ok());
        let c = imap_criteria("from:bo -from:eva is:unread hej after:2026-02-03 before:2026-03-01 in:inbox");
        assert_eq!(c.base.len(), 3);
        assert_eq!(c.not, Some(Term::From("eva".into())));
        assert_eq!(c.free, vec!["hej"]);
        assert_eq!(c.in_folders, vec!["inbox"]);
        assert_eq!(c.before, brevduva_time::Date::new(2026, 3, 1).ok());
    }
}

/// Searching older mail the first sync left on the server, against a server kept in memory (testkit.rs).
#[cfg(test)]
mod older {
    use super::*;
    use crate::testkit::{Kit, kit, mail};

    /// More than the first sync of a folder takes whole (sync.rs).
    const BIG: usize = 501;

    /// An Inbox too big to be taken whole, with a one-month window: its old mail (a year ago) is left on the server:
    /// `BIG` notes from Ann, and three about the budget from Carol (one saying "pineapple" in its text). Two recent
    /// messages are mirrored.
    async fn big_inbox() -> Kit {
        let k = kit().await;
        k.core.set_sync_window("a", Some(1)).await.unwrap();
        let old = brevduva_time::Timestamp::now() - brevduva_time::SignedDuration::from_hours(365 * 24);
        for n in 0..BIG {
            k.imap.deliver_dated("INBOX", &mail("ann@example.test", &format!("Note {n}")), &["\\Seen"], old);
        }
        for (n, text) in ["figures", "pineapple", "more figures"].iter().enumerate() {
            let raw = format!(
                "From: Carol <carol@example.test>\r\nTo: me@example.test\r\nSubject: Budget {n}\r\nDate: Mon, 1 Jan 2001 10:00:00 +0000\r\n\r\nThe {text}.\r\n"
            );
            k.imap.deliver_dated("INBOX", raw.as_bytes(), &[], old);
        }
        k.imap.deliver("INBOX", &mail("ann@example.test", "Recent one"), &[]);
        k.imap.deliver("INBOX", &mail("bo@example.test", "Recent budget"), &[]);
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.mirror("INBOX").await.len(), 2);
        k
    }

    fn query(q: &str) -> SearchQuery {
        SearchQuery { q: Some(q.into()), ..Default::default() }
    }

    async fn found(k: &Kit, q: SearchQuery) -> Box<SearchResult> {
        match k.core.search("a", q, None).await.unwrap() {
            SearchAnswer::Full(r) => r,
            e => panic!("{e:?}"),
        }
    }

    fn subjects(r: &SearchResult) -> Vec<String> {
        let mut s: Vec<String> = r.items.iter().map(|h| h.subject.clone()).collect();
        s.sort();
        s
    }

    /// Waits for the older-mail pull to say it's done.
    async fn pulled(events: &mut tokio::sync::broadcast::Receiver<Event>) {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("the pull ends").unwrap() {
                Event::Search { .. } => return,
                _ => continue,
            }
        }
    }

    /// A search answers from the mirror at once, while the older mail on the server that matches is brought in;
    /// asked again, those messages are among the results, and the folder has fewer left on the server.
    #[tokio::test]
    async fn a_search_brings_in_older_mail_that_matches() {
        let k = big_inbox().await;
        let inbox = k.folder("INBOX").await.to_string();
        let mut events = k.core.events();
        let first = found(&k, query("from:carol")).await;
        assert!(first.items.is_empty());
        pulled(&mut events).await;
        let again = found(&k, query("from:carol")).await;
        assert_eq!(subjects(&again), ["Budget 0", "Budget 1", "Budget 2"]);
        assert!(!again.pulling && again.notes.is_empty(), "{:?}", again.notes);
        assert_eq!(k.core.folder(&inbox).await.unwrap().older_on_server, BIG as i64);
        // plain words match subjects and senders, the mirror's and the server's
        let mut events = k.core.events();
        found(&k, query("budget")).await;
        pulled(&mut events).await;
        assert_eq!(subjects(&*found(&k, query("budget")).await), ["Budget 0", "Budget 1", "Budget 2", "Recent budget"]);
    }

    /// Only so many older messages come in for one search; the rest are said to be there.
    #[tokio::test]
    async fn a_search_that_matches_much_older_mail_brings_some_and_says_so() {
        let k = big_inbox().await;
        let mut events = k.core.events();
        found(&k, query("from:ann")).await;
        pulled(&mut events).await;
        let r = found(&k, query("from:ann")).await;
        // the recent one, and the newest older ones up to the limit
        assert_eq!(r.total, 1 + PULL_PER_FOLDER as i64);
        assert!(r.notes.iter().any(|n| n.starts_with("Older mail matches too.")), "{:?}", r.notes);
    }

    /// A search of the messages' text (text=1) asks the server, after the older mail that matches came in.
    #[tokio::test]
    async fn a_text_search_asks_the_server() {
        let k = big_inbox().await;
        let r = found(&k, SearchQuery { text: Some("1".into()), ..query("pineapple") }).await;
        assert_eq!(subjects(&r), ["Budget 1"]);
        assert!(
            k.imap.commands().iter().any(|c| c.starts_with("UID SEARCH CHARSET UTF-8 TEXT pineapple")),
            "{:?}",
            k.imap.commands()
        );
    }

    /// The server refusing the search leaves the results to the mirror, and says so.
    #[tokio::test]
    async fn a_server_that_refuses_the_search_leaves_the_mirrors_results() {
        let k = big_inbox().await;
        k.imap.refuse_next("UID SEARCH", "[SERVERBUG] search failed");
        let mut events = k.core.events();
        found(&k, query("from:carol")).await;
        pulled(&mut events).await;
        let r = found(&k, query("from:carol")).await;
        assert!(r.items.is_empty());
        assert!(r.notes.iter().any(|n| n.starts_with("Could not search older mail on the server")), "{:?}", r.notes);
    }

    /// With nothing left on the server, or nothing to search by, the server isn't asked.
    #[tokio::test]
    async fn a_mailbox_taken_whole_is_searched_here_only() {
        let k = kit().await;
        k.imap.deliver("INBOX", &mail("carol@example.test", "Budget"), &[]);
        k.core.sync_account("a").await.unwrap();
        let before = k.imap.connections();
        let mut events = k.core.events();
        let r = found(&k, query("from:carol")).await;
        assert_eq!(subjects(&r), ["Budget"]);
        pulled(&mut events).await;
        assert_eq!(k.imap.connections(), before);
        assert!(matches!(k.core.search("a", query("  "), None).await.unwrap(), SearchAnswer::Empty { .. }));
    }

    /// A newer search replaces one still waiting for its pull: the old pull is let go, not kept as done.
    #[tokio::test]
    async fn a_search_the_page_stopped_waiting_for_is_let_go() {
        let k = big_inbox().await;
        let mut abandon = Abandon::new(&k.core);
        found_with(&k, query("from:carol"), &mut abandon).await;
        assert!(!abandon.finished);
        drop(abandon);
        let mut events = k.core.events();
        found(&k, query("budget")).await;
        pulled(&mut events).await;
    }

    async fn found_with(k: &Kit, q: SearchQuery, a: &mut Abandon) {
        let _ = k.core.search("a", q, Some(a)).await.unwrap();
    }
}
