//! Reading a message (NCMail's `GET /api/messages/:id` and the routes around it): its body, parsed from the source and
//! kept sealed in the database so opening it again is a database read; the sanitised HTML; the sender checks (what the
//! receiving server concluded, look-alike domains, names that pretend); the unsubscribe and read-receipt offers; the
//! source and the attachments. Marking read, flagging, moving and deleting are here too (the offline queue for them comes
//! with step 7).
//!
//! Not yet: signed and encrypted mail is shown as it arrives (S/MIME and OpenPGP come with step 10). Sending read receipts
//! and unsubscribing by mail are in [`crate::compose`].

use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::mail::auth::{self, AuthResult, Warning};
use crate::mail::body::{self, AttachmentMeta, Body, HEADERS_VERSION};
use crate::mail::imap::{ImapError, Session};
use crate::mail::sanitize::{self, SafeHtml};
use crate::mail::{listunsub, mdn, parts};
use crate::messages::{Item, LABEL_PREFIX, shown, shown_subject};
use crate::secure::types::EncryptionStatus;
use crate::store::rusqlite::{self, OptionalExtension, params};
use crate::{Core, Error, Issue, Refusal, blocking, store};

/// Messages larger than this aren't opened here (NCMail's NCMAIL_MAX_MESSAGE_MB, 100).
fn max_message_bytes() -> i64 {
    std::env::var("BREVDUVA_MAX_MESSAGE_MB").ok().and_then(|v| v.parse::<i64>().ok()).filter(|n| *n > 0).unwrap_or(100)
        * 1024
        * 1024
}
/// Bodies kept ahead of opening are of messages smaller than this: nearly every message that is only words and a few
/// pictures. A message with a large attachment is fetched when it is opened, not ahead, so a first sync of a mailbox
/// full of attachments doesn't pull them all down (each server counts that against its daily limits).
const PREFETCH_MAX_BYTES: i64 = 512 * 1024;
/// Days of mail whose bodies are kept for reading offline unless the account says otherwise (the desktop app's 30).
fn offline_days() -> i64 {
    std::env::var("BREVDUVA_OFFLINE_DAYS").ok().and_then(|v| v.parse::<i64>().ok()).filter(|n| *n >= 0).unwrap_or(30)
}
/// Bodies kept ahead in one run when messages with large attachments are kept too, at most (bytes).
const PREFETCH_RUN_BYTES: i64 = 64 * 1024 * 1024;

/// What an account keeps on this computer for reading without a connection (Settings > account > Sync and search):
/// the bodies of the last `days` days of mail (`None`: all mail synced here), and whether messages with large
/// attachments are kept too (else they are fetched when opened).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offline {
    pub days: Option<i64>,
    #[serde(default)]
    pub attachments: bool,
    /// The days kept when nothing was chosen (only in answers).
    #[serde(default, skip_deserializing)]
    pub default_days: i64,
}

/// The longest choice of days that isn't "everything" (ten years).
const OFFLINE_MAX_DAYS: i64 = 3650;

pub(crate) fn unfinished_key(account_id: &str) -> String {
    format!("prefetch-unfinished:{account_id}")
}

/// How often fetching a body ahead may stop halfway (the app ended while reading it) before it is left alone: opening
/// the message still reads it.
const MAX_UNFINISHED: u32 = 2;
/// At most this many messages are remembered as left alone, the newest kept.
const MAX_UNFINISHED_KEPT: usize = 200;

pub(crate) fn offline_key(account_id: &str) -> String {
    format!("offline:{account_id}")
}
/// Senders whose images load without asking, at most.
const MAX_IMAGE_SENDERS: i64 = 2000;
/// The source shown in "View source", at most (UTF-16 units, as NCMail counts).
const SOURCE_LIMIT: usize = 2_000_000;

/// A message row with its folder.
#[derive(Debug, Clone)]
pub(crate) struct Msg {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    /// The UID as the mirror has it: below zero while an offline move waits for the server ([`crate::changes`]).
    pub mirror_uid: i64,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub date: i64,
    pub flags: Vec<String>,
    pub has_attachments: bool,
    pub size: i64,
    pub message_id: Option<String>,
    pub to: Value,
    pub cc: Value,
    pub account_id: String,
    pub folder_path: String,
    pub folder_special: Option<String>,
    /// The folder's UIDVALIDITY as the mirror has it: what `uid` means something under.
    pub folder_uidvalidity: Option<i64>,
    /// Mail from a person whose sender could not be confirmed ([`crate::messages::UNVERIFIED_SQL`]).
    pub unverified: bool,
}

/// A parsed body as it's cached: what the parser gave, and the sanitised HTML.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Cached {
    #[serde(flatten)]
    pub body: Body,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe: Option<SafeHtml>,
}

/// One message for the reader, its fields in NCMail's order.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageView {
    #[serde(flatten)]
    pub item: Item,
    pub auth: AuthResult,
    pub warnings: Vec<Warning>,
    pub folder_id: String,
    pub account_id: String,
    pub to: Value,
    pub cc: Value,
    pub message_id: Option<String>,
    pub references: Vec<String>,
    pub reply_to: Vec<crate::mail::body::Address>,
    pub delivered_to: Vec<String>,
    /// Someone else's address a server forwarded this from to you (an Exchange forwarding rule, say).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forwarded_from: Option<String>,
    pub unsubscribe: Option<listunsub::Offer>,
    pub list_post: Option<String>,
    pub receipt_to: Option<String>,
    pub images_trustable: bool,
    pub html: Option<String>,
    pub has_remote_images: bool,
    pub remote_blocked: bool,
    pub text: String,
    pub attachments: Vec<Value>,
    pub has_invite: bool,
    pub security: Value,
}

/// An attachment's content, for a download.
pub struct AttachmentFile {
    pub filename: String,
    pub content_type: String,
    pub content: Vec<u8>,
}

/// "View source".
#[derive(Debug, Serialize)]
pub struct Source {
    pub headers: Vec<SourceHeader>,
    pub source: String,
    pub truncated: bool,
    pub size: usize,
}

#[derive(Debug, Serialize)]
pub struct SourceHeader {
    pub name: String,
    pub value: String,
}

/// What unsubscribing did.
#[derive(Debug, Serialize)]
pub struct Unsubscribed {
    pub done: bool,
    pub method: &'static str,
    pub target: String,
}

/// A change of flags (`PATCH /api/messages/:id`).
#[derive(Debug, Default, Deserialize)]
pub struct FlagsInput {
    pub seen: Option<Value>,
    pub flagged: Option<Value>,
}

fn sql(e: rusqlite::Error) -> Error {
    Error::Store(store::StoreError::from(e))
}

fn refused(r: Refusal, m: &str) -> Error {
    Error::Refused(r, m.into())
}

fn imap_refused(e: ImapError) -> Error {
    match e {
        ImapError::Lost(m) => Error::Refused(Refusal::Lost, m),
        ImapError::UidsChanged(m) => Error::Refused(Refusal::Gone, m),
        e => Error::Refused(Refusal::Unavailable, e.to_string()),
    }
}

fn target(m: &Msg) -> crate::changes::Target {
    crate::changes::Target { id: m.id, uid: m.mirror_uid, folder_id: m.folder_id }
}

fn not_found() -> Error {
    refused(Refusal::NotFound, "Message not found")
}

fn too_large() -> Error {
    Error::Refused(
        Refusal::TooLarge,
        format!(
            "This message is larger than {} MB, too large to open here. Open it in another mail app.",
            max_message_bytes() / 1024 / 1024
        ),
    )
}

pub(crate) fn bound(id: i64) -> Vec<u8> {
    format!("body:{id}").into_bytes()
}

/// Whom a forwarded message was forwarded from, for the reader: only someone else's address. One of your own (an alias
/// that forwards to you, your own rule) or the sender's (mail passed on again by whoever wrote it) says nothing new.
fn forwarded_from(h: &body::BodyHeaders, own: &[String], from_addr: &str) -> Option<String> {
    let a = h.forwarded_for.as_deref()?;
    let mine = own.iter().any(|o| o == a) || h.delivered_to.iter().any(|d| d == a);
    (!mine && !a.eq_ignore_ascii_case(from_addr)).then(|| a.to_string())
}

