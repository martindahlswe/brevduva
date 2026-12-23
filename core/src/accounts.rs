//! Mail accounts and their sender identities (NCMail's `/api/accounts` and `/api/accounts/:id/identities`): the same
//! rules, on SQLite. One person, so no owner column.

use crate::store::rusqlite::{self, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::mail::{Security, Server, TestResult};
use crate::store::{self, iso, new_id, now_ms};
use crate::{Core, Error, Issue, Refusal, blocking};

/// Mail accounts one person may add. Each one holds IMAP connections and a mirror.
pub const MAX_ACCOUNTS: i64 = 20;

/// A server as the account form sends it. The password may be blank when editing or testing (keep the stored one).
#[derive(Clone, Deserialize)]
pub struct ServerInput {
    pub host: String,
    pub port: i64,
    pub security: String,
    pub username: String,
    #[serde(default)]
    pub password: String,
}

/// A server as the page sees it: never the password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerSummary {
    pub host: String,
    pub port: i64,
    pub security: String,
    pub username: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    pub name: String,
    pub sender_name: Option<String>,
    pub email: String,
    pub imap: ServerInput,
    pub smtp: ServerInput,
    #[serde(default)]
    pub sync_months: Option<i64>,
}

#[derive(Clone, Deserialize)]
pub struct AccountUpdate {
    pub name: String,
    pub email: String,
    pub imap: ServerInput,
    pub smtp: ServerInput,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestInput {
    pub account_id: Option<String>,
    pub imap: ServerInput,
    pub smtp: ServerInput,
}

/// An address the account can send as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub email: String,
    pub is_default: bool,
    pub signature_html: String,
    pub signature_text: String,
    pub signature_is_html: bool,
    pub reply_to: String,
    /// The folder mail sent from it is saved in; `None` (left out, as NCMail's answer has no such field): your own Sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_folder: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityInput {
    pub name: Option<String>,
    pub email: Option<String>,
    pub signature_html: Option<String>,
    pub signature_text: Option<String>,
    pub signature_is_html: Option<bool>,
    pub reply_to: Option<String>,
    pub is_default: Option<bool>,
    /// The folder mail sent from it is saved in; "" for your own Sent.
    pub sent_folder: Option<String>,
    /// Added from this shared mailbox's suggestion (its top folder): it isn't offered again.
    pub shared_root: Option<String>,
}

/// An account as the page sees it (NCMail's `AccountSummary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub name: String,
    pub email: String,
    pub identities: Vec<Identity>,
    pub index_bodies: bool,
    pub supports_acl: bool,
    pub imap: ServerSummary,
    pub smtp: ServerSummary,
    pub created_at: String,
}

/// An edited account, and whether its mailbox changed (its mirror is then synced again from the start).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Updated {
    #[serde(flatten)]
    pub account: Account,
    pub resynced: bool,
}

// --- checks, with zod's words where the page could show them ---

fn issue(path: &[&str], message: &str) -> Issue {
    Issue { path: path.iter().map(|s| s.to_string()).collect(), message: message.into() }
}

/// An email address as zod's `.email()` accepts it.
pub fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.rsplit_once('@') else { return false };
    let local_ok = !local.is_empty()
        && !local.starts_with('.')
        && !s.contains("..")
        && local.chars().all(|c| c.is_ascii_alphanumeric() || "_'+-.".contains(c))
        && local.chars().last().is_some_and(|c| c.is_ascii_alphanumeric() || "_+-".contains(c));
    let labels: Vec<&str> = domain.split('.').collect();
    let domain_ok = labels.len() >= 2
        && labels[..labels.len() - 1].iter().all(|l| {
            l.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        && labels.last().is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()));
    local_ok && domain_ok
}

fn check_server(s: &ServerInput, at: &str, need_password: bool, issues: &mut Vec<Issue>) {
    if s.host.is_empty() {
        issues.push(issue(&[at, "host"], "String must contain at least 1 character(s)"));
    }
    if !(1..=65535).contains(&s.port) {
        issues.push(issue(&[at, "port"], "Port must be between 1 and 65535"));
    }
    if Security::parse(&s.security).is_none() {
        issues.push(issue(&[at, "security"], "Invalid enum value. Expected 'tls' | 'starttls' | 'none'"));
    }
    if s.username.is_empty() {
        issues.push(issue(&[at, "username"], "String must contain at least 1 character(s)"));
    }
    if need_password && s.password.is_empty() {
        issues.push(issue(&[at, "password"], "String must contain at least 1 character(s)"));
    }
}

fn done(issues: Vec<Issue>) -> Result<(), Error> {
    if issues.is_empty() { Ok(()) } else { Err(Error::Invalid(issues)) }
}

fn refused(r: Refusal, s: &str) -> Error {
    Error::Refused(r, s.into())
}

fn to_server(s: &ServerInput) -> Server {
    Server {
        host: s.host.clone(),
        port: s.port as u16,
        security: Security::parse(&s.security).unwrap_or(Security::Tls),
        username: s.username.clone(),
        password: s.password.clone(),
    }
}

/// The same server and login: a blank password may then keep the stored one.
fn same_server(a: &ServerInput, b: &Server) -> bool {
    a.host.trim().eq_ignore_ascii_case(b.host.trim()) && a.port == i64::from(b.port) && a.username == b.username
}

