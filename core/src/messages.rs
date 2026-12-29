//! A folder's message list (NCMail's `GET /api/folders/:id/messages`): keyset pages in one of several orders, filtered
//! to unread, starred or with attachments; with `threads`, one row per conversation (its newest message here), with
//! the conversation's count, unread count and senders across the account. And one conversation (`/api/threads/:id`).

use serde::{Deserialize, Serialize};

use crate::store::rusqlite::{self, OptionalExtension, params_from_iter, types::Value};
use crate::{Core, Error, Refusal, blocking, store};

pub(crate) const LABEL_PREFIX: &str = "$ncl_";

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub labels: Vec<String>,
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
    /// The start of the message's text, from what this computer keeps of it (asked for with `preview=1`; empty when nothing
    /// is kept, as for signed and encrypted mail).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadInfo>,
    #[serde(skip)]
    pub thread_id: Option<i64>,
    /// Its conversation is muted (mute.rs); left out when not, as NCMail's rows have no such field.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// Mail from a person whose sender the account's own server could not confirm (senders.rs): the list shows it as
    /// not verified. Left out when not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unverified: bool,
    /// Who it was sent to: its first To and then Cc addresses, at most [`SENT_TO_MAX`] (the list shows them in place of
    /// the sender in Sent and Drafts). From the addresses kept with the row, so no more is read; left out when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to_list: Vec<Recipient>,
    /// How many more To and Cc addresses it has than [`Item::to_list`] carries; left out when none.
    #[serde(skip_serializing_if = "is_zero")]
    pub to_more: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// One recipient of a list row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
}

/// The most recipients a list row carries: enough for a row's width; the rest are counted.
pub const SENT_TO_MAX: usize = 5;

/// A row's [`Item::to_list`] and [`Item::to_more`] from its To and Cc as the mirror keeps them (JSON lists of
/// `{name, address}`; anything else counts as none).
/// A name or address from the mirror, as it may be shown.
pub(crate) fn shown(s: String) -> String {
    crate::mail::shown::name(&s).into_owned()
}

/// A subject from the mirror, as it may be shown.
pub(crate) fn shown_subject(s: String) -> String {
    crate::mail::shown::subject(&s).into_owned()
}

pub(crate) fn sent_to(to: &str, cc: &str) -> (Vec<Recipient>, usize) {
    let all: Vec<Recipient> = [to, cc]
        .into_iter()
        .flat_map(|j| serde_json::from_str::<Vec<Recipient>>(j).unwrap_or_default())
        // (mail mirrored before names were cleaned as they come in)
        .map(|r| Recipient { name: shown(r.name), address: shown(r.address) })
        .filter(|r| !r.address.is_empty() || !r.name.is_empty())
        .collect();
    let more = all.len().saturating_sub(SENT_TO_MAX);
    (all.into_iter().take(SENT_TO_MAX).collect(), more)
}

/// What a conversation row adds.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadInfo {
    pub thread_id: Option<String>,
    pub count: i64,
    pub unseen_count: i64,
    pub names: Vec<String>,
}

/// Where the next page starts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Next {
    pub v: serde_json::Value,
    pub id: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<Next>,
}

/// The list's query string.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub limit: Option<String>,
    pub cursor: Option<String>,
    pub before_date: Option<String>,
    pub before_id: Option<String>,
    pub unread: Option<String>,
    pub filter: Option<String>,
    pub sort: Option<String>,
    pub threads: Option<String>,
    /// `1`: each row carries [`Item::preview`].
    pub preview: Option<String>,
    /// Only the messages of one of the split inbox's tabs: `important`, `newsletters`, `notifications`, `screener`
    /// (screener.rs).
    pub category: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Date,
    Text,
    Int,
}

/// (name, SQL key, descending, kind)
const SORTS: &[(&str, &str, bool, Kind)] = &[
    ("date_desc", "m.date", true, Kind::Date),
    ("date_asc", "m.date", false, Kind::Date),
    ("from", "lower(coalesce(nullif(m.from_name, ''), m.from_addr))", false, Kind::Text),
    ("subject", "lower(m.subject)", false, Kind::Text),
    ("size", "m.size", true, Kind::Int),
];

