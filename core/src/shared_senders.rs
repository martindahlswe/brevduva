//! Sending as a shared mailbox you can read, and where each sender address keeps its sent mail.
//!
//!  - a shared mailbox (someone else's folders, or public ones, with an Inbox of their own) is offered as a sender
//!    address once its address is known for sure: the address most of the mail in its Inbox was delivered to. When
//!    that isn't clear, nothing is offered. Adding it or saying no thanks is remembered, so it is offered only once.
//!  - each sender address may keep its sent mail in a folder of its own (a shared mailbox's Sent); when that folder is
//!    gone or may not be written to, or saving there fails, the copy goes to your own Sent and you are told: a sent
//!    message is never left without its copy because of this setting.
//!
//! Both are kept in the desktop app's settings (`settings` table), not in a table of their own, so that an earlier
//! version of the app still opens the data folder.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::accounts::valid_email;
use crate::mail::acl::AclSession;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Event, Refusal};

/// `{ identity id: folder path }`: the sender addresses that keep their sent mail somewhere other than your own Sent.
const SENT_FOLDERS: &str = "identity_sent_folders";
/// `[{ "account": id, "root": path }]`: the shared mailboxes already offered and answered (added, or no thanks).
const ANSWERED: &str = "shared_senders_answered";

/// How many of a shared Inbox's newest messages are looked at.
const LOOK_AT: usize = 100;
/// The fewest messages that can tell a mailbox's address.
const AT_LEAST: usize = 3;

/// A shared mailbox you can read, offered as a sender address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    /// Its address, as the mail in its Inbox says.
    pub address: String,
    /// Its top folder (the one its Inbox and Sent are in); what a no-thanks is remembered by.
    pub root: String,
    /// Its name as the folder list shows it.
    pub name: String,
    /// Its Sent folder, where mail sent from it is saved; `None`: your own Sent.
    pub sent_folder: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct Answer {
    pub root: String,
}

/// A folder of the list, for working out shared mailboxes.
#[derive(Debug, Clone)]
pub(crate) struct Folder {
    pub path: String,
    pub name: String,
    pub delimiter: String,
    pub personal: bool,
    /// In another user's namespace ("Shared/<owner>/..."), not a public one.
    pub other_user: bool,
    pub selectable: bool,
    /// The role the server's own flag gives it (only known from the server's list, not the mirror).
    pub flagged: Option<&'static str>,
}

/// A shared mailbox: its top folder and its Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mailbox {
    pub root: String,
    pub inbox: String,
    pub name: String,
}

fn parent(path: &str, delimiter: &str) -> Option<String> {
    if delimiter.is_empty() {
        return None;
    }
    path.rsplit_once(delimiter).map(|(p, _)| p.to_string())
}

/// The shared mailboxes in a folder list: someone else's (or public) folder named INBOX makes its parent one; another
/// user's top folder ("Shared/support": Dovecot lists their INBOX so) is their Inbox; a public folder at the top of its
/// namespace ("Public/support") is a mailbox's Inbox when a Sent folder is in it, else only a shared folder.
pub(crate) fn mailboxes(folders: &[Folder]) -> Vec<Mailbox> {
    let mut out: Vec<Mailbox> = Vec::new();
    let shared = folders.iter().filter(|f| !f.personal);
    for f in shared.clone().filter(|f| f.selectable && f.name.eq_ignore_ascii_case("INBOX")) {
        let Some(root) = parent(&f.path, &f.delimiter) else { continue };
        let name = root.rsplit(f.delimiter.as_str()).next().unwrap_or(&root).to_string();
        out.push(Mailbox { root, inbox: f.path.clone(), name });
    }
    for f in
        shared.filter(|f| f.selectable && !f.delimiter.is_empty() && f.path.matches(f.delimiter.as_str()).count() == 1)
    {
        if out.iter().any(|m| m.root == f.path) || f.name.eq_ignore_ascii_case("INBOX") {
            continue;
        }
        // a public folder at the top that has an INBOX of its own is handled above; one that holds a Sent folder is a
        // mailbox of its own; any other is only a shared folder
        let inside = format!("{}{}", f.path, f.delimiter);
        let has_sent = folders.iter().any(|c| c.path.starts_with(&inside) && sent_role(c));
        if f.other_user || has_sent {
            out.push(Mailbox { root: f.path.clone(), inbox: f.path.clone(), name: f.name.clone() });
        }
    }
    out.sort_by(|a, b| a.root.cmp(&b.root));
    out.dedup_by(|a, b| a.root == b.root);
    out
}