fn check_identity(b: &IdentityInput, partial: bool, issues: &mut Vec<Issue>) {
    match &b.name {
        Some(n) if n.is_empty() => issues.push(issue(&["name"], "String must contain at least 1 character(s)")),
        // the name goes into the From line of every message: one line of text
        Some(n) if n.chars().any(|c| c.is_control()) => issues.push(issue(&["name"], "Invalid input")),
        None if !partial => issues.push(issue(&["name"], "Required")),
        _ => {}
    }
    match &b.email {
        Some(e) if !valid_email(e) => issues.push(issue(&["email"], "Invalid email")),
        None if !partial => issues.push(issue(&["email"], "Required")),
        _ => {}
    }
    if b.signature_html.as_ref().is_some_and(|s| s.encode_utf16().count() > 400_000) {
        issues.push(issue(&["signatureHtml"], "String must contain at most 400000 character(s)"));
    }
    if b.signature_text.as_ref().is_some_and(|s| s.encode_utf16().count() > 20_000) {
        issues.push(issue(&["signatureText"], "String must contain at most 20000 character(s)"));
    }
    if b.reply_to.as_ref().is_some_and(|r| !r.is_empty() && !valid_email(r)) {
        issues.push(issue(&["replyTo"], "Invalid email"));
    }
}

// --- rows ---

fn identity(r: &Row) -> rusqlite::Result<Identity> {
    Ok(Identity {
        id: r.get("id")?,
        account_id: r.get("account_id")?,
        name: r.get("name")?,
        email: r.get("email")?,
        is_default: r.get("is_default")?,
        signature_html: r.get("signature_html")?,
        signature_text: r.get("signature_text")?,
        signature_is_html: r.get("signature_is_html")?,
        reply_to: r.get("reply_to")?,
        sent_folder: None,
    })
}

/// Fills in where each sender address keeps its sent mail (kept apart from the identities table: see shared_senders.rs).
fn with_sent_folders(c: &rusqlite::Connection, mut list: Vec<Identity>) -> rusqlite::Result<Vec<Identity>> {
    let sent = crate::shared_senders::sent_folders(c)?;
    for i in &mut list {
        i.sent_folder = sent.get(&i.id).cloned();
    }
    Ok(list)
}

fn identity_by_id(c: &rusqlite::Connection, id: &str) -> rusqlite::Result<Identity> {
    let i = c.query_row("select * from identities where id = ?1", [id], identity)?;
    Ok(with_sent_folders(c, vec![i])?.remove(0))
}

fn server_summary(r: &Row, p: &str) -> rusqlite::Result<ServerSummary> {
    Ok(ServerSummary {
        host: r.get(format!("{p}_host").as_str())?,
        port: r.get(format!("{p}_port").as_str())?,
        security: r.get(format!("{p}_security").as_str())?,
        username: r.get(format!("{p}_username").as_str())?,
    })
}

fn account(r: &Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get("id")?,
        name: r.get("name")?,
        email: r.get("email")?,
        identities: Vec::new(),
        index_bodies: r.get("index_bodies")?,
        supports_acl: r.get("supports_acl")?,
        imap: server_summary(r, "imap")?,
        smtp: server_summary(r, "smtp")?,
        created_at: iso(r.get("created_at")?),
    })
}

const IDENTITY_ORDER: &str = "order by is_default desc, created_at, rowid";

fn identities_of(c: &rusqlite::Connection, account_id: &str) -> rusqlite::Result<Vec<Identity>> {
    let mut q = c.prepare(&format!("select * from identities where account_id = ?1 {IDENTITY_ORDER}"))?;
    let list = q.query_map([account_id], identity)?.collect::<rusqlite::Result<Vec<_>>>()?;
    with_sent_folders(c, list)
}

fn account_by_id(c: &rusqlite::Connection, id: &str) -> rusqlite::Result<Option<Account>> {
    let Some(mut a) = c.query_row("select * from accounts where id = ?1", [id], account).optional()? else {
        return Ok(None);
    };
    a.identities = identities_of(c, id)?;
    Ok(Some(a))
}

fn unique_violation(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE)
}

const SAME_ADDRESS: &str = "That address is already configured for this account";

impl Core {
    /// Every account, oldest first, each with its identities (the default first).
    pub async fn accounts(&self) -> Result<Vec<Account>, Error> {
        let store = self.store.clone();
        Ok(blocking(move || {
            store.with(|c| -> rusqlite::Result<Vec<Account>> {
                let mut q = c.prepare("select * from accounts order by created_at, rowid")?;
                let mut all: Vec<Account> = q.query_map([], account)?.collect::<rusqlite::Result<_>>()?;
                for a in &mut all {
                    a.identities = identities_of(c, &a.id)?;
                }
                Ok(all)
            })
        })
        .await?
        .map_err(store::StoreError::from)?)
    }

    /// Adds an account, with its address as its first (default) identity, and starts its first sync.
    pub async fn add_account(&self, a: AccountInput) -> Result<Account, Error> {
        let account = self.add_account_now(a).await?;
        let (core, id) = (self.clone(), account.id.clone());
        tokio::spawn(async move {
            if let Err(e) = core.sync_account(&id).await {
                crate::note!("the first sync of an account failed: {e}");
            }
            core.reconcile_idle().await;
        });
        Ok(account)
    }

