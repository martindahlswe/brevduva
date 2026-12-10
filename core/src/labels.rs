//! Labels, saved searches and the combined inbox (NCMail's labels.ts and unified.ts).
//!  - labels are IMAP keywords (`$ncl_<slug>`) on the messages themselves, so other mail clients keep them and they work
//!    across folders; the table only holds each label's name and colour
//!  - saved searches are named queries
//!  - the combined inbox lists the Inbox of every account, newest first

use serde_json::{Value, json};

use crate::compose::In;
use crate::messages::{Item, LIST_COLS, item_of};
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Refusal, store};

pub(crate) use crate::messages::LABEL_PREFIX;

const COLORS: [&str; 9] = ["#e11d48", "#ea580c", "#ca8a04", "#16a34a", "#0d9488", "#2563eb", "#7c3aed", "#c026d3", "#64748b"];

fn label_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({ "slug": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "color": r.get::<_, String>(2)? }))
}

fn color_ok(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// A label's name and colour, checked as NCMail's zod schema does.
fn label_input(input: &Value, name_required: bool) -> Result<(Option<String>, Option<String>), Error> {
    let mut i = In::new(input);
    let name = i.string("name").map(|n| n.trim().to_string());
    match &name {
        None if name_required && i.issues.is_empty() => i.issue(&["name"], "Required"),
        Some(n) if n.is_empty() => i.issue(&["name"], "String must contain at least 1 character(s)"),
        Some(n) if n.chars().count() > 40 => i.issue(&["name"], "String must contain at most 40 character(s)"),
        _ => {}
    }
    let color = i.string("color");
    if color.as_deref().is_some_and(|c| !color_ok(c)) {
        i.issue(&["color"], "Invalid");
    }
    i.done()?;
    Ok((name, color))
}

impl Core {
    pub async fn labels(&self, account_id: &str) -> Result<Value, Error> {
        let a = account_id.to_string();
        let rows: Vec<Value> =
            self.read(move |c| c.prepare("select slug, name, color from labels where account_id = ?1 order by name collate text")?.query_map([a], label_json)?.collect()).await?;
        Ok(Value::Array(rows))
    }

    /// Adds a label, or renames the one with the same slug.
    pub async fn add_label(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let (name, color) = label_input(&input, true)?;
        let name = name.unwrap_or_default();
        let slug = crate::search::slug(&name).chars().take(40).collect::<String>().trim_end_matches('-').to_string();
        if slug.is_empty() {
            return Err(Error::Refused(Refusal::BadInput, "Use letters or numbers in the label name".into()));
        }
        let a = account_id.to_string();
        self.account_known(&a).await?;
        self.read(move |c| {
            let n: i64 = c.query_row("select count(*) from labels where account_id = ?1", [&a], |r| r.get(0))?;
            let fallback = COLORS[n as usize % COLORS.len()].to_string();
            c.query_row(
                "insert into labels (account_id, slug, name, color) values (?1, ?2, ?3, ?4)
                 on conflict (account_id, slug) do update set name = excluded.name, color = coalesce(?5, labels.color) returning slug, name, color",
                params![a, slug, name, color.clone().unwrap_or(fallback), color],
                label_json,
            )
        })
        .await
    }

    pub async fn update_label(&self, account_id: &str, slug: &str, input: Value) -> Result<Value, Error> {
        let (name, color) = label_input(&input, false)?;
        let (a, s) = (account_id.to_string(), slug.to_string());
        let row = self
            .read(move |c| {
                c.query_row(
                    "update labels set name = coalesce(?3, name), color = coalesce(?4, color) where account_id = ?1 and slug = ?2 returning slug, name, color",
                    params![a, s, name, color],
                    label_json,
                )
                .optional()
            })
            .await?;
        row.ok_or_else(|| Error::Refused(Refusal::NotFound, "No such label".into()))
    }

    pub async fn remove_label(&self, account_id: &str, slug: &str) -> Result<(), Error> {
        let (a, s) = (account_id.to_string(), slug.to_string());
        self.read(move |c| c.execute("delete from labels where account_id = ?1 and slug = ?2", params![a, s])).await?;
        Ok(())
    }

    pub async fn saved_searches(&self, account_id: &str) -> Result<Value, Error> {
        let a = account_id.to_string();
        let rows: Vec<Value> = self
            .read(move |c| {
                c.prepare("select id, name, query from saved_searches where account_id = ?1 order by name collate text, id")?
                    .query_map([a], |r| Ok(json!({ "id": r.get::<_, i64>(0)?.to_string(), "name": r.get::<_, String>(1)?, "query": r.get::<_, String>(2)? })))?
                    .collect()
            })
            .await?;
        Ok(Value::Array(rows))
    }

    pub async fn add_saved_search(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let text = |i: &mut In, k: &str, max: usize| {
            let v = i.string(k).map(|v| v.trim().to_string());
            match &v {
                None if i.issues.iter().all(|x| x.path.first().map(String::as_str) != Some(k)) => i.issue(&[k], "Required"),
                Some(v) if v.is_empty() => i.issue(&[k], "String must contain at least 1 character(s)"),
                Some(v) if v.chars().count() > max => i.issue(&[k], &format!("String must contain at most {max} character(s)")),
                _ => {}
            }
            v.unwrap_or_default()
        };
        let name = text(&mut i, "name", 60);
        let query = text(&mut i, "query", 500);
        i.done()?;
        let a = account_id.to_string();
        self.account_known(&a).await?;
        let now = store::now_ms();
        self.read(move |c| {
            c.query_row(
                "insert into saved_searches (account_id, name, query, created_at) values (?1, ?2, ?3, ?4) returning id, name, query",
                params![a, name, query, now],
                |r| Ok(json!({ "id": r.get::<_, i64>(0)?.to_string(), "name": r.get::<_, String>(1)?, "query": r.get::<_, String>(2)? })),
            )
        })
        .await
    }

    pub async fn remove_saved_search(&self, account_id: &str, id: &str) -> Result<(), Error> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Refused(Refusal::NotFound, "Not found".into()));
        }
        let (a, id) = (account_id.to_string(), id.parse::<i64>().unwrap_or(-1));
        self.read(move |c| c.execute("delete from saved_searches where account_id = ?1 and id = ?2", params![a, id])).await?;
        Ok(())
    }

    async fn account_known(&self, id: &str) -> Result<(), Error> {
        let a = id.to_string();
        let n: i64 = self.read(move |c| c.query_row("select count(*) from accounts where id = ?1", [a], |r| r.get(0))).await?;
        if n == 0 {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        }
        Ok(())
    }

    /// `GET /api/unified/messages`: the Inbox of every account in one list, newest first (or oldest, `sort=date_asc`).
    pub async fn unified(&self, limit: Option<&str>, cursor: Option<&str>, filter: Option<&str>, sort: Option<&str>) -> Result<Value, Error> {
        let limit = limit.and_then(|l| l.parse::<f64>().ok()).map_or(50, |l| l as i64).min(300);
        let asc = sort == Some("date_asc");
        let cond = match filter {
            Some("unread") => "and not m.seen",
            Some("starred") => "and m.flagged",
            Some("attachments") => "and m.has_attachments",
            _ => "",
        };
        // a cursor that can't be read starts from the top
        let cur: Option<(i64, i64)> = cursor.and_then(|c| serde_json::from_str::<Value>(c).ok()).and_then(|j| {
            let v = chrono::DateTime::parse_from_rfc3339(j.get("v")?.as_str()?).ok()?.timestamp_millis();
            let id = j.get("id").and_then(|i| i.as_str().map(str::to_string).or_else(|| i.as_i64().map(|n| n.to_string())))?.parse().ok()?;
            Some((v, id))
        });
        let (dir, op) = if asc { ("asc", ">") } else { ("desc", "<") };
        let after = if cur.is_some() { format!("and (m.date, m.id) {op} (?2, ?3)") } else { String::new() };
        let (cv, ci) = cur.unwrap_or((0, 0));
        #[allow(clippy::type_complexity)]
        let rows: Vec<(Item, i64, String, String, String, i64)> = self
            .read(move |c| {
                let sql = format!(
                    "select {LIST_COLS}, f.id as fid, f.name as fname, a.id as aid, a.name as aname from messages m
                     join folders f on f.id = m.folder_id join accounts a on a.id = f.account_id
                     where f.special_use = '\\Inbox' {cond} {after} and ?2 = ?2 and ?3 = ?3
                     order by m.date {dir}, m.id {dir} limit ?1"
                );
                c.prepare(&sql)?
                    .query_map(params![limit.max(0) + 1, cv, ci], |r| {
                        Ok((item_of(r)?, r.get("fid")?, r.get("fname")?, r.get("aid")?, r.get("aname")?, r.get("date")?))
                    })?
                    .collect()
            })
            .await?;
        let more = rows.len() as i64 > limit;
        let next = if more && limit > 0 {
            let (item, _, _, _, _, _) = &rows[limit as usize - 1];
            Some(json!({ "v": item.date, "id": item.id, "date": item.date }))
        } else {
            None
        };
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit.max(0) as usize)
            .map(|(item, fid, fname, aid, aname, _)| {
                let mut v = serde_json::to_value(item).unwrap_or_default();
                if let Value::Object(o) = &mut v {
                    o.insert("folderId".into(), fid.to_string().into());
                    o.insert("folderName".into(), fname.into());
                    o.insert("accountId".into(), aid.into());
                    o.insert("accountName".into(), aname.into());
                }
                v
            })
            .collect();
        Ok(json!({ "items": items, "next": next }))
    }
}