/// SQL that is true when the message `m` is mail from a person whose sender could not be confirmed (senders.rs): what
/// is marked as not verified. (Newsletters and notifications aren't: a mailing list often breaks its senders'
/// signatures, and their mail is never let through by who sent it.)
macro_rules! unverified_sql {
    () => {
        "(m.unverified and coalesce(m.category, 'people') = 'people')"
    };
}
pub(crate) const UNVERIFIED_SQL: &str = unverified_sql!();

/// The columns [`item_of`] reads.
pub(crate) const LIST_COLS: &str = concat!(
    "m.id, m.uid, m.subject, m.from_name, m.from_addr, m.date, m.flags, m.has_attachments, m.size, m.thread_id, m.to_addrs, m.cc_addrs, ",
    unverified_sql!(),
    " as unverified"
);

/// A list row from a query that selected [`LIST_COLS`].
pub(crate) fn item_of(r: &rusqlite::Row) -> rusqlite::Result<Item> {
    let flags: Vec<String> = serde_json::from_str(&r.get::<_, String>("flags")?).unwrap_or_default();
    let (sent_to, sent_to_more) = sent_to(&r.get::<_, String>("to_addrs")?, &r.get::<_, String>("cc_addrs")?);
    Ok(Item {
        labels: flags.iter().filter_map(|f| f.strip_prefix(LABEL_PREFIX).map(str::to_string)).collect(),
        id: r.get::<_, i64>("id")?.to_string(),
        uid: r.get::<_, i64>("uid")?.to_string(),
        subject: shown_subject(r.get("subject")?),
        from_name: shown(r.get("from_name")?),
        from_addr: shown(r.get("from_addr")?),
        date: store::iso(r.get("date")?),
        seen: flags.iter().any(|f| f == "\\Seen"),
        flagged: flags.iter().any(|f| f == "\\Flagged"),
        answered: flags.iter().any(|f| f == "\\Answered"),
        has_attachments: r.get("has_attachments")?,
        size: r.get("size")?,
        preview: None,
        thread: None,
        thread_id: r.get("thread_id")?,
        muted: false,
        unverified: r.get("unverified")?,
        to_list: sent_to,
        to_more: sent_to_more,
    })
}

/// Conversations leave out Trash, Junk and Drafts (unsent copies of your replies) unless you're looking at that folder
/// (`?{folder}`).
fn hidden_folders(folder: usize) -> String {
    format!("(f.special_use is null or f.special_use not in ('\\Trash', '\\Junk', '\\Drafts') or f.id = ?{folder})")
}

/// One message of a conversation, with its folder.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMessage {
    #[serde(flatten)]
    pub item: Item,
    pub folder_id: String,
    pub folder_name: String,
}

fn ms_of_iso(s: &str) -> Option<i64> {
    brevduva_time::rfc3339_ms(s)
}