    async fn add_account_now(&self, a: AccountInput) -> Result<Account, Error> {
        let mut issues = Vec::new();
        if a.name.is_empty() {
            issues.push(issue(&["name"], "String must contain at least 1 character(s)"));
        }
        if a.sender_name.as_ref().is_some_and(String::is_empty) {
            issues.push(issue(&["senderName"], "String must contain at least 1 character(s)"));
        }
        if !valid_email(&a.email) {
            issues.push(issue(&["email"], "Invalid email"));
        }
        check_server(&a.imap, "imap", true, &mut issues);
        check_server(&a.smtp, "smtp", true, &mut issues);
        if a.sync_months.is_some_and(|m| !(0..=600).contains(&m)) {
            issues.push(issue(&["syncMonths"], "Number must be between 0 and 600"));
        }
        done(issues)?;
        let imap_pw = self.secrets.seal(&a.imap.password)?;
        let smtp_pw = self.secrets.seal(&a.smtp.password)?;
        let store = self.store.clone();
        blocking(move || {
            store.with(|c| -> Result<Account, Error> {
                let tx = c.transaction().map_err(store::StoreError::from)?;
                let n: i64 = tx.query_row("select count(*) from accounts", [], |r| r.get(0)).map_err(store::StoreError::from)?;
                if n >= MAX_ACCOUNTS {
                    return Err(refused(
                        Refusal::Conflict,
                        &format!("You can have at most {MAX_ACCOUNTS} mail accounts. Remove one to add another."),
                    ));
                }
                let (id, now) = (new_id(), now_ms());
                tx.execute(
                    "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, sync_months, created_at)
                     values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                    params![id, a.name, a.email, a.imap.host, a.imap.port, a.imap.security, a.imap.username, imap_pw,
                        a.smtp.host, a.smtp.port, a.smtp.security, a.smtp.username, smtp_pw, a.sync_months, now],
                )
                .map_err(store::StoreError::from)?;
                tx.execute(
                    "insert into identities (id, account_id, name, email, is_default, created_at) values (?1, ?2, ?3, ?4, 1, ?5)",
                    params![new_id(), id, a.sender_name.as_deref().unwrap_or(&a.name), a.email, now],
                )
                .map_err(store::StoreError::from)?;
                let account = account_by_id(&tx, &id).map_err(store::StoreError::from)?.expect("just added");
                tx.commit().map_err(store::StoreError::from)?;
                Ok(account)
            })
        })
        .await?
    }

    /// The account's servers with their passwords (for connecting).
    pub async fn account_servers(&self, id: &str) -> Result<(Server, Server), Error> {
        let (store, id) = (self.store.clone(), id.to_string());
        let row = blocking(move || {
            store.with(|c| {
                c.query_row(
                    "select imap_host, imap_port, imap_security, imap_username, imap_password_enc,
                            smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc from accounts where id = ?1",
                    [&id],
                    |r| {
                        let s = |i: usize| -> rusqlite::Result<(String, i64, String, String, String)> {
                            Ok((r.get(i)?, r.get(i + 1)?, r.get(i + 2)?, r.get(i + 3)?, r.get(i + 4)?))
                        };
                        Ok((s(0)?, s(5)?))
                    },
                )
                .optional()
            })
        })
        .await?
        .map_err(store::StoreError::from)?;
        let Some((i, s)) = row else { return Err(refused(Refusal::NotFound, "Account not found")) };
        let server =
            |(host, port, security, username, enc): (String, i64, String, String, String)| -> Result<Server, Error> {
                Ok(Server {
                    host,
                    port: port as u16,
                    security: Security::parse(&security).unwrap_or(Security::Tls),
                    username,
                    password: self.secrets.open(&enc)?,
                })
            };
        Ok((server(i)?, server(s)?))
    }

    /// Edits an account. Blank passwords keep the stored ones, but only for the same server and login. If the IMAP
    /// server or login changed, the mirror belongs to another mailbox: it is dropped and synced again.
    pub async fn update_account(&self, id: &str, a: AccountUpdate) -> Result<Updated, Error> {
        let mut issues = Vec::new();
        if a.name.is_empty() {
            issues.push(issue(&["name"], "String must contain at least 1 character(s)"));
        }
        if !valid_email(&a.email) {
            issues.push(issue(&["email"], "Invalid email"));
        }
        check_server(&a.imap, "imap", false, &mut issues);
        check_server(&a.smtp, "smtp", false, &mut issues);
        done(issues)?;
        let (cur_imap, cur_smtp) = self.account_servers(id).await?;
        if a.imap.password.is_empty() && !same_server(&a.imap, &cur_imap) {
            return Err(refused(Refusal::BadInput, "Enter the password for the new mail server."));
        }
        if a.smtp.password.is_empty() && !same_server(&a.smtp, &cur_smtp) {
            return Err(refused(Refusal::BadInput, "Enter the password for the new outgoing mail server."));
        }
        let seal = |s: &ServerInput, cur: &Server| {
            self.secrets.seal(if s.password.is_empty() { &cur.password } else { &s.password })
        };
        let (imap_pw, smtp_pw) = (seal(&a.imap, &cur_imap)?, seal(&a.smtp, &cur_smtp)?);
        let resynced = !a.imap.host.eq_ignore_ascii_case(&cur_imap.host)
            || a.imap.username.to_lowercase() != cur_imap.username.to_lowercase();
        let moved = (!a.imap.host.trim().eq_ignore_ascii_case(cur_imap.host.trim())).then(|| cur_imap.host.clone());
        let (store, id) = (self.store.clone(), id.to_string());
        let account = blocking(move || {
            store.with(|c| -> Result<Account, Error> {
                let tx = c.transaction().map_err(store::StoreError::from)?;
                let old_email: Option<String> = tx
                    .query_row("select email from accounts where id = ?1", [&id], |r| r.get(0))
                    .optional()
                    .map_err(store::StoreError::from)?;
                let Some(old_email) = old_email else { return Err(refused(Refusal::NotFound, "Account not found")) };
                tx.execute(
                    "update accounts set name = ?2, email = ?3,
                       imap_host = ?4, imap_port = ?5, imap_security = ?6, imap_username = ?7, imap_password_enc = ?8,
                       smtp_host = ?9, smtp_port = ?10, smtp_security = ?11, smtp_username = ?12, smtp_password_enc = ?13
                     where id = ?1",
                    params![id, a.name, a.email, a.imap.host, a.imap.port, a.imap.security, a.imap.username, imap_pw,
                        a.smtp.host, a.smtp.port, a.smtp.security, a.smtp.username, smtp_pw],
                )
                .map_err(store::StoreError::from)?;
                // the account's email is also one of its sender addresses: keep them in step
                if a.email.to_lowercase() != old_email.to_lowercase() {
                    let find = |email: &str| {
                        tx.query_row(
                            "select id, is_default from identities where account_id = ?1 and lower(email) = lower(?2)",
                            [&id, email],
                            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
                        )
                        .optional()
                    };
                    let (old, dup) = (find(&old_email).map_err(store::StoreError::from)?, find(&a.email).map_err(store::StoreError::from)?);
                    let r = match (old, dup) {
                        // the new address is already a sender address: fold the old one into it
                        (Some((old_id, was_default)), Some((dup_id, _))) => tx
                            .execute("delete from identities where id = ?1", [&old_id])
                            .and_then(|_| {
                                if was_default {
                                    tx.execute("update identities set is_default = 1 where id = ?1", [&dup_id])
                                } else {
                                    Ok(0)
                                }
                            }),
                        (Some((old_id, _)), None) => tx.execute("update identities set email = ?2 where id = ?1", [&old_id, &a.email]),
                        (None, None) => tx.execute(
                            "insert into identities (id, account_id, name, email, is_default, created_at)
                             values (?1, ?2, ?3, ?4, not exists (select 1 from identities where account_id = ?2), ?5)",
                            params![new_id(), id, a.name, a.email, now_ms()],
                        ),
                        (None, Some(_)) => Ok(0),
                    };
                    r.map_err(store::StoreError::from)?;
                }
                // a filter login of its own saved without a server was for the mail server as it was: it stays with
                // that one rather than going to the new server
                if let Some(old_host) = &moved {
                    tx.execute(
                        "update sieve_settings set host = ?2 where account_id = ?1 and host = '' and username <> '' and password_enc is not null",
                        params![id, old_host],
                    )
                    .map_err(store::StoreError::from)?;
                }
                // another mailbox: the mirror belongs to the old one (messages cascade)
                if resynced {
                    tx.execute("delete from folders where account_id = ?1", [&id]).map_err(store::StoreError::from)?;
                }
                let account = account_by_id(&tx, &id).map_err(store::StoreError::from)?.expect("just edited");
                tx.commit().map_err(store::StoreError::from)?;
                Ok(account)
            })
        })
        .await??;
        // its IDLE connection starts again with the new settings (as NCMail does on every edit)
        let (core, id) = (self.clone(), account.id.clone());
        tokio::spawn(async move {
            core.restart_idle(&id).await;
            if resynced {
                let _ = core.sync_account(&id).await;
            }
        });
        Ok(Updated { account, resynced })
    }