fn domain_of(addr: &str) -> String {
    addr.split('@').nth(1).unwrap_or("").to_lowercase()
}

/// Accounts whose bodies are being fetched ahead of opening (one run at a time each).
fn prefetching() -> &'static Mutex<HashSet<String>> {
    static P: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

impl Core {
    pub(crate) async fn read<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<R> + Send + 'static,
    ) -> Result<R, Error> {
        let store = self.store.clone();
        blocking(move || store.with(f)).await?.map_err(sql)
    }

    /// A message of a folder you may read; any other is "not found".
    pub(crate) async fn load_message(&self, id: &str) -> Result<Msg, Error> {
        let Ok(id) = id.parse::<i64>() else { return Err(not_found()) };
        self.read(move |c| {
            c.query_row(
                &format!(
                    "select m.id, m.folder_id, m.uid, m.subject, m.from_name, m.from_addr, m.date, m.flags, m.has_attachments, m.size,
                            m.message_id, m.to_addrs, m.cc_addrs, f.account_id, f.path, f.special_use, f.uidvalidity, {}
                     from messages m join folders f on f.id = m.folder_id
                     where m.id = ?1 and ((f.rights is null and (f.namespace = 'personal' or f.selectable)) or instr(f.rights, 'r') > 0)",
                    crate::messages::UNVERIFIED_SQL
                ),
                [id],
                |r| {
                    Ok(Msg {
                        id: r.get(0)?,
                        folder_id: r.get(1)?,
                        uid: r.get::<_, i64>(2)? as u32,
                        mirror_uid: r.get(2)?,
                        subject: shown_subject(r.get(3)?),
                        from_name: shown(r.get(4)?),
                        from_addr: shown(r.get(5)?),
                        date: r.get(6)?,
                        flags: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                        has_attachments: r.get(8)?,
                        size: r.get(9)?,
                        message_id: r.get(10)?,
                        to: shown_list(&r.get::<_, String>(11)?),
                        cc: shown_list(&r.get::<_, String>(12)?),
                        account_id: r.get(13)?,
                        folder_path: r.get(14)?,
                        folder_special: r.get(15)?,
                        folder_uidvalidity: r.get(16)?,
                        unverified: r.get(17)?,
                    })
                },
            )
            .optional()
        })
        .await?
        .ok_or_else(not_found)
    }

    /// Runs `f` on a connection with the message's folder open (read-only unless `write`). Refused when the folder's
    /// UIDVALIDITY is no longer the mirror's (the message's UID may name another message now): the folder is synced.
    pub(crate) async fn in_folder<T>(
        &self,
        m: &Msg,
        write: bool,
        f: impl AsyncFnOnce(&mut Session) -> Result<T, ImapError>,
    ) -> Result<T, Error> {
        let (imap, _) = self.account_servers(&m.account_id).await?;
        let mut s = self.imap_session(&imap).await.map_err(imap_refused)?;
        let kept = crate::sync::kept_uidvalidity(m.folder_uidvalidity);
        let opened =
            if write { s.select_kept(&m.folder_path, kept).await } else { s.examine_kept(&m.folder_path, kept).await };
        let r = match opened {
            Ok(_) => f(&mut s).await,
            Err(e) => Err(e),
        };
        self.imap_done(&imap, s).await;
        self.resync_if_renumbered(&r, m.folder_id);
        r.map_err(imap_refused)
    }

    /// A folder found renumbered on the server (a new UIDVALIDITY) is mirrored afresh at once.
    pub(crate) fn resync_if_renumbered<T>(&self, r: &Result<T, ImapError>, folder_id: i64) {
        if let Err(ImapError::UidsChanged(_)) = r {
            crate::note!(
                "folder {folder_id} has a new UIDVALIDITY on the server; nothing was done with its old UIDs, syncing it"
            );
            self.sync_soon(folder_id);
        }
    }

    /// The message's source, from the mail server.
    pub(crate) async fn fetch_raw(&self, m: &Msg) -> Result<Vec<u8>, Error> {
        if m.size > max_message_bytes() {
            return Err(too_large());
        }
        let uid = m.uid;
        let raw = self.in_folder(m, false, async |s| s.fetch_raw(uid).await).await?;
        let raw = raw.ok_or_else(|| refused(Refusal::NotFound, "The message is no longer on the mail server"))?;
        if raw.len() as i64 > max_message_bytes() {
            return Err(too_large());
        }
        Ok(raw)
    }

    pub(crate) async fn cached_body(&self, id: i64) -> Result<Option<Cached>, Error> {
        let sealed: Option<(i64, String)> = self
            .read(move |c| {
                c.query_row("select v, sealed from message_bodies where message_id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()
            })
            .await?;
        let Some((v, sealed)) = sealed else { return Ok(None) };
        let opened =
            self.secrets.open_bound(&sealed, &bound(id)).ok().and_then(|j| serde_json::from_str::<Cached>(&j).ok());
        match opened {
            Some(b) if v as u32 == HEADERS_VERSION => Ok(Some(b)),
            // unreadable (another key) or from an older parser: dropped, and read again
            _ => {
                self.read(move |c| c.execute("delete from message_bodies where message_id = ?1", [id])).await?;
                Ok(None)
            }
        }
    }

    pub(crate) async fn store_body(&self, id: i64, body: Cached) -> Result<Cached, Error> {
        // cleaning a big HTML body, writing it out and sealing it are slow CPU work: they run on a blocking thread, as in
        // safe_html_of, so a heavy mail (prefetched with no one opening it) never holds up one of the few async threads
        // the core runs on
        let secrets = self.secrets.clone();
        let (body, sealed) = blocking(move || {
            let mut body = body;
            if let Some(html) = body.body.html.as_deref()
                && body.safe.as_ref().is_none_or(|s| s.v != sanitize::VERSION)
            {
                body.safe = Some(sanitize::sanitize(html, true));
            }
            let sealed = secrets.seal_bound(&serde_json::to_string(&body).expect("a body serialises"), &bound(id));
            (body, sealed)
        })
        .await?;
        let sealed = sealed?;
        // the message may be gone meanwhile (moved, deleted): then there's nothing to keep
        self.read(move |c| {
            c.execute(
                "insert into message_bodies (message_id, v, sealed) select ?1, ?2, ?3 where exists (select 1 from messages where id = ?1)
                 on conflict (message_id) do update set v = excluded.v, sealed = excluded.sealed",
                params![id, HEADERS_VERSION, sealed],
            )
        })
        .await?;
        Ok(body)
    }

    /// The parsed body: the cached copy, else the source downloaded and parsed (and cached, unless signed or encrypted).
    pub(crate) async fn body_of(&self, m: &Msg) -> Result<(Cached, Option<Vec<u8>>), Error> {
        if let Some(b) = self.cached_body(m.id).await? {
            return Ok((b, None));
        }
        if m.size > parts::LARGE_MESSAGE_BYTES {
            // a server that answers the part requests oddly is no reason to fail: the full download below still works
            let (uid, max) = (m.uid, max_message_bytes() as u64);
            if let Ok(Some(body)) = self.in_folder(m, false, async |s| parts::light_body(s, uid, max).await).await {
                return Ok((self.store_body(m.id, Cached { body, safe: None }).await?, None));
            }
        }
        let raw = self.fetch_raw(m).await?;
        self.note_autocrypt(&m.account_id, m.folder_special.as_deref(), &raw).await;
        let parsed = blocking({
            let raw = raw.clone();
            move || body::parse(&raw)
        })
        .await?;
        let cached = Cached { body: parsed, safe: None };
        if cached.body.headers.secure.is_some() {
            return Ok((cached, Some(raw)));
        }
        Ok((self.store_body(m.id, cached).await?, Some(raw)))
    }

    /// The sanitised HTML of a body, made again (and kept) when the copy is from an older sanitiser.
    async fn safe_html_of(&self, m: &Msg, body: &mut Cached) -> Result<Option<SafeHtml>, Error> {
        let Some(html) = body.body.html.clone() else { return Ok(None) };
        if let Some(s) = body.safe.as_ref().filter(|s| s.v == sanitize::VERSION) {
            return Ok(Some(s.clone()));
        }
        let safe = blocking(move || sanitize::sanitize(&html, true)).await?;
        body.safe = Some(safe.clone());
        if body.body.headers.secure.is_none() {
            let _ = self.store_body(m.id, body.clone()).await;
        }
        Ok(Some(safe))
    }

    /// Cues that the sender may not be who they say (NCMail's senderWarnings): look-alike domains, an address in the
    /// name, and a name you know from another address. People you've written to, and your own addresses, aren't doubted.
    async fn sender_warnings(&self, from_name: &str, from_addr: &str) -> Result<Vec<Warning>, Error> {
        let addr = from_addr.to_lowercase();
        let domain = domain_of(&addr);
        if domain.is_empty() {
            return Ok(Vec::new());
        }
        let (name, a) = (from_name.trim().to_string(), addr.clone());
        let (known_self, known, namesakes) = self
            .read(move |c| {
                let known_self = c
                    .query_row(
                        "select 1 from contacts where email = ?1 and to_count > 0 union select 1 from identities where lower(email) = ?1 limit 1",
                        [&a],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                let mut known: Vec<String> = c
                    .prepare("select distinct lower(substr(email, instr(email, '@') + 1)) from identities")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let mut q = c.prepare(
                    "select substr(email, instr(email, '@') + 1) as d, sum(to_count * 3 + from_count) as w from contacts group by d
                     having sum(to_count) > 0 or sum(from_count) >= 3 order by w desc limit 400",
                )?;
                known.extend(q.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
                let namesakes: Vec<String> = if name.split_whitespace().count() >= 2 {
                    c.prepare(
                        "select email from contacts where lower(name) = lower(?1) and email <> ?2 and (to_count > 0 or from_count >= 2) limit 2",
                    )?
                    .query_map(params![name, a], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
                } else {
                    Vec::new()
                };
                Ok((known_self, known, namesakes))
            })
            .await?;
        if known_self {
            return Ok(Vec::new());
        }
        let mut known = known;
        known.extend(auth::BRANDS.iter().map(|b| b.to_string()));
        let mut out = auth::domain_warnings(&domain, &known);
        let spoof = auth::name_spoof(from_name, &domain);
        let spoofed = spoof.is_some();
        out.extend(spoof);
        if !spoofed && let Some(other) = namesakes.first() {
            let name = from_name.trim();
            out.push(Warning {
                kind: "impersonation",
                level: "warn",
                message: format!("You know someone called {name} at {other}, but this message comes from a different address ({addr})."),
            });
        }
        Ok(out)
    }

    /// The authserv-ids of the account's own receiving server, whose Authentication-Results are believed: the ones
    /// set in the environment, else the ones set for the account, else its mail server's host name (the name such
    /// servers usually write) as far as recent mail shows that it writes it (authserv.rs). Read each time, so a changed
    /// setting holds for mail read before, invitations and unsubscribing alike.
    pub(crate) async fn trusted_authserv_ids(&self, account_id: &str) -> Result<Vec<String>, Error> {
        let (host, saved) = self.authserv_of(account_id).await?.unwrap_or_default();
        let writes_host = crate::authserv::writes_host(&self.authserv_seen(account_id).await?, &host);
        Ok(auth::trusted_authserv_ids(&auth::configured_authserv_ids(), &saved, &host, writes_host))
    }

    /// What the account's receiving server said about the sender, worked out from the headers each time it's asked.
    pub(crate) async fn auth_of(&self, account_id: &str, h: &body::BodyHeaders) -> Result<AuthResult, Error> {
        let trusted = self.trusted_authserv_ids(account_id).await?;
        let mut a = auth::parse_auth(&h.auth_results, h.received_spf.as_deref(), &trusted);
        a.several_from = h.from_count > 1;
        Ok(a)
    }

    async fn own_addresses(&self, account_id: &str) -> Result<Vec<String>, Error> {
        let a = account_id.to_string();
        self.read(move |c| {
            c.prepare("select lower(email) from identities where account_id = ?1")?
                .query_map([a], |r| r.get(0))?
                .collect()
        })
        .await
    }

    /// One message for the reader (NCMail's `GET /api/messages/:id`).
    pub async fn message(&self, id: &str) -> Result<MessageView, Error> {
        let mut m = self.load_message(id).await?;
        let (mut b, raw) = self.body_of(&m).await?;
        let mut security = None;
        if b.body.headers.secure.is_some() {
            // signed or encrypted: never cached (what you see is the decrypted text, which must not be kept here)
            let raw = match raw {
                Some(r) => r,
                None => self.fetch_raw(&m).await?,
            };
            let (inner, sec) = self.inspect_secure(raw, 0, Some(m.from_addr.clone())).await?;
            // a Web Key Service's confirmation request comes encrypted to the key it is about
            if sec.encryption.as_ref().is_some_and(|e| e.status == EncryptionStatus::Decrypted) {
                let (core, account, from, inner) =
                    (self.clone(), m.account_id.clone(), m.from_addr.clone(), inner.clone());
                tokio::spawn(async move { core.wks_confirm(&account, &from, &inner).await });
            }
            if sec.protected_headers {
                self.show_protected_headers(&mut m, &inner).await?;
            }
            let parsed = blocking(move || body::parse(&inner)).await?;
            let outer = std::mem::take(&mut b.body.headers);
            let mut h = parsed.headers;
            // the list's posting address only comes from the inner part when the sender's signature vouches for it
            let doubtful = sec.encryption.as_ref().is_some_and(|e| e.authenticated == Some(false));
            h.list_post = if doubtful { None } else { h.list_post }.or(outer.list_post);
            h.secure = outer.secure;
            h.receipt = outer.receipt;
            h.forwarded_for = outer.forwarded_for;
            b.body = body::Body { html: parsed.html, text: parsed.text, attachments: parsed.attachments, headers: h };
            security = Some(sec);
        }
        // S/MIME encryption alone does not protect integrity: without the sender's valid signature, no remote content
        let unverified =
            security.as_ref().and_then(|s| s.encryption.as_ref()).is_some_and(|e| e.authenticated == Some(false));
        let safe = if security.is_some() {
            match b.body.html.clone() {
                Some(h) => Some(blocking(move || sanitize::sanitize(&h, !unverified)).await?),
                None => None,
            }
        } else {
            self.safe_html_of(&m, &mut b).await?
        };
        let h = &b.body.headers;
        let auth: &AuthResult = &self.auth_of(&m.account_id, h).await?;
        let from_domain = domain_of(&m.from_addr);
        let failed = auth::auth_warnings(auth, &from_domain);
        let mut warnings = failed.clone();
        // known or not, a sender that could not be confirmed is said so (a failed check already says worse)
        if m.unverified && failed.is_empty() {
            warnings.push(unverified_warning(&m.from_addr));
        }
        warnings.extend(self.sender_warnings(&m.from_name, &m.from_addr).await.unwrap_or_default());
        let unsubscribe =
            listunsub::offer(h.unsubscribe.as_ref(), &auth.dkim_pass, m.folder_special.as_deref(), &m.from_addr);
        let own = self.own_addresses(&m.account_id).await?;
        let from_mine = own.contains(&m.from_addr.to_lowercase());
        let receipt_to = mdn::receipt_offer(h.receipt.as_ref(), &m.flags, m.folder_special.as_deref(), from_mine);
        let images_trustable = m.folder_special.as_deref() != Some("\\Junk")
            && failed.is_empty()
            && !unverified
            && auth::sender_authenticated(auth, &from_domain);
        let attachments: Vec<Value> = b
            .body
            .attachments
            .iter()
            .filter(|a| !a.inline)
            .map(|a| json!({ "idx": a.idx, "filename": a.filename, "contentType": a.content_type, "size": a.size, "inline": a.inline }))
            .collect();
        let has_invite =
            b.body.attachments.iter().any(|a| crate::mail::invite::may_hold_invite(&a.content_type, &a.filename));
        Ok(MessageView {
            item: item_of(&m),
            auth: auth.clone(),
            warnings,
            folder_id: m.folder_id.to_string(),
            account_id: m.account_id.clone(),
            to: m.to.clone(),
            cc: m.cc.clone(),
            message_id: m.message_id.clone(),
            references: h.references.clone(),
            reply_to: h.reply_to.clone(),
            delivered_to: h.delivered_to.clone(),
            forwarded_from: forwarded_from(h, &own, &m.from_addr),
            unsubscribe,
            list_post: h.list_post.clone(),
            receipt_to,
            images_trustable,
            html: safe.as_ref().map(|s| s.html.clone()),
            has_remote_images: !unverified && safe.as_ref().is_some_and(|s| s.has_remote_images),
            remote_blocked: unverified && safe.as_ref().is_some_and(|s| s.has_remote_images),
            text: b.body.text.clone(),
            attachments,
            has_invite,
            security: security.as_ref().map_or(Value::Null, crate::protect::security_view),
        })
    }

    /// A signed or encrypted message that carries its header fields inside (so that they are protected too, with
    /// perhaps "..." outside): the reader shows the inner Subject, To, Cc and Date. The list shows the inner Subject
    /// from now on.
    async fn show_protected_headers(&self, m: &mut Msg, inner: &[u8]) -> Result<(), Error> {
        let (head, _) = crate::secure::mime::split_message(inner);
        let block = crate::secure::mime::latin1_bytes(&head);
        let shown = protected_view(&block);
        if let Some(to) = shown.to {
            m.to = to;
        }
        if let Some(cc) = shown.cc {
            m.cc = cc;
        }
        if let Some(date) = shown.date {
            m.date = date;
        }
        let Some(subject) = shown.subject.filter(|s| *s != m.subject) else { return Ok(()) };
        m.subject = subject.clone();
        let id = m.id;
        self.write(move |c| {
            c.execute("update messages set subject = ?1 where id = ?2", params![subject, id]).map(|_| ())
        })
        .await?;
        self.publish(crate::events::Event::Sync {
            account_id: m.account_id.clone(),
            folder_id: Some(m.folder_id.to_string()),
        });
        Ok(())
    }

    /// The message's source for "View source".
    pub async fn message_source(&self, id: &str) -> Result<Source, Error> {
        let m = self.load_message(id).await?;
        let raw = self.fetch_raw(&m).await?;
        let size = raw.len();
        let text = String::from_utf8_lossy(&raw).into_owned();
        let head = match (text.find("\r\n\r\n"), text.find("\n\n")) {
            (Some(a), Some(b)) => &text[..a.min(b)],
            (Some(a), None) | (None, Some(a)) => &text[..a],
            (None, None) => &text[..],
        };
        let unfolded = unfold_headers(head);
        let headers = unfolded
            .split('\n')
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.is_empty())
            .map(|l| match l.find(':') {
                Some(i) => SourceHeader { name: l[..i].to_string(), value: l[i + 1..].trim().to_string() },
                // as NCMail's slice(0, -1) does with no colon
                None => SourceHeader {
                    name: l.chars().take(l.chars().count().saturating_sub(1)).collect(),
                    value: l.trim().to_string(),
                },
            })
            .collect();
        let units = text.encode_utf16().count();
        let (source, truncated) =
            if units > SOURCE_LIMIT { (cut_utf16(&text, SOURCE_LIMIT), true) } else { (text, false) };
        Ok(Source { headers, source, truncated, size })
    }

    /// The message's source to save as a file: its name (from the subject) and bytes.
    pub async fn message_eml(&self, id: &str) -> Result<(String, Vec<u8>), Error> {
        let m = self.load_message(id).await?;
        let raw = self.fetch_raw(&m).await?;
        let subject = if m.subject.is_empty() { "message" } else { &m.subject };
        let mut name = String::new();
        let mut in_run = false;
        for c in subject.chars() {
            if c.is_ascii_alphanumeric() || c == '_' || c == ' ' || c == '.' || c == '-' {
                name.push(c);
                in_run = false;
            } else if !in_run {
                name.push('_');
                in_run = true;
            }
        }
        let name: String = name
            .encode_utf16()
            .take(60)
            .collect::<Vec<_>>()
            .iter()
            .map(|u| char::from_u32(*u as u32).unwrap_or('_'))
            .collect();
        Ok((name, raw))
    }

    /// Attachments by idx, or with `None` every one that isn't an inline picture.
    pub async fn message_attachments(&self, id: &str, which: Option<usize>) -> Result<Vec<AttachmentFile>, Error> {
        let m = self.load_message(id).await?;
        let (b, raw) = self.body_of(&m).await?;
        if raw.is_none() && b.body.headers.secure.is_none() {
            // only the parts asked for, when the kept body says where they are
            let metas = &b.body.attachments;
            let want: Vec<&AttachmentMeta> = match which {
                Some(i) => metas.get(i).into_iter().collect(),
                None => metas.iter().filter(|a| !a.inline).collect(),
            };
            if !want.is_empty() {
                let (uid, max) = (m.uid, max_message_bytes() as u64);
                let got =
                    self.in_folder(&m, false, async |s| parts::download_attachments(s, uid, &want, max).await).await;
                if let Ok(Some(contents)) = got {
                    return Ok(want
                        .iter()
                        .zip(contents)
                        .map(|(a, content)| AttachmentFile {
                            filename: a.filename.clone(),
                            content_type: a.content_type.clone(),
                            content,
                        })
                        .collect());
                }
            }
        }
        let mut raw = match raw {
            Some(r) => r,
            None => self.fetch_raw(&m).await?,
        };
        if b.body.headers.secure.is_some() {
            raw = self.inspect_secure(raw, 0, Some(m.from_addr.clone())).await?.0;
        }
        let files = blocking(move || body::attachments(&raw, which)).await?.unwrap_or_default();
        if which.is_some() && files.is_empty() {
            return Err(refused(Refusal::NotFound, "No such attachment"));
        }
        Ok(files
            .into_iter()
            .map(|a| AttachmentFile { filename: a.filename, content_type: a.content_type, content: a.content })
            .collect())
    }

    /// Marks a message read or unread, starred or not, on the server and here.
    pub async fn set_flags(&self, id: &str, input: FlagsInput) -> Result<Value, Error> {
        let mut issues = Vec::new();
        let mut want = |name: &str, v: &Option<Value>| -> Option<bool> {
            match v {
                None => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(other) => {
                    issues.push(Issue {
                        path: vec![name.into()],
                        message: format!("Expected boolean, received {}", js_type(other)),
                    });
                    None
                }
            }
        };
        let seen = want("seen", &input.seen);
        let flagged = want("flagged", &input.flagged);
        if !issues.is_empty() {
            return Err(Error::Invalid(issues));
        }
        let m = self.load_message(id).await?;
        let (mut add, mut remove) = (Vec::new(), Vec::new());
        if let Some(s) = seen {
            if s { add.push("\\Seen") } else { remove.push("\\Seen") }
        }
        if let Some(f) = flagged {
            if f { add.push("\\Flagged") } else { remove.push("\\Flagged") }
        }
        let (add, remove): (Vec<String>, Vec<String>) =
            (add.iter().map(|s| s.to_string()).collect(), remove.iter().map(|s| s.to_string()).collect());
        let lock = self.folder_flags_lock(m.folder_id);
        let _held = lock.lock().await;
        let (uid, a2, r2) = (m.uid, add.clone(), remove.clone());
        let online = self.on_server(&m, async move |s| {
            let (a, r): (Vec<&str>, Vec<&str>) =
                (a2.iter().map(String::as_str).collect(), r2.iter().map(String::as_str).collect());
            s.store_flags(uid, &a, &r).await
        });
        let queued = self
            .online_or_queued(&m.account_id, online, async || {
                self.queue_flags(&m.account_id, vec![target(&m)], add.clone(), remove.clone()).await
            })
            .await?
            .is_none();
        // offline: here now, on the server later. A starred sender is a known one: a No about them in the Screener
        // goes (once the copy here says so)
        if queued {
            if flagged == Some(true) {
                self.forgive_known_later();
            }
            return Ok(json!({ "ok": true, "queued": true }));
        }
        let (mid, fid, was_seen) = (m.id, m.folder_id, m.flags.iter().any(|f| f == "\\Seen"));
        self.read(move |c| {
            let tx = c.transaction()?;
            let flags: String = tx
                .query_row("select flags from messages where id = ?1", [mid], |r| r.get(0))
                .optional()?
                .unwrap_or_else(|| "[]".into());
            let mut flags: Vec<String> = serde_json::from_str(&flags).unwrap_or_default();
            for f in &add {
                flags.retain(|x| x != f);
                flags.push(f.clone());
            }
            flags.retain(|x| !remove.contains(x));
            let seen_now = flags.iter().any(|x| x == "\\Seen");
            tx.execute(
                "update messages set flags = ?2, seen = ?3, flagged = ?4 where id = ?1",
                params![
                    mid,
                    serde_json::to_string(&flags).expect("flags"),
                    seen_now,
                    flags.iter().any(|x| x == "\\Flagged")
                ],
            )?;
            if let Some(s) = seen
                && s != was_seen
            {
                tx.execute(
                    "update folders set unseen = max(unseen + ?2, 0) where id = ?1",
                    params![fid, if s { -1 } else { 1 }],
                )?;
            }
            tx.commit()
        })
        .await?;
        if flagged == Some(true) {
            self.forgive_known_later();
        }
        Ok(json!({ "ok": true }))
    }

    /// Runs `f` on the message's folder; the mail server's own error, so offline changes can tell "can't be reached".
    fn on_server<T>(
        &self,
        m: &Msg,
        f: impl AsyncFnOnce(&mut Session) -> Result<T, ImapError>,
    ) -> impl Future<Output = Result<T, ImapError>> {
        let (core, account, path, fid) = (self.clone(), m.account_id.clone(), m.folder_path.clone(), m.folder_id);
        let kept = crate::sync::kept_uidvalidity(m.folder_uidvalidity);
        async move {
            let (imap, _) = core.account_servers(&account).await.map_err(|e| ImapError::Refused(e.to_string()))?;
            let mut s = core.imap_session(&imap).await?;
            // the UID is the mirror's: only while the folder keeps its UIDVALIDITY (RFC 3501 §2.3.1.1)
            let r = match s.select_kept(&path, kept).await {
                Ok(_) => f(&mut s).await,
                Err(e) => Err(e),
            };
            core.imap_done(&imap, s).await;
            core.resync_if_renumbered(&r, fid);
            r
        }
    }

    /// Moves a message; offline, the move waits (None) when the target is known by id.
    async fn move_message(&self, m: &Msg, dest: &str, dest_id: Option<i64>) -> Result<(), Error> {
        let (uid, d) = (m.uid, dest.to_string());
        let online = self.on_server(m, async move |s| s.move_to(uid, &d).await);
        let queue = async || match dest_id {
            Some(id) => self.queue_move(&m.account_id, vec![target(m)], id).await,
            None => Err(refused(Refusal::Offline, "The mail server cannot be reached right now.")),
        };
        if self.online_or_queued(&m.account_id, online, queue).await?.is_none() {
            return Ok(());
        }
        let (mid, fid, unseen) = (m.id, m.folder_id, i64::from(!m.flags.iter().any(|f| f == "\\Seen")));
        self.read(move |c| {
            c.execute("delete from messages where id = ?1", [mid])?;
            c.execute(
                "update folders set total = max(total - 1, 0), unseen = max(unseen - ?2, 0) where id = ?1",
                params![fid, unseen],
            )
        })
        .await?;
        Ok(())
    }

    /// Moves a message to another folder of its account.
    pub async fn move_to_folder(&self, id: &str, folder_id: Option<Value>) -> Result<Value, Error> {
        let Some(Value::String(dest_id)) = folder_id else {
            return Err(Error::Invalid(vec![Issue { path: vec!["folderId".into()], message: "Required".into() }]));
        };
        let m = self.load_message(id).await?;
        let d = dest_id.parse::<i64>().unwrap_or(-1);
        let dest: Option<(String, String)> = self
            .read(move |c| {
                c.query_row("select path, account_id from folders where id = ?1", [d], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
            })
            .await?;
        let Some((path, account)) = dest.filter(|(_, a)| *a == m.account_id) else {
            return Err(refused(Refusal::BadInput, "Bad destination"));
        };
        let _ = account;
        self.move_message(&m, &path, Some(d)).await?;
        let core = self.clone();
        tokio::spawn(async move {
            let _ = core.sync_folder(&dest_id).await;
        });
        Ok(json!({ "ok": true }))
    }

    /// Delete: to the Trash; from the Trash (or with none), for good.
    pub async fn delete_message(&self, id: &str) -> Result<Value, Error> {
        let m = self.load_message(id).await?;
        let a = m.account_id.clone();
        let trash: Option<(i64, String)> = self
            .read(move |c| {
                c.query_row(
                    "select id, path from folders where account_id = ?1 and special_use = '\\Trash'",
                    [a],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        match trash {
            Some((tid, tpath)) if m.folder_special.as_deref() != Some("\\Trash") => {
                self.move_message(&m, &tpath, Some(tid)).await?;
                let core = self.clone();
                tokio::spawn(async move {
                    let _ = core.sync_folder(&tid.to_string()).await;
                });
            }
            _ => {
                let uid = m.uid;
                let online = self.on_server(&m, async move |s| s.delete(uid).await);
                let queue = async || self.queue_expunge(&m.account_id, vec![target(&m)]).await;
                if self.online_or_queued(&m.account_id, online, queue).await?.is_some() {
                    let mid = m.id;
                    self.read(move |c| c.execute("delete from messages where id = ?1", [mid])).await?;
                }
            }
        }
        Ok(json!({ "ok": true }))
    }

    /// Unsubscribes from the list a message came from, the way the reader offered.
    pub async fn unsubscribe(&self, id: &str) -> Result<Unsubscribed, Error> {
        let m = self.load_message(id).await?;
        let (b, _) = self.body_of(&m).await?;
        let h = &b.body.headers;
        let auth = self.auth_of(&m.account_id, h).await?;
        let offer =
            listunsub::offer(h.unsubscribe.as_ref(), &auth.dkim_pass, m.folder_special.as_deref(), &m.from_addr)
                .ok_or_else(|| refused(Refusal::BadInput, "This message offers no way to unsubscribe."))?;
        match offer.method {
            "one-click" => {
                let url = h.unsubscribe.as_ref().and_then(|u| u.http.clone()).unwrap_or_default();
                listunsub::one_click(&url).await.map_err(|e| Error::Refused(Refusal::Unavailable, e))?;
                Ok(Unsubscribed { done: true, method: offer.method, target: offer.target })
            }
            "mail" => {
                // one address, and the subject the list asks for (some lists need it to know who leaves); the link's
                // body and other recipients aren't used
                let mailto = h.unsubscribe.as_ref().and_then(|u| u.mailto.as_deref());
                let to = listunsub::mailto_address(mailto)
                    .ok_or_else(|| refused(Refusal::BadInput, "This message offers no way to unsubscribe."))?;
                self.unsubscribe_by_mail(&m, &to, listunsub::mailto_subject(mailto)).await?;
                Ok(Unsubscribed { done: true, method: offer.method, target: to })
            }
            _ => Ok(Unsubscribed { done: false, method: offer.method, target: offer.target }),
        }
    }

    /// Senders whose remote images load without asking.
    pub async fn image_senders(&self) -> Result<Vec<String>, Error> {
        self.read(|c| {
            c.prepare("select sender from image_senders order by ltrim(sender, '@')")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
        .await
    }

    pub async fn add_image_sender(&self, sender: Option<Value>) -> Result<Value, Error> {
        let s = match sender {
            Some(Value::String(s)) => s.trim().to_lowercase(),
            _ => return Err(Error::Invalid(vec![Issue { path: vec!["sender".into()], message: "Required".into() }])),
        };
        if s.chars().count() > 320 || !(image_sender_ok(&s)) {
            return Err(Error::Invalid(vec![Issue {
                path: vec!["sender".into()],
                message: "Not an address or @domain".into(),
            }]));
        }
        let s2 = s.clone();
        let full = self.read(|c| c.query_row("select count(*) from image_senders", [], |r| r.get::<_, i64>(0))).await?
            >= MAX_IMAGE_SENDERS;
        if full {
            return Err(Error::Refused(
                Refusal::BadInput,
                format!("You already allow images from {MAX_IMAGE_SENDERS} senders. Remove some first."),
            ));
        }
        self.read(move |c| c.execute("insert into image_senders (sender) values (?1) on conflict do nothing", [s2]))
            .await?;
        Ok(json!({ "sender": s }))
    }

    pub async fn remove_image_sender(&self, sender: &str) -> Result<(), Error> {
        let s = sender.to_lowercase();
        self.read(move |c| c.execute("delete from image_senders where sender = ?1", [s])).await?;
        Ok(())
    }

    /// Keeps bodies ready ahead of opening: every message of the account's offline window ([`Offline`], 30 days unless
    /// chosen) in every folder (Trash and Junk aside), newest
    /// and the Inbox first, a few hundred per run; each sync continues where the last one stopped. Read-only.
    pub(crate) fn prefetch_bodies(&self, account_id: &str) {
        if !prefetching().lock().unwrap_or_else(|p| p.into_inner()).insert(account_id.to_string()) {
            return;
        }
        let (core, account) = (self.clone(), account_id.to_string());
        tokio::spawn(async move {
            let _ = core.prefetch_now(&account, 30).await;
            prefetching().lock().unwrap_or_else(|p| p.into_inner()).remove(&account);
        });
    }

    /// What `account_id` keeps for reading offline.
    pub async fn offline(&self, account_id: &str) -> Result<Offline, Error> {
        let kept = self.setting(&offline_key(account_id)).await?.and_then(|v| serde_json::from_str::<Offline>(&v).ok());
        let default_days = offline_days();
        Ok(match kept {
            Some(o) => Offline { default_days, ..o },
            None => Offline { days: Some(default_days), attachments: false, default_days },
        })
    }

    /// Sets what `account_id` keeps for reading offline, and starts keeping more at once. Bodies already kept stay
    /// when the choice gets shorter: they go with the message.
    pub async fn set_offline(&self, account_id: &str, o: Offline) -> Result<Offline, Error> {
        if o.days.is_some_and(|d| !(1..=OFFLINE_MAX_DAYS).contains(&d)) {
            return Err(Error::Invalid(vec![Issue {
                path: vec!["days".into()],
                message: format!("Number must be between 1 and {OFFLINE_MAX_DAYS}"),
            }]));
        }
        let a = account_id.to_string();
        let known: bool = self
            .read(move |c| c.query_row("select exists (select 1 from accounts where id = ?1)", [a], |r| r.get(0)))
            .await?;
        if !known {
            return Err(Error::Refused(Refusal::NotFound, "Account not found".into()));
        }
        let value = json!({ "days": o.days, "attachments": o.attachments }).to_string();
        self.set_setting(&offline_key(account_id), Some(&value)).await?;
        self.prefetch_bodies(account_id);
        self.offline(account_id).await
    }

    async fn prefetch_now(&self, account_id: &str, limit: i64) -> Result<(), Error> {
        let keep = self.offline(account_id).await?;
        // the environment's 0 keeps only the Inbox's newest, for tests; a choice in Settings is days or everything
        let days = keep.days.unwrap_or(i64::MAX / 86_400_000);
        let largest = if keep.attachments { max_message_bytes() } else { PREFETCH_MAX_BYTES };
        let (a, since) = (account_id.to_string(), store::now_ms().saturating_sub(days.saturating_mul(86_400_000)));
        let rows: Vec<(i64, u32, String, Option<i64>, i64)> = self
            .read(move |c| {
                let q = if days > 0 {
                    "select m.id, m.uid, f.path, f.uidvalidity, m.size from messages m join folders f on f.id = m.folder_id
                     where f.account_id = ?1 and m.uid > 0 and m.size < ?3 and coalesce(f.special_use, '') not in ('\\Trash', '\\Junk')
                       and m.date > ?4 and not exists (select 1 from message_bodies b where b.message_id = m.id)
                     order by (f.special_use = '\\Inbox') desc, m.date desc, m.id desc limit max(?2, 300)"
                } else {
                    "select m.id, m.uid, f.path, f.uidvalidity, m.size from messages m join folders f on f.id = m.folder_id
                     where f.account_id = ?1 and m.uid > 0 and f.special_use = '\\Inbox' and m.size < ?3 and ?4 = ?4
                       and not exists (select 1 from message_bodies b where b.message_id = m.id)
                     order by m.date desc, m.id desc limit ?2"
                };
                c.prepare(q)?.query_map(params![a, limit, largest, since], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect()
            })
            .await?;
        let mut unfinished = self.unfinished(account_id).await?;
        let rows: Vec<_> =
            rows.into_iter().filter(|r| unfinished.get(&r.0).is_none_or(|n| *n < MAX_UNFINISHED)).collect();
        if rows.is_empty() {
            return Ok(());
        }
        #[allow(clippy::type_complexity)]
        let mut by_folder: Vec<(String, Option<i64>, Vec<(i64, u32)>)> = Vec::new();
        // (with large attachments kept, a run stops at PREFETCH_RUN_BYTES; the next sync goes on)
        let mut bytes = 0i64;
        for (id, uid, path, uv, size) in rows {
            if bytes > 0 && bytes + size > PREFETCH_RUN_BYTES {
                break;
            }
            bytes += size;
            match by_folder.iter_mut().find(|(p, _, _)| *p == path) {
                Some((_, _, l)) => l.push((id, uid)),
                None => by_folder.push((path, uv, vec![(id, uid)])),
            }
        }
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = self.imap_session(&imap).await.map_err(imap_refused)?;
        for (path, uv, list) in by_folder {
            // (a renumbered folder: its UIDs may name other messages, whose bodies mustn't be kept as these)
            if s.examine_kept(&path, crate::sync::kept_uidvalidity(uv)).await.is_err() {
                continue;
            }
            let uids: Vec<u32> = list.iter().map(|(_, u)| *u).collect();
            let Ok(raws) = s.fetch_raws(&uids).await else { break };
            for (uid, raw) in raws {
                if raw.len() as i64 > largest {
                    continue;
                }
                let Some((id, _)) = list.iter().find(|(_, u)| *u == uid) else { continue };
                // noted before it is read and forgotten after: a message that ends the app isn't tried at every start
                *unfinished.entry(*id).or_insert(0) += 1;
                self.keep_unfinished(account_id, &mut unfinished).await?;
                // Junk and Trash aren't prefetched; Sent and Drafts are your own mail, which Autocrypt skips
                self.note_autocrypt(account_id, None, &raw).await;
                let parsed = blocking(move || body::parse(&raw)).await?;
                if parsed.headers.secure.is_none() {
                    let _ = self.store_body(*id, Cached { body: parsed, safe: None }).await;
                }
                unfinished.remove(id);
                self.keep_unfinished(account_id, &mut unfinished).await?;
            }
        }
        self.imap_done(&imap, s).await;
        Ok(())
    }

    /// The messages whose bodies were being read ahead when the app ended, and how often.
    async fn unfinished(&self, account_id: &str) -> Result<BTreeMap<i64, u32>, Error> {
        let kept = self.setting(&unfinished_key(account_id)).await?;
        Ok(kept.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
    }

    async fn keep_unfinished(&self, account_id: &str, list: &mut BTreeMap<i64, u32>) -> Result<(), Error> {
        while list.len() > MAX_UNFINISHED_KEPT {
            list.pop_first();
        }
        let value = (!list.is_empty()).then(|| serde_json::to_string(list).unwrap_or_default());
        self.set_setting(&unfinished_key(account_id), value.as_deref()).await
    }
}

/// What the reader says of mail whose sender could not be confirmed (senders.rs): anyone can write a known address.
fn unverified_warning(from_addr: &str) -> auth::Warning {
    auth::Warning {
        kind: "unverified",
        level: "warn",
        message: format!(
            "Your mail server could not confirm that this message comes from {from_addr}. Anyone can write a sender's address, so it may not be from who it says."
        ),
    }
}

/// The list row of a message (NCMail's listItem).
/// What an opened message's own header block says, for the fields it has.
#[derive(Debug, Default, PartialEq)]
struct ProtectedView {
    subject: Option<String>,
    to: Option<Value>,
    cc: Option<Value>,
    date: Option<i64>,
}

fn protected_view(block: &[u8]) -> ProtectedView {
    use crate::mail::headers::{Fetched, raw_header, to_row};
    let row = to_row(Fetched {
        uid: 0,
        flags: Vec::new(),
        size: 0,
        has_attachments: false,
        invite: false,
        internal_date: None,
        header_block: block,
    });
    let has = |n: &str| raw_header(block, n).is_some();
    ProtectedView {
        subject: has("Subject").then_some(row.subject),
        to: has("To").then(|| json!(row.to)),
        cc: has("Cc").then(|| json!(row.cc)),
        date: has("Date").then_some(row.date),
    }
}

/// The addresses of a mirrored message, as they may be shown.
fn shown_list(kept: &str) -> Value {
    let mut list: Value = serde_json::from_str(kept).unwrap_or(json!([]));
    for field in list.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut).flat_map(|o| o.values_mut())
    {
        if let Value::String(s) = field {
            *s = shown(std::mem::take(s));
        }
    }
    list
}

fn item_of(m: &Msg) -> Item {
    let (sent_to, sent_to_more) = crate::messages::sent_to(&m.to.to_string(), &m.cc.to_string());
    Item {
        labels: m.flags.iter().filter_map(|f| f.strip_prefix(LABEL_PREFIX).map(str::to_string)).collect(),
        id: m.id.to_string(),
        uid: m.uid.to_string(),
        subject: m.subject.clone(),
        from_name: m.from_name.clone(),
        from_addr: m.from_addr.clone(),
        date: store::iso(m.date),
        seen: m.flags.iter().any(|f| f == "\\Seen"),
        flagged: m.flags.iter().any(|f| f == "\\Flagged"),
        answered: m.flags.iter().any(|f| f == "\\Answered"),
        has_attachments: m.has_attachments,
        size: m.size,
        preview: None,
        thread: None,
        thread_id: None,
        muted: false,
        unverified: m.unverified,
        to_list: sent_to,
        to_more: sent_to_more,
    }
}

/// What zod calls a value's type in its messages.
pub(crate) fn js_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// An address or "@domain" (NCMail's image-sender rule).
fn image_sender_ok(s: &str) -> bool {
    let domain_ok = |d: &str| {
        let Some((left, last)) = d.rsplit_once('.') else { return false };
        !left.is_empty()
            && left.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
            && !last.is_empty()
            && last.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    match s.strip_prefix('@') {
        Some(d) => domain_ok(d),
        None => match s.split_once('@') {
            Some((local, d)) => {
                !local.is_empty()
                    && !local.contains(|c: char| c.is_whitespace() || "@<>()\",;:\\".contains(c))
                    && domain_ok(d)
            }
            None => false,
        },
    }
}

/// Folded header lines joined (`\r?\n` then white space becomes one space).
fn unfold_headers(head: &str) -> String {
    let mut out = String::with_capacity(head.len());
    let mut chars = head.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            let mut look = chars.clone();
            look.next();
            if matches!(look.peek(), Some(' ' | '\t')) {
                chars.next();
                while matches!(chars.peek(), Some(' ' | '\t')) {
                    chars.next();
                }
                out.push(' ');
                continue;
            }
        } else if c == '\n' && matches!(chars.peek(), Some(' ' | '\t')) {
            while matches!(chars.peek(), Some(' ' | '\t')) {
                chars.next();
            }
            out.push(' ');
            continue;
        }
        out.push(c);
    }
    out
}

/// The first `units` UTF-16 units of `s` (as JavaScript's slice), on a character boundary.
fn cut_utf16(s: &str, units: usize) -> String {
    let mut n = 0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if n + c.len_utf16() > units {
            break;
        }
        n += c.len_utf16();
        end = i + c.len_utf8();
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_from_is_shown_only_for_someone_elses_address() {
        let h = |fwd: Option<&str>, delivered: &[&str]| body::BodyHeaders {
            forwarded_for: fwd.map(str::to_string),
            delivered_to: delivered.iter().map(|d| d.to_string()).collect(),
            ..Default::default()
        };
        let own = vec!["me@example.test".to_string(), "alias@example.test".to_string()];
        // another mailbox's rule (Exchange) or a generic server forwarding: shown
        assert_eq!(
            forwarded_from(&h(Some("anna@corp.example"), &["me@example.test"]), &own, "erik@corp.example").as_deref(),
            Some("anna@corp.example")
        );
        // nothing forwarded (a Bcc, a list): nothing
        assert_eq!(forwarded_from(&h(None, &["me@example.test"]), &own, "erik@corp.example"), None);
        // your own alias, or an address delivered to you, or the sender passing it on again: nothing
        assert_eq!(forwarded_from(&h(Some("alias@example.test"), &[]), &own, "erik@corp.example"), None);
        assert_eq!(
            forwarded_from(&h(Some("box@example.test"), &["box@example.test"]), &own, "erik@corp.example"),
            None
        );
        assert_eq!(forwarded_from(&h(Some("erik@corp.example"), &[]), &own, "Erik@Corp.example"), None);
    }

    /// The receiving server believed is the account's own mail server (by its host name, as such servers write their
    /// authserv-id, once its mail shows that): its result counts, a sender-written one doesn't, and the verdict is
    /// worked out at reading time.
    #[tokio::test]
    async fn the_accounts_server_is_believed() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let server = |h: &str| crate::accounts::ServerInput {
            host: h.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let a = core
            .add_account(crate::accounts::AccountInput {
                name: "Work".into(),
                sender_name: None,
                email: "me@example.com".into(),
                imap: server("Mail.Example.com"),
                smtp: server("smtp.example.com"),
                sync_months: None,
            })
            .await
            .unwrap();
        let raw = |ar: &str| {
            format!("Authentication-Results: {ar}\r\nFrom: a@bank.test\r\nSubject: hi\r\n\r\nhello\r\n").into_bytes()
        };
        let verdict = async |ar: &str| {
            let h = body::parse(&raw(ar)).headers;
            auth::sender_authenticated(&core.auth_of(&a.id, &h).await.unwrap(), "bank.test")
        };
        assert!(!verdict("mail.example.com; dmarc=pass header.from=bank.test").await, "not known yet");
        let seen: Vec<crate::authserv::Seen> =
            (0..20).map(|i| (i, "mail.example.com".into(), format!("d{}.test", i % 5))).collect();
        let key = crate::authserv::seen_key(&a.id);
        core.set_setting(&key, Some(&serde_json::to_string(&seen).unwrap())).await.unwrap();
        assert!(verdict("mail.example.com; dmarc=pass header.from=bank.test").await);
        assert!(!verdict("evil.test; dmarc=pass header.from=bank.test").await);
        assert!(!verdict("mx.example.com; dmarc=pass header.from=bank.test").await, "only the server's own name");
    }

    /// The offline window: 30 days unless chosen, days or everything, kept per account and gone with it.
    #[tokio::test]
    async fn offline_window_is_kept_per_account() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let server = |h: &str| crate::accounts::ServerInput {
            host: h.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let a = core
            .add_account(crate::accounts::AccountInput {
                name: "Work".into(),
                sender_name: None,
                email: "me@example.com".into(),
                imap: server("127.0.0.1"),
                smtp: server("127.0.0.1"),
                sync_months: None,
            })
            .await
            .unwrap();
        let o = core.offline(&a.id).await.unwrap();
        assert_eq!((o.days, o.attachments, o.default_days), (Some(offline_days()), false, offline_days()));
        let set = core.set_offline(&a.id, Offline { days: None, attachments: true, default_days: 0 }).await.unwrap();
        assert_eq!((set.days, set.attachments), (None, true));
        assert_eq!(core.offline(&a.id).await.unwrap().days, None);
        let set =
            core.set_offline(&a.id, Offline { days: Some(365), attachments: false, default_days: 0 }).await.unwrap();
        assert_eq!(set.days, Some(365));
        assert!(matches!(
            core.set_offline(&a.id, Offline { days: Some(0), attachments: false, default_days: 0 }).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            core.set_offline("nope", Offline { days: Some(30), attachments: false, default_days: 0 }).await,
            Err(Error::Refused(Refusal::NotFound, _))
        ));
        core.remove_account(&a.id).await.unwrap();
        assert_eq!(core.setting(&offline_key(&a.id)).await.unwrap(), None);
    }

    /// What the reader takes from a protected part's own headers: only the fields it has.
    #[test]
    fn protected_view_takes_the_fields_present() {
        let v = protected_view(b"Subject: =?utf-8?q?M=C3=A5nadsrapport?=\r\nCc: Carol <carol@example.net>\r\nDate: Tue, 02 May 2024 09:00:00 +0000\r\n");
        assert_eq!(v.subject.as_deref(), Some("M\u{e5}nadsrapport"));
        assert_eq!(v.cc, Some(json!([{ "name": "Carol", "address": "carol@example.net" }])));
        assert_eq!(v.date, Some(1_714_640_400_000));
        assert_eq!(v.to, None);
        assert_eq!(protected_view(b"Content-Type: text/plain\r\n"), ProtectedView::default());
    }

    #[test]
    fn small_rules() {
        assert!(image_sender_ok("a@b.test") && image_sender_ok("@b.test"));
        assert!(!image_sender_ok("b.test") && !image_sender_ok("a b@c.test") && !image_sender_ok("@nodot"));
        assert_eq!(unfold_headers("A: 1\r\n  2\r\nB: 3"), "A: 1 2\r\nB: 3");
        assert_eq!(cut_utf16("a😀b", 2), "a");
        assert_eq!(cut_utf16("a😀b", 3), "a😀");
    }

    /// Writing out and sealing a big body that is already clean (a long plain-text mail, or one cleaned before) is CPU
    /// work too: a ticker task on the same (single-threaded) runtime must keep ticking while it is stored, and the body
    /// comes back and is kept as it was.
    #[tokio::test]
    async fn sealing_a_big_clean_body_does_not_hold_up_the_async_thread() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let text = "a line of plain text, \"quoted\" and with a tab\there\n".repeat(400_000);
        let html = "<p>x</p>".repeat(400_000);
        let safe = SafeHtml { v: sanitize::VERSION, html: html.clone(), has_remote_images: false };
        let body = Body { html: Some(html), text, attachments: vec![], headers: Default::default() };
        let cached = Cached { body, safe: Some(safe) };
        let alone = Instant::now();
        core.secrets.seal_bound(&serde_json::to_string(&cached).unwrap(), &bound(1)).unwrap();
        let alone = alone.elapsed();

        let ticks = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let ticker = tokio::spawn({
            let ticks = ticks.clone();
            async move {
                loop {
                    ticks.lock().unwrap().push(Instant::now());
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        });
        tokio::task::yield_now().await;
        let start = Instant::now();
        let stored = core.store_body(1, cached.clone()).await.unwrap();
        let took = start.elapsed();
        ticker.abort();
        assert_eq!(
            serde_json::to_string(&stored).unwrap(),
            serde_json::to_string(&cached).unwrap(),
            "stored as it came"
        );
        let ticks = ticks.lock().unwrap();
        let during = ticks.iter().filter(|t| **t >= start).count() as u32;
        assert!(alone.as_millis() >= 40, "the body is too small to tell: writing and sealing it alone takes {alone:?}");
        // judged against how long storing took this time, not against the separate measurement above: on a busy
        // machine one of the two can be several times slower than the other
        let expected = (took.as_millis() / 5) as u32;
        assert!(
            during > expected / 4,
            "the ticker ticked {during} times while storing took {took:?}; sealing alone takes {alone:?}"
        );
    }

    /// `store_body` (reached by prefetch, with no one opening the mail) cleaned the HTML
    /// right on the async thread, so a heavy mail stopped everything else the core was doing until it finished. A
    /// ticker task on the same (single-threaded) runtime must keep ticking while a slow body is stored.
    #[tokio::test]
    async fn storing_a_heavy_body_does_not_hold_up_the_async_thread() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        // the attack from the report (a 20,000-declaration rule and 100,000 matching tags), plus a big plain body so
        // cleaning takes a while even with the style limits
        let decls: String = (0..20_000).map(|i| format!("a{i}:x;")).collect();
        let html = format!("<style>p{{{decls}}}</style>{}{}", "<p>".repeat(100_000), "<div>word</div>".repeat(100_000));
        let alone = Instant::now();
        sanitize::sanitize(&html, true);
        let alone = alone.elapsed();

        let ticks = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let ticker = tokio::spawn({
            let ticks = ticks.clone();
            async move {
                loop {
                    ticks.lock().unwrap().push(Instant::now());
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        });
        tokio::task::yield_now().await;
        let body = Body { html: Some(html), text: String::new(), attachments: vec![], headers: Default::default() };
        let start = Instant::now();
        let stored = core.store_body(1, Cached { body, safe: None }).await.unwrap();
        let took = start.elapsed();
        ticker.abort();
        assert!(stored.safe.is_some());
        let ticks = ticks.lock().unwrap();
        let during = ticks.iter().filter(|t| **t >= start).count() as u32;
        assert!(took < Duration::from_secs(30), "storing took {took:?}");
        // the ticker kept running for at least a quarter of the time the cleaning takes (one tick per 5 ms, or a bit fewer)
        let expected = (alone.as_millis() / 5) as u32;
        assert!(
            during > expected / 4,
            "the ticker ticked {during} times while storing took {took:?}; cleaning alone takes {alone:?}"
        );
    }

    /// A message whose body was being read ahead when the app ended, twice, is not read ahead again; opening it still
    /// reads it. One read to its end leaves no note.
    #[tokio::test]
    async fn a_message_that_ends_the_app_is_not_read_ahead_for_ever() {
        let k = crate::testkit::kit().await;
        for subject in ["Bad", "Good"] {
            k.imap.deliver("INBOX", &crate::testkit::mail("bo@example.test", subject), &[]);
        }
        k.core.sync_account("a").await.unwrap();
        // (dated long ago, so the sync fetched neither)
        k.sql("update messages set date = unixepoch() * 1000").await;
        let id = k.number("select id from messages where subject = 'Bad'").await;
        let left = async |n: u32| {
            let mut list = BTreeMap::from([(id, n)]);
            k.core.keep_unfinished("a", &mut list).await.unwrap();
        };
        let bodies =
            "select count(*) from message_bodies b join messages m on m.id = b.message_id where m.subject = 'Bad'";
        left(MAX_UNFINISHED).await;
        k.core.prefetch_now("a", 10).await.unwrap();
        assert_eq!(k.number(bodies).await, 0);
        assert_eq!(k.number("select count(*) from message_bodies").await, 1, "the other one is read ahead");
        assert_eq!(k.core.unfinished("a").await.unwrap(), BTreeMap::from([(id, MAX_UNFINISHED)]));
        assert!(k.core.message(&id.to_string()).await.unwrap().text.contains("Bad."));
        // stopped once: tried again, and forgotten when it went well
        k.sql("delete from message_bodies").await;
        left(1).await;
        k.core.prefetch_now("a", 10).await.unwrap();
        assert_eq!(k.number(bodies).await, 1);
        assert!(k.core.unfinished("a").await.unwrap().is_empty());
    }

    /// Mail stored before names were cleaned shows them without the characters that turn the text around.
    #[tokio::test]
    async fn names_stored_before_are_shown_clean() {
        let k = crate::testkit::kit().await;
        k.imap.deliver("INBOX", &crate::testkit::mail("Bo <bo@example.test>", "Hello"), &[]);
        k.core.sync_account("a").await.unwrap();
        k.sql("update messages set from_name = 'Bank' || char(0x202e) || 'x', subject = 'He' || char(0x2066) || 'llo'")
            .await;
        let id = k.number("select max(id) from messages").await.to_string();
        let m = serde_json::to_value(k.core.message(&id).await.unwrap()).unwrap().to_string();
        assert!(m.contains("Bankx") && !m.contains('\u{202e}') && !m.contains('\u{2066}'), "{m}");
        let fid = k.folder("INBOX").await.to_string();
        let l = serde_json::to_value(k.core.messages(&fid, Default::default()).await.unwrap()).unwrap().to_string();
        assert!(l.contains("Bankx") && !l.contains('\u{202e}') && !l.contains('\u{2066}'), "{l}");
    }
}
