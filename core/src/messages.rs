//! A folder's message list (NCMail's `GET /api/folders/:id/messages`): keyset pages in one of several orders, filtered
//! to unread, starred or with attachments. Conversations (`threads`) come with threading in step 5; until then each
//! message is its own conversation.

use serde::{Deserialize, Serialize};

use crate::store::rusqlite::{self, params_from_iter, types::Value};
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
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadInfo>,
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

fn ms_of_iso(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

impl Core {
    pub async fn messages(&self, folder_id: &str, q: ListQuery) -> Result<Page, Error> {
        let limit = q.limit.as_deref().and_then(|l| l.parse::<f64>().ok()).map_or(50, |l| l as i64).clamp(i64::MIN, 300);
        let (name, key, desc, kind) =
            *SORTS.iter().find(|s| Some(s.0) == q.sort.as_deref()).unwrap_or(&SORTS[0]);
        let filter = q.filter.clone().unwrap_or_else(|| if q.unread.as_deref() == Some("1") { "unread".into() } else { "all".into() });
        let threaded = q.threads.as_deref() == Some("1") && name.starts_with("date");
        let cursor: Option<(serde_json::Value, String)> = match (&q.cursor, &q.before_date, &q.before_id) {
            (Some(c), _, _) => serde_json::from_str::<serde_json::Value>(c)
                .ok()
                .map(|j| (j.get("v").cloned().unwrap_or_default(), j.get("id").map(|v| v.as_str().map_or(v.to_string(), str::to_string)).unwrap_or_default())),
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
        match filter.as_str() {
            "unread" => sql += " and not m.seen",
            "starred" => sql += " and m.flagged",
            "attachments" => sql += " and m.has_attachments",
            _ => {}
        }
        args.push(Value::Integer(limit + 1));
        let dir = if desc { "desc" } else { "asc" };
        let query = format!(
            "select m.id, m.uid, m.subject, m.from_name, m.from_addr, m.date, m.flags, m.has_attachments, m.size, {key} as sk
             from messages m where {sql} order by {key}{} {dir}, m.id {dir} limit ?{}",
            if kind == Kind::Text { " collate text" } else { "" },
            args.len()
        );
        let store = self.store.clone();
        let rows = blocking(move || {
            store.with(|c| -> rusqlite::Result<Vec<(Item, Value, i64)>> {
                let mut st = c.prepare(&query)?;
                st.query_map(params_from_iter(args), |r| {
                    let flags: Vec<String> = serde_json::from_str(&r.get::<_, String>("flags")?).unwrap_or_default();
                    let date: i64 = r.get("date")?;
                    let id: i64 = r.get("id")?;
                    Ok((
                        Item {
                            labels: flags.iter().filter_map(|f| f.strip_prefix(LABEL_PREFIX).map(str::to_string)).collect(),
                            id: id.to_string(),
                            uid: r.get::<_, i64>("uid")?.to_string(),
                            subject: r.get("subject")?,
                            from_name: r.get("from_name")?,
                            from_addr: r.get("from_addr")?,
                            date: store::iso(date),
                            seen: flags.iter().any(|f| f == "\\Seen"),
                            flagged: flags.iter().any(|f| f == "\\Flagged"),
                            answered: flags.iter().any(|f| f == "\\Answered"),
                            has_attachments: r.get("has_attachments")?,
                            size: r.get("size")?,
                            thread: None,
                        },
                        r.get::<_, Value>("sk")?,
                        date,
                    ))
                })?
                .collect()
            })
        })
        .await?
        .map_err(|e| Error::Store(store::StoreError::from(e)))?;
        let more = rows.len() as i64 > limit;
        let last = (limit >= 1).then(|| rows.get(limit as usize - 1).cloned()).flatten();
        let items = rows
            .into_iter()
            .take(limit.max(0) as usize)
            .map(|(mut it, _, _)| {
                if threaded {
                    let name = if it.from_name.is_empty() { it.from_addr.clone() } else { it.from_name.clone() };
                    it.thread = Some(ThreadInfo { thread_id: None, count: 1, unseen_count: i64::from(!it.seen), names: vec![name] });
                }
                it
            })
            .collect();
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