    /// Removes an account with everything of it (identities, folders, messages), and stops its IDLE connection. An
    /// unknown id is already gone.
    pub async fn remove_account(&self, id: &str) -> Result<(), Error> {
        let (store, id) = (self.store.clone(), id.to_string());
        blocking(move || {
            store.with(|c| {
                c.execute("delete from settings where key = ?1", [crate::sync::prefix_key(&id)])?;
                for key in [
                    crate::filters_nc::route_key(&id),
                    crate::filters_nc::nc_account_key(&id),
                    format!("sieve-via:{id}"),
                    crate::reading::offline_key(&id),
                    crate::reading::unfinished_key(&id),
                    crate::authserv::seen_key(&id),
                ] {
                    c.execute("delete from settings where key = ?1", [key])?;
                }
                c.execute("delete from accounts where id = ?1", [&id])
            })
        })
        .await?
        .map_err(store::StoreError::from)?;
        self.reconcile_idle().await;
        // its mail leaves Spotlight too
        self.spotlight_wake().notify_one();
        Ok(())
    }

    /// Signs in to both servers with the given settings. When editing (`account_id`), a blank password means the
    /// stored one, but only for the same server and login it was entered for: a stored password is never sent to a
    /// server named for the first time.
    pub async fn test_servers(&self, t: TestInput) -> Result<TestResult, Error> {
        let mut issues = Vec::new();
        if t.account_id.as_ref().is_some_and(|id| !store::is_id(id)) {
            issues.push(issue(&["accountId"], "Invalid uuid"));
        }
        check_server(&t.imap, "imap", false, &mut issues);
        check_server(&t.smtp, "smtp", false, &mut issues);
        done(issues)?;
        let (mut imap, mut smtp) = (to_server(&t.imap), to_server(&t.smtp));
        if let Some(id) = &t.account_id
            && (imap.password.is_empty() || smtp.password.is_empty())
        {
            let (si, ss) = self.account_servers(id).await?;
            if imap.password.is_empty() && same_server(&t.imap, &si) {
                imap.password = si.password;
            }
            if smtp.password.is_empty() && same_server(&t.smtp, &ss) {
                smtp.password = ss.password;
            }
        }
        if imap.password.is_empty() || smtp.password.is_empty() {
            return Err(refused(Refusal::BadInput, "Enter the password for both servers"));
        }
        Ok(crate::mail::test_servers(&imap, &smtp).await)
    }

    /// The account's sender identities, the default first.
    pub async fn identities(&self, account_id: &str) -> Result<Vec<Identity>, Error> {
        let (store, id) = (self.store.clone(), account_id.to_string());
        Ok(blocking(move || store.with(|c| identities_of(c, &id))).await?.map_err(store::StoreError::from)?)
    }