fn sent_role(f: &Folder) -> bool {
    f.flagged == Some("\\Sent") || crate::mail::mailbox::role_by_name(&f.name) == Some("\\Sent")
}

/// The Sent folder inside a shared mailbox: the one its server flags \Sent (the shallowest), else a folder right under
/// its top named Sent, Sent Items, Sent Messages (or Sent in another language). `None`: it has none.
pub(crate) fn sent_folder_in(root: &str, folders: &[Folder]) -> Option<String> {
    let inside: Vec<&Folder> = folders
        .iter()
        .filter(|f| f.selectable && !f.delimiter.is_empty() && f.path.starts_with(&format!("{root}{}", f.delimiter)))
        .collect();
    let depth = |f: &Folder| f.path.matches(f.delimiter.as_str()).count();
    let mut flagged: Vec<&&Folder> = inside.iter().filter(|f| f.flagged == Some("\\Sent")).collect();
    flagged.sort_by(|a, b| depth(a).cmp(&depth(b)).then(a.path.cmp(&b.path)));
    if let Some(f) = flagged.first() {
        return Some(f.path.clone());
    }
    let child = |f: &&&Folder| parent(&f.path, &f.delimiter).as_deref() == Some(root);
    let plain = ["sent", "sent items", "sent messages"];
    let mut named: Vec<(usize, &String)> = inside
        .iter()
        .filter(child)
        .filter_map(|f| {
            let n = f.name.to_lowercase();
            if let Some(i) = plain.iter().position(|p| *p == n) {
                Some((i, &f.path))
            } else {
                (crate::mail::mailbox::role_by_name(&f.name) == Some("\\Sent")).then_some((plain.len(), &f.path))
            }
        })
        .collect();
    named.sort();
    named.first().map(|(_, p)| (*p).clone())
}

/// A shared mailbox's address from who its mail went to: for each message, the addresses the server delivered it to
/// (else those in To and Cc), without your own. One address must be on at least 60% of the messages (and at least
/// three), and on more than twice as many as any other; otherwise there is no telling, and `None`.
pub(crate) fn mailbox_address(messages: &[(Vec<String>, Vec<String>)], own: &HashSet<String>) -> Option<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut n = 0;
    for (delivered, to) in messages {
        let mine = |a: &&String| !own.contains(a.as_str()) && valid_email(a);
        let d: Vec<&String> = delivered.iter().filter(mine).collect();
        let pick: Vec<&String> = if d.is_empty() { to.iter().filter(mine).collect() } else { d };
        let pick: HashSet<&str> = pick.into_iter().map(String::as_str).collect();
        if pick.is_empty() {
            continue;
        }
        n += 1;
        for a in pick {
            *counts.entry(a).or_default() += 1;
        }
    }
    if n < AT_LEAST {
        return None;
    }
    let mut ranked: Vec<(&str, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let (best, count) = *ranked.first()?;
    let second = ranked.get(1).map_or(0, |r| r.1);
    (count >= AT_LEAST && count * 10 >= n * 6 && count > 2 * second).then(|| best.to_string())
}

/// Why a sent copy didn't go where its sender address keeps sent mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fallback {
    /// The folder isn't on the server (any more).
    Missing,
    /// You may not add messages to it (no `i` right, RFC 4314).
    NoRights,
    /// The server refused the copy, or the connection went.
    Failed,
}

impl Fallback {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Fallback::Missing => "missing",
            Fallback::NoRights => "rights",
            Fallback::Failed => "failed",
        }
    }
}

/// Whether a copy may be saved in a folder as the mirror knows it (`None`: not on the server). Rights not known (your
/// own folder, a server without ACL) count as allowed: saving it will tell.
pub(crate) fn may_save_in(folder: Option<(bool, Option<&str>)>) -> Result<(), Fallback> {
    match folder {
        None | Some((false, _)) => Err(Fallback::Missing),
        Some((true, Some(r))) if !r.contains('i') => Err(Fallback::NoRights),
        Some(_) => Ok(()),
    }
}