impl Core {
    pub async fn messages(&self, folder_id: &str, q: ListQuery) -> Result<Page, Error> {
        let folder_id = &folder_id.to_string();
        let limit =
            q.limit.as_deref().and_then(|l| l.parse::<f64>().ok()).map_or(50, |l| l as i64).clamp(i64::MIN, 300);
        let (name, key, desc, kind) = *SORTS.iter().find(|s| Some(s.0) == q.sort.as_deref()).unwrap_or(&SORTS[0]);
        let filter = q
            .filter
            .clone()
            .unwrap_or_else(|| if q.unread.as_deref() == Some("1") { "unread".into() } else { "all".into() });
        let threaded = q.threads.as_deref() == Some("1") && name.starts_with("date");
        let cursor: Option<(serde_json::Value, String)> = match (&q.cursor, &q.before_date, &q.before_id) {
            (Some(c), _, _) => serde_json::from_str::<serde_json::Value>(c).ok().map(|j| {
                (
                    j.get("v").cloned().unwrap_or_default(),
                    j.get("id").map(|v| v.as_str().map_or(v.to_string(), str::to_string)).unwrap_or_default(),
                )
            }),
            (None, Some(d), Some(i)) => Some((serde_json::Value::String(d.clone()), i.clone())),
            _ => None,
        };
        let bad = || Error::Refused(Refusal::BadInput, "Invalid cursor".into());
        let mut args: Vec<Value> = vec![Value::Integer(folder_id.parse::<i64>().unwrap_or(-1))];
        let mut sql = String::from(
            "m.folder_id = ?1 and exists (select 1 from folders f where f.id = ?1
               and ((f.rights is null and (f.namespace = 'personal' or f.selectable)) or instr(f.rights, 'r') > 0))",
        );
        if let Some((v, id)) = cursor {
            let id_ok = !id.is_empty() && id.len() <= 18 && id.chars().all(|c| c.is_ascii_digit());
            let v_text = match &v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => return Err(bad()),
            };
            if !id_ok || v_text.len() > 200 {
                return Err(bad());
            }
            let v = match kind {
                Kind::Date => Value::Integer(ms_of_iso(&v_text).ok_or_else(bad)?),
                Kind::Int => Value::Integer(v_text.parse().map_err(|_| bad())?),
                Kind::Text => Value::Text(v_text),
            };
            args.push(v);
            args.push(Value::Integer(id.parse().map_err(|_| bad())?));
            let (op, (v, i)) = (if desc { "<" } else { ">" }, (args.len() - 1, args.len()));
            sql += &if kind == Kind::Text {
                format!(" and ({key} collate text {op} ?{v} or ({key} collate text = ?{v} and m.id {op} ?{i}))")
            } else {
                format!(" and ({key}, m.id) {op} (?{v}, ?{i})")
            };
        }
        let cond = |a: &str| match filter.as_str() {
            "unread" => format!("not {a}.seen"),
            "starred" => format!("{a}.flagged"),
            "attachments" => format!("{a}.has_attachments"),
            _ => String::new(),
        };
        if threaded {
            // only the newest message of each conversation in this folder
            sql += " and not exists (select 1 from messages n where n.folder_id = ?1 and n.thread_id = m.thread_id and (n.date, n.id) > (m.date, m.id))";
            if !cond("m").is_empty() {
                sql += &format!(
                    " and ({} or exists (select 1 from messages u where u.folder_id = ?1 and u.thread_id = m.thread_id and {}))",
                    cond("m"),
                    cond("u")
                );
            }
        } else if !cond("m").is_empty() {
            sql += &format!(" and {}", cond("m"));
        }
        if let Some(tab) = q.category.as_deref().and_then(crate::screener::Tab::parse) {
            sql += &format!(" and {}", crate::screener::tab_sql("m", tab));
        }
        args.push(Value::Integer(limit + 1));
        let dir = if desc { "desc" } else { "asc" };
        let query = format!(
            "select {LIST_COLS}, {key} as sk
             from messages m where {sql} order by {key}{} {dir}, m.id {dir} limit ?{}",
            if kind == Kind::Text { " collate text" } else { "" },
            args.len()
        );
        let store = self.store.clone();
        let rows = blocking(move || {
            store.with(|c| -> rusqlite::Result<Vec<(Item, Value, i64)>> {
                let mut st = c.prepare(&query)?;
                st.query_map(params_from_iter(args), |r| {
                    Ok((item_of(r)?, r.get::<_, Value>("sk")?, r.get::<_, i64>("date")?))
                })?
                .collect()
            })
        })
        .await?
        .map_err(|e| Error::Store(store::StoreError::from(e)))?;
        let more = rows.len() as i64 > limit;
        let last = (limit >= 1).then(|| rows.get(limit as usize - 1).cloned()).flatten();
        let mut items: Vec<Item> = rows.into_iter().take(limit.max(0) as usize).map(|(it, _, _)| it).collect();
        if threaded && !items.is_empty() {
            self.add_thread_stats(folder_id, &mut items).await?;
        }
        if q.preview.as_deref() == Some("1") && !items.is_empty() {
            self.add_previews(&mut items).await?;
        }
        if !items.is_empty() {
            self.add_muted(folder_id, &mut items).await?;
        }
        let next = match (more, last) {
            (true, Some((it, sk, date))) => Some(Next {
                v: match (kind, sk) {
                    (Kind::Date, Value::Integer(ms)) => serde_json::Value::String(store::iso(ms)),
                    (_, Value::Integer(n)) => serde_json::Value::from(n),
                    (_, Value::Text(t)) => serde_json::Value::String(t),
                    _ => serde_json::Value::Null,
                },
                id: it.id,
                date: store::iso(date),
            }),
            _ => None,
        };
        Ok(Page { items, next })
    }
}