    /// Adds a sender address (the default if it's the account's first).
    pub async fn add_identity(&self, account_id: &str, b: IdentityInput) -> Result<Identity, Error> {
        let mut issues = Vec::new();
        check_identity(&b, false, &mut issues);
        done(issues)?;
        let html = b
            .signature_html
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(crate::mail::signature::clean)
            .unwrap_or_default();
        let (store, account_id) = (self.store.clone(), account_id.to_string());
        blocking(move || {
            store.with(|c| -> Result<Identity, Error> {
                let exists: bool = c
                    .query_row("select exists (select 1 from accounts where id = ?1)", [&account_id], |r| r.get(0))
                    .map_err(store::StoreError::from)?;
                if !exists {
                    return Err(refused(Refusal::NotFound, "Account not found"));
                }
                if let Some(p) = &b.sent_folder {
                    crate::shared_senders::check_sent_folder(c, &account_id, p)?;
                }
                let id = new_id();
                let r = c.execute(
                    "insert into identities (id, account_id, name, email, is_default, signature_html, signature_text, reply_to, signature_is_html, created_at)
                     values (?1, ?2, ?3, ?4, not exists (select 1 from identities where account_id = ?2), ?5, ?6, ?7, ?8, ?9)",
                    params![id, account_id, b.name, b.email, html, b.signature_text.unwrap_or_default(),
                        b.reply_to.unwrap_or_default(), b.signature_is_html.unwrap_or(false), now_ms()],
                );
                match r {
                    Err(e) if unique_violation(&e) => return Err(refused(Refusal::Conflict, SAME_ADDRESS)),
                    r => r.map_err(store::StoreError::from)?,
                };
                if b.sent_folder.is_some() {
                    crate::shared_senders::set_sent_folder(c, &id, b.sent_folder.as_deref()).map_err(store::StoreError::from)?;
                }
                if let Some(root) = &b.shared_root {
                    crate::shared_senders::mark_answered(c, &account_id, root).map_err(store::StoreError::from)?;
                }
                Ok(identity_by_id(c, &id).map_err(store::StoreError::from)?)
            })
        })
        .await?
    }