// --- kept in the settings table ---

fn get_json(c: &rusqlite::Connection, key: &str) -> rusqlite::Result<Option<Value>> {
    let v: Option<String> = c.query_row("select value from settings where key = ?1", [key], |r| r.get(0)).optional()?;
    Ok(v.and_then(|v| serde_json::from_str(&v).ok()))
}

fn set_json(c: &rusqlite::Connection, key: &str, v: &Value) -> rusqlite::Result<()> {
    c.execute(
        "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
        params![key, v.to_string()],
    )?;
    Ok(())
}

/// Every sender address's own place for sent mail, for the identities that still exist.
pub(crate) fn sent_folders(c: &rusqlite::Connection) -> rusqlite::Result<HashMap<String, String>> {
    let Some(Value::Object(m)) = get_json(c, SENT_FOLDERS)? else { return Ok(HashMap::new()) };
    Ok(m.into_iter().filter_map(|(k, v)| v.as_str().filter(|s| !s.is_empty()).map(|s| (k, s.to_string()))).collect())
}

/// Sets (or with `None`, clears) where a sender address keeps its sent mail; entries of identities that are gone go too.
pub(crate) fn set_sent_folder(c: &rusqlite::Connection, identity_id: &str, path: Option<&str>) -> rusqlite::Result<()> {
    let mut all = sent_folders(c)?;
    match path.filter(|p| !p.is_empty()) {
        Some(p) => all.insert(identity_id.to_string(), p.to_string()),
        None => all.remove(identity_id),
    };
    let alive: HashSet<String> = {
        let mut q = c.prepare("select id from identities")?;
        q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    all.retain(|k, _| alive.contains(k));
    set_json(c, SENT_FOLDERS, &serde_json::to_value(all).unwrap_or_default())
}

fn answered(c: &rusqlite::Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let Some(Value::Array(a)) = get_json(c, ANSWERED)? else { return Ok(Vec::new()) };
    Ok(a.iter()
        .filter_map(|v| Some((v.get("account")?.as_str()?.to_string(), v.get("root")?.as_str()?.to_string())))
        .collect())
}

/// Remembers that a shared mailbox was offered and answered, so it isn't offered again.
pub(crate) fn mark_answered(c: &rusqlite::Connection, account_id: &str, root: &str) -> rusqlite::Result<()> {
    let mut all = answered(c)?;
    if !all.iter().any(|(a, r)| a == account_id && r == root) {
        all.push((account_id.to_string(), root.to_string()));
    }
    // accounts that are gone take their answers with them
    let alive: HashSet<String> = {
        let mut q = c.prepare("select id from accounts")?;
        q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    all.retain(|(a, _)| alive.contains(a));
    let v: Vec<Value> = all.into_iter().map(|(a, r)| serde_json::json!({ "account": a, "root": r })).collect();
    set_json(c, ANSWERED, &Value::Array(v))
}

impl Core {
    /// `GET /api/accounts/:id/shared-senders`: the shared mailboxes of the account whose address is known for sure and
    /// that aren't a sender address yet nor answered before. Asks the mail server (the folder list, and who the newest
    /// mail in each shared Inbox went to).
    pub async fn shared_sender_suggestions(&self, account_id: &str) -> Result<Vec<Suggestion>, Error> {
        let a = account_id.to_string();
        type Mirrored = HashMap<String, (bool, Option<String>)>;
        let (own, done, mirrored): (HashSet<String>, Vec<String>, Mirrored) = self
            .read(move |c| {
                let mut q = c.prepare("select lower(email) from identities where account_id = ?1 union select lower(email) from accounts where id = ?1")?;
                let own = q.query_map([&a], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                let done = answered(c)?.into_iter().filter(|(x, _)| *x == a).map(|(_, r)| r).collect();
                let mut q = c.prepare("select path, selectable, rights from folders where account_id = ?1")?;
                let mirrored = q.query_map([&a], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<rusqlite::Result<_>>()?;
                Ok((own, done, mirrored))
            })
            .await?;
        // a shared Sent is offered only when the app knows it (the mirror's folder list) and you may add mail to it;
        // otherwise mail sent from the mailbox is saved in your own Sent
        let usable = |path: &String| may_save_in(mirrored.get(path).map(|(sel, r)| (*sel, r.as_deref()))).is_ok();
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = self.imap_session(&imap).await.map_err(crate::sync::refused)?;
        let r = async {
            let listed = s.list().await?;
            let folders: Vec<Folder> = listed
                .iter()
                .map(|f| Folder {
                    path: f.path.clone(),
                    name: f.name.clone(),
                    delimiter: f.delimiter.clone().unwrap_or_default(),
                    personal: f.namespace == crate::mail::mailbox::Namespace::Personal,
                    other_user: matches!(f.namespace, crate::mail::mailbox::Namespace::Other(_)),
                    selectable: f.selectable,
                    flagged: f.flagged,
                })
                .collect();
            let mut out = Vec::new();
            for m in mailboxes(&folders).into_iter().filter(|m| !done.contains(&m.root)) {
                // a mailbox that won't open (no read right) tells nothing
                if s.examine(&m.inbox).await.is_err() {
                    continue;
                }
                let mut uids = s.uid_search(crate::mail::imap::SearchKey::All).await?;
                uids.sort_unstable();
                let newest: Vec<u32> = uids.iter().rev().take(LOOK_AT).copied().collect();
                let blocks = s
                    .fetch_header_fields(&newest, &["TO", "CC", "DELIVERED-TO", "X-ORIGINAL-TO", "ENVELOPE-TO"])
                    .await?;
                s.unselect().await;
                let msgs: Vec<(Vec<String>, Vec<String>)> =
                    blocks.iter().map(|(_, b)| crate::mail::body::recipients_in_headers(b)).collect();
                let Some(address) = mailbox_address(&msgs, &own) else { continue };
                out.push(Suggestion {
                    address,
                    sent_folder: sent_folder_in(&m.root, &folders).filter(usable),
                    root: m.root,
                    name: m.name,
                });
            }
            Ok::<_, crate::mail::imap::ImapError>(out)
        }
        .await;
        self.imap_done(&imap, s).await;
        r.map_err(crate::sync::refused)
    }

    /// `POST /api/accounts/:id/shared-senders/decline`: no thanks; this shared mailbox isn't offered again.
    pub async fn decline_shared_sender(&self, account_id: &str, a: Answer) -> Result<(), Error> {
        let account = account_id.to_string();
        self.read(move |c| mark_answered(c, &account, &a.root)).await
    }

    /// Where mail sent as `from` keeps its copy, when not in your own Sent: the folder set for that sender address.
    pub(crate) async fn sent_folder_for(&self, account_id: &str, from: &str) -> Result<Option<String>, Error> {
        let (a, f) = (account_id.to_string(), from.to_string());
        self.read(move |c| {
            let id: Option<String> = c
                .query_row(
                    "select id from identities where account_id = ?1 and lower(email) = lower(?2)",
                    [&a, &f],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(id.and_then(|id| sent_folders(c).ok()?.remove(&id)))
        })
        .await
    }

    /// Whether a sent copy may go into `path`: on the server, and (with ACL) your rights there include adding messages.
    /// Your rights in someone else's folder are asked again now (MYRIGHTS); when that can't be asked, the last known
    /// ones count.
    pub(crate) async fn may_save_sent_in(
        &self,
        account_id: &str,
        imap: &crate::mail::Server,
        path: &str,
    ) -> Result<(), Fallback> {
        let (a, p) = (account_id.to_string(), path.to_string());
        let known = self
            .read(move |c| {
                c.query_row(
                    "select f.selectable, f.rights, f.namespace <> 'personal', a.supports_acl from folders f join accounts a on a.id = f.account_id
                     where f.account_id = ?1 and f.path = ?2",
                    [&a, &p],
                    |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?)),
                )
                .optional()
            })
            .await
            .map_err(|_| Fallback::Failed)?;
        let Some((selectable, mut rights, shared, acl)) = known else { return Err(Fallback::Missing) };
        if selectable
            && shared
            && acl
            && let Ok(mut s) = AclSession::open(imap).await
        {
            if let Ok(Some(now)) = s.my_rights(path).await {
                rights = Some(now);
            }
            s.logout().await;
        }
        may_save_in(Some((selectable, rights.as_deref())))
    }

    /// Tells the windows that a sent copy went to your own Sent (or nowhere, when you have none) instead of `folder`.
    pub(crate) fn tell_sent_copy_moved(&self, account_id: &str, folder: &str, why: Fallback, saved: bool) {
        crate::note!(
            "a sent copy could not be saved in the sender's own folder ({}), saved in Sent: {saved}",
            why.word()
        );
        self.publish(Event::SentCopy {
            account_id: account_id.into(),
            folder: folder.into(),
            reason: why.word().into(),
            saved,
            error: None,
            draft_kept: false,
        });
    }

    /// Tells the user that a message went but no copy of it could be saved (`draft_kept`: its draft stays in Drafts,
    /// as the copy of what was sent).
    pub(crate) fn tell_copy_not_saved(&self, account_id: &str, u: crate::compose::Unsaved, draft_kept: bool) {
        self.publish(Event::SentCopy {
            account_id: account_id.into(),
            folder: u.folder,
            reason: u.reason.into(),
            saved: false,
            error: u.error,
            draft_kept,
        });
    }
}

/// A folder path an identity may keep sent mail in: one of the account's folders.
pub(crate) fn check_sent_folder(c: &rusqlite::Connection, account_id: &str, path: &str) -> Result<(), Error> {
    if path.is_empty() {
        return Ok(());
    }
    let found: bool = c
        .query_row(
            "select exists (select 1 from folders where account_id = ?1 and path = ?2 and selectable)",
            [account_id, path],
            |r| r.get(0),
        )
        .map_err(crate::store::StoreError::from)?;
    if found { Ok(()) } else { Err(Error::Refused(Refusal::BadInput, "That folder isn't on the mail server".into())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, personal: bool, flagged: Option<&'static str>) -> Folder {
        Folder {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            delimiter: "/".into(),
            personal,
            other_user: path.starts_with("Shared/"),
            selectable: true,
            flagged,
        }
    }

    fn list() -> Vec<Folder> {
        vec![
            f("INBOX", true, None),
            f("Sent", true, Some("\\Sent")),
            f("Shared/support/INBOX", false, None),
            f("Shared/support/Sent Items", false, None),
            f("Shared/support/Archive/Sent", false, None),
            f("Shared/bo/Team", false, None),
            f("Shared/eva", false, None),
            f("Public/sales", false, None),
            f("Public/sales/Skickat", false, None),
            f("Public/news", false, None),
        ]
    }

    #[test]
    fn shared_mailboxes_are_those_with_an_inbox_or_a_sent_folder() {
        let m = mailboxes(&list());
        let roots: Vec<(&str, &str, &str)> =
            m.iter().map(|m| (m.root.as_str(), m.inbox.as_str(), m.name.as_str())).collect();
        // eva's top folder is her Inbox (as Dovecot lists it); bo's Team folder and the public news folder are only
        // shared folders
        assert_eq!(
            roots,
            [
                ("Public/sales", "Public/sales", "sales"),
                ("Shared/eva", "Shared/eva", "eva"),
                ("Shared/support", "Shared/support/INBOX", "support")
            ]
        );
    }

    #[test]
    fn the_sent_folder_is_the_flagged_one_else_one_named_sent_right_under_the_top() {
        let mut l = list();
        assert_eq!(sent_folder_in("Shared/support", &l).as_deref(), Some("Shared/support/Sent Items"));
        assert_eq!(sent_folder_in("Public/sales", &l).as_deref(), Some("Public/sales/Skickat"));
        // a plain "Sent" wins over other names; deeper folders named Sent don't count
        l.push(f("Shared/support/Sent", false, None));
        assert_eq!(sent_folder_in("Shared/support", &l).as_deref(), Some("Shared/support/Sent"));
        // the server's flag wins over every name, at any depth
        l.push(f("Shared/support/Outgoing", false, Some("\\Sent")));
        assert_eq!(sent_folder_in("Shared/support", &l).as_deref(), Some("Shared/support/Outgoing"));
        // none: your own Sent is used
        assert_eq!(sent_folder_in("Shared/bo", &l), None);
        // a folder that can't hold mail doesn't count
        let mut l = list();
        l.iter_mut().filter(|x| x.path.ends_with("Sent Items")).for_each(|x| x.selectable = false);
        assert_eq!(sent_folder_in("Shared/support", &l), None);
        // a mailbox whose top shares a beginning with another isn't mixed up with it
        let l = vec![f("Shared/supporters/Sent", false, None)];
        assert_eq!(sent_folder_in("Shared/support", &l), None);
    }

    fn m(delivered: &[&str], to: &[&str]) -> (Vec<String>, Vec<String>) {
        (delivered.iter().map(|s| s.to_string()).collect(), to.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn the_address_most_mail_went_to_or_none() {
        let own: HashSet<String> = ["me@example.test".to_string()].into();
        // delivered to the mailbox, whatever To says (Bcc, lists)
        let mail = [
            m(&["support@example.test"], &["list@x.test"]),
            m(&["support@example.test"], &["me@example.test", "bo@x.test"]),
            m(&[], &["support@example.test", "me@example.test"]),
            m(&[], &["support@example.test"]),
        ];
        assert_eq!(mailbox_address(&mail, &own).as_deref(), Some("support@example.test"));
        // too little mail to tell
        assert_eq!(mailbox_address(&mail[..2], &own), None);
        // your own address never counts
        let mine = [m(&[], &["me@example.test"]), m(&[], &["me@example.test"]), m(&[], &["me@example.test"])];
        assert_eq!(mailbox_address(&mine, &own), None);
        // two addresses about as often: no telling
        let mixed = [
            m(&[], &["a@example.test"]),
            m(&[], &["a@example.test"]),
            m(&[], &["a@example.test"]),
            m(&[], &["b@example.test"]),
            m(&[], &["b@example.test"]),
        ];
        assert_eq!(mailbox_address(&mixed, &own), None);
        // the same two on every message: no telling either
        let both = vec![m(&[], &["a@example.test", "b@example.test"]); 4];
        assert_eq!(mailbox_address(&both, &own), None);
        // under 60%: no telling
        let thin = [
            m(&[], &["a@example.test"]),
            m(&[], &["a@example.test"]),
            m(&[], &["a@example.test"]),
            m(&[], &["b@example.test"]),
            m(&[], &["c@example.test"]),
            m(&[], &["d@example.test"]),
        ];
        assert_eq!(mailbox_address(&thin, &own), None);
        // what isn't an address doesn't count
        let junk = vec![m(&["x@y"], &["undisclosed-recipients:;"]); 5];
        assert_eq!(mailbox_address(&junk, &own), None);
    }

    #[test]
    fn a_copy_goes_where_it_may() {
        assert_eq!(may_save_in(None), Err(Fallback::Missing));
        assert_eq!(may_save_in(Some((false, None))), Err(Fallback::Missing));
        assert_eq!(may_save_in(Some((true, Some("lrs")))), Err(Fallback::NoRights));
        assert_eq!(may_save_in(Some((true, Some("lrswi")))), Ok(()));
        // rights not known: saving will tell
        assert_eq!(may_save_in(Some((true, None))), Ok(()));
    }

    #[test]
    fn settings_are_kept_and_tidied() {
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "create table settings (key text primary key, value text not null);
             create table accounts (id text primary key);
             create table identities (id text primary key, account_id text);
             insert into accounts values ('a'), ('b');
             insert into identities values ('i1', 'a'), ('i2', 'a');",
        )
        .unwrap();
        let c = &mut c;
        set_sent_folder(c, "i1", Some("Shared/support/Sent")).unwrap();
        set_sent_folder(c, "i2", Some("Archive")).unwrap();
        set_sent_folder(c, "i2", Some("")).unwrap();
        assert_eq!(sent_folders(c).unwrap(), HashMap::from([("i1".to_string(), "Shared/support/Sent".to_string())]));
        c.execute("delete from identities where id = 'i1'", []).unwrap();
        set_sent_folder(c, "i2", None).unwrap();
        assert!(sent_folders(c).unwrap().is_empty());
        mark_answered(c, "a", "Shared/support").unwrap();
        mark_answered(c, "a", "Shared/support").unwrap();
        mark_answered(c, "b", "Public/sales").unwrap();
        assert_eq!(answered(c).unwrap().len(), 2);
        c.execute("delete from accounts where id = 'b'", []).unwrap();
        mark_answered(c, "a", "Public/x").unwrap();
        assert_eq!(answered(c).unwrap(), [("a".into(), "Shared/support".into()), ("a".into(), "Public/x".into())]);
    }
}
