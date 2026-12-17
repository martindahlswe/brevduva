//! Creating, renaming and deleting folders on the mail server, and sharing them (NCMail's folderRoutes.ts, acl.ts and
//! aclRoutes.ts). The mirror follows at once, so the sidebar doesn't wait for a sync; a renamed folder keeps its id,
//! so its mail, open views and Undo survive.

use serde_json::{Value, json};

use crate::compose::In;
use crate::contacts::refuse;
use crate::filters::within;
use crate::mail::acl::AclSession;
use crate::mail::imap::{Coded, ImapError, Session};
use crate::store::rusqlite::{OptionalExtension, params};
use crate::sync::refused;
use crate::{Core, Error, Event, Refusal};

#[derive(Debug, Clone)]
struct FolderRow {
    id: i64,
    account_id: String,
    path: String,
    name: String,
    delimiter: String,
    special_use: Option<String>,
    namespace: String,
    rights: Option<String>,
    selectable: bool,
}

impl FolderRow {
    fn personal(&self) -> bool {
        self.namespace == "personal"
    }
    fn is_inbox(&self) -> bool {
        self.path.eq_ignore_ascii_case("INBOX") || self.special_use.as_deref() == Some("\\Inbox")
    }
    fn has_right(&self, r: char) -> bool {
        self.rights.as_deref().is_some_and(|x| x.contains(r))
    }
    /// Subfolders may be made here: anywhere of your own, or where the server grants "k" (RFC 4314).
    fn may_create_in(&self) -> bool {
        self.personal() || self.has_right('k')
    }
    /// The folder itself may be renamed or deleted: not Inbox or another special folder, and your own or one where
    /// the server grants "x".
    fn manageable(&self, rename: bool) -> Result<(), Error> {
        if self.is_inbox() || self.special_use.is_some() {
            let who = if self.is_inbox() { "Inbox" } else { &self.name };
            return Err(Error::Refused(Refusal::BadInput, format!("{who} is a special folder and cannot be {}.", if rename { "renamed" } else { "deleted" })));
        }
        if !self.personal() && !self.has_right('x') {
            return Err(Error::Refused(Refusal::Forbidden, format!("You may not {} this folder.", if rename { "rename" } else { "delete" })));
        }
        Ok(())
    }
}

const FOLDER_COLS: &str = "id, account_id, path, name, coalesce(delimiter, ''), special_use, namespace, rights, selectable";

fn folder_row(r: &crate::store::rusqlite::Row<'_>) -> crate::store::rusqlite::Result<FolderRow> {
    Ok(FolderRow {
        id: r.get(0)?,
        account_id: r.get(1)?,
        path: r.get(2)?,
        name: r.get(3)?,
        delimiter: r.get(4)?,
        special_use: r.get(5)?,
        namespace: r.get(6)?,
        rights: r.get(7)?,
        selectable: r.get(8)?,
    })
}

/// A folder name as typed: one level (no separator), no IMAP wildcards or control characters.
fn check_name(raw: &str, delim: &str) -> Result<String, Error> {
    let bad = |m: String| Err(Error::Refused(Refusal::BadInput, m));
    let name = raw.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    if name.is_empty() {
        return bad("Enter a name for the folder.".into());
    }
    if name.encode_utf16().count() > 200 {
        return bad("That name is too long.".into());
    }
    if name == "." || name == ".." {
        return bad("Choose another name.".into());
    }
    if name.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}' || c == '*' || c == '%') {
        return bad("A folder name cannot contain * or %.".into());
    }
    if !delim.is_empty() && name.contains(delim) {
        return bad(format!("A folder name cannot contain \"{delim}\". Create the folder inside another one instead."));
    }
    if name.eq_ignore_ascii_case("INBOX") {
        return bad("That name is reserved for the Inbox.".into());
    }
    Ok(name.to_string())
}

fn parent_of(path: &str, delim: &str) -> Option<String> {
    if delim.is_empty() {
        return None;
    }
    path.rfind(delim).map(|i| path[..i].to_string())
}