    /// Changes what's sent of a sender address; `is_default: true` makes it the default.
    pub async fn update_identity(
        &self,
        account_id: &str,
        identity_id: &str,
        b: IdentityInput,
    ) -> Result<Identity, Error> {
        let mut issues = Vec::new();
        check_identity(&b, true, &mut issues);
        done(issues)?;
        let html = b.signature_html.as_deref().map(crate::mail::signature::clean);
        let (store, account_id, identity_id) = (self.store.clone(), account_id.to_string(), identity_id.to_string());
        blocking(move || {
            store.with(|c| -> Result<Identity, Error> {
                let tx = c.transaction().map_err(store::StoreError::from)?;
                let cur: Option<bool> = tx
                    .query_row(
                        "select is_default from identities where id = ?1 and account_id = ?2",
                        [&identity_id, &account_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(store::StoreError::from)?;
                let Some(cur_default) = cur else { return Err(refused(Refusal::NotFound, "Identity not found")) };
                if let Some(p) = &b.sent_folder {
                    crate::shared_senders::check_sent_folder(&tx, &account_id, p)?;
                    crate::shared_senders::set_sent_folder(&tx, &identity_id, Some(p))
                        .map_err(store::StoreError::from)?;
                }
                match b.is_default {
                    Some(true) => {
                        tx.execute("update identities set is_default = 0 where account_id = ?1", [&account_id])
                            .map_err(store::StoreError::from)?;
                    }
                    Some(false) if cur_default => {
                        return Err(refused(Refusal::BadInput, "Pick another identity as default instead"));
                    }
                    _ => {}
                }
                let r = tx.execute(
                    "update identities set name = coalesce(?3, name), email = coalesce(?4, email),
                       is_default = case when ?5 is 1 then 1 else is_default end,
                       signature_html = coalesce(?6, signature_html), signature_text = coalesce(?7, signature_text),
                       reply_to = coalesce(?8, reply_to), signature_is_html = coalesce(?9, signature_is_html)
                     where id = ?1 and account_id = ?2",
                    params![
                        identity_id,
                        account_id,
                        b.name,
                        b.email,
                        b.is_default,
                        html,
                        b.signature_text,
                        b.reply_to,
                        b.signature_is_html
                    ],
                );
                match r {
                    Err(e) if unique_violation(&e) => return Err(refused(Refusal::Conflict, SAME_ADDRESS)),
                    r => r.map_err(store::StoreError::from)?,
                };
                let out = identity_by_id(&tx, &identity_id).map_err(store::StoreError::from)?;
                tx.commit().map_err(store::StoreError::from)?;
                Ok(out)
            })
        })
        .await?
    }

    /// Removes a sender address; the account keeps at least one, and the next oldest becomes the default.
    pub async fn remove_identity(&self, account_id: &str, identity_id: &str) -> Result<(), Error> {
        let (store, account_id, identity_id) = (self.store.clone(), account_id.to_string(), identity_id.to_string());
        blocking(move || {
            store.with(|c| -> Result<(), Error> {
                let tx = c.transaction().map_err(store::StoreError::from)?;
                let all: Vec<(String, bool)> = {
                    let mut q = tx
                        .prepare(
                            "select id, is_default from identities where account_id = ?1 order by created_at, rowid",
                        )
                        .map_err(store::StoreError::from)?;
                    q.query_map([&account_id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .and_then(Iterator::collect)
                        .map_err(store::StoreError::from)?
                };
                let Some((_, was_default)) = all.iter().find(|(id, _)| *id == identity_id) else {
                    return Err(refused(Refusal::NotFound, "Identity not found"));
                };
                if all.len() == 1 {
                    return Err(refused(Refusal::BadInput, "An account needs at least one sender address"));
                }
                tx.execute("delete from identities where id = ?1", [&identity_id]).map_err(store::StoreError::from)?;
                crate::shared_senders::set_sent_folder(&tx, &identity_id, None).map_err(store::StoreError::from)?;
                if *was_default {
                    let next = all.iter().find(|(id, _)| *id != identity_id).expect("another one");
                    tx.execute("update identities set is_default = 1 where id = ?1", [&next.0])
                        .map_err(store::StoreError::from)?;
                }
                tx.commit().map_err(store::StoreError::from)?;
                Ok(())
            })
        })
        .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(host: &str) -> ServerInput {
        ServerInput {
            host: host.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "pw".into(),
        }
    }

    fn input(email: &str) -> AccountInput {
        AccountInput {
            name: "Work".into(),
            sender_name: Some("Me Myself".into()),
            email: email.into(),
            imap: server("imap.example.com"),
            smtp: server("smtp.example.com"),
            sync_months: None,
        }
    }

    #[tokio::test]
    async fn accounts_and_identities_follow_ncmails_rules() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let a = core.add_account(input("me@example.com")).await.unwrap();
        assert_eq!(a.identities.len(), 1);
        assert!(a.identities[0].is_default && a.identities[0].name == "Me Myself");
        assert_eq!(core.account_servers(&a.id).await.unwrap().0.password, "pw");
        assert!(matches!(
            core.add_account(AccountInput { email: "nope".into(), ..input("") }).await,
            Err(Error::Invalid(_))
        ));

        let second = core
            .add_identity(
                &a.id,
                IdentityInput {
                    name: Some("Alias".into()),
                    email: Some("alias@example.com".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!second.is_default);
        let dup =
            IdentityInput { name: Some("X".into()), email: Some("ALIAS@example.com".into()), ..Default::default() };
        assert!(matches!(core.add_identity(&a.id, dup).await, Err(Error::Refused(Refusal::Conflict, _))));
        let first = a.identities[0].id.clone();
        let no = IdentityInput { is_default: Some(false), ..Default::default() };
        assert!(matches!(core.update_identity(&a.id, &first, no).await, Err(Error::Refused(Refusal::BadInput, _))));
        let html = IdentityInput {
            is_default: Some(true),
            signature_html: Some("<b onclick=x>Hi</b>".into()),
            ..Default::default()
        };
        let s = core.update_identity(&a.id, &second.id, html).await.unwrap();
        assert!(s.is_default && s.signature_html == "<b>Hi</b>");
        assert_eq!(core.identities(&a.id).await.unwrap()[0].id, second.id);
        // changing an address to one the account already has is refused the same way (the database's unique index)
        let taken = IdentityInput { email: Some("alias@example.com".into()), ..Default::default() };
        assert!(matches!(core.update_identity(&a.id, &first, taken).await, Err(Error::Refused(Refusal::Conflict, _))));

        // the login address changes: its identity follows; a blank password stays for the same server only
        let mut up = AccountUpdate {
            name: "Work".into(),
            email: "new@example.com".into(),
            imap: server("imap.example.com"),
            smtp: server("smtp.example.com"),
        };
        up.imap.password.clear();
        let u = core.update_account(&a.id, up.clone()).await.unwrap();
        assert!(!u.resynced && u.account.identities.iter().any(|i| i.email == "new@example.com"));
        assert_eq!(core.account_servers(&a.id).await.unwrap().0.password, "pw");
        up.imap.host = "imap.other.example".into();
        assert!(matches!(core.update_account(&a.id, up).await, Err(Error::Refused(Refusal::BadInput, _))));

        core.remove_identity(&a.id, &second.id).await.unwrap();
        let left = core.identities(&a.id).await.unwrap();
        assert!(left.len() == 1 && left[0].is_default);
        assert!(matches!(core.remove_identity(&a.id, &left[0].id).await, Err(Error::Refused(Refusal::BadInput, _))));
        core.remove_account(&a.id).await.unwrap();
        assert!(core.accounts().await.unwrap().is_empty());
        assert!(core.identities(&a.id).await.unwrap().is_empty());
    }

    #[test]
    fn an_identity_name_is_one_line() {
        let with = |n: &str| {
            let b = IdentityInput {
                name: Some(n.into()),
                email: Some("a@b.co".into()),
                signature_html: None,
                signature_text: None,
                signature_is_html: None,
                reply_to: None,
                is_default: None,
                sent_folder: None,
                shared_root: None,
            };
            let mut issues = Vec::new();
            check_identity(&b, false, &mut issues);
            issues.len()
        };
        assert_eq!(with("Anna \"AJ\" Berg"), 0);
        assert_eq!(with("Åsa Ek"), 0);
        for bad in ["Anna\r\nBcc: x@y.z", "Anna\nBerg", "Anna\tBerg", "A\u{0}"] {
            assert_eq!(with(bad), 1, "{bad:?}");
        }
    }

    #[test]
    fn email_addresses_as_zod() {
        for ok in ["a@b.co", "first.last+tag@mail.example.org", "o'neil@example.com"] {
            assert!(valid_email(ok), "{ok}");
        }
        for bad in ["", "a", "a@b", "a@b.c", ".a@b.co", "a..b@b.co", "a.@b.co", "a@-b.co", "a b@b.co"] {
            assert!(!valid_email(bad), "{bad}");
        }
    }

    /// A server on this computer at a port where nothing answers: whatever is started in the background (the first
    /// sync, IDLE) fails at once, without the network.
    async fn nowhere() -> ServerInput {
        let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        ServerInput {
            host: "127.0.0.1".into(),
            port: port.into(),
            security: "none".into(),
            username: "me".into(),
            password: "pw".into(),
        }
    }

    async fn local_account(core: &Core, email: &str) -> Account {
        let s = nowhere().await;
        core.add_account_now(AccountInput {
            name: "Work".into(),
            sender_name: None,
            email: email.into(),
            imap: s.clone(),
            smtp: s,
            sync_months: Some(6),
        })
        .await
        .unwrap()
    }

    fn issue_paths(r: Result<impl std::fmt::Debug, Error>) -> Vec<String> {
        match r {
            Err(Error::Invalid(issues)) => issues.into_iter().map(|i| i.path.join(".")).collect(),
            other => panic!("not invalid: {other:?}"),
        }
    }

    fn emails(list: &[Identity]) -> Vec<(String, bool)> {
        list.iter().map(|i| (i.email.clone(), i.is_default)).collect()
    }

    #[tokio::test]
    async fn an_account_is_checked_before_it_is_added_and_twenty_is_the_most() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let bad = ServerInput {
            host: String::new(),
            port: 0,
            security: "ssl".into(),
            username: String::new(),
            password: String::new(),
        };
        let r = core
            .add_account_now(AccountInput {
                name: String::new(),
                sender_name: Some(String::new()),
                email: "me".into(),
                imap: bad.clone(),
                smtp: bad,
                sync_months: Some(601),
            })
            .await;
        assert_eq!(
            issue_paths(r),
            [
                "name",
                "senderName",
                "email",
                "imap.host",
                "imap.port",
                "imap.security",
                "imap.username",
                "imap.password",
                "smtp.host",
                "smtp.port",
                "smtp.security",
                "smtp.username",
                "smtp.password",
                "syncMonths"
            ]
        );
        let first = local_account(&core, "me0@example.test").await;
        // without a sender name, the account's name is the sender's
        assert_eq!((first.identities[0].name.as_str(), first.imap.security.as_str()), ("Work", "none"));
        for n in 1..MAX_ACCOUNTS {
            local_account(&core, &format!("me{n}@example.test")).await;
        }
        let s = nowhere().await;
        let r = core
            .add_account_now(AccountInput {
                name: "One more".into(),
                sender_name: None,
                email: "more@example.test".into(),
                imap: s.clone(),
                smtp: s,
                sync_months: None,
            })
            .await;
        assert!(matches!(r, Err(Error::Refused(Refusal::Conflict, _))));
        assert_eq!(core.accounts().await.unwrap().len(), MAX_ACCOUNTS as usize);
    }

    /// The account's address is also one of its sender addresses: when it changes, the sender address follows, or
    /// is folded into one that already has the new address, or is added.
    #[tokio::test]
    async fn the_sender_addresses_follow_a_new_account_address() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let a = local_account(&core, "me@example.test").await;
        let (imap, smtp) = (a.imap.clone(), a.smtp.clone());
        let same = |s: &ServerSummary| ServerInput {
            host: s.host.clone(),
            port: s.port,
            security: s.security.clone(),
            username: s.username.clone(),
            password: String::new(),
        };
        let update = |email: &str| AccountUpdate {
            name: "Work".into(),
            email: email.into(),
            imap: same(&imap),
            smtp: same(&smtp),
        };
        core.add_identity(
            &a.id,
            IdentityInput {
                name: Some("Alias".into()),
                email: Some("alias@example.test".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // to an address that is a sender address already: the old one goes, and the other becomes the default
        let u = core.update_account(&a.id, update("ALIAS@example.test")).await.unwrap();
        assert_eq!(emails(&u.account.identities), [("alias@example.test".into(), true)]);
        // from an address that is no sender address (any more) to a new one: added, not the default
        let alias = u.account.identities[0].id.clone();
        core.update_identity(
            &a.id,
            &alias,
            IdentityInput { email: Some("other@example.test".into()), ..Default::default() },
        )
        .await
        .unwrap();
        let u = core.update_account(&a.id, update("new@example.test")).await.unwrap();
        assert_eq!(
            emails(&u.account.identities),
            [("other@example.test".into(), true), ("new@example.test".into(), false)]
        );
        // from such an address to one that is a sender address: nothing to do
        let new = u.account.identities[1].id.clone();
        core.update_identity(
            &a.id,
            &new,
            IdentityInput { email: Some("third@example.test".into()), ..Default::default() },
        )
        .await
        .unwrap();
        let u = core.update_account(&a.id, update("other@example.test")).await.unwrap();
        assert_eq!(
            emails(&u.account.identities),
            [("other@example.test".into(), true), ("third@example.test".into(), false)]
        );
        assert!(!u.resynced);

        // a new outgoing server needs its password; an account that isn't there, or a form that isn't right, is refused
        let mut moved = update("other@example.test");
        moved.smtp.host = "localhost".into();
        let r = core.update_account(&a.id, moved).await;
        assert!(matches!(&r, Err(Error::Refused(Refusal::BadInput, m)) if m.contains("outgoing")), "{r:?}");
        assert!(matches!(
            core.update_account("00000000-0000-4000-8000-000000000000", update("x@example.test")).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
        assert_eq!(
            issue_paths(core.update_account(&a.id, AccountUpdate { name: String::new(), ..update("nope") }).await),
            ["name", "email"]
        );
    }

    /// Another IMAP server or login is another mailbox: the mirror of the old one goes (and is synced again). A filter
    /// login of its own saved without a server stays with the server it was for.
    #[tokio::test]
    async fn another_mail_server_means_another_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let a = local_account(&core, "me@example.test").await;
        let id = a.id.clone();
        core.read(move |c| {
            c.execute("insert into folders (account_id, path, name) values (?1, 'INBOX', 'INBOX')", [&id])?;
            c.execute("insert into sieve_settings (account_id, host, username, password_enc) values (?1, '', 'filters', 'sealed')", [&id])
        })
        .await
        .unwrap();
        let server = |host: &str, user: &str, pw: &str| ServerInput {
            host: host.into(),
            port: a.imap.port,
            security: "none".into(),
            username: user.into(),
            password: pw.into(),
        };
        let smtp = server("127.0.0.1", "me", "");
        // the same server in other letters, with a new password: the same mailbox
        let u = core
            .update_account(
                &a.id,
                AccountUpdate {
                    name: "Work".into(),
                    email: "me@example.test".into(),
                    imap: server("127.0.0.1", "ME", "new"),
                    smtp: smtp.clone(),
                },
            )
            .await
            .unwrap();
        assert!(!u.resynced);
        assert_eq!(core.account_servers(&a.id).await.unwrap().0.password, "new");
        let u = core
            .update_account(
                &a.id,
                AccountUpdate {
                    name: "Work".into(),
                    email: "me@example.test".into(),
                    imap: server("localhost", "me", "pw2"),
                    smtp,
                },
            )
            .await
            .unwrap();
        assert!(u.resynced);
        let id = a.id.clone();
        let (host, kept): (String, i64) = core
            .read(move |c| {
                Ok((
                    c.query_row("select host from sieve_settings where account_id = ?1", [&id], |r| r.get(0))?,
                    c.query_row("select count(*) from folders where account_id = ?1", [&id], |r| r.get(0))?,
                ))
            })
            .await
            .unwrap();
        assert_eq!((host.as_str(), kept), ("127.0.0.1", 0));
    }

    /// Removing an account forgets what is kept of it in the settings too; other accounts' stay.
    #[tokio::test]
    async fn a_removed_account_leaves_no_settings_behind() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let (a, b) = (local_account(&core, "a@example.test").await, local_account(&core, "b@example.test").await);
        let keys = |id: &str| {
            [
                crate::sync::prefix_key(id),
                crate::filters_nc::route_key(id),
                crate::filters_nc::nc_account_key(id),
                format!("sieve-via:{id}"),
                crate::reading::offline_key(id),
                crate::reading::unfinished_key(id),
                crate::authserv::seen_key(id),
            ]
        };
        let all: Vec<String> = keys(&a.id).into_iter().chain(keys(&b.id)).collect();
        core.read(move |c| {
            for k in &all {
                c.execute("insert into settings (key, value) values (?1, 'x')", [k])?;
            }
            Ok(())
        })
        .await
        .unwrap();
        core.remove_account(&a.id).await.unwrap();
        // already gone: nothing to do
        core.remove_account(&a.id).await.unwrap();
        let left: Vec<String> = core
            .read(|c| c.prepare("select key from settings order by key")?.query_map([], |r| r.get(0))?.collect())
            .await
            .unwrap();
        let mut want = keys(&b.id).to_vec();
        want.sort();
        let left: Vec<String> = left.into_iter().filter(|k| want.contains(k) || k.contains(&a.id)).collect();
        assert_eq!(left, want);
        assert_eq!(
            core.accounts().await.unwrap().iter().map(|x| x.email.as_str()).collect::<Vec<_>>(),
            ["b@example.test"]
        );
    }

    /// Testing servers when editing: a blank password is the stored one, but only for the server and login it was
    /// entered for.
    #[tokio::test]
    async fn a_stored_password_is_tested_only_with_its_own_server() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let a = local_account(&core, "me@example.test").await;
        let blank = |s: &ServerSummary| ServerInput {
            host: s.host.clone(),
            port: s.port,
            security: s.security.clone(),
            username: s.username.clone(),
            password: String::new(),
        };
        let t = |account_id: Option<&str>, imap: ServerInput| TestInput {
            account_id: account_id.map(String::from),
            imap,
            smtp: blank(&a.smtp),
        };
        assert_eq!(issue_paths(core.test_servers(t(Some("nope"), blank(&a.imap))).await), ["accountId"]);
        assert!(matches!(core.test_servers(t(None, blank(&a.imap))).await, Err(Error::Refused(Refusal::BadInput, _))));
        let elsewhere = ServerInput { host: "localhost".into(), ..blank(&a.imap) };
        assert!(matches!(
            core.test_servers(t(Some(&a.id), elsewhere)).await,
            Err(Error::Refused(Refusal::BadInput, _))
        ));
        // the stored ones: tried (here nothing answers, which is what the result says)
        let r = core.test_servers(t(Some(&a.id), blank(&a.imap))).await.unwrap();
        assert!(serde_json::to_string(&r).unwrap().contains("false"));
    }

    /// Sender addresses: what is required, where sent mail goes, and that the account keeps a default.
    #[tokio::test]
    async fn sender_addresses_are_checked_and_one_stays_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let a = local_account(&core, "me@example.test").await;
        let id = a.id.clone();
        core.read(move |c| {
            c.execute("insert into folders (account_id, path, name) values (?1, 'Shared/team/Sent', 'Sent')", [&id])
        })
        .await
        .unwrap();
        assert_eq!(issue_paths(core.add_identity(&a.id, IdentityInput::default()).await), ["name", "email"]);
        let long = IdentityInput {
            name: Some("A".into()),
            email: Some("a@example.test".into()),
            signature_html: Some("x".repeat(400_001)),
            signature_text: Some("x".repeat(20_001)),
            reply_to: Some("not an address".into()),
            ..Default::default()
        };
        assert_eq!(issue_paths(core.add_identity(&a.id, long).await), ["signatureHtml", "signatureText", "replyTo"]);
        let team = |sent: &str| IdentityInput {
            name: Some("Team".into()),
            email: Some("team@example.test".into()),
            sent_folder: Some(sent.into()),
            shared_root: Some("Shared/team".into()),
            ..Default::default()
        };
        assert!(matches!(
            core.add_identity("00000000-0000-4000-8000-000000000000", team("")).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
        assert!(matches!(core.add_identity(&a.id, team("Nowhere")).await, Err(Error::Refused(Refusal::BadInput, _))));
        let t = core.add_identity(&a.id, team("Shared/team/Sent")).await.unwrap();
        assert_eq!((t.sent_folder.as_deref(), t.is_default), (Some("Shared/team/Sent"), false));
        // back to your own Sent
        let t = core
            .update_identity(
                &a.id,
                &t.id,
                IdentityInput {
                    sent_folder: Some(String::new()),
                    reply_to: Some("desk@example.test".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!((t.sent_folder, t.reply_to.as_str()), (None, "desk@example.test"));
        let taken = IdentityInput { email: Some("ME@example.test".into()), ..Default::default() };
        assert!(matches!(core.update_identity(&a.id, &t.id, taken).await, Err(Error::Refused(Refusal::Conflict, _))));
        assert!(matches!(
            core.update_identity(&a.id, "nope", IdentityInput::default()).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
        assert_eq!(
            issue_paths(
                core.update_identity(&a.id, &t.id, IdentityInput { name: Some(String::new()), ..Default::default() })
                    .await
            ),
            ["name"]
        );

        // the default removed: the next oldest takes its place
        core.remove_identity(&a.id, &a.identities[0].id).await.unwrap();
        assert_eq!(emails(&core.identities(&a.id).await.unwrap()), [("team@example.test".into(), true)]);
        assert!(matches!(core.remove_identity(&a.id, "nope").await, Err(Error::Refused(Refusal::NotFound, _))));
    }
}
