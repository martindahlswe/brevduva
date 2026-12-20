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
            return Err(Error::Refused(
                Refusal::BadInput,
                format!("{who} is a special folder and cannot be {}.", if rename { "renamed" } else { "deleted" }),
            ));
        }
        if !self.personal() && !self.has_right('x') {
            return Err(Error::Refused(
                Refusal::Forbidden,
                format!("You may not {} this folder.", if rename { "rename" } else { "delete" }),
            ));
        }
        Ok(())
    }
}

const FOLDER_COLS: &str =
    "id, account_id, path, name, coalesce(delimiter, ''), special_use, namespace, rights, selectable";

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
            ImapError::Refused(_) if !e.text.is_empty() => {
                Error::Refused(Refusal::Unavailable, format!("{fallback}: {}", e.text))
            }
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
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 18 && s.bytes().all(|b| b.is_ascii_digit()) => {
            Some(Some(s.clone()))
        }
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
        self.read(move |c| {
            c.query_row(&format!("select {FOLDER_COLS} from folders where id = ?1"), [id], folder_row).optional()
        })
        .await?
        .ok_or_else(|| refuse(Refusal::NotFound, "Folder not found"))
    }

    async fn folder_at(&self, account_id: &str, path: &str) -> Result<Option<FolderRow>, Error> {
        let (a, p) = (account_id.to_string(), path.to_string());
        self.read(move |c| {
            c.query_row(
                &format!("select {FOLDER_COLS} from folders where account_id = ?1 and path = ?2"),
                params![a, p],
                folder_row,
            )
            .optional()
        })
        .await
    }

    async fn path_taken(&self, account_id: &str, path: &str) -> Result<bool, Error> {
        let (a, p) = (account_id.to_string(), path.to_lowercase());
        self.read(move |c| {
            c.query_row(
                "select exists (select 1 from folders where account_id = ?1 and lower(path) = ?2)",
                params![a, p],
                |r| r.get(0),
            )
        })
        .await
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
                format!(
                    "{} contains {what}, a special folder, so it cannot be {}.",
                    f.name,
                    if rename { "renamed or moved" } else { "deleted" }
                ),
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
    async fn rename_folder(
        &self,
        s: &mut Session,
        imap: &crate::mail::Server,
        f: &FolderRow,
        to: &str,
    ) -> Result<(), Error> {
        s.rename_coded(&f.path, to)
            .await
            .map_err(|e| server_error(e, "The mail server could not rename the folder"))?;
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
    async fn delete_folder_tree(
        &self,
        s: &mut Session,
        imap: &crate::mail::Server,
        f: &FolderRow,
    ) -> Result<(), Error> {
        let d = f.delimiter.clone();
        let mut below: Vec<String> = if d.is_empty() {
            Vec::new()
        } else {
            s.list()
                .await
                .map_err(refused)?
                .into_iter()
                .map(|l| l.path)
                .filter(|p| p != &f.path && within(p, &f.path, &d))
                .collect()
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
            let delim = parent
                .as_ref()
                .map(|p| p.delimiter.clone())
                .filter(|d| !d.is_empty())
                .or(ns_delim.map(String::from))
                .unwrap_or_else(|| "/".into());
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
        Ok(
            json!({ "id": row.as_ref().map(|r| r.id.to_string()), "path": path, "name": row.map_or(path.clone(), |r| r.name) }),
        )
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
            return Err(refuse(
                Refusal::BadInput,
                "A folder cannot be moved between your own folders and shared ones.",
            ));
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
                        let pd = parent
                            .as_ref()
                            .map(|p| p.delimiter.clone())
                            .filter(|x| !x.is_empty())
                            .unwrap_or_else(|| d.clone());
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
        let filters = if f.personal() {
            self.rename_in_filters(&f.account_id, &f.path, &to, &d).await
        } else {
            Default::default()
        };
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
                    let td =
                        [td.as_str(), d.as_str(), "/"].into_iter().find(|x| !x.is_empty()).unwrap_or("/").to_string();
                    let a = f.account_id.clone();
                    let taken: std::collections::HashSet<String> = self
                        .read(move |c| {
                            c.prepare("select lower(path) from folders where account_id = ?1")?
                                .query_map([&a], |r| r.get(0))?
                                .collect()
                        })
                        .await?;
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
            return Err(refuse(
                Refusal::Conflict,
                "The mail server closed the connection when asked about this folder, so NCMail does not ask it again for now.",
            ));
        }
        Ok(Shareable { f, imap_username })
    }

    /// An ACL command on this folder; a connection that goes away during it is noted (the server may crash on it).
    async fn on_folder<T>(
        &self,
        f: &FolderRow,
        run: impl AsyncFnOnce(&mut AclSession) -> Result<T, ImapError>,
    ) -> Result<T, Error> {
        let (imap, _) = self.account_servers(&f.account_id).await?;
        let mut s = AclSession::open(&imap).await.map_err(refused)?;
        let r = run(&mut s).await;
        match r {
            Err(ImapError::Lost(_)) => {
                let (a, p, now) = (f.account_id.clone(), f.path.clone(), crate::store::now_ms());
                self.read(move |c| crate::sync::note_drop(c, &a, &p, now)).await?;
                Err(refuse(
                    Refusal::Unavailable,
                    "The mail server closed the connection when asked about this folder. Try again later.",
                ))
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
                .filter(|(who, _)| {
                    who.to_lowercase() != me
                        && !["owner", "anyone", "authenticated"].contains(&who.to_lowercase().as_str())
                })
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// What the fake mail server has and was asked.
    struct State {
        /// Capabilities, in the greeting and when asked.
        caps: &'static str,
        /// The personal namespace's prefix and the delimiter of every folder.
        prefix: &'static str,
        delim: char,
        folders: Vec<String>,
        /// Your rights in a folder, where not all of them (MYRIGHTS).
        my_rights: Vec<(String, String)>,
        /// Who else may use a folder (GETACL): (folder, user, rights).
        acl: Vec<(String, String, String)>,
        /// Each command after its tag, in order.
        log: Vec<String>,
        /// The next command with this name gets this answer instead ("CLOSE": the connection goes away).
        refuse: Vec<(&'static str, &'static str)>,
    }

    /// A mail server that keeps a folder list: LIST, STATUS, CREATE, RENAME (subfolders follow), DELETE and the ACL
    /// commands change and answer from it. Folders whose last part is Trash or Sent have that role (SPECIAL-USE); those
    /// under "Shared" are in the shared namespace.
    #[derive(Clone)]
    struct Fake {
        port: u16,
        state: Arc<Mutex<State>>,
    }

    impl Fake {
        fn with(&self, f: impl FnOnce(&mut State)) {
            f(&mut self.state.lock().unwrap());
        }
        /// The commands sent that start with `verb`, their words unquoted (quoting is up to the client).
        fn sent(&self, verb: &str) -> Vec<String> {
            self.state
                .lock()
                .unwrap()
                .log
                .iter()
                .filter(|l| l.to_uppercase().starts_with(verb))
                .map(|l| words(l).join(" "))
                .collect()
        }
        fn folders(&self) -> Vec<String> {
            let mut f = self.state.lock().unwrap().folders.clone();
            f.sort();
            f
        }
    }

    /// The words of a command: atoms and quoted strings (unquoted), a parenthesised list as one.
    fn words(s: &str) -> Vec<String> {
        let (mut out, mut cur, mut quoted, mut escaped, mut depth, mut started) =
            (Vec::new(), String::new(), false, false, 0, false);
        for ch in s.chars() {
            if quoted {
                match ch {
                    _ if escaped => {
                        cur.push(ch);
                        escaped = false;
                    }
                    '\\' => escaped = true,
                    '"' => quoted = false,
                    _ => cur.push(ch),
                }
                continue;
            }
            match ch {
                '"' => (quoted, started) = (true, true),
                ' ' if depth == 0 => {
                    if started {
                        out.push(std::mem::take(&mut cur));
                        started = false;
                    }
                }
                _ => {
                    depth += i32::from(ch == '(') - i32::from(ch == ')');
                    cur.push(ch);
                    started = true;
                }
            }
        }
        if started {
            out.push(cur);
        }
        out
    }

    fn quote(s: &str) -> String {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }

    /// One command's untagged lines and its tagged answer (None: the connection is closed).
    fn answer(st: &mut State, tag: &str, rest: &str) -> Option<String> {
        st.log.push(rest.to_string());
        let w = words(rest);
        let verb = w.first().map(|v| v.to_uppercase()).unwrap_or_default();
        let arg = |i: usize| w.get(i).cloned().unwrap_or_default();
        if let Some(i) = st.refuse.iter().position(|(v, _)| *v == verb) {
            let (_, a) = st.refuse.remove(i);
            return (a != "CLOSE").then(|| format!("{tag} {a}\r\n"));
        }
        let d = st.delim.to_string();
        let ok = format!("{tag} OK done\r\n");
        let inside = |p: &str, of: &str| p == of || p.starts_with(&format!("{of}{d}"));
        Some(match verb.as_str() {
            "CAPABILITY" => format!("* CAPABILITY {}\r\n{ok}", st.caps),
            "LOGIN" => format!("{tag} OK [CAPABILITY {}] in\r\n", st.caps),
            "NAMESPACE" => format!(
                "* NAMESPACE (({} {})) NIL ((\"Shared{d}\" {}))\r\n{ok}",
                quote(st.prefix),
                quote(&d),
                quote(&d)
            ),
            "LIST" => {
                let mut out = String::new();
                for f in &st.folders {
                    let role = match f.rsplit(st.delim).next() {
                        Some("Trash") if !f.starts_with("Shared") => " \\Trash",
                        Some("Sent") if !f.starts_with("Shared") => " \\Sent",
                        _ => "",
                    };
                    out.push_str(&format!("* LIST (\\HasNoChildren{role}) {} {}\r\n", quote(&d), quote(f)));
                }
                out + &ok
            }
            "STATUS" => format!("* STATUS {} (MESSAGES 0 UNSEEN 0)\r\n{ok}", quote(&arg(1))),
            "CREATE" => {
                let p = arg(1);
                if st.folders.iter().any(|f| f.eq_ignore_ascii_case(&p)) {
                    return Some(format!("{tag} NO [ALREADYEXISTS] Mailbox exists\r\n"));
                }
                st.folders.push(p);
                ok
            }
            "RENAME" => {
                let (from, to) = (arg(1), arg(2));
                for f in st.folders.iter_mut().filter(|f| inside(f, &from)) {
                    *f = format!("{to}{}", &f[from.len()..]);
                }
                ok
            }
            "DELETE" => {
                let p = arg(1);
                let Some(i) = st.folders.iter().position(|f| *f == p) else {
                    return Some(format!("{tag} NO [NONEXISTENT] No such mailbox\r\n"));
                };
                st.folders.remove(i);
                ok
            }
            "MYRIGHTS" => {
                let p = arg(1);
                let r = st.my_rights.iter().find(|(f, _)| *f == p).map_or("lrswipkxtecda", |(_, r)| r.as_str());
                format!("* MYRIGHTS {} {r}\r\n{ok}", quote(&p))
            }
            "GETACL" => {
                let p = arg(1);
                let others: String =
                    st.acl.iter().filter(|(f, _, _)| *f == p).map(|(_, u, r)| format!(" {u} {r}")).collect();
                format!("* ACL {} u lrswipkxtecda anyone l{others}\r\n{ok}", quote(&p))
            }
            "SETACL" => {
                let (p, u, r) = (arg(1), arg(2), arg(3));
                st.acl.retain(|(f, x, _)| !(*f == p && *x == u));
                st.acl.push((p, u, r));
                ok
            }
            "DELETEACL" => {
                let (p, u) = (arg(1), arg(2));
                st.acl.retain(|(f, x, _)| !(*f == p && *x == u));
                ok
            }
            "LOGOUT" => format!("* BYE bye\r\n{ok}"),
            _ => ok,
        })
    }

    async fn fake_imap(folders: &[&str]) -> Fake {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            caps: "IMAP4rev1 NAMESPACE SPECIAL-USE ACL RIGHTS=texk",
            prefix: "",
            delim: '/',
            folders: folders.iter().map(|f| f.to_string()).collect(),
            my_rights: Vec::new(),
            acl: Vec::new(),
            log: Vec::new(),
            refuse: Vec::new(),
        }));
        let st = state.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let st = st.clone();
                tokio::spawn(async move {
                    let mut io = BufReader::new(tcp);
                    let caps = st.lock().unwrap().caps;
                    if io.get_mut().write_all(format!("* OK [CAPABILITY {caps}] ready\r\n").as_bytes()).await.is_err() {
                        return;
                    }
                    let mut line = String::new();
                    while io.read_line(&mut line).await.unwrap_or(0) > 0 {
                        let (tag, rest) = line.trim_end().split_once(' ').unwrap_or(("*", ""));
                        let (tag, rest) = (tag.to_string(), rest.to_string());
                        line.clear();
                        let Some(a) = answer(&mut st.lock().unwrap(), &tag, &rest) else { return };
                        if io.get_mut().write_all(a.as_bytes()).await.is_err() || rest.eq_ignore_ascii_case("LOGOUT") {
                            return;
                        }
                    }
                });
            }
        });
        Fake { port, state }
    }

    /// A port on this computer where nothing answers.
    async fn closed_port() -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    }

    /// The account "a" on the fake server, its folders mirrored. Its Sieve server (for filters) doesn't answer.
    async fn core_on(fake: &Fake) -> (tempfile::TempDir, Core) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let pw = core.secrets.seal("pw").unwrap();
        let (port, closed) = (fake.port, closed_port().await);
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                   smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                 values ('a', 'Me', 'me@example.test', '127.0.0.1', ?1, 'none', 'u', ?2, '127.0.0.1', ?3, 'none', 'u', ?2, 0)",
                params![port, pw, closed],
            )?;
            c.execute("insert into sieve_settings (account_id, host, port, security, username, password_enc) values ('a', '127.0.0.1', ?1, 'none', '', null)", [closed])
        })
        .await
        .unwrap();
        let (mut s, imap) = core.folder_session("a").await.unwrap();
        core.sync_folder_list(&mut s, &imap, "a").await.unwrap();
        core.imap_done(&imap, s).await;
        (dir, core)
    }

    async fn id_of(core: &Core, path: &str) -> String {
        let p = path.to_string();
        let id: i64 = core
            .read(move |c| {
                c.query_row("select id from folders where account_id = 'a' and path = ?1", [p], |r| r.get(0))
            })
            .await
            .unwrap();
        id.to_string()
    }

    /// The mirror's folders of account "a", by path, with their ids.
    async fn mirror(core: &Core) -> Vec<(String, i64)> {
        core.read(|c| {
            c.prepare("select path, id from folders where account_id = 'a' order by path")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .await
        .unwrap()
    }

    fn refused_as(r: &Result<Value, Error>, why: Refusal) -> bool {
        matches!(r, Err(Error::Refused(w, _)) if *w == why)
    }

    fn message_of(r: Result<Value, Error>) -> String {
        match r {
            Err(Error::Refused(_, m)) => m,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_new_folder_is_made_on_the_server_and_in_the_mirror_at_once() {
        let fake = fake_imap(&["INBOX", "Projects", "Trash"]).await;
        let (_dir, core) = core_on(&fake).await;
        let made = core.create_folder("a", json!({ "name": "  Receipts " })).await.unwrap();
        assert_eq!((made["path"].as_str(), made["name"].as_str()), (Some("Receipts"), Some("Receipts")));
        assert_eq!(made["id"].as_str().unwrap(), id_of(&core, "Receipts").await);
        let projects = id_of(&core, "Projects").await;
        let inner = core.create_folder("a", json!({ "name": "2025", "parentId": projects })).await.unwrap();
        assert_eq!(inner["path"], "Projects/2025");
        assert_eq!(fake.folders(), ["INBOX", "Projects", "Projects/2025", "Receipts", "Trash"]);
        assert_eq!(
            mirror(&core).await.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
            ["INBOX", "Projects", "Projects/2025", "Receipts", "Trash"]
        );
    }

    /// On servers that keep every folder inside Inbox, the top of your folders is under its prefix.
    #[tokio::test]
    async fn a_new_folder_at_the_top_goes_under_the_servers_prefix() {
        let fake = fake_imap(&["INBOX", "INBOX.Sent"]).await;
        fake.with(|s| (s.prefix, s.delim) = ("INBOX.", '.'));
        let (_dir, core) = core_on(&fake).await;
        let made = core.create_folder("a", json!({ "name": "Bills" })).await.unwrap();
        assert_eq!(made["path"], "INBOX.Bills");
        // the separator is this server's
        assert!(message_of(core.create_folder("a", json!({ "name": "a.b" })).await).contains("\".\""));
    }

    /// A name the server would refuse or misread is turned down before it is asked, in words a person can act on.
    #[tokio::test]
    async fn a_folder_name_is_checked_before_the_server_is_asked() {
        let fake = fake_imap(&["INBOX", "Projects"]).await;
        let (_dir, core) = core_on(&fake).await;
        let long = "x".repeat(201);
        for bad in ["", "   ", "a/b", "inbox", "Mail*", "50%", "..", "tab\there", long.as_str()] {
            let r = core.create_folder("a", json!({ "name": bad })).await;
            assert!(refused_as(&r, Refusal::BadInput), "{bad:?}: {r:?}");
        }
        // a name already there (in any case) is not sent either
        assert!(refused_as(&core.create_folder("a", json!({ "name": "projects" })).await, Refusal::Conflict));
        for input in [
            json!({}),
            json!({ "name": 5 }),
            json!({ "name": "x".repeat(401) }),
            json!({ "name": "A", "parentId": "abc" }),
            json!({ "name": "A", "parentId": 3 }),
        ] {
            assert!(matches!(core.create_folder("a", input.clone()).await, Err(Error::Invalid(_))), "{input}");
        }
        assert!(fake.sent("CREATE").is_empty());
        // a parent that isn't there, or is another account's
        assert!(refused_as(
            &core.create_folder("a", json!({ "name": "A", "parentId": "999" })).await,
            Refusal::NotFound
        ));
        let other: i64 = core
            .read(|c| {
                c.execute_batch(
                    "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
                     values ('b', 'B', 'b@example.test', '127.0.0.1', 1, 'none', 'u', 'x', '127.0.0.1', 1, 'none', 'u', 'x', 0);
                     insert into folders (account_id, path, name, delimiter) values ('b', 'Theirs', 'Theirs', '/');",
                )?;
                c.query_row("select id from folders where account_id = 'b'", [], |r| r.get(0))
            })
            .await
            .unwrap();
        assert!(refused_as(
            &core.create_folder("a", json!({ "name": "A", "parentId": other.to_string() })).await,
            Refusal::BadInput
        ));
        assert!(refused_as(&core.create_folder("nobody", json!({ "name": "A" })).await, Refusal::NotFound));
    }

    /// The server's refusals keep their meaning: taken, not allowed, a limit, or its own words.
    #[tokio::test]
    async fn the_servers_refusal_to_make_a_folder_is_said_in_words() {
        let fake = fake_imap(&["INBOX"]).await;
        let (_dir, core) = core_on(&fake).await;
        let cases: [(&'static str, Refusal, &str); 6] = [
            ("NO [ALREADYEXISTS] exists", Refusal::Conflict, "A folder with that name already exists there."),
            ("NO [NOPERM] no", Refusal::Forbidden, "The mail server does not allow this."),
            ("NO [OVERQUOTA] full", Refusal::BadInput, "The mail server refused: a limit was reached."),
            ("NO [LIMIT] too many", Refusal::BadInput, "The mail server refused: a limit was reached."),
            ("NO Not today", Refusal::Unavailable, "The mail server could not create the folder: Not today"),
            ("NO [CANNOT] no such thing", Refusal::Unavailable, "The mail server could not create the folder. "),
        ];
        for (said, why, words) in cases {
            fake.with(|s| s.refuse.push(("CREATE", said)));
            match core.create_folder("a", json!({ "name": "New" })).await {
                Err(Error::Refused(w, m)) => assert!(w == why && m.starts_with(words), "{said}: {w:?} {m}"),
                other => panic!("{said}: {other:?}"),
            }
        }
        assert_eq!(fake.folders(), ["INBOX"]);
        assert!(mirror(&core).await.iter().all(|(p, _)| p != "New"));
    }

    /// A renamed or moved folder keeps its id, so its mail and open views stay with it; its subfolders come along.
    #[tokio::test]
    async fn a_renamed_folder_keeps_its_id_its_mail_and_its_subfolders() {
        let fake = fake_imap(&["INBOX", "Projects", "Projects/2024", "Archive"]).await;
        let (_dir, core) = core_on(&fake).await;
        let (projects, inner) = (id_of(&core, "Projects").await, id_of(&core, "Projects/2024").await);
        let p = projects.parse::<i64>().unwrap();
        core.read(move |c| {
            c.execute("insert into messages (folder_id, uid, date, subject) values (?1, 1, 0, 'Plan')", [p])
        })
        .await
        .unwrap();

        let r = core.rename_folder_route(&projects, json!({ "name": "Work" })).await.unwrap();
        assert_eq!(
            (r["id"].as_str(), r["path"].as_str(), r["filtersUpdated"].as_i64()),
            (Some(projects.as_str()), Some("Work"), Some(0))
        );
        assert_eq!(fake.folders(), ["Archive", "INBOX", "Work", "Work/2024"]);
        assert_eq!((id_of(&core, "Work").await, id_of(&core, "Work/2024").await), (projects.clone(), inner.clone()));
        let kept: String = core
            .read(move |c| c.query_row("select subject from messages where folder_id = ?1", [p], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(kept, "Plan");

        // into another folder, and back to the top
        let archive = id_of(&core, "Archive").await;
        assert_eq!(
            core.rename_folder_route(&projects, json!({ "parentId": archive })).await.unwrap()["path"],
            "Archive/Work"
        );
        assert_eq!(id_of(&core, "Archive/Work/2024").await, inner);
        assert_eq!(
            core.rename_folder_route(&projects, json!({ "parentId": null, "name": "Projects" })).await.unwrap()["path"],
            "Projects"
        );
        assert_eq!(fake.folders(), ["Archive", "INBOX", "Projects", "Projects/2024"]);
        assert_eq!(fake.sent("RENAME").len(), 3);

        // the same name asks nothing of the server
        let same = core.rename_folder_route(&projects, json!({ "name": "Projects" })).await.unwrap();
        assert_eq!((same["path"].as_str(), same["filtersUpdated"].as_i64()), (Some("Projects"), Some(0)));
        assert_eq!(fake.sent("RENAME").len(), 3);
        // nor a name taken by another folder
        assert!(refused_as(
            &core.rename_folder_route(&projects, json!({ "name": "archive" })).await,
            Refusal::Conflict
        ));
        assert_eq!(fake.sent("RENAME").len(), 3);
        // only the case changes: the same folder to a server that ignores case, so not taken
        assert_eq!(
            core.rename_folder_route(&projects, json!({ "name": "PROJECTS" })).await.unwrap()["path"],
            "PROJECTS"
        );
        assert_eq!(
            mirror(&core).await.iter().find(|(p, _)| p == "PROJECTS/2024").map(|(_, id)| id.to_string()),
            Some(inner)
        );
    }

    /// Inbox, Trash and other special folders stay where they are, also when they would go along inside another.
    /// A folder is never moved into itself, nor into a folder of another account.
    #[tokio::test]
    async fn special_folders_are_never_renamed_moved_or_deleted() {
        let fake = fake_imap(&["INBOX", "Trash", "Box", "Box/Sent", "Projects", "Projects/2024"]).await;
        let (_dir, core) = core_on(&fake).await;
        let inbox = id_of(&core, "INBOX").await;
        assert_eq!(
            message_of(core.rename_folder_route(&inbox, json!({ "name": "Mail" })).await),
            "Inbox is a special folder and cannot be renamed."
        );
        assert_eq!(
            message_of(core.delete_folder(&id_of(&core, "Trash").await, true).await),
            "Trash is a special folder and cannot be deleted."
        );
        let r = core.rename_folder_route(&id_of(&core, "Box").await, json!({ "name": "Crate" })).await;
        assert_eq!(message_of(r), "Box contains Sent, a special folder, so it cannot be renamed or moved.");
        let r = core.delete_folder(&id_of(&core, "Box").await, true).await;
        assert_eq!(message_of(r), "Box contains Sent, a special folder, so it cannot be deleted.");
        let projects = id_of(&core, "Projects").await;
        for into in ["Projects", "Projects/2024"] {
            let r = core.rename_folder_route(&projects, json!({ "parentId": id_of(&core, into).await })).await;
            assert_eq!(message_of(r), "A folder cannot be moved into itself.");
        }
        assert!(matches!(core.rename_folder_route(&projects, json!({ "name": 1 })).await, Err(Error::Invalid(_))));
        assert!(refused_as(&core.rename_folder_route("x", json!({ "name": "A" })).await, Refusal::NotFound));
        assert!(refused_as(&core.delete_folder("123456", true).await, Refusal::NotFound));
        assert!(fake.sent("RENAME").is_empty() && fake.sent("DELETE").is_empty());
    }

    /// A folder of yours goes to Trash, under a name free there; one already in Trash (and everything inside it) is
    /// deleted for good, the deepest first.
    #[tokio::test]
    async fn a_deleted_folder_goes_to_trash_and_from_there_for_good() {
        let fake = fake_imap(&["INBOX", "Trash", "Trash/Old", "Old", "Old/Sub"]).await;
        let (_dir, core) = core_on(&fake).await;
        let old = id_of(&core, "Old").await;
        let r = core.delete_folder(&old, false).await.unwrap();
        assert_eq!(r, json!({ "movedToTrash": true, "path": "Trash/Old 2", "filtersStillUsing": 0 }));
        assert_eq!(fake.folders(), ["INBOX", "Trash", "Trash/Old", "Trash/Old 2", "Trash/Old 2/Sub"]);
        assert_eq!(id_of(&core, "Trash/Old 2").await, old);

        // in Trash: only for good
        assert_eq!(message_of(core.delete_folder(&old, false).await), "This folder can only be deleted permanently.");
        let r = core.delete_folder(&old, true).await.unwrap();
        assert_eq!(r, json!({ "movedToTrash": false, "path": null, "filtersStillUsing": 0 }));
        assert_eq!(fake.sent("DELETE"), ["DELETE Trash/Old 2/Sub", "DELETE Trash/Old 2"]);
        assert_eq!(fake.folders(), ["INBOX", "Trash", "Trash/Old"]);
        assert!(mirror(&core).await.iter().all(|(p, _)| !p.starts_with("Trash/Old 2")));
    }

    /// Without a Trash a folder can only be deleted for good; a folder already gone from the server says so.
    #[tokio::test]
    async fn without_trash_a_folder_is_deleted_for_good_or_not_at_all() {
        let fake = fake_imap(&["INBOX", "Old", "Gone"]).await;
        let (_dir, core) = core_on(&fake).await;
        let old = id_of(&core, "Old").await;
        assert!(refused_as(&core.delete_folder(&old, false).await, Refusal::BadInput));
        assert_eq!(core.delete_folder(&old, true).await.unwrap()["movedToTrash"], false);
        assert_eq!(fake.folders(), ["Gone", "INBOX"]);
        fake.with(|s| s.refuse.push(("DELETE", "NO [NONEXISTENT] no such folder")));
        let r = core.delete_folder(&id_of(&core, "Gone").await, true).await;
        assert_eq!(message_of(r), "The folder is no longer on the mail server.");
        fake.with(|s| s.refuse.push(("RENAME", "NO [NOPERM] not yours")));
        let r = core.rename_folder_route(&id_of(&core, "Gone").await, json!({ "name": "Here" })).await;
        assert!(refused_as(&r, Refusal::Forbidden));
    }

    /// Someone else's folders change only as far as the server's rights for them go (RFC 4314 "k", "x"), and never
    /// move between your own folders and shared ones.
    #[tokio::test]
    async fn someone_elses_folders_follow_the_rights_the_server_grants() {
        let fake = fake_imap(&["INBOX", "Projects", "Shared/team", "Shared/open"]).await;
        fake.with(|s| s.my_rights = vec![("Shared/team".into(), "lrs".into()), ("Shared/open".into(), "lrskx".into())]);
        let (_dir, core) = core_on(&fake).await;
        let (team, open, projects) =
            (id_of(&core, "Shared/team").await, id_of(&core, "Shared/open").await, id_of(&core, "Projects").await);
        assert_eq!(
            message_of(core.rename_folder_route(&team, json!({ "name": "Crew" })).await),
            "You may not rename this folder."
        );
        assert_eq!(message_of(core.delete_folder(&team, true).await), "You may not delete this folder.");
        assert!(refused_as(
            &core.create_folder("a", json!({ "name": "Notes", "parentId": team })).await,
            Refusal::Forbidden
        ));
        assert_eq!(
            message_of(core.rename_folder_route(&projects, json!({ "parentId": team })).await),
            "You may not create folders inside that one."
        );
        let r = core.rename_folder_route(&projects, json!({ "parentId": open })).await;
        assert_eq!(message_of(r), "A folder cannot be moved between your own folders and shared ones.");
        assert_eq!(
            message_of(core.rename_folder_route(&open, json!({ "parentId": null })).await),
            "Only your own folders can be moved to the top."
        );
        // where the rights allow it, it's done; shared folders never go to your Trash
        assert_eq!(
            core.create_folder("a", json!({ "name": "Notes", "parentId": open })).await.unwrap()["path"],
            "Shared/open/Notes"
        );
        assert_eq!(message_of(core.delete_folder(&open, false).await), "This folder can only be deleted permanently.");
        assert_eq!(
            core.rename_folder_route(&open, json!({ "name": "public" })).await.unwrap()["path"],
            "Shared/public"
        );
        assert_eq!(fake.folders(), ["INBOX", "Projects", "Shared/public", "Shared/public/Notes", "Shared/team"]);
    }

    /// Sharing a folder of yours: who has it (not you, nor the server's special identifiers), to read or also to
    /// change; given and taken back with SETACL and DELETEACL.
    #[tokio::test]
    async fn a_folder_is_shared_and_unshared_with_other_users() {
        let fake = fake_imap(&["INBOX", "Projects"]).await;
        fake.with(|s| {
            s.acl = vec![
                ("Projects".into(), "anna".into(), "lrswipte".into()),
                ("Projects".into(), "bob".into(), "lr".into()),
                ("Projects".into(), "carl".into(), "l".into()),
            ]
        });
        let (_dir, core) = core_on(&fake).await;
        let projects = id_of(&core, "Projects").await;
        let acl = core.folder_acl(&projects).await.unwrap();
        assert_eq!(
            acl,
            json!([{ "user": "anna", "access": "write", "rights": "lrswipte" }, { "user": "bob", "access": "read", "rights": "lr" }, { "user": "carl", "access": "other", "rights": "l" }])
        );
        assert_eq!(
            core.share_folder(&projects, json!({ "user": " dana ", "access": "read" })).await.unwrap(),
            json!({ "user": "dana", "access": "read" })
        );
        core.share_folder(&projects, json!({ "user": "bob", "access": "write" })).await.unwrap();
        core.unshare_folder(&projects, "anna").await.unwrap();
        assert_eq!(fake.sent("SETACL"), ["SETACL Projects dana lrs", "SETACL Projects bob lrswipte"]);
        assert_eq!(fake.sent("DELETEACL"), ["DELETEACL Projects anna"]);
        let users: Vec<String> = core
            .folder_acl(&projects)
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|e| format!("{} {}", e["user"], e["access"]))
            .collect();
        assert_eq!(users, ["\"carl\" \"other\"", "\"dana\" \"read\"", "\"bob\" \"write\""]);

        // not with yourself, nor with anyone or a group; only to read or to change
        assert_eq!(
            message_of(core.share_folder(&projects, json!({ "user": "U", "access": "read" })).await),
            "That is you."
        );
        for input in [
            json!({ "user": "anyone", "access": "read" }),
            json!({ "user": "-bob", "access": "read" }),
            json!({ "user": "a b", "access": "read" }),
            json!({ "user": "", "access": "read" }),
            json!({ "user": "eva", "access": "admin" }),
            json!({ "access": "read" }),
            json!({ "user": 7, "access": "read" }),
        ] {
            assert!(matches!(core.share_folder(&projects, input.clone()).await, Err(Error::Invalid(_))), "{input}");
        }
        assert!(matches!(core.unshare_folder(&projects, "$admins").await, Err(Error::Invalid(_))));
        // Inbox is yours too, but special folders that can't be opened can't be shared
        core.read(|c| c.execute("update folders set selectable = 0 where path = 'INBOX'", [])).await.unwrap();
        assert!(refused_as(&core.folder_acl(&id_of(&core, "INBOX").await).await, Refusal::BadInput));
    }

    /// Sharing needs a server with ACL; a folder whose server hung up when asked about it twice is left alone for a
    /// while, and a connection lost while sharing counts as one such time.
    #[tokio::test]
    async fn sharing_needs_the_server_to_support_it_and_to_stay_connected() {
        let fake = fake_imap(&["INBOX", "Projects"]).await;
        fake.with(|s| s.caps = "IMAP4rev1 NAMESPACE SPECIAL-USE");
        let (_dir, core) = core_on(&fake).await;
        let projects = id_of(&core, "Projects").await;
        assert_eq!(message_of(core.folder_acl(&projects).await), "Your mail server does not support sharing folders.");

        let fake = fake_imap(&["INBOX", "Projects"]).await;
        let (_dir, core) = core_on(&fake).await;
        let projects = id_of(&core, "Projects").await;
        fake.with(|s| s.refuse.push(("GETACL", "CLOSE")));
        assert!(refused_as(&core.folder_acl(&projects).await, Refusal::Unavailable));
        let drops: i64 = core
            .read(|c| c.query_row("select drops from folders where path = 'Projects'", [], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(drops, 1);
        fake.with(|s| s.refuse.push(("SETACL", "CLOSE")));
        assert!(refused_as(
            &core.share_folder(&projects, json!({ "user": "bob", "access": "read" })).await,
            Refusal::Unavailable
        ));
        let r = core.folder_acl(&projects).await;
        assert!(refused_as(&r, Refusal::Conflict), "{r:?}");
        // a refusal is said as the server's
        core.read(|c| c.execute("update folders set drops = 0, dropped_at = null", [])).await.unwrap();
        fake.with(|s| s.refuse.push(("DELETEACL", "NO not allowed")));
        assert!(matches!(core.unshare_folder(&projects, "bob").await, Err(Error::Refused(..))));
    }

    #[test]
    fn helpers() {
        assert_eq!(parent_of("a/b/c", "/").as_deref(), Some("a/b"));
        assert_eq!(parent_of("top", "/"), None);
        assert_eq!(parent_of("a/b", ""), None);
        let taken: std::collections::HashSet<String> =
            ["trash/old", "trash/old 2"].iter().map(|s| s.to_string()).collect();
        assert_eq!(free_name("Old", &taken, |n| format!("trash/{n}").to_lowercase()), "Old 3");
        assert_eq!(free_name("New", &taken, |n| format!("trash/{n}").to_lowercase()), "New");
        let all: std::collections::HashSet<String> =
            (0..1000).map(|i| if i < 2 { "trash/x".to_string() } else { format!("trash/x {i}") }).collect();
        assert!(free_name("x", &all, |n| format!("trash/{n}")).starts_with("x 1"));
        assert_eq!((access_of("lrswipkxte"), access_of("lrs"), access_of("l")), ("write", "read", "other"));
        assert_eq!(check_name("\u{feff} Bills \u{85}", "/").unwrap(), "Bills \u{85}");
    }
}