/// The server's refusal of a folder command, in words a person can act on.
fn server_error(e: Coded, fallback: &str) -> Error {
    match e.code.as_str() {
        "ALREADYEXISTS" => refuse(Refusal::Conflict, "A folder with that name already exists there."),
        "NONEXISTENT" => refuse(Refusal::NotFound, "The folder is no longer on the mail server."),
        "NOPERM" => refuse(Refusal::Forbidden, "The mail server does not allow this."),
        "LIMIT" | "OVERQUOTA" => refuse(Refusal::BadInput, "The mail server refused: a limit was reached."),
        "" => match e.error {
            ImapError::Refused(_) if !e.text.is_empty() => Error::Refused(Refusal::Unavailable, format!("{fallback}: {}", e.text)),
            _ => Error::Refused(Refusal::Unavailable, fallback.to_string()),
        },
        _ => Error::Refused(Refusal::Unavailable, format!("{fallback}. {}", e.error)),
    }
}

/// "Name", or "Name 2", "Name 3"... when that is taken among `taken`.
fn free_name(name: &str, taken: &std::collections::HashSet<String>, path_for: impl Fn(&str) -> String) -> String {
    if !taken.contains(&path_for(name)) {
        return name.to_string();
    }
    for i in 2..1000 {
        let n = format!("{name} {i}");
        if !taken.contains(&path_for(&n)) {
            return n;
        }
    }
    format!("{name} {}", crate::store::now_ms())
}

fn folder_id(input: &Value, k: &str, i: &mut In<'_>) -> Option<Option<String>> {
    match input.get(k) {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 18 && s.bytes().all(|b| b.is_ascii_digit()) => Some(Some(s.clone())),
        Some(Value::String(_)) => {
            i.issue(&[k], "Invalid string: must match pattern /^\\d{1,18}$/");
            None
        }
        Some(v) => {
            i.issue(&[k], &format!("Invalid input: expected string, received {}", crate::reading::js_type(v)));
            None
        }
    }
}

fn name_field(input: &Value, i: &mut In<'_>, required: bool) -> Option<String> {
    match input.get("name") {
        None => {
            if required {
                i.issue(&["name"], "Invalid input: expected string, received undefined");
            }
            None
        }
        Some(Value::String(s)) => {
            if s.encode_utf16().count() > 400 {
                i.issue(&["name"], "Too big: expected string to have <=400 characters");
            }
            Some(s.clone())
        }
        Some(v) => {
            i.issue(&["name"], &format!("Invalid input: expected string, received {}", crate::reading::js_type(v)));
            None
        }
    }
}

/// A user name on the mail server; never the special identifiers (anyone, owner, groups, negative rights).
fn user_id(v: Option<&Value>, path: &[&str], i: &mut In<'_>) -> Option<String> {
    let bad = "Enter the other person's user name on the mail server";
    match v {
        None => {
            i.issue(path, "Invalid input: expected string, received undefined");
            None
        }
        Some(Value::String(s)) => {
            let t = s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
            let n = t.encode_utf16().count();
            if n < 1 {
                i.issue(path, "Too small: expected string to have >=1 characters");
                return None;
            }
            if n > 256 {
                i.issue(path, "Too big: expected string to have <=256 characters");
                return None;
            }
            let special = ["anyone", "authenticated", "owner", "administrators"].contains(&t.to_lowercase().as_str());
            if t.chars().any(|c| c.is_whitespace() || c == '"' || c == '\\') || t.starts_with(['-', '$']) || special {
                i.issue(path, bad);
                return None;
            }
            Some(t.to_string())
        }
        Some(v) => {
            i.issue(path, &format!("Invalid input: expected string, received {}", crate::reading::js_type(v)));
            None
        }
    }
}

/// What sharing grants: reading, or also changing (flags, adding, deleting). Never sharing or making folders.
fn access_of(rights: &str) -> &'static str {
    if "lrswite".chars().all(|c| rights.contains(c)) {
        "write"
    } else if "lr".chars().all(|c| rights.contains(c)) {
        "read"
    } else {
        "other"
    }
}

/// A folder of yours whose sharing may be changed, with the account's IMAP user name.
struct Shareable {
    f: FolderRow,
    imap_username: String,
}

impl Core {
    async fn load_folder(&self, id: &str) -> Result<FolderRow, Error> {
        let Ok(id) = id.parse::<i64>() else { return Err(refuse(Refusal::NotFound, "Folder not found")) };
        self.read(move |c| c.query_row(&format!("select {FOLDER_COLS} from folders where id = ?1"), [id], folder_row).optional())
            .await?
            .ok_or_else(|| refuse(Refusal::NotFound, "Folder not found"))
    }

