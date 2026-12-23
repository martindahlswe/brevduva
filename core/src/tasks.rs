//! The Tasks view: the task lists of the connected CalDAV servers (Nextcloud Tasks and the like: calendars that hold
//! VTODOs), with their tasks.
//!  - a task list is a calendar collection (`dav_collections`, kind 'calendar', `components` naming VTODO), so it is
//!    copied, kept up to date and changed exactly as a calendar is (calendar.rs): the copy is shown at once and works
//!    offline, changes go to the server with the ETag they were made on, and are queued while it can't be reached
//!  - lists that hold only tasks stay out of the calendar; a calendar that holds both is in both views
//!  - a task made from a message (`POST /api/messages/:id/task`) links back to it; the view opens that message

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::calendar::{FRESH_MS, VIEW_WAIT, dav_unreachable, key, object_url, read_only, within_wait};
use crate::changes::offline_changes;
use crate::compose::In;
use crate::contacts::{Col, b64, dav_refused, inside, name_in, refuse, text, unb64};
use crate::dav::client::{self, DavError};
use crate::dav::events::Budget;
use crate::dav::tasks::{self as todo, TodoFields};
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error, Refusal, store};

/// The calendars (on `c`) that hold tasks.
const TASKS: &str = "instr(c.components, 'VTODO') > 0";

/// The task lists were looked for once since the app started (a copy made before task lists were known has none).
static LOOKED: AtomicBool = AtomicBool::new(false);

fn task_id(cal: &Col, url: &str, uid: &str) -> String {
    b64(&json!([cal.id, name_in(&cal.url, url), uid]))
}

fn parse_task_id(id: &str) -> Result<(String, String, String), Error> {
    match unb64(id).as_deref() {
        Some([Value::String(c), Value::String(n), Value::String(u), ..]) => Ok((c.clone(), n.clone(), u.clone())),
        _ => Err(refuse(Refusal::NotFound, "That task was not found.")),
    }
}

/// The message a task links back to (a task made from a message: "…/apps/ncmail/?message=42").
pub(crate) fn message_of(url: &str) -> Option<String> {
    let at = url.find("/apps/ncmail/")?;
    let rest = &url[at..];
    let q = rest.find("message=")?;
    let digits: String = rest[q + 8..].chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty() && digits.len() < 19).then_some(digits)
}

/// The fields of a request body: `title`, `note`, `due` ("2027-01-02", a moment, or null to take it away), `priority`
/// (0: none, 1 highest to 9 lowest), `done`.
fn fields_in(i: &mut In) -> TodoFields {
    let mut f = TodoFields { title: text(i, "title", 500), note: text(i, "note", 20_000), ..Default::default() };
    match i.get("due") {
        None => {}
        Some(Value::Null) => f.due = Some(None),
        Some(Value::String(s)) if s.is_empty() => f.due = Some(None),
        Some(Value::String(s)) if todo::due_ok(s) => f.due = Some(Some(s.clone())),
        Some(_) => i.issue(&["due"], "Expected a date (2027-01-02) or a time"),
    }
    match i.int("priority") {
        Some(p) if (0..=9).contains(&p) => f.priority = Some(p as u8),
        Some(_) => i.issue(&["priority"], "Expected a number from 0 to 9"),
        None => {}
    }
    f.done = i.bool("done");
    f
}

/// An object of a task list, as the server has it now (or, offline, as the copy has it).
struct Found {
    cal: Col,
    url: String,
    uid: String,
    etag: String,
    data: String,
    creds: client::Creds,
}

impl Core {
    async fn task_list_ids(&self, enabled_only: bool) -> Result<Vec<String>, Error> {
        let sql = format!(
            "select c.id from dav_collections c where c.kind = 'calendar' and {TASKS}{} order by c.rowid",
            if enabled_only { " and c.enabled" } else { "" }
        );
        self.read(move |db| db.prepare(&sql)?.query_map([], |r| r.get(0))?.collect()).await
    }