/// What a preview needs of a kept body ([`crate::reading::Cached`]).
#[derive(Deserialize)]
struct KeptText {
    #[serde(default)]
    text: String,
    html: Option<String>,
}

impl KeptText {
    fn preview(&self) -> String {
        match &self.html {
            Some(h) if self.text.trim().is_empty() => preview_of(&crate::mail::body::html_to_text(h)),
            _ => preview_of(&self.text),
        }
    }
}

/// How much of a message's text a list row shows at most.
const PREVIEW_CHARS: usize = 200;

/// A list row's preview of `text` (as the text index keeps it): the words before any quoted reply, forwarded message or
/// signature, on one line, at most [`PREVIEW_CHARS`] characters.
/// "Den tis 8 dec. 2026 kl. 10:00 skrev Bo Ek <bo@example.com>:", "8 dec. 2026 kl. 10:00 skrev Bo Ek:": the line
/// before a quote in Swedish (a date or an address in it, so "Hon skrev så här:" is not taken for one).
fn swedish_quote_line(lower: &str) -> bool {
    lower.ends_with(':')
        && lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == "skrev")
        && lower.chars().any(|c| c.is_ascii_digit() || c == '@')
}

pub(crate) fn preview_of(text: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    let mut len = 0;
    for line in text.lines() {
        let t = line.trim();
        let lower = t.to_lowercase();
        if t == "--"
            || lower.starts_with("-----original message")
            || lower.starts_with("-----ursprungligt meddelande")
            || lower.starts_with("---------- forwarded message")
            || lower.starts_with("---------- vidarebefordrat meddelande")
            || (lower.starts_with("on ") && lower.ends_with("wrote:"))
            || swedish_quote_line(&lower)
        {
            break;
        }
        if t.starts_with('>') {
            continue;
        }
        for w in t.split_whitespace() {
            len += w.chars().count() + 1;
            words.push(w);
            if len > PREVIEW_CHARS {
                break;
            }
        }
        if len > PREVIEW_CHARS {
            break;
        }
    }
    let joined = words.join(" ");
    if joined.chars().count() <= PREVIEW_CHARS {
        return joined;
    }
    let cut: String = joined.chars().take(PREVIEW_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

impl Core {
    /// Each row's [`Item::preview`]: from the text index where it has the message, else from the copy kept for reading
    /// offline (left empty without either; signed and encrypted mail is in neither).
    async fn add_previews<'a>(&self, items: impl IntoIterator<Item = &'a mut Item>) -> Result<(), Error> {
        let items: Vec<&mut Item> = items.into_iter().collect();
        let ids: Vec<i64> = items.iter().filter_map(|i| i.id.parse().ok()).collect();
        let (store, secrets) = (self.store.clone(), self.secrets.clone());
        let texts = blocking(move || {
            let (mut texts, kept) = store.with(|c| -> rusqlite::Result<_> {
                // the first part is enough: quotes and signatures come after what the preview shows
                let mut q = c.prepare("select substr(text, 1, 2000) from message_text where rowid = ?1")?;
                let mut kept = c.prepare("select sealed from message_bodies where message_id = ?1 and v = ?2")?;
                let mut out = std::collections::HashMap::new();
                let mut sealed: Vec<(i64, String)> = Vec::new();
                for id in ids {
                    if let Some(t) = q.query_row([id], |r| r.get::<_, String>(0)).map(Some).or_else(|e| match e {
                        rusqlite::Error::QueryReturnedNoRows => Ok(None),
                        e => Err(e),
                    })? {
                        out.insert(id, preview_of(&t));
                    } else if let Some(s) = kept
                        .query_row(rusqlite::params![id, crate::mail::body::HEADERS_VERSION], |r| r.get(0))
                        .optional()?
                    {
                        sealed.push((id, s));
                    }
                }
                Ok((out, sealed))
            })?;
            // opened outside the database's lock: a page of long messages takes a moment
            for (id, sealed) in kept {
                let kept = secrets.open_bound(&sealed, &crate::reading::bound(id)).ok();
                if let Some(k) = kept.and_then(|j| serde_json::from_str::<KeptText>(&j).ok()) {
                    texts.insert(id, k.preview());
                }
            }
            Ok::<_, rusqlite::Error>(texts)
        })
        .await?
        .map_err(|e| Error::Store(store::StoreError::from(e)))?;
        for it in items {
            it.preview = Some(it.id.parse::<i64>().ok().and_then(|id| texts.get(&id).cloned()).unwrap_or_default());
        }
        Ok(())
    }
}

impl Core {
    /// Marks the rows whose conversation is muted.
    async fn add_muted(&self, folder_id: &str, items: &mut [Item]) -> Result<(), Error> {
        let fid = folder_id.parse::<i64>().unwrap_or(-1);
        let threads: Vec<i64> = items.iter().filter_map(|i| i.thread_id).collect();
        if threads.is_empty() {
            return Ok(());
        }
        let store = self.store.clone();
        let muted = blocking(move || {
            store.with(|c| {
                let account: String =
                    c.query_row("select account_id from folders where id = ?1", [fid], |r| r.get(0))?;
                crate::mute::muted_threads(c, &account, &threads)
            })
        })
        .await?
        .map_err(|e| Error::Store(store::StoreError::from(e)))?;
        for it in items.iter_mut() {
            it.muted = it.thread_id.is_some_and(|t| muted.contains(&t));
        }
        Ok(())
    }
}

/// A conversation's (count, unread, starred, with attachments, senders).
type Stats = (i64, i64, bool, bool, Vec<String>);

impl Core {
    /// Each row's conversation across the account (without Trash, Junk and Drafts unless looking at them).
    async fn add_thread_stats(&self, folder_id: &str, items: &mut [Item]) -> Result<(), Error> {
        let fid = folder_id.parse::<i64>().unwrap_or(-1);
        let threads: Vec<i64> =
            items.iter().filter_map(|i| i.thread_id).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let store = self.store.clone();
        let stats = blocking(move || {
            store.with(|c| -> rusqlite::Result<std::collections::HashMap<i64, Stats>> {
                // one row per conversation and sender, counted in SQL from the conversation index alone (it holds
                // these columns), rather than every message of each conversation: some have thousands
                let ids = threads.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                let mut q = c.prepare(&format!(
                    "select m.thread_id, coalesce(nullif(m.from_name, ''), m.from_addr), count(*), sum(not m.seen), max(m.flagged), max(m.has_attachments)
                     from messages m indexed by messages_thread join folders f on f.id = m.folder_id
                     where f.account_id = (select account_id from folders where id = ?1) and m.thread_id in ({ids}) and {} and {}
                     group by 1, 2",
                    hidden_folders(1),
                    crate::threads::READABLE
                ))?;
                let mut out: std::collections::HashMap<i64, Stats> = std::collections::HashMap::new();
                let rows = q.query_map([fid], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, bool>(4)?, r.get::<_, bool>(5)?))
                })?;
                for row in rows {
                    let (t, name, n, unseen, flagged, att) = row?;
                    let name = shown(name);
                    let st = out.entry(t).or_insert_with(|| (0, 0, false, false, Vec::new()));
                    st.0 += n;
                    st.1 += unseen;
                    st.2 |= flagged;
                    st.3 |= att;
                    st.4.push(name);
                }
                for st in out.values_mut() {
                    // in the order of PostgreSQL's array_agg(distinct ...)
                    st.4.sort_by(|a, b| store::text_order(a, b));
                    st.4.dedup();
                }
                Ok(out)
            })
        })
        .await?
        .map_err(|e| Error::Store(store::StoreError::from(e)))?;
        for it in items.iter_mut() {
            match it.thread_id.and_then(|t| stats.get(&t)) {
                None => {
                    let name = if it.from_name.is_empty() { it.from_addr.clone() } else { it.from_name.clone() };
                    it.thread = Some(ThreadInfo {
                        thread_id: None,
                        count: 1,
                        unseen_count: i64::from(!it.seen),
                        names: vec![name],
                    });
                }
                Some((count, unseen, flagged, att, names)) => {
                    it.seen = *unseen == 0;
                    it.flagged = *flagged;
                    it.has_attachments = *att;
                    it.thread = Some(ThreadInfo {
                        thread_id: it.thread_id.map(|t| t.to_string()),
                        count: *count,
                        unseen_count: *unseen,
                        names: names.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// One conversation, oldest first, across the account of `folder_id` (so your own replies in Sent are part of it). With
    /// `preview`, each message carries [`Item::preview`], which its row shows while it is closed.
    pub async fn thread(
        &self,
        thread_id: &str,
        folder_id: Option<&str>,
        preview: bool,
    ) -> Result<Vec<ThreadMessage>, Error> {
        let Ok(tid) = thread_id.parse::<i64>() else {
            return Err(Error::Refused(Refusal::BadInput, "Invalid conversation".into()));
        };
        let fid = folder_id.and_then(|f| f.parse::<i64>().ok());
        let store = self.store.clone();
        let mut list = blocking(move || {
            store.with(|c| -> rusqlite::Result<Vec<ThreadMessage>> {
                let mut q = c.prepare(&format!(
                    "select {LIST_COLS}, f.id as fid, f.name as fname from messages m join folders f on f.id = m.folder_id
                     where m.thread_id = ?2 and f.account_id = (select account_id from folders where id = ?1) and {} and {}
                     order by m.date asc, m.id asc",
                    hidden_folders(1),
                    crate::threads::READABLE
                ))?;
                q.query_map(rusqlite::params![fid, tid], |r| {
                    Ok(ThreadMessage { item: item_of(r)?, folder_id: r.get::<_, i64>("fid")?.to_string(), folder_name: r.get("fname")? })
                })?
                .collect()
            })
        })
        .await?
        .map_err(|e| Error::Store(store::StoreError::from(e)))?;
        if preview && !list.is_empty() {
            self.add_previews(list.iter_mut().map(|m| &mut m.item)).await?;
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews() {
        assert_eq!(
            preview_of("Hi Lina,\n\nThe slides  are attached.\n\nOn Tue, 8 Dec 2026, Bo wrote:\n> old text"),
            "Hi Lina, The slides are attached."
        );
        assert_eq!(preview_of("> quoted first\nMy answer\n-- \nBo Ek\n070-123"), "My answer");
        assert_eq!(preview_of("Kort.\n---------- Forwarded message ---------\nFrom: x"), "Kort.");
        // in Swedish
        assert_eq!(
            preview_of("Hej!\n\nDen tis 8 dec. 2026 kl. 10:00 skrev Bo Ek <bo@example.com>:\n> gammalt"),
            "Hej!"
        );
        assert_eq!(preview_of("Ja.\n8 dec. 2026 kl. 10:00 skrev Bo Ek:\nnot quoted with >"), "Ja.");
        assert_eq!(preview_of("Kort.\n---------- Vidarebefordrat meddelande ----------\nFrån: x"), "Kort.");
        assert_eq!(preview_of("Hon skrev så här:\nVi ses."), "Hon skrev så här: Vi ses.");
        let long = "ord ".repeat(100);
        let p = preview_of(&long);
        assert!(p.ends_with('…') && p.chars().count() <= PREVIEW_CHARS, "{p}");
        assert_eq!(preview_of(""), "");
    }

    #[test]
    fn sent_to_takes_to_then_cc_and_counts_the_rest() {
        let r = |n: &str, a: &str| Recipient { name: n.into(), address: a.into() };
        assert_eq!(sent_to("[]", "[]"), (vec![], 0));
        assert_eq!(sent_to("not json", ""), (vec![], 0));
        let (list, more) = sent_to(
            r#"[{"name":"Anna Berg","address":"anna@x.se"},{"name":"","address":"bo@x.se"}]"#,
            r#"[{"name":"Cia","address":"cia@x.se"}]"#,
        );
        assert_eq!(list, [r("Anna Berg", "anna@x.se"), r("", "bo@x.se"), r("Cia", "cia@x.se")]);
        assert_eq!(more, 0);
        let to = serde_json::to_string(&(0..8).map(|i| r("", &format!("p{i}@x.se"))).collect::<Vec<_>>()).unwrap();
        let (list, more) = sent_to(&to, "[]");
        assert_eq!((list.len(), more), (SENT_TO_MAX, 8 - SENT_TO_MAX));
        assert_eq!(list[0].address, "p0@x.se");
    }

    #[tokio::test]
    async fn list_rows_carry_who_they_were_sent_to() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.store.with(|c| {
            c.execute_batch(
                r#"insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                   values ('a1', 'Work', 'me@example.com', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
                   insert into folders (id, account_id, path, name, special_use) values (13, 'a1', 'Sent', 'Sent', '\Sent');
                   insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, to_addrs, cc_addrs)
                     values (1, 13, 1, 'Lunch', 'Me', 'me@example.com', 1000,
                             '[{"name":"Anna Berg","address":"anna@x.se"}]', '[{"name":"","address":"bo@x.se"}]'),
                            (2, 13, 2, 'Note', 'Me', 'me@example.com', 2000, '[]', '[]');"#,
            )
            .unwrap();
        });
        let page = core.messages("13", ListQuery::default()).await.unwrap();
        let v = serde_json::to_value(&page).unwrap();
        let items = v["items"].as_array().unwrap();
        assert_eq!(items[0]["subject"], "Note");
        // none: left out, as NCMail's rows have no such field
        assert!(items[0].get("toList").is_none() && items[0].get("toMore").is_none());
        assert_eq!(
            items[1]["toList"],
            serde_json::json!([{ "name": "Anna Berg", "address": "anna@x.se" }, { "name": "", "address": "bo@x.se" }])
        );
        assert!(items[1].get("toMore").is_none());
    }
    /// Without the text index, a row's first words come from the copy kept for reading offline; a message with neither has
    /// an empty preview, so nothing is fetched for it. The conversation carries them too.
    #[tokio::test]
    async fn previews_come_from_the_kept_copy_without_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.store.with(|c| {
            c.execute_batch(
                r#"insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                   values ('a1', 'Work', 'me@example.com', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
                   insert into folders (id, account_id, path, name, special_use) values (13, 'a1', 'INBOX', 'INBOX', '\Inbox');
                   insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, thread_id)
                     values (1, 13, 1, 'Lunch', 'Ann', 'ann@example.com', 1000, 1),
                            (2, 13, 2, 'Re: Lunch', 'Bo', 'bo@example.com', 2000, 1),
                            (3, 13, 3, 'Re: Lunch', 'Cy', 'cy@example.com', 3000, 1),
                            (4, 13, 4, 'Re: Lunch', 'Di', 'di@example.com', 4000, 1);
                   insert into message_text (rowid, text) values (3, 'From the index.');"#,
            )
            .unwrap();
        });
        let plain = b"From: a@example.com\r\nSubject: Lunch\r\n\r\nShall we say noon?\r\n-- \r\nAnn\r\n";
        let html = b"From: b@example.com\r\nSubject: Re: Lunch\r\nContent-Type: text/html\r\n\r\n<p>Noon is <b>fine</b>.</p>\r\n";
        for (id, raw) in [(1, &plain[..]), (2, &html[..])] {
            let body = crate::mail::body::parse(raw);
            core.store_body(id, crate::reading::Cached { body, safe: None }).await.unwrap();
        }
        let want = [("1", "Shall we say noon?"), ("2", "Noon is fine."), ("3", "From the index."), ("4", "")];
        let page = core
            .messages(
                "13",
                ListQuery { preview: Some("1".into()), sort: Some("date_asc".into()), ..Default::default() },
            )
            .await
            .unwrap();
        let rows: Vec<_> = page.items.iter().map(|i| (i.id.as_str(), i.preview.as_deref().unwrap())).collect();
        assert_eq!(rows, want);
        let thread = core.thread("1", Some("13"), true).await.unwrap();
        let cards: Vec<_> = thread.iter().map(|m| (m.item.id.as_str(), m.item.preview.as_deref().unwrap())).collect();
        assert_eq!(cards, want);
        // not asked for: left out
        let thread = core.thread("1", Some("13"), false).await.unwrap();
        assert!(thread.iter().all(|m| m.item.preview.is_none()));
        let page = core.messages("13", ListQuery::default()).await.unwrap();
        assert!(page.items.iter().all(|i| i.preview.is_none()));
    }
}