    async fn folder_at(&self, account_id: &str, path: &str) -> Result<Option<FolderRow>, Error> {
        let (a, p) = (account_id.to_string(), path.to_string());
        self.read(move |c| c.query_row(&format!("select {FOLDER_COLS} from folders where account_id = ?1 and path = ?2"), params![a, p], folder_row).optional()).await
    }

    async fn path_taken(&self, account_id: &str, path: &str) -> Result<bool, Error> {
        let (a, p) = (account_id.to_string(), path.to_lowercase());
        self.read(move |c| c.query_row("select exists (select 1 from folders where account_id = ?1 and lower(path) = ?2)", params![a, p], |r| r.get(0))).await
    }

    /// Inbox and special folders (Sent, Trash...) inside `f` go wherever `f` goes: such a folder is not moved,
    /// renamed or deleted.
    async fn no_special_inside(&self, f: &FolderRow, rename: bool) -> Result<(), Error> {
        if f.delimiter.is_empty() {
            return Ok(());
        }
        let (a, p, d) = (f.account_id.clone(), f.path.clone(), f.delimiter.clone());
        let inner: Option<(String, String)> = self
            .read(move |c| {
                c.query_row(
                    "select name, path from folders where account_id = ?1 and substr(path, 1, length(?2) + length(?3)) = ?2 || ?3
                       and (special_use is not null or upper(path) = 'INBOX') limit 1",
                    params![a, p, d],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        if let Some((name, path)) = inner {
            let what = if path.eq_ignore_ascii_case("INBOX") { "Inbox".to_string() } else { name };
            return Err(Error::Refused(
                Refusal::BadInput,
                format!("{} contains {what}, a special folder, so it cannot be {}.", f.name, if rename { "renamed or moved" } else { "deleted" }),
            ));
        }
        Ok(())
    }

    /// The account's IMAP connection, with the account's folder changes taking turns.
    async fn folder_session(&self, account_id: &str) -> Result<(Session, crate::mail::Server), Error> {
        let (imap, _) = self.account_servers(account_id).await?;
        let s = self.imap_session(&imap).await.map_err(refused)?;
        Ok((s, imap))
    }

    /// Renames (or moves) a folder on the server, then the mirror: rows keep their ids; subfolders follow.
    async fn rename_folder(&self, s: &mut Session, imap: &crate::mail::Server, f: &FolderRow, to: &str) -> Result<(), Error> {
        s.rename_coded(&f.path, to).await.map_err(|e| server_error(e, "The mail server could not rename the folder"))?;
        let (a, from, to, d) = (f.account_id.clone(), f.path.clone(), to.to_string(), f.delimiter.clone());
        self.read(move |c| {
            let tx = c.transaction()?;
            // a sync in between may already have listed the new name as an empty folder: the moved rows take its place
            tx.execute(
                "delete from folders where account_id = ?1 and (path = ?2 or (?3 <> '' and substr(path, 1, length(?2) + length(?3)) = ?2 || ?3))
                   and not (path = ?4 or (?3 <> '' and substr(path, 1, length(?4) + length(?3)) = ?4 || ?3))",
                params![a, to, d, from],
            )?;
            tx.execute(
                "update folders set path = ?3 || substr(path, length(?2) + 1)
                  where account_id = ?1 and (path = ?2 or (?4 <> '' and substr(path, 1, length(?2) + length(?4)) = ?2 || ?4))",
                params![a, from, to, d],
            )?;
            tx.commit()
        })
        .await?;
        self.sync_folder_list(s, imap, &f.account_id).await?;
        Ok(())
    }

    /// Deletes a folder and everything inside it on the server, deepest first (servers keep a parent whose children
    /// remain).
    async fn delete_folder_tree(&self, s: &mut Session, imap: &crate::mail::Server, f: &FolderRow) -> Result<(), Error> {
        let d = f.delimiter.clone();
        let mut below: Vec<String> = if d.is_empty() {
            Vec::new()
        } else {
            s.list().await.map_err(refused)?.into_iter().map(|l| l.path).filter(|p| p != &f.path && within(p, &f.path, &d)).collect()
        };
        below.sort_by_key(|p| std::cmp::Reverse(p.len()));
        for p in below.iter().chain(std::iter::once(&f.path)) {
            s.delete_coded(p).await.map_err(|e| server_error(e, "The mail server could not delete the folder"))?;
        }
        let (a, p) = (f.account_id.clone(), f.path.clone());
        self.read(move |c| {
            c.execute(
                "delete from folders where account_id = ?1 and (path = ?2 or (?3 <> '' and substr(path, 1, length(?2) + length(?3)) = ?2 || ?3))",
                params![a, p, d],
            )
        })
        .await?;
        self.sync_folder_list(s, imap, &f.account_id).await?;
        Ok(())
    }

    /// A new folder: at the top of the account, or inside `parentId`.
    pub async fn create_folder(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let raw = name_field(&input, &mut i, true);
        let parent_id = folder_id(&input, "parentId", &mut i).flatten();
        i.done()?;
        let parent = match &parent_id {
            Some(p) => Some(self.load_folder(p).await?),
            None => None,
        };
        if let Some(p) = &parent {
            if p.account_id != account_id {
                return Err(refuse(Refusal::BadInput, "That folder belongs to another account."));
            }
            if !p.may_create_in() {
                return Err(refuse(Refusal::Forbidden, "You may not create folders inside this one."));
            }
        }
        let (mut s, imap) = self.folder_session(account_id).await?;
        let _turn = self.locks.hold(format!("account:{account_id}")).await;
        let made = async {
            let (prefix, ns_delim) = s.personal_namespace().await;
            let delim = parent.as_ref().map(|p| p.delimiter.clone()).filter(|d| !d.is_empty()).or(ns_delim.map(String::from)).unwrap_or_else(|| "/".into());
            let name = check_name(&raw.unwrap_or_default(), &delim)?;
            // the top means the top of your own folders, which on some servers sits under a prefix such as "INBOX."
            let path = match &parent {
                Some(p) => format!("{}{delim}{name}", p.path),
                None => format!("{prefix}{name}"),
            };
            if self.path_taken(account_id, &path).await? {
                return Err(refuse(Refusal::Conflict, "A folder with that name already exists there."));
            }
            s.create_coded(&path).await.map_err(|e| server_error(e, "The mail server could not create the folder"))?;
            self.sync_folder_list(&mut s, &imap, account_id).await?;
            Ok(path)
        }
        .await;
        self.imap_done(&imap, s).await;
        let path = made?;
        let row = self.folder_at(account_id, &path).await?;
        self.publish(Event::Sync { account_id: account_id.into(), folder_id: None });
        Ok(json!({ "id": row.as_ref().map(|r| r.id.to_string()), "path": path, "name": row.map_or(path.clone(), |r| r.name) }))
    }

    /// Renames a folder, or moves it into another one (`parentId`; null: the top). Subfolders come along, and filters
    /// that file mail into it are pointed at the new place.
    pub async fn rename_folder_route(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let raw = name_field(&input, &mut i, false);
        let moving_to = folder_id(&input, "parentId", &mut i);
        i.done()?;
        let f = self.load_folder(id).await?;
        f.manageable(true)?;
        let d = f.delimiter.clone();
        let name = check_name(raw.as_deref().unwrap_or(&f.name), &d)?;
        let moving = moving_to.is_some();
        let parent = match moving_to.flatten() {
            Some(p) => Some(self.load_folder(&p).await?),
            None => None,
        };
        if let Some(p) = &parent {
            if p.account_id != f.account_id {
                return Err(refuse(Refusal::BadInput, "That folder belongs to another account."));
            }
            if within(&p.path, &f.path, &d) {
                return Err(refuse(Refusal::BadInput, "A folder cannot be moved into itself."));
            }
            if !p.may_create_in() {
                return Err(refuse(Refusal::Forbidden, "You may not create folders inside that one."));
            }
        }
        if moving && parent.is_none() && !f.personal() {
            return Err(refuse(Refusal::BadInput, "Only your own folders can be moved to the top."));
        }
        if parent.as_ref().is_some_and(|p| p.personal() != f.personal()) {
            return Err(refuse(Refusal::BadInput, "A folder cannot be moved between your own folders and shared ones."));
        }
        self.account_servers(&f.account_id).await?;
        let to = {
            let _turn = self.locks.hold(format!("account:{}", f.account_id)).await;
            // read again under the lock: another change may have moved it (or its parent) meanwhile
            let now = self.load_folder(id).await?;
            let parent_moved = match &parent {
                Some(p) => self.load_folder(&p.id.to_string()).await?.path != p.path,
                None => false,
            };
            if now.path != f.path || parent_moved {
                return Err(refuse(Refusal::Conflict, "The folder changed meanwhile. Try again."));
            }
            self.no_special_inside(&f, true).await?;
            let (mut s, imap) = self.folder_session(&f.account_id).await?;
            let r = async {
                let base = if !moving { parent_of(&f.path, &d) } else { parent.as_ref().map(|p| p.path.clone()) };
                let to = match base {
                    None => format!("{}{name}", if moving { s.personal_namespace().await.0 } else { String::new() }),
                    Some(b) => {
                        let pd = parent.as_ref().map(|p| p.delimiter.clone()).filter(|x| !x.is_empty()).unwrap_or_else(|| d.clone());
                        format!("{b}{pd}{name}")
                    }
                };
                if to == f.path {
                    return Ok(to);
                }
                // a change of case only is the same folder to case-insensitive servers; anything else must be free
                if to.to_lowercase() != f.path.to_lowercase() && self.path_taken(&f.account_id, &to).await? {
                    return Err(refuse(Refusal::Conflict, "A folder with that name already exists there."));
                }
                self.rename_folder(&mut s, &imap, &f, &to).await?;
                Ok(to)
            }
            .await;
            self.imap_done(&imap, s).await;
            r?
        };
        if to == f.path {
            return Ok(json!({ "id": f.id.to_string(), "path": f.path, "filtersUpdated": 0, "filtersNotUpdated": 0 }));
        }
        self.publish(Event::Sync { account_id: f.account_id.clone(), folder_id: None });
        let filters = if f.personal() { self.rename_in_filters(&f.account_id, &f.path, &to, &d).await } else { Default::default() };
        Ok(json!({
            "id": f.id.to_string(), "path": to, "filtersUpdated": filters.updated, "filtersNotUpdated": filters.skipped,
            "filtersPending": filters.pending, "filtersFailed": filters.failed,
        }))
    }

    /// Deletes a folder with its subfolders. Your own go to Trash first (as a subfolder there); `permanent`, a folder
    /// already in Trash, or an account without Trash deletes for good.
    pub async fn delete_folder(&self, id: &str, permanent: bool) -> Result<Value, Error> {
        let f = self.load_folder(id).await?;
        f.manageable(false)?;
        let d = f.delimiter.clone();
        let a = f.account_id.clone();
        let trash: Option<(String, String)> = self
            .read(move |c| {
                c.query_row(
                    "select path, coalesce(delimiter, '') from folders where account_id = ?1 and special_use = '\\Trash' and namespace = 'personal' and selectable limit 1",
                    [&a],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        let in_trash = trash.as_ref().is_some_and(|(p, td)| within(&f.path, p, if td.is_empty() { &d } else { td }));
        let to_trash = !permanent && f.personal() && trash.is_some() && !in_trash;
        if !to_trash && !permanent {
            return Err(refuse(Refusal::BadInput, "This folder can only be deleted permanently."));
        }
        self.account_servers(&f.account_id).await?;
        let path = {
            let _turn = self.locks.hold(format!("account:{}", f.account_id)).await;
            if self.load_folder(id).await?.path != f.path {
                return Err(refuse(Refusal::Conflict, "The folder changed meanwhile. Try again."));
            }
            self.no_special_inside(&f, false).await?;
            let (mut s, imap) = self.folder_session(&f.account_id).await?;
            let r: Result<Option<String>, Error> = async {
                if let (true, Some((tp, td))) = (to_trash, &trash) {
                    let td = [td.as_str(), d.as_str(), "/"].into_iter().find(|x| !x.is_empty()).unwrap_or("/").to_string();
                    let a = f.account_id.clone();
                    let taken: std::collections::HashSet<String> =
                        self.read(move |c| c.prepare("select lower(path) from folders where account_id = ?1")?.query_map([&a], |r| r.get(0))?.collect()).await?;
                    let name = free_name(&f.name, &taken, |n| format!("{tp}{td}{n}").to_lowercase());
                    let path = format!("{tp}{td}{name}");
                    self.rename_folder(&mut s, &imap, &f, &path).await?;
                    Ok(Some(path))
                } else {
                    self.delete_folder_tree(&mut s, &imap, &f).await?;
                    Ok(None)
                }
            }
            .await;
            self.imap_done(&imap, s).await;
            r?
        };
        self.publish(Event::Sync { account_id: f.account_id.clone(), folder_id: None });
        // filters still filing into the old place would make it again; say so, so they can be changed
        let still = if f.personal() { self.filters_using(&f.account_id, &f.path, &d).await } else { 0 };
        Ok(json!({ "movedToTrash": to_trash, "path": path, "filtersStillUsing": still }))
    }

    async fn shareable(&self, id: &str) -> Result<Shareable, Error> {
        let f = self.load_folder(id).await?;
        let a = f.account_id.clone();
        let (supports_acl, imap_username, drops, dropped_at): (bool, String, i64, Option<i64>) = self
            .read(move |c| {
                c.query_row(
                    "select a.supports_acl, a.imap_username, f.drops, f.dropped_at from accounts a, folders f where a.id = ?1 and f.id = ?2",
                    params![a, f.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
            })
            .await?;
        // your own folders, or any where the server lets you manage access ("a"), such as a public folder you look after
        if !f.selectable || !(f.personal() || f.has_right('a')) {
            return Err(refuse(Refusal::BadInput, "You cannot change who can use this folder."));
        }
        if !supports_acl {
            return Err(refuse(Refusal::BadInput, "Your mail server does not support sharing folders."));
        }
        if crate::sync::quarantined(drops, dropped_at, crate::store::now_ms()) {
            return Err(refuse(Refusal::Conflict, "The mail server closed the connection when asked about this folder, so NCMail does not ask it again for now."));
        }
        Ok(Shareable { f, imap_username })
    }

    /// An ACL command on this folder; a connection that goes away during it is noted (the server may crash on it).
    async fn on_folder<T>(&self, f: &FolderRow, run: impl AsyncFnOnce(&mut AclSession) -> Result<T, ImapError>) -> Result<T, Error> {
        let (imap, _) = self.account_servers(&f.account_id).await?;
        let mut s = AclSession::open(&imap).await.map_err(refused)?;
        let r = run(&mut s).await;
        match r {
            Err(ImapError::Lost(_)) => {
                let (a, p, now) = (f.account_id.clone(), f.path.clone(), crate::store::now_ms());
                self.read(move |c| crate::sync::note_drop(c, &a, &p, now)).await?;
                Err(refuse(Refusal::Unavailable, "The mail server closed the connection when asked about this folder. Try again later."))
            }
            r => {
                s.logout().await;
                r.map_err(refused)
            }
        }
    }

    /// Who else may use one of your folders.
    pub async fn folder_acl(&self, id: &str) -> Result<Value, Error> {
        let sh = self.shareable(id).await?;
        let path = sh.f.path.clone();
        let entries = self.on_folder(&sh.f, async |s| s.get_acl(&path).await).await?;
        let me = sh.imap_username.to_lowercase();
        Ok(Value::Array(
            entries
                .into_iter()
                .filter(|(who, _)| who.to_lowercase() != me && !["owner", "anyone", "authenticated"].contains(&who.to_lowercase().as_str()))
                .map(|(who, rights)| json!({ "user": who, "access": access_of(&rights), "rights": rights }))
                .collect(),
        ))
    }

    /// Shares a folder with another user of the same mail server, to read or also to change.
    pub async fn share_folder(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let user = user_id(input.get("user"), &["user"], &mut i);
        let access = match input.get("access").and_then(Value::as_str) {
            Some(a @ ("read" | "write")) => a,
            _ => {
                i.issue(&["access"], "Invalid option: expected one of \"read\"|\"write\"");
                ""
            }
        };
        i.done()?;
        let user = user.unwrap_or_default();
        let sh = self.shareable(id).await?;
        if user.to_lowercase() == sh.imap_username.to_lowercase() {
            return Err(refuse(Refusal::BadInput, "That is you."));
        }
        let rights = if access == "write" { "lrswipte" } else { "lrs" };
        let path = sh.f.path.clone();
        self.on_folder(&sh.f, async |s| s.set_acl(&path, &user, rights).await).await?;
        Ok(json!({ "user": user, "access": access }))
    }

    /// Stops sharing a folder with someone.
    pub async fn unshare_folder(&self, id: &str, user: &str) -> Result<(), Error> {
        let v = Value::String(user.to_string());
        let empty = Value::Object(Default::default());
        let mut i = In::new(&empty);
        let user = user_id(Some(&v), &[], &mut i);
        i.done()?;
        let user = user.unwrap_or_default();
        let sh = self.shareable(id).await?;
        let path = sh.f.path.clone();
        self.on_folder(&sh.f, async |s| s.delete_acl(&path, &user).await).await
    }
}
