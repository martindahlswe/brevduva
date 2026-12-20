//! VIPs: the people whose mail matters most (as Apple Mail's). Kept here only, by address and the same for every
//! account (not in an address book: a star on a contact makes each of its addresses a VIP), in the `settings` table as
//! JSON (`vips`: `[{ "address": lower case, "name": as shown }]`, no schema change).
//!
//! What being a VIP does:
//!  - the VIP smart folder (`GET /api/vips/messages`): their mail from every account in one list, newest first, and its
//!    unread count (`GET /api/vips`)
//!  - with the split inbox on, their mail is always Important, never in the Screener, a newsletter or a notification
//!    (screener.rs); adding a sender you said No to takes that No back
//!  - the notices (notices.rs): "Only from VIPs" for an account, and "VIPs still get through" quiet hours
//!
//! Their mail is found by an index of senders (migration 20), so neither the list nor its count goes through every
//! message.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compose::In;
use crate::messages::{Item, LIST_COLS, item_of};
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Refusal};

/// The setting with the VIPs.
pub(crate) const VIPS: &str = "vips";
/// At most this many VIPs.
const MAX_VIPS: usize = 500;

/// One VIP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vip {
    pub address: String,
    #[serde(default)]
    pub name: String,
}

/// `GET /api/vips`: the VIPs, and their mail in the VIP smart folder: how much, and how much unread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Vips {
    pub vips: Vec<Vip>,
    pub total: i64,
    pub unseen: i64,
}

/// SQL that is true when the lower-case address `a` (an SQL expression) is a VIP's (a list worked out once per query).
pub fn vip_sql(a: &str) -> String {
    format!(
        "({a} in (select json_extract(value, '$.address') from json_each(coalesce((select value from settings where key = '{VIPS}'), '[]'))))"
    )
}

/// SQL that is true when the message `m` is from a VIP. (As the index of senders has it: `lower(from_addr)`.)
pub fn from_vip_sql(m: &str) -> String {
    vip_sql(&format!("lower({m}.from_addr)"))
}

/// The folders the VIP smart folder covers, as SQL on `f`: those you may read, but not Trash, Junk, Drafts or Sent, and
/// not the servers' virtual folders that hold the same messages again (All Mail, Flagged).
fn vip_folders(f: &str) -> String {
    format!(
        "((({f}.rights is null and ({f}.namespace = 'personal' or {f}.selectable)) or instr({f}.rights, 'r') > 0)
          and coalesce({f}.special_use, '') not in ('\\Trash', '\\Junk', '\\Drafts', '\\Sent', '\\All', '\\Flagged'))"
    )
}