    /// Asks each connected server again which calendars it has: task lists are found (and calendars learn what they
    /// hold). One that doesn't answer is left as it was.
    async fn look_for_task_lists(&self) {
        let accounts: Vec<crate::contacts::DavAccount> = self
            .read(|db| {
                db.prepare(&format!(
                    "select {} from dav_accounts a order by a.created_at",
                    crate::contacts::ACCOUNT_COLS
                ))?
                .query_map([], |r| crate::contacts::account_of(r, 0))?
                .collect()
            })
            .await
            .unwrap_or_default();
        for a in accounts {
            let Ok(c) = self.dav_creds(&a).await else { continue };
            if let Err(e) = tokio::time::timeout(VIEW_WAIT * 2, self.store_collections(&a, &c))
                .await
                .unwrap_or(Err(refuse(Refusal::Unavailable, "timed out")))
            {
                crate::note!("looking for task lists failed: {e}");
            }
        }
    }

    /// `GET /api/tasks/lists?refresh`: the task lists of every connected server (`refresh`: asks the servers again).
    pub async fn task_lists(&self, refresh: bool) -> Result<Value, Error> {
        // once after starting, and when asked: lists made since (or before the app knew task lists) are found
        if refresh || !LOOKED.swap(true, Ordering::SeqCst) {
            self.look_for_task_lists().await;
        }
        let rows: Vec<Value> = self
            .read(|db| {
                db.prepare(&format!(
                    "select c.id, c.name, c.color, c.enabled, c.read_only, a.name, instr(c.components, 'VEVENT') > 0
                     from dav_collections c join dav_accounts a on a.id = c.dav_account_id
                     where c.kind = 'calendar' and {TASKS} order by a.created_at, a.rowid, ulower(c.name)"
                ))?
                .query_map([], |r| {
                    Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "color": r.get::<_, String>(2)?, "enabled": r.get::<_, bool>(3)?,
                        "readOnly": r.get::<_, bool>(4)?, "account": r.get::<_, String>(5)?, "alsoCalendar": r.get::<_, bool>(6)? }))
                })?
                .collect()
            })
            .await?;
        Ok(Value::Array(rows))
    }

    /// `PATCH /api/tasks/lists/:id`: shows or hides a task list (`enabled`).
    pub async fn set_task_list(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let enabled = i.bool("enabled");
        i.done()?;
        let cal = self.task_list(id).await?;
        if let Some(on) = enabled {
            let cid = cal.id.clone();
            self.read(move |db| db.execute("update dav_collections set enabled = ?2 where id = ?1", params![cid, on]))
                .await?;
        }
        Ok(json!({ "ok": true }))
    }

    async fn task_list(&self, id: &str) -> Result<Col, Error> {
        let cal = self
            .collection(id, Some("calendar"))
            .await
            .map_err(|_| refuse(Refusal::NotFound, "That task list was not found."))?;
        let cid = cal.id.clone();
        let tasks: bool = self
            .read(move |db| {
                db.query_row(&format!("select {TASKS} from dav_collections c where c.id = ?1"), [cid], |r| r.get(0))
            })
            .await?;
        if !tasks {
            return Err(refuse(Refusal::NotFound, "That task list was not found."));
        }
        Ok(cal)
    }

    /// The copied objects of one list.
    async fn list_objects(&self, cal_id: &str) -> Result<Vec<(String, String)>, Error> {
        let c = cal_id.to_string();
        let rows: Vec<(String, Vec<u8>)> = self
            .read(move |db| {
                db.prepare("select url, sealed from dav_objects where collection_id = ?1")?
                    .query_map([c], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(url, sealed)| {
                self.secrets
                    .open_for("dav", &sealed, &url)
                    .ok()
                    .map(|b| (url, String::from_utf8_lossy(&b).into_owned()))
            })
            .collect())
    }

    /// `GET /api/tasks?list&refresh`: the tasks of the shown lists (or of one), from their copies. A copy older than a
    /// minute is brought up to date first, waiting only briefly, as the calendar does.
    pub async fn tasks(&self, list: Option<&str>, refresh: bool) -> Result<Value, Error> {
        let lists: Vec<Col> = match list.filter(|l| !l.is_empty()) {
            Some(id) => vec![self.task_list(id).await?],
            None => {
                let mut out = Vec::new();
                for id in self.task_list_ids(true).await? {
                    out.push(self.collection(&id, Some("calendar")).await?);
                }
                out
            }
        };
        let deadline = tokio::time::Instant::now() + VIEW_WAIT;
        let mut waiting = Vec::new();
        let mut running = Vec::new();
        for cal in &lists {
            if !refresh && cal.calendar_synced_at.is_some_and(|t| store::now_ms() - t < FRESH_MS) {
                continue;
            }
            let (core, c) = (self.clone(), cal.clone());
            running.push((
                cal.id.clone(),
                cal.calendar_synced_at.is_none(),
                tokio::spawn(async move { core.sync_calendar(&c).await }),
            ));
        }
        for (id, never, task) in running {
            if never {
                let _ = task.await;
            } else if tokio::time::timeout_at(deadline, task).await.is_err() {
                waiting.push(id);
            }
        }
        let mut out = Vec::new();
        let mut errors = Vec::new();
        let mut pending = 0i64;
        let mut failed: Vec<String> = Vec::new();
        let mut budget = Budget::default();
        for cal in &lists {
            let objects = self.list_objects(&cal.id).await?;
            let read;
            (budget, read) = crate::blocking(move || {
                // one object that can't be read doesn't hide the rest
                let read: Vec<_> = objects
                    .into_iter()
                    .filter_map(|(url, data)| Some((url, todo::todos_by(&data, &mut budget).ok()?)))
                    .collect();
                (budget, read)
            })
            .await?;
            for (url, found) in read {
                for t in found {
                    let mut v = serde_json::to_value(&t).unwrap_or_default();
                    if let Value::Object(o) = &mut v {
                        o.insert("id".into(), json!(task_id(cal, &url, &t.uid)));
                        o.insert("listId".into(), json!(cal.id));
                        o.insert("color".into(), json!(cal.color));
                        o.insert("readOnly".into(), json!(cal.read_only));
                        o.insert("messageId".into(), json!(message_of(&t.url)));
                    }
                    out.push(v);
                }
            }
            let (cid, w) = (cal.id.clone(), waiting.contains(&cal.id));
            let (err, at, n, f): (Option<String>, Option<i64>, i64, Vec<String>) = self
                .read(move |db| {
                    let (err, at) = db
                        .query_row(
                            "select last_error, calendar_synced_at from dav_collections where id = ?1",
                            [&cid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        .unwrap_or((None, None));
                    let n = db.query_row(
                        "select count(*) from pending_dav_changes where collection_id = ?1",
                        [&cid],
                        |r| r.get(0),
                    )?;
                    let f = db
                        .prepare("delete from pending_dav_failures where collection_id = ?1 returning error")?
                        .query_map([&cid], |r| r.get(0))?
                        .collect::<Result<Vec<String>, _>>()?;
                    Ok((err, at, n, f))
                })
                .await?;
            if w || err.is_some() {
                errors.push(json!({ "listId": cal.id, "error": if w { "The server is not answering.".to_string() } else { err.unwrap_or_default() }, "syncedAt": at.map(store::iso) }));
            }
            pending += n;
            failed.extend(f);
        }
        Ok(json!({ "tasks": out, "errors": errors, "pending": pending, "failed": failed }))
    }

    /// `POST /api/tasks`: a new task in a list.
    pub async fn add_task(&self, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let mut f = fields_in(&mut i);
        let list = i.string("listId");
        if list.is_none() && input.is_object() {
            i.issue(&["listId"], "Required");
        }
        // made from a message (the smart features' "What do I need to do?"): it says where from, and links back
        let message = i.string("messageId");
        if message.as_deref().is_some_and(|m| m.is_empty() || !m.chars().all(|c| c.is_ascii_digit())) {
            i.issue(&["messageId"], "Invalid");
        }
        i.done()?;
        if let Some(m) = message {
            let (note, url) = self.task_from_message(&m, f.note.as_deref().unwrap_or("")).await?;
            f.note = Some(note);
            f.url = url;
        }
        let cal = self.task_list(&list.unwrap_or_default()).await?;
        if cal.read_only {
            return Err(read_only(&cal));
        }
        let uid = store::new_id();
        let url = object_url(&cal, &uid)?;
        let data = todo::new_todo(&uid, &f).map_err(crate::calendar::ical_refused)?;
        let c = self.dav_creds(&cal.account).await?;
        let queued = self.write_object(&cal.id, &c, &url, Some(&data), true, "").await?;
        Ok(json!({ "id": task_id(&cal, &url, &uid), "queued": queued }))
    }

    /// The object a task id names, as the server has it (offline: as the copy has it).
    async fn found(&self, id: &str) -> Result<Found, Error> {
        let (cal_id, name, uid) = parse_task_id(id)?;
        let cal = self.task_list(&cal_id).await?;
        let url = inside(&cal.url, &name, "That task was not found.")?;
        if cal.read_only {
            return Err(read_only(&cal));
        }
        let creds = self.dav_creds(&cal.account).await?;
        let k = key(&cal.id);
        let fetched = if offline_changes() && self.is_down(&k) {
            Err(DavError { status: 502, message: "Could not reach the server.".into(), unreachable: true })
        } else {
            within_wait(client::get_object(&creds, &url)).await
        };
        let obj = match fetched {
            Ok(o) => o.map(|o| (o.etag, o.data)),
            Err(e) => {
                if !offline_changes() || !dav_unreachable(&e) {
                    return Err(dav_refused(e));
                }
                self.mark_down(&k);
                let (ci, u) = (cal.id.clone(), url.clone());
                let row: Option<(String, Vec<u8>)> = self
                    .read(move |db| {
                        db.query_row(
                            "select etag, sealed from dav_objects where collection_id = ?1 and url = ?2",
                            params![ci, u],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                    })
                    .await?;
                let Some((etag, sealed)) = row else { return Err(dav_refused(e)) };
                Some((etag, String::from_utf8_lossy(&self.secrets.open_for("dav", &sealed, &url)?).into_owned()))
            }
        };
        let Some((etag, data)) = obj else {
            return Err(refuse(Refusal::NotFound, "That task was deleted in the meantime."));
        };
        Ok(Found { cal, url, uid, etag, data, creds })
    }

    /// `PATCH /api/tasks/:id`: changes a task (done or not, its title, note, due date, priority).
    pub async fn update_task(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let f = fields_in(&mut i);
        i.done()?;
        let t = self.found(id).await?;
        let (was, uid) = (t.data.clone(), t.uid.clone());
        let data =
            crate::blocking(move || todo::update_todo(&was, &uid, &f)).await?.map_err(crate::calendar::ical_refused)?;
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, Some(&data), false, &t.etag).await?;
        Ok(json!({ "ok": true, "queued": queued }))
    }

    /// `DELETE /api/tasks/:id`: removes the task (with the object it's in, when that holds nothing else of its own).
    pub async fn remove_task(&self, id: &str) -> Result<Value, Error> {
        let t = self.found(id).await?;
        let data = t.data.clone();
        let others: HashSet<String> = crate::blocking(move || todo::todos(&data))
            .await?
            .map_err(crate::calendar::ical_refused)?
            .into_iter()
            .map(|x| x.uid)
            .filter(|u| *u != t.uid)
            .collect();
        if !others.is_empty() {
            return Err(refuse(
                Refusal::BadInput,
                "This task is stored together with other tasks; delete it in your task app.",
            ));
        }
        let queued = self.write_object(&t.cal.id, &t.creds, &t.url, None, false, &t.etag).await?;
        Ok(json!({ "ok": true, "queued": queued }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_back_to_the_message() {
        assert_eq!(message_of("https://cloud.example/index.php/apps/ncmail/?message=42").as_deref(), Some("42"));
        assert_eq!(message_of("https://cloud.example/apps/ncmail/?folder=1&message=7#x").as_deref(), Some("7"));
        assert_eq!(message_of("https://example.org/?message=42"), None);
        assert_eq!(message_of(""), None);
    }

    #[test]
    fn task_ids_round_trip() {
        let id = b64(&json!(["c1", "a.ics", "uid-1"]));
        assert_eq!(parse_task_id(&id).unwrap(), ("c1".to_string(), "a.ics".to_string(), "uid-1".to_string()));
        assert!(parse_task_id("nonsense").is_err());
    }

    #[test]
    fn reads_the_fields() {
        let v = json!({ "title": "x", "due": null, "priority": 3, "done": true });
        let mut i = In::new(&v);
        let f = fields_in(&mut i);
        assert!(i.issues.is_empty());
        assert_eq!((f.due, f.priority, f.done), (Some(None), Some(3), Some(true)));
        let v = json!({ "due": "tomorrow", "priority": 12 });
        let mut i = In::new(&v);
        fields_in(&mut i);
        assert_eq!(i.issues.len(), 2);
    }

    /// Offline (the server marked as out of reach): a task is added, listed, done and deleted on the copy, and each
    /// change waits in the queue for the server.
    #[tokio::test]
    async fn offline_tasks_wait_for_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (acc, list, cal) = (store::new_id(), store::new_id(), store::new_id());
        let (a, l, c) = (acc.clone(), list.clone(), cal.clone());
        core.read(move |db| {
            db.execute("insert into dav_accounts (id, name, base_url, created_at) values (?1, 'Test', 'https://dav.test/', 0)", [&a])?;
            db.execute(
                "insert into dav_collections (id, dav_account_id, kind, url, name, components, calendar_synced_at) values
                   (?1, ?2, 'calendar', 'https://dav.test/tasks/', 'Chores', 'VTODO', ?4), (?3, ?2, 'calendar', 'https://dav.test/cal/', 'Cal', 'VEVENT', ?4)",
                params![l, a, c, store::now_ms()],
            )
        })
        .await
        .unwrap();
        LOOKED.store(true, Ordering::SeqCst);
        let lists = core.task_lists(false).await.unwrap();
        assert_eq!(
            lists.as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect::<Vec<_>>(),
            ["Chores"]
        );
        // the list of tasks alone is not a calendar
        let cals = core.calendars().await.unwrap();
        assert_eq!(cals.as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Cal"]);
        assert!(core.add_task(json!({ "listId": cal, "title": "Not here" })).await.is_err());

        core.mark_down(&key(&list));
        let made = core
            .add_task(json!({ "listId": list, "title": "Water the plants", "due": "2027-01-02", "priority": 1 }))
            .await
            .unwrap();
        assert_eq!(made["queued"], true);
        let id = made["id"].as_str().unwrap().to_string();
        let shown = core.tasks(None, false).await.unwrap();
        let t = &shown["tasks"][0];
        assert_eq!(
            (t["title"].as_str(), t["due"].as_str(), t["priority"].as_i64(), t["done"].as_bool()),
            (Some("Water the plants"), Some("2027-01-02"), Some(1), Some(false))
        );
        assert_eq!(shown["pending"], 1);

        assert_eq!(core.update_task(&id, json!({ "done": true })).await.unwrap()["queued"], true);
        let shown = core.tasks(Some(&list), false).await.unwrap();
        assert_eq!(shown["tasks"][0]["done"], true);
        // still one change waiting: the creation, now with the task done
        assert_eq!(shown["pending"], 1);

        core.remove_task(&id).await.unwrap();
        let shown = core.tasks(None, false).await.unwrap();
        assert_eq!(shown["tasks"].as_array().unwrap().len(), 0);
        // made and removed while offline: nothing for the server
        assert_eq!(shown["pending"], 0);

        // made from a message: it says which (without Nextcloud there is no link back)
        core.read(|db| {
            db.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX');
                 insert into messages (id, folder_id, uid, date, subject, from_name, from_addr) values (7, 1, 1, 0, 'Budget 2027', 'Anna', 'anna@x.test');",
            )
        })
        .await
        .unwrap();
        assert!(core.add_task(json!({ "listId": list, "title": "x", "messageId": "7; drop" })).await.is_err());
        assert!(core.add_task(json!({ "listId": list, "title": "x", "messageId": "99" })).await.is_err());
        core.add_task(
            json!({ "listId": list, "title": "Send the budget", "note": "From the summary", "messageId": "7" }),
        )
        .await
        .unwrap();
        let t = &core.tasks(None, false).await.unwrap()["tasks"][0];
        let note = t["note"].as_str().unwrap();
        assert!(
            note.starts_with("From the summary\nFrom: Anna <anna@x.test>")
                && note.contains("Subject: Budget 2027")
                && !note.contains("Open in Mail"),
            "{note}"
        );
    }
}
