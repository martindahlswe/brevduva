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

const COLORS: [&str; 9] =
    ["#e11d48", "#ea580c", "#ca8a04", "#16a34a", "#0d9488", "#2563eb", "#7c3aed", "#c026d3", "#64748b"];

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
        let rows: Vec<Value> = self
            .read(move |c| {
                c.prepare("select slug, name, color from labels where account_id = ?1 order by name collate text")?
                    .query_map([a], label_json)?
                    .collect()
            })
            .await?;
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
                None if i.issues.iter().all(|x| x.path.first().map(String::as_str) != Some(k)) => {
                    i.issue(&[k], "Required")
                }
                Some(v) if v.is_empty() => i.issue(&[k], "String must contain at least 1 character(s)"),
                Some(v) if v.chars().count() > max => {
                    i.issue(&[k], &format!("String must contain at most {max} character(s)"))
                }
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
        self.read(move |c| c.execute("delete from saved_searches where account_id = ?1 and id = ?2", params![a, id]))
            .await?;
        Ok(())
    }

    async fn account_known(&self, id: &str) -> Result<(), Error> {
        let a = id.to_string();
        let n: i64 =
            self.read(move |c| c.query_row("select count(*) from accounts where id = ?1", [a], |r| r.get(0))).await?;
        if n == 0 {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        }
        Ok(())
    }

    /// `GET /api/unified/messages`: the Inbox of every account in one list, newest first (or oldest, `sort=date_asc`).
    /// `category` keeps one of the split inbox's tabs (screener.rs).
    pub async fn unified(
        &self,
        limit: Option<&str>,
        cursor: Option<&str>,
        filter: Option<&str>,
        sort: Option<&str>,
        category: Option<&str>,
    ) -> Result<Value, Error> {
        self.listing("f.special_use = '\\Inbox'", limit, cursor, filter, sort, category).await
    }

    /// `GET /api/unified/messages?scope=starred|unread`: the smart folders, every account's starred (or unread) mail
    /// in one list, newest first. Trash and Junk are left out, and for unread also Sent and Drafts; only your own
    /// folders (not those shared with you).
    pub async fn smart_folder(
        &self,
        scope: &str,
        limit: Option<&str>,
        cursor: Option<&str>,
        filter: Option<&str>,
        sort: Option<&str>,
    ) -> Result<Value, Error> {
        let Some(sql) = smart_sql(scope) else { return Err(Error::Refused(Refusal::NotFound, "No such list".into())) };
        self.listing(sql, limit, cursor, filter, sort, None).await
    }

    /// `GET /api/unified/counts`: how many messages each smart folder holds.
    pub async fn smart_counts(&self) -> Result<Value, Error> {
        let (starred, unread) = self
            .read(|c| {
                let n = |scope: &str| -> rusqlite::Result<i64> {
                    c.query_row(
                        &format!(
                            "select count(*) from messages m join folders f on f.id = m.folder_id where {}",
                            smart_sql(scope).unwrap_or("0")
                        ),
                        [],
                        |r| r.get(0),
                    )
                };
                Ok((n("starred")?, n("unread")?))
            })
            .await?;
        Ok(json!({ "starred": starred, "unread": unread }))
    }

    /// One list from the messages of several folders (`place`, on `m` and `f`), newest first.
    async fn listing(
        &self,
        place: &str,
        limit: Option<&str>,
        cursor: Option<&str>,
        filter: Option<&str>,
        sort: Option<&str>,
        category: Option<&str>,
    ) -> Result<Value, Error> {
        let place = place.to_string();
        let limit = limit.and_then(|l| l.parse::<f64>().ok()).map_or(50, |l| l as i64).min(300);
        let asc = sort == Some("date_asc");
        let mut cond = match filter {
            Some("unread") => "and not m.seen",
            Some("starred") => "and m.flagged",
            Some("attachments") => "and m.has_attachments",
            _ => "",
        }
        .to_string();
        if let Some(tab) = category.and_then(crate::screener::Tab::parse) {
            cond += &format!(" and {}", crate::screener::tab_sql("m", tab));
        }
        // a cursor that can't be read starts from the top
        let cur: Option<(i64, i64)> = cursor.and_then(|c| serde_json::from_str::<Value>(c).ok()).and_then(|j| {
            let v = chrono::DateTime::parse_from_rfc3339(j.get("v")?.as_str()?).ok()?.timestamp_millis();
            let id = j
                .get("id")
                .and_then(|i| i.as_str().map(str::to_string).or_else(|| i.as_i64().map(|n| n.to_string())))?
                .parse()
                .ok()?;
            Some((v, id))
        });
        let (dir, op) = if asc { ("asc", ">") } else { ("desc", "<") };
        let after = if cur.is_some() { format!("and (m.date, m.id) {op} (?2, ?3)") } else { String::new() };
        let (cv, ci) = cur.unwrap_or((0, 0));
        #[allow(clippy::type_complexity)]
        let muted = crate::mute::muted_sql("m");
        let rows: Vec<(Item, i64, String, String, String, i64)> = self
            .read(move |c| {
                let sql = format!(
                    "select {LIST_COLS}, f.id as fid, f.name as fname, a.id as aid, a.name as aname, {muted} as muted from messages m
                     join folders f on f.id = m.folder_id join accounts a on a.id = f.account_id
                     where {place} {cond} {after} and ?2 = ?2 and ?3 = ?3
                     order by m.date {dir}, m.id {dir} limit ?1"
                );
                c.prepare(&sql)?
                    .query_map(params![limit.max(0) + 1, cv, ci], |r| {
                        let mut item = item_of(r)?;
                        item.muted = r.get("muted")?;
                        Ok((item, r.get("fid")?, r.get("fname")?, r.get("aid")?, r.get("aname")?, r.get("date")?))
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

/// Which messages a smart folder holds (on `m` and `f`). Gmail's All Mail and Starred (\\All, \\Flagged) hold copies of
/// mail already in another folder, so they are left out, as for VIPs.
fn smart_sql(scope: &str) -> Option<&'static str> {
    Some(match scope {
        "starred" => {
            "m.flagged and coalesce(f.namespace, 'personal') = 'personal' and coalesce(f.special_use, '') not in ('\\Trash', '\\Junk', '\\All', '\\Flagged')"
        }
        "unread" => {
            "not m.seen and coalesce(f.namespace, 'personal') = 'personal'
               and coalesce(f.special_use, '') not in ('\\Trash', '\\Junk', '\\Sent', '\\Drafts', '\\All', '\\Flagged')"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::followups::tests::add;

    #[tokio::test]
    async fn the_unified_inbox_tells_muted_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (muted, other) = core.store.with(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', 'h', 993, 'tls', 'u', 'p', 'h', 465, 'tls', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name, special_use) values (1, 'a', 'INBOX', 'Inbox', '\\Inbox');",
            )
            .unwrap();
            let muted = add(c, 1, 1, "<bo1@y.test>", "", &[], "bo@y.test", 1_000);
            let other = add(c, 1, 2, "<eva1@z.test>", "", &[], "eva@z.test", 2_000);
            c.execute("insert into muted_keys (account_id, msgid, muted_at) select 'a', msgid, 0 from thread_keys k join messages m on m.thread_id = k.thread_id where m.id = ?1", [muted]).unwrap();
            (muted, other)
        });
        let list = core.unified(None, None, None, None, None).await.unwrap();
        let flags: Vec<(String, bool)> = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| (i["id"].as_str().unwrap().to_string(), i["muted"].as_bool().unwrap_or(false)))
            .collect();
        assert_eq!(flags, vec![(other.to_string(), false), (muted.to_string(), true)]);
    }

    #[tokio::test]
    async fn smart_folders_gather_starred_and_unread_mail() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let ids = core.store.with(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@x.test', 'h', 993, 'tls', 'u', 'p', 'h', 465, 'tls', 'u', 'p', 0),
                        ('b', 'Work', 'me@w.test', 'h', 993, 'tls', 'u', 'p', 'h', 465, 'tls', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name, special_use) values (1, 'a', 'INBOX', 'Inbox', '\\Inbox'), (2, 'a', 'Trash', 'Trash', '\\Trash'),
                   (3, 'b', 'Projects', 'Projects', null), (4, 'b', 'Sent', 'Sent', '\\Sent'),
                   (5, 'b', '[Gmail]/All Mail', 'All Mail', '\\All'), (6, 'b', '[Gmail]/Starred', 'Starred', '\\Flagged');",
            )
            .unwrap();
            let read_starred = add(c, 1, 1, "<1@x>", "", &[], "a@y.test", 1_000);
            let unread = add(c, 3, 1, "<2@x>", "", &[], "b@y.test", 2_000);
            let trashed = add(c, 2, 1, "<3@x>", "", &[], "c@y.test", 3_000);
            let sent = add(c, 4, 1, "<4@x>", "", &[], "me@w.test", 4_000);
            let unread_starred = add(c, 3, 2, "<5@x>", "", &[], "d@y.test", 5_000);
            // Gmail's copies of it in All Mail and Starred: not counted twice
            add(c, 5, 1, "<5@x>", "", &[], "d@y.test", 5_000);
            add(c, 6, 1, "<5@x>", "", &[], "d@y.test", 5_000);
            c.execute("update messages set seen = 1", []).unwrap();
            c.execute("update messages set seen = 0 where id in (?1, ?2, ?3, ?4)", params![unread, trashed, sent, unread_starred]).unwrap();
            c.execute("update messages set flagged = 1 where id in (?1, ?2, ?3) or folder_id in (5, 6)", params![read_starred, trashed, unread_starred]).unwrap();
            c.execute("update messages set seen = 0 where folder_id in (5, 6)", []).unwrap();
            [read_starred, unread, unread_starred]
        });
        let ids_of = |v: &Value| {
            v["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["id"].as_str().unwrap().parse::<i64>().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids_of(&core.smart_folder("starred", None, None, None, None).await.unwrap()), vec![ids[2], ids[0]]);
        assert_eq!(ids_of(&core.smart_folder("unread", None, None, None, None).await.unwrap()), vec![ids[2], ids[1]]);
        // with the list's own filters, and a page at a time
        assert_eq!(
            ids_of(&core.smart_folder("starred", None, None, Some("unread"), None).await.unwrap()),
            vec![ids[2]]
        );
        let first = core.smart_folder("unread", Some("1"), None, None, None).await.unwrap();
        assert_eq!(ids_of(&first), vec![ids[2]]);
        let next = core.smart_folder("unread", Some("1"), Some(&first["next"].to_string()), None, None).await.unwrap();
        assert_eq!(ids_of(&next), vec![ids[1]]);
        assert_eq!(core.smart_counts().await.unwrap(), json!({ "starred": 2, "unread": 2 }));
        assert!(core.smart_folder("drafts", None, None, None, None).await.is_err());
        assert_eq!(
            core.smart_folder("starred", None, None, None, None).await.unwrap()["items"][0]["accountName"],
            "Work"
        );
    }
}