pub(crate) fn list(c: &rusqlite::Connection) -> rusqlite::Result<Vec<Vip>> {
    Ok(c.query_row("select value from settings where key = ?1", [VIPS], |r| r.get::<_, String>(0))
        .optional()?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

fn keep(c: &rusqlite::Connection, list: &[Vip]) -> rusqlite::Result<()> {
    c.execute(
        "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
        params![VIPS, serde_json::to_string(list).unwrap_or_else(|_| "[]".into())],
    )?;
    Ok(())
}

fn counts(c: &rusqlite::Connection) -> rusqlite::Result<(i64, i64)> {
    c.query_row(
        &format!(
            "select count(*), coalesce(sum(not m.seen), 0) from messages m join folders f on f.id = m.folder_id where {} and {}",
            from_vip_sql("m"),
            vip_folders("f")
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

fn view(c: &rusqlite::Connection) -> rusqlite::Result<Vips> {
    let (total, unseen) = counts(c)?;
    Ok(Vips { vips: list(c)?, total, unseen })
}

/// Of the VIPs, the sorted list (by name, then address), so the settings list it the same way each time.
fn sorted(mut list: Vec<Vip>) -> Vec<Vip> {
    list.sort_by(|a, b| {
        let key = |v: &Vip| if v.name.is_empty() { v.address.clone() } else { v.name.to_lowercase() };
        key(a).cmp(&key(b)).then_with(|| a.address.cmp(&b.address))
    });
    list
}

/// The VIP smart folder's rows (as `/api/unified/messages` has them: each with its folder and account).
#[allow(clippy::type_complexity)]
pub(crate) fn rows(
    c: &rusqlite::Connection,
    limit: i64,
    cursor: Option<(i64, i64)>,
    asc: bool,
    cond: &str,
) -> rusqlite::Result<Vec<(Item, i64, String, String, String)>> {
    let (dir, op) = if asc { ("asc", ">") } else { ("desc", "<") };
    let after = if cursor.is_some() { format!("and (m.date, m.id) {op} (?2, ?3)") } else { String::new() };
    let (cv, ci) = cursor.unwrap_or((0, 0));
    let sql = format!(
        "select {LIST_COLS}, f.id as fid, f.name as fname, a.id as aid, a.name as aname, {} as muted from messages m
          join folders f on f.id = m.folder_id join accounts a on a.id = f.account_id
         where {} and {} {cond} {after} and ?2 = ?2 and ?3 = ?3
         order by m.date {dir}, m.id {dir} limit ?1",
        crate::mute::muted_sql("m"),
        from_vip_sql("m"),
        vip_folders("f"),
    );
    c.prepare(&sql)?
        .query_map(params![limit.max(0) + 1, cv, ci], |r| {
            let mut item = item_of(r)?;
            item.muted = r.get("muted")?;
            Ok((item, r.get("fid")?, r.get("fname")?, r.get("aid")?, r.get("aname")?))
        })?
        .collect()
}

impl Core {
    /// `GET /api/vips`: the VIPs, and the VIP smart folder's counts.
    pub async fn vips(&self) -> Result<Vips, Error> {
        self.read(|c| view(c)).await
    }

    /// `POST /api/vips` `{ addresses: [...], name? }`: makes them VIPs (a contact's addresses at once; `name` as it is
    /// shown). A sender you said No to in the Screener is taken back, so their mail comes to the Inbox again.
    pub async fn add_vips(&self, input: Value) -> Result<Vips, Error> {
        let mut i = In::new(&input);
        let raw = i.strings("addresses");
        let name = i.string("name").unwrap_or_default();
        if i.get("addresses").is_none() {
            i.issue(&["addresses"], "Required");
        }
        let mut addresses = Vec::new();
        for (n, a) in raw.iter().enumerate() {
            match crate::screener::address_of(a) {
                Some(a) => addresses.push(a),
                None => i.issue(&["addresses", &n.to_string()], "Invalid email"),
            }
        }
        i.done()?;
        let name: String = name.replace(['\r', '\n'], " ").trim().chars().take(200).collect();
        let adding = addresses.clone();
        let refused: Vec<String> = self
            .read(move |c| {
                let mut list = list(c)?;
                for a in &adding {
                    match list.iter_mut().find(|v| &v.address == a) {
                        Some(v) if !name.is_empty() => v.name = name.clone(),
                        Some(_) => {}
                        None => list.push(Vip { address: a.clone(), name: name.clone() }),
                    }
                }
                if list.len() > MAX_VIPS {
                    return Ok(None);
                }
                keep(c, &sorted(list))?;
                let mut q = c.prepare("select 1 from screener where address = ?1 and decision = 'no'")?;
                let mut no = Vec::new();
                for a in &adding {
                    if q.exists([a])? {
                        no.push(a.clone());
                    }
                }
                Ok(Some(no))
            })
            .await?
            .ok_or_else(|| Error::Refused(Refusal::BadInput, format!("You can have at most {MAX_VIPS} VIPs.")))?;
        for a in refused {
            self.undecide(&a).await?;
        }
        self.vips().await
    }

    /// `DELETE /api/vips/{address}`: no longer a VIP.
    pub async fn remove_vip(&self, address: &str) -> Result<Vips, Error> {
        let a = address.trim().to_lowercase();
        self.read(move |c| {
            let mut list = list(c)?;
            list.retain(|v| v.address != a);
            keep(c, &list)?;
            view(c)
        })
        .await
    }

    /// `GET /api/vips/messages`: the VIP smart folder: mail from VIPs in every account's folders (not Trash, Junk,
    /// Drafts or Sent), newest first (or oldest, `sort=date_asc`), as `/api/unified/messages` lists it.
    pub async fn vip_messages(
        &self,
        limit: Option<&str>,
        cursor: Option<&str>,
        filter: Option<&str>,
        sort: Option<&str>,
    ) -> Result<Value, Error> {
        let limit = limit.and_then(|l| l.parse::<f64>().ok()).map_or(50, |l| l as i64).clamp(0, 300);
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
            let id = j
                .get("id")
                .and_then(|i| i.as_str().map(str::to_string).or_else(|| i.as_i64().map(|n| n.to_string())))?
                .parse()
                .ok()?;
            Some((v, id))
        });
        let rows = self.read(move |c| rows(c, limit, cur, asc, cond)).await?;
        let next = (rows.len() as i64 > limit && limit > 0).then(|| {
            let item = &rows[limit as usize - 1].0;
            json!({ "v": item.date, "id": item.id, "date": item.date })
        });
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit as usize)
            .map(|(item, fid, fname, aid, aname)| {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Two accounts: Inbox, Archive, Trash and Sent of the first, Inbox of the second.
    fn setup(c: &rusqlite::Connection) {
        c.execute_batch(
            "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
             values ('a1', 'Work', 'me@example.com', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0),
                    ('a2', 'Home', 'me@home.test', 'h', 993, 'tls', 'u', 'x', 'h', 465, 'tls', 'u', 'x', 0);
             insert into folders (id, account_id, path, name, special_use) values (10, 'a1', 'INBOX', 'Inbox', '\\Inbox');
             insert into folders (id, account_id, path, name, special_use) values (11, 'a1', 'Archive', 'Archive', '\\Archive');
             insert into folders (id, account_id, path, name, special_use) values (12, 'a1', 'Trash', 'Trash', '\\Trash');
             insert into folders (id, account_id, path, name, special_use) values (13, 'a1', 'Sent', 'Sent', '\\Sent');
             insert into folders (id, account_id, path, name, special_use) values (20, 'a2', 'INBOX', 'Inbox', '\\Inbox');",
        )
        .unwrap();
    }

    fn mail(c: &rusqlite::Connection, id: i64, folder: i64, from: &str, date: i64, seen: bool) {
        c.execute(
            "insert into messages (id, folder_id, uid, subject, from_name, from_addr, date, seen) values (?1, ?2, ?1, 'Hi', '', ?3, ?4, ?5)",
            params![id, folder, from, date, seen],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn the_vip_smart_folder_lists_their_mail_from_every_account() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.store.with(|c| {
            setup(c);
            mail(c, 1, 10, "Ann@Example.com", 1_000, false); // a VIP, written in capitals
            mail(c, 2, 11, "ann@example.com", 2_000, true); // archived
            mail(c, 3, 20, "bo@home.test", 3_000, false); // the other account
            mail(c, 4, 12, "ann@example.com", 4_000, false); // in Trash
            mail(c, 5, 13, "ann@example.com", 5_000, false); // in Sent
            mail(c, 6, 10, "eve@example.com", 6_000, false); // not a VIP
        });
        assert_eq!(core.vips().await.unwrap(), Vips { vips: vec![], total: 0, unseen: 0 });
        let ids = |v: &Value| {
            v["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert!(ids(&core.vip_messages(None, None, None, None).await.unwrap()).is_empty());

        let v = core.add_vips(json!({ "addresses": ["ann@example.com"], "name": "Ann" })).await.unwrap();
        assert_eq!(v.vips, vec![Vip { address: "ann@example.com".into(), name: "Ann".into() }]);
        assert_eq!((v.total, v.unseen), (2, 1));
        let v = core.add_vips(json!({ "addresses": ["BO@home.test"] })).await.unwrap();
        assert_eq!(v.vips.iter().map(|v| v.address.as_str()).collect::<Vec<_>>(), ["ann@example.com", "bo@home.test"]);
        assert_eq!((v.total, v.unseen), (3, 2));

        let list = core.vip_messages(None, None, None, None).await.unwrap();
        assert_eq!(ids(&list), ["3", "2", "1"]);
        assert_eq!(list["items"][0]["accountName"], "Home");
        assert_eq!(list["items"][1]["folderName"], "Archive");
        assert_eq!(ids(&core.vip_messages(None, None, Some("unread"), None).await.unwrap()), ["3", "1"]);
        assert_eq!(ids(&core.vip_messages(None, None, None, Some("date_asc")).await.unwrap()), ["1", "2", "3"]);
        // a page at a time
        let first = core.vip_messages(Some("2"), None, None, None).await.unwrap();
        assert_eq!(ids(&first), ["3", "2"]);
        let cursor = first["next"].to_string();
        let rest = core.vip_messages(Some("2"), Some(&cursor), None, None).await.unwrap();
        assert_eq!(ids(&rest), ["1"]);
        assert!(rest["next"].is_null());

        let v = core.remove_vip("Ann@example.com").await.unwrap();
        assert_eq!((v.vips.len(), v.total, v.unseen), (1, 1, 1));
        assert!(core.add_vips(json!({ "addresses": ["not an address"] })).await.is_err());
        assert!(core.add_vips(json!({})).await.is_err());
    }

    #[tokio::test]
    async fn a_vip_you_said_no_to_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        core.store.with(|c| {
            c.execute("insert into screener (address, decision, decided_at) values ('ann@example.com', 'no', 0), ('bo@example.com', 'newsletter', 0)", [])
                .unwrap()
        });
        core.add_vips(json!({ "addresses": ["ann@example.com", "bo@example.com"] })).await.unwrap();
        let left: Vec<String> = core.store.with(|c| {
            c.prepare("select address from screener")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        });
        assert_eq!(left, ["bo@example.com"]);
    }

    #[test]
    fn mail_from_vips_is_found_by_an_index() {
        let c = crate::followups::tests::db();
        let plan: Vec<String> = c
            .prepare(&format!("explain query plan select count(*) from messages m where {}", from_vip_sql("m")))
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            plan.iter()
                .any(|p| p.contains("USING COVERING INDEX messages_from") || p.contains("USING INDEX messages_from")),
            "{plan:?}"
        );
    }
}
