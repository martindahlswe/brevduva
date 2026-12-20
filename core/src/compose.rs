//! Writing mail (NCMail's send.ts, drafts.ts, templates.ts, receipts.ts):
//!  - sending: built here, delivered over SMTP (Bcc in the envelope only), then a copy in Sent unless the provider files
//!    one itself; with a delay (undo send) or a time (send later) it waits in the outbox ([`crate::outbox`])
//!  - drafts live in the server's Drafts folder: saving appends the new version and removes the one it replaces
//!  - templates: reusable messages, kept here
//!  - read receipts: sent only when the person chooses to

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::mail::compose::{self, Attachment, Outgoing, Recipient};
use crate::mail::imap::ImapError;
use crate::mail::{body, mdn, sanitize, smtp};
use crate::shared_senders::Fallback;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::uploads::{MAX_ATTACHMENTS, max_message_bytes};
use crate::{Core, Error, Issue, Refusal, store};

fn bad(m: &str) -> Error {
    Error::Refused(Refusal::BadInput, m.into())
}

fn too_big() -> Error {
    Error::Refused(
        Refusal::TooLarge,
        format!("Attachments can be at most {} MB per message", max_message_bytes() / 1024 / 1024),
    )
}

/// Reads a JSON body field by field, collecting what's wrong as zod would (the page shows only the first sentence).
pub(crate) struct In<'a> {
    o: Option<&'a Map<String, Value>>,
    pub issues: Vec<Issue>,
}

impl<'a> In<'a> {
    pub fn new(v: &'a Value) -> In<'a> {
        let mut i = In { o: v.as_object(), issues: Vec::new() };
        if i.o.is_none() {
            i.issue(&[], &format!("Expected object, received {}", crate::reading::js_type(v)));
        }
        i
    }
    pub fn issue(&mut self, path: &[&str], m: &str) {
        self.issues.push(Issue { path: path.iter().map(|s| s.to_string()).collect(), message: m.into() });
    }
    pub(crate) fn get(&self, k: &str) -> Option<&'a Value> {
        self.o.and_then(|o| o.get(k))
    }
    fn wrong(&mut self, k: &str, want: &str, v: &Value) {
        self.issue(&[k], &format!("Expected {want}, received {}", crate::reading::js_type(v)));
    }
    pub fn string(&mut self, k: &str) -> Option<String> {
        match self.get(k) {
            None => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(v) => {
                self.wrong(k, "string", v);
                None
            }
        }
    }
    pub fn bool(&mut self, k: &str) -> Option<bool> {
        match self.get(k) {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(v) => {
                self.wrong(k, "boolean", v);
                None
            }
        }
    }
    pub fn int(&mut self, k: &str) -> Option<i64> {
        match self.get(k) {
            None => None,
            Some(Value::Number(n)) => match n.as_i64() {
                Some(i) => Some(i),
                None => {
                    self.issue(&[k], "Expected integer, received float");
                    None
                }
            },
            Some(v) => {
                self.wrong(k, "number", v);
                None
            }
        }
    }
    pub fn strings(&mut self, k: &str) -> Vec<String> {
        match self.get(k) {
            None => Vec::new(),
            Some(Value::Array(a)) => {
                let mut out = Vec::new();
                for (i, v) in a.iter().enumerate() {
                    match v {
                        Value::String(s) => out.push(s.clone()),
                        v => self.issue(
                            &[k, &i.to_string()],
                            &format!("Expected string, received {}", crate::reading::js_type(v)),
                        ),
                    }
                }
                out
            }
            Some(v) => {
                self.wrong(k, "array", v);
                Vec::new()
            }
        }
    }
    pub fn array(&mut self, k: &str) -> Vec<&'a Value> {
        match self.get(k) {
            None => Vec::new(),
            Some(Value::Array(a)) => a.iter().collect(),
            Some(v) => {
                self.wrong(k, "array", v);
                Vec::new()
            }
        }
    }
    pub fn uuid(&mut self, k: &str) -> Option<String> {
        let s = self.string(k)?;
        if store::is_id(&s) {
            Some(s)
        } else {
            self.issue(&[k], "Invalid uuid");
            None
        }
    }
    pub fn done(self) -> Result<(), Error> {
        if self.issues.is_empty() { Ok(()) } else { Err(Error::Invalid(self.issues)) }
    }
}

/// How a message refers to an attachment: a file uploaded before, a message of yours attached whole ("forward as
/// attachment", fetched when the message is built), or (older clients, tests) the content itself.
#[derive(Debug, Clone)]
pub(crate) enum AttachmentIn {
    Upload { id: String, filename: Option<String> },
    Message { id: String, filename: Option<String> },
    Content { filename: String, content_type: Option<String>, base64: String },
}

fn attachments_in(i: &mut In) -> Vec<AttachmentIn> {
    let list = i.array("attachments");
    if list.len() > MAX_ATTACHMENTS {
        i.issue(&["attachments"], &format!("Array must contain at most {MAX_ATTACHMENTS} element(s)"));
    }
    let mut out = Vec::new();
    for (n, a) in list.into_iter().enumerate() {
        let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
        let ok = |k: &str| a.get(k).is_none_or(Value::is_string);
        let got = match (s("uploadId"), s("messageId"), s("contentBase64")) {
            (Some(id), _, _) if store::is_id(&id) && ok("filename") => {
                Some(AttachmentIn::Upload { id, filename: s("filename") })
            }
            (_, Some(id), _)
                if !id.is_empty()
                    && id.len() <= 18
                    && id.bytes().all(|b| b.is_ascii_digit())
                    && s("filename").is_none_or(|f| f.chars().count() <= 255)
                    && ok("filename") =>
            {
                Some(AttachmentIn::Message { id, filename: s("filename") })
            }
            (_, _, Some(b)) if s("filename").is_some() && ok("contentType") => Some(AttachmentIn::Content {
                filename: s("filename").unwrap_or_default(),
                content_type: s("contentType"),
                base64: b,
            }),
            _ => None,
        };
        match got {
            Some(g) => out.push(g),
            None => i.issue(&["attachments", &n.to_string()], "Invalid input"),
        }
    }
    out
}

/// A message as the composer sends it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mail {
    pub to: Vec<Recipient>,
    pub cc: Vec<Recipient>,
    pub bcc: Vec<Recipient>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub attachments: Vec<AttachmentIn>,
    pub read_receipt: bool,
    /// The sender's Autocrypt header line (sent mail only, [`crate::encryption`]).
    pub autocrypt: Option<String>,
}

/// Who a message is from: an identity of the account.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sender {
    pub name: String,
    pub email: String,
    pub signature_html: String,
    pub signature_text: String,
    pub reply_to: String,
}

/// A finished message and who it goes to: nothing left to look up.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub raw: Vec<u8>,
    pub from: String,
    pub to: Vec<String>,
    /// Encrypted mail with Bcc: one copy per Bcc recipient, encrypted just for them (and you), each sent on its own.
    /// Only `raw` is filed in Sent.
    pub copies: Vec<(String, Vec<u8>)>,
    /// Its Message-ID, with <> (empty for one read back from the outbox).
    pub message_id: String,
}

/// `security` as zod checks it: an object with booleans `sign` (when `with_sign`) and `encrypt`, and a protocol.
pub(crate) fn security_in(i: &mut In, with_sign: bool) -> Option<crate::protect::SecurityRequest> {
    use crate::secure::types::Protocol;
    let v = i.get("security")?;
    let Some(o) = v.as_object() else {
        i.issue(&["security"], &format!("Invalid input: expected object, received {}", crate::reading::js_type(v)));
        return None;
    };
    let flag = |k: &str, i: &mut In| match o.get(k) {
        Some(Value::Bool(b)) => Some(*b),
        other => {
            let got = other.map_or("undefined".to_string(), |v| crate::reading::js_type(v).to_string());
            i.issue(&["security", k], &format!("Invalid input: expected boolean, received {got}"));
            None
        }
    };
    let sign = if with_sign { flag("sign", i) } else { Some(false) };
    let encrypt = flag("encrypt", i);
    let protocol = match o.get("protocol").and_then(Value::as_str).and_then(Protocol::parse) {
        Some(p) => Some(p),
        None => {
            i.issue(&["security", "protocol"], "Invalid option: expected one of \"pgp\"|\"smime\"");
            None
        }
    };
    Some(crate::protect::SecurityRequest { sign: sign?, encrypt: encrypt?, protocol: protocol? })
}

/// Recipients for sending: exactly one address each, or the request is refused.
fn recipients(i: &mut In, k: &str) -> Vec<Recipient> {
    let mut out = Vec::new();
    for (n, s) in i.strings(k).into_iter().enumerate() {
        let len = s.chars().count();
        if len < 3 {
            i.issue(&[k, &n.to_string()], "String must contain at least 3 character(s)");
        } else if len > 998 {
            i.issue(&[k, &n.to_string()], "String must contain at most 998 character(s)");
        } else {
            match compose::parse_recipient(&s) {
                Some(r) => out.push(r),
                None => i.issue(
                    &[k, &n.to_string()],
                    &format!("\"{}\" is not a single email address", s.chars().take(80).collect::<String>()),
                ),
            }
        }
    }
    out
}

/// Recipients of a draft: kept as written where they aren't one address (a draft may be unfinished).
fn draft_recipients(i: &mut In, k: &str) -> Vec<Recipient> {
    i.strings(k)
        .into_iter()
        .filter_map(|s| {
            compose::parse_recipient(&s).or_else(|| {
                let t = s.replace(['\r', '\n'], " ").trim().to_string();
                (!t.is_empty()).then_some(Recipient { name: String::new(), address: t })
            })
        })
        .collect()
}

/// The parts of a message shared by sending and drafts.
fn mail_in(i: &mut In, draft: bool) -> Mail {
    let (to, cc, bcc) = if draft {
        (draft_recipients(i, "to"), draft_recipients(i, "cc"), draft_recipients(i, "bcc"))
    } else {
        let to = recipients(i, "to");
        if i.get("to").is_none() {
            i.issue(&["to"], "Required");
        } else if i.get("to").and_then(Value::as_array).is_some_and(|a| a.is_empty()) {
            i.issue(&["to"], "Array must contain at least 1 element(s)");
        }
        (to, recipients(i, "cc"), recipients(i, "bcc"))
    };
    let subject = i.string("subject").unwrap_or_default();
    // the longest a header line may be (RFC 5322 §2.1.1)
    if subject.chars().count() > 998 {
        i.issue(&["subject"], "String must contain at most 998 character(s)");
    }
    let html = i.string("html");
    if html.as_ref().is_some_and(|h| h.len() > compose::MAX_HTML) {
        i.issue(&["html"], &format!("String must contain at most {} character(s)", compose::MAX_HTML));
    }
    Mail {
        to,
        cc,
        bcc,
        subject,
        text: i.string("text").unwrap_or_default(),
        html,
        // copied from the message replied to, so from its sender: an id that isn't one clean <id> (a line break in it
        // would add a header line to the reply) is left out, and the reply goes without it
        in_reply_to: i.string("inReplyTo").and_then(|r| compose::msg_id(&r)),
        references: i.strings("references").iter().filter_map(|r| compose::msg_id(r)).collect(),
        attachments: attachments_in(i),
        read_receipt: i.bool("readReceipt").unwrap_or(false),
        autocrypt: None,
    }
}

/// "Re: Plans / May?" becomes "Re_ Plans _ May_.eml".
fn eml_name(subject: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in if subject.is_empty() { "message" } else { subject }.chars() {
        if "\\/:*?\"<>|\r\n\t".contains(c) {
            if !in_run {
                out.push('_');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    let t: String = out.trim().chars().take(80).collect::<String>().trim_end().to_string();
    format!("{}.eml", if t.is_empty() { "message".into() } else { t })
}

/// Providers that file sent mail in Sent themselves; a copy of ours would be a duplicate.
fn auto_saves_sent(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    ["gmail.com", "googlemail.com", "office365.com", "outlook.com"].iter().any(|d| h.ends_with(d))
}

impl Core {
    /// The identity to send as: the one asked for, or the account's default.
    pub(crate) async fn sender(&self, account_id: &str, identity_id: Option<&str>) -> Result<Sender, Error> {
        let (a, i) = (account_id.to_string(), identity_id.map(str::to_string));
        self.read(move |c| {
            c.query_row(
                "select name, email, signature_html, signature_text, reply_to from identities
                 where account_id = ?1 and (?2 is null or id = ?2) order by is_default desc limit 1",
                params![a, i],
                |r| {
                    Ok(Sender {
                        name: r.get(0)?,
                        email: r.get(1)?,
                        signature_html: r.get(2)?,
                        signature_text: r.get(3)?,
                        reply_to: r.get(4)?,
                    })
                },
            )
            .optional()
        })
        .await?
        .ok_or_else(|| bad("Unknown sender identity for this account"))
    }

    /// Attachment references as content, within the size allowed for one message (`extra`: what else it carries).
    async fn resolve_attachments(&self, list: &[AttachmentIn], extra: usize) -> Result<Vec<Attachment>, Error> {
        let mut seen = std::collections::HashSet::new();
        let mut total = extra;
        let mut out = Vec::new();
        for a in list {
            match a {
                AttachmentIn::Message { id, filename } => {
                    if !seen.insert(format!("m{id}")) {
                        return Err(bad("The same message was attached twice."));
                    }
                    let gone = || bad("A forwarded message is no longer available. Please add it again.");
                    let m = self.load_message(id).await.map_err(|_| gone())?;
                    let room = max_message_bytes().saturating_sub(total);
                    if m.size as usize > room {
                        return Err(too_big());
                    }
                    let uid = m.uid;
                    let raw = self.in_folder(&m, false, async |s| s.fetch_raw(uid).await).await?.ok_or_else(gone)?;
                    total += raw.len();
                    if total > max_message_bytes() {
                        return Err(too_big());
                    }
                    let filename = filename
                        .as_deref()
                        .map(|f| f.replace(['\r', '\n'], " "))
                        .filter(|f| !f.is_empty())
                        .unwrap_or_else(|| eml_name(&m.subject));
                    out.push(Attachment { filename, content_type: "message/rfc822".into(), content: raw, cid: None });
                }
                AttachmentIn::Upload { id, filename } => {
                    if !seen.insert(id.clone()) {
                        return Err(bad("The same attachment was added twice."));
                    }
                    let (info, content) = self
                        .upload(id)
                        .await?
                        .ok_or_else(|| bad("An attachment is no longer available. Please add it again."))?;
                    total += content.len();
                    out.push(Attachment {
                        filename: filename.clone().unwrap_or(info.filename),
                        content_type: info.content_type,
                        content,
                        cid: None,
                    });
                }
                AttachmentIn::Content { filename, content_type, base64 } => {
                    let content =
                        STANDARD.decode(base64.trim()).map_err(|_| bad("An attachment could not be read."))?;
                    total += content.len();
                    out.push(Attachment {
                        filename: filename.clone(),
                        content_type: content_type.clone().unwrap_or_default(),
                        content,
                        cid: None,
                    });
                }
            }
        }
        if total > max_message_bytes() {
            return Err(too_big());
        }
        Ok(out)
    }

    /// The message's source. Drafts keep Bcc; sent mail must not show it.
    pub(crate) async fn build_raw(
        &self,
        from: &Sender,
        m: &Mail,
        keep_bcc: bool,
        message_id: Option<String>,
    ) -> Result<Vec<u8>, Error> {
        let domain = from
            .email
            .rsplit_once('@')
            .map(|(_, d)| d.to_string())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "brevduva.local".into());
        let (html, mut images) = match &m.html {
            Some(h) => {
                let (h, imgs) = compose::extract_inline_images(h, &domain);
                (Some(h), imgs)
            }
            None => (None, Vec::new()),
        };
        let inline_bytes = images.iter().map(|i| i.content.len()).sum();
        let files = self.resolve_attachments(&m.attachments, inline_bytes).await?;
        // the plain-text version compares the signature as stored, with its pictures as data: URLs
        let text = match &m.html {
            Some(h) => compose::plain_text(h, &from.signature_html, &from.signature_text),
            None => m.text.clone(),
        };
        images.extend(files);
        let reply_to = (!from.reply_to.is_empty() && !from.reply_to.eq_ignore_ascii_case(&from.email))
            .then(|| from.reply_to.clone());
        let built = compose::build(&Outgoing {
            from_name: from.name.clone(),
            from_email: from.email.clone(),
            reply_to,
            to: m.to.clone(),
            cc: m.cc.clone(),
            bcc: m.bcc.clone(),
            subject: m.subject.clone(),
            text,
            html,
            message_id: message_id.unwrap_or_else(|| compose::new_message_id(&from.email)),
            in_reply_to: m.in_reply_to.clone(),
            references: m.references.clone(),
            read_receipt: m.read_receipt,
            attachments: images,
            keep_bcc,
            date_ms: store::now_ms(),
        });
        // a header of its own at the top: everything else stays as built
        Ok(match &m.autocrypt {
            Some(h) => [format!("{h}\r\n").into_bytes(), built].concat(),
            None => built,
        })
    }

    pub(crate) async fn prepare(
        &self,
        from: &Sender,
        m: &Mail,
        security: Option<crate::protect::SecurityRequest>,
    ) -> Result<Prepared, Error> {
        let message_id = compose::new_message_id(&from.email);
        let raw = self.build_raw(from, m, false, Some(message_id.clone())).await?;
        let addrs = |v: &[Recipient]| v.iter().map(|r| r.address.clone()).collect::<Vec<_>>();
        let all: Vec<String> = [addrs(&m.to), addrs(&m.cc), addrs(&m.bcc)].concat();
        let Some(sec) = security.filter(|s| s.sign || s.encrypt) else {
            return Ok(Prepared { raw, from: from.email.clone(), to: all, copies: Vec::new(), message_id });
        };
        if !sec.encrypt || m.bcc.is_empty() {
            let raw = self.protect_message(&raw, &from.email, &all, sec).await?;
            return Ok(Prepared { raw, from: from.email.clone(), to: all, copies: Vec::new(), message_id });
        }
        // encrypted mail names each recipient's key, so the To/Cc copy is encrypted for To and Cc only (and you), and
        // every Bcc recipient gets a copy encrypted just for them (and you)
        self.recipient_keys(&all, sec.protocol).await?; // every missing key reported at once
        let open: Vec<String> = [addrs(&m.to), addrs(&m.cc)].concat();
        let mut copies: Vec<(String, Vec<u8>)> = Vec::new();
        for b in addrs(&m.bcc) {
            if copies.iter().any(|(t, _)| *t == b) {
                continue;
            }
            let c = self.protect_message(&raw, &from.email, std::slice::from_ref(&b), sec).await?;
            copies.push((b, c));
        }
        let raw = self.protect_message(&raw, &from.email, &open, sec).await?;
        Ok(Prepared { raw, from: from.email.clone(), to: open, copies, message_id })
    }

    /// SMTP delivery, then a copy in Sent (unless the provider files one itself). `delivered` runs as soon as the server
    /// has taken the message, before the copy is saved. A copy that could not be saved doesn't make it fail (the
    /// message went): the user is told in a note.
    pub(crate) async fn deliver(
        &self,
        account_id: &str,
        p: &Prepared,
        delivered: impl AsyncFnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        if let Some(u) = self.deliver_parts(account_id, p, false, |_| std::future::ready(()), delivered).await? {
            self.tell_copy_not_saved(account_id, u, false);
        }
        Ok(())
    }

    /// [`Core::deliver`] in parts: the main transaction (skipped when `main_sent`: an earlier try sent it), then each
    /// Bcc copy, `sent` told of each that went, so that a try after a failure sends only what didn't go. Once all
    /// went it is a success, also when no copy could be kept: then the copy that wasn't saved is returned, for the
    /// caller to keep the draft and tell the user ([`Core::tell_copy_not_saved`]).
    pub(crate) async fn deliver_parts<F: Future<Output = ()>>(
        &self,
        account_id: &str,
        p: &Prepared,
        main_sent: bool,
        sent: impl Fn(Part) -> F,
        delivered: impl AsyncFnOnce() -> Result<(), Error>,
    ) -> Result<Option<Unsaved>, Error> {
        let (imap, smtp_server) = self.account_servers(account_id).await?;
        if !p.to.is_empty() && !main_sent {
            let r = smtp::send(&smtp_server, &p.from, &p.to, &p.raw).await;
            went(r, &imap.host).await?;
            sent(Part::Main).await;
        }
        // Bcc copies encrypted one by one go in transactions of their own
        for (to, raw) in &p.copies {
            let r = smtp::send(&smtp_server, &p.from, std::slice::from_ref(to), raw).await;
            went(r, &imap.host).await?;
            sent(Part::Copy(to.clone())).await;
        }
        delivered().await?;
        if auto_saves_sent(&smtp_server.host) {
            return Ok(None);
        }
        self.save_sent_copy(account_id, &imap, p).await
    }

    /// The copy of a message that went, in the sender address's own Sent folder or else in yours. Never fails: what
    /// couldn't be saved is returned (the message itself went, so the send is not a failure).
    async fn save_sent_copy(
        &self,
        account_id: &str,
        imap: &crate::mail::Server,
        p: &Prepared,
    ) -> Result<Option<Unsaved>, Error> {
        // the sender address's own place for sent mail (a shared mailbox's Sent), if it has one and may be used
        let wanted = self.sent_folder_for(account_id, &p.from).await?;
        let mut moved: Option<(String, Fallback)> = None;
        if let Some(path) = wanted {
            match self.may_save_sent_in(account_id, imap, &path).await {
                Ok(()) => {
                    let saved = self.append_now(imap, &path, &["\\Seen"], &p.raw).await;
                    match saved {
                        Ok(_) => {
                            let (a, fp) = (account_id.to_string(), path.clone());
                            let fid: Option<i64> = self
                                .read(move |c| {
                                    c.query_row(
                                        "select id from folders where account_id = ?1 and path = ?2",
                                        [&a, &fp],
                                        |r| r.get(0),
                                    )
                                    .optional()
                                })
                                .await?;
                            if let Some(fid) = fid {
                                self.sync_soon(fid);
                            }
                            return Ok(None);
                        }
                        Err(e) => {
                            crate::note!("a sent copy could not be saved in the sender address's folder: {e}");
                            moved = Some((path, Fallback::Failed));
                        }
                    }
                }
                Err(why) => moved = Some((path, why)),
            }
        }
        let a = account_id.to_string();
        let sent: Option<(i64, String)> = self
            .read(move |c| {
                c.query_row(
                    "select id, path from folders where account_id = ?1 and special_use = '\\Sent'",
                    [&a],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        let Some((sent_id, path)) = sent else {
            // no Sent of your own to fall back on
            return Ok(moved.map(|(folder, why)| Unsaved { folder, reason: why.word(), error: None }));
        };
        match self.append_now(imap, &path, &["\\Seen"], &p.raw).await {
            Ok(_) => {
                if let Some((folder, why)) = moved {
                    self.tell_sent_copy_moved(account_id, &folder, why, true);
                }
                self.sync_soon(sent_id);
                Ok(None)
            }
            Err(e) => {
                let error = crate::sync::refused(e).to_string();
                crate::note!("a sent message's copy could not be saved in {path}: {error}");
                Ok(Some(match moved {
                    Some((folder, why)) => Unsaved { folder, reason: why.word(), error: Some(error) },
                    None => Unsaved { folder: path, reason: Fallback::Failed.word(), error: Some(error) },
                }))
            }
        }
    }

    /// Saves a message in `path` (APPEND) on a connection checked first, once more on a new one when it broke before
    /// the message was sent ([`Core::imap_append`]).
    pub(crate) async fn append_now(
        &self,
        imap: &crate::mail::Server,
        path: &str,
        flags: &[&str],
        raw: &[u8],
    ) -> Result<Option<u32>, ImapError> {
        let mut s = self.imap_session_to_save(imap).await?;
        let r = self.imap_append(imap, &mut s, path, flags, raw).await;
        self.imap_done(imap, s).await;
        r
    }

    /// Syncs a folder in the background.
    pub(crate) fn sync_soon(&self, folder_id: i64) {
        let core = self.clone();
        tokio::spawn(async move {
            let _ = core.sync_folder(&folder_id.to_string()).await;
        });
    }

    /// `POST /api/accounts/:id/send`: now, after a few seconds (undo send) or at a set time (send later).
    pub async fn send(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let identity = i.uuid("identityId");
        let draft_uid = i.int("draftUid");
        let mut m = mail_in(&mut i, false);
        let delay = i.int("delaySeconds").unwrap_or(0);
        if !(0..=60).contains(&delay) {
            i.issue(
                &["delaySeconds"],
                if delay < 0 {
                    "Number must be greater than or equal to 0"
                } else {
                    "Number must be less than or equal to 60"
                },
            );
        }
        let send_at = i.string("sendAt");
        let at = send_at.as_deref().map(|s| {
            chrono::DateTime::parse_from_rfc3339(s).ok().filter(|_| s.ends_with('Z')).map(|d| d.timestamp_millis())
        });
        if let Some(None) = at {
            i.issue(&["sendAt"], "Invalid datetime");
        }
        let security = security_in(&mut i, true);
        let follow_up = i.string("followUpAt");
        let follow_up = follow_up.as_deref().map(|s| {
            chrono::DateTime::parse_from_rfc3339(s).ok().filter(|_| s.ends_with('Z')).map(|d| d.timestamp_millis())
        });
        if let Some(None) = follow_up {
            i.issue(&["followUpAt"], "Invalid datetime");
        }
        let follow_up = follow_up.flatten();
        i.done()?;
        self.account_servers(account_id).await?;
        let from = self.sender(account_id, identity.as_deref()).await?;
        m.autocrypt = self.autocrypt_header(account_id, &from.email).await;
        let prepared = self.prepare(&from, &m, security).await?;
        let draft_uid = draft_uid.map(|u| u as u32);
        if let Some(Some(at)) = at {
            let now = store::now_ms();
            if at > now + 366 * 86_400_000 {
                return Err(bad("Send later can be at most a year ahead"));
            }
            let q = self.queue_outbox(account_id, &prepared, &m.subject, at.max(now), draft_uid, follow_up).await?;
            return Ok(
                json!({ "ok": true, "queued": true, "outboxId": q.0, "sendAt": q.1, "scheduled": at > now + 120_000 }),
            );
        }
        if delay > 0 {
            let q = self
                .queue_outbox(account_id, &prepared, &m.subject, store::now_ms() + delay * 1000, draft_uid, follow_up)
                .await?;
            return Ok(json!({ "ok": true, "queued": true, "outboxId": q.0, "sendAt": q.1 }));
        }
        let went = std::sync::atomic::AtomicBool::new(false);
        let unsaved = self
            .deliver_parts(
                account_id,
                &prepared,
                false,
                |_| {
                    went.store(true, std::sync::atomic::Ordering::SeqCst);
                    std::future::ready(())
                },
                async || {
                    if let Some(due) = follow_up {
                        self.remember_follow_up(
                            account_id,
                            &prepared.message_id,
                            &m.subject,
                            &prepared.to,
                            store::now_ms(),
                            due,
                        )
                        .await;
                    }
                    Ok(())
                },
            )
            .await
            .map_err(|e| not_sent(e, went.load(std::sync::atomic::Ordering::SeqCst)))?;
        match unsaved {
            // no copy of what was sent anywhere: the draft stays as one
            Some(u) => self.tell_copy_not_saved(account_id, u, draft_uid.is_some()),
            None => {
                if let Some(uid) = draft_uid
                    && let Err(e) = self.delete_draft(account_id, uid).await
                {
                    crate::note!("could not remove sent draft: {e}");
                }
            }
        }
        Ok(json!({ "ok": true }))
    }

    async fn drafts_folder(&self, account_id: &str) -> Result<(i64, String), Error> {
        let a = account_id.to_string();
        self.read(move |c| {
            c.query_row("select id, path from folders where account_id = ?1 and special_use = '\\Drafts'", [&a], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
        })
        .await?
        .ok_or_else(|| bad("This account has no Drafts folder on the server"))
    }

    /// A folder's UIDVALIDITY as the mirror has it (None before its first sync).
    async fn kept_uidvalidity(&self, fid: i64) -> Result<Option<u32>, Error> {
        let v: Option<i64> = self
            .read(move |c| c.query_row("select uidvalidity from folders where id = ?1", [fid], |r| r.get(0)).optional())
            .await?
            .flatten();
        Ok(crate::sync::kept_uidvalidity(v))
    }

    /// Deletes a draft for good by its UID in Drafts; refused, with nothing deleted, when Drafts was renumbered on the
    /// server since that UID was learnt (RFC 3501 §2.3.1.1: it may be another message's now).
    pub(crate) async fn delete_draft(&self, account_id: &str, uid: u32) -> Result<(), Error> {
        let (fid, path) = self.drafts_folder(account_id).await?;
        let kept = self.kept_uidvalidity(fid).await?;
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = self.imap_session(&imap).await.map_err(crate::sync::refused)?;
        let r = async {
            s.select_kept(&path, kept).await?;
            s.delete(uid).await
        }
        .await;
        self.imap_done(&imap, s).await;
        self.resync_if_renumbered(&r, fid);
        r.map_err(crate::sync::refused)?;
        self.read(move |c| c.execute("delete from messages where folder_id = ?1 and uid = ?2", params![fid, uid]))
            .await?;
        self.sync_soon(fid);
        Ok(())
    }

    /// `DELETE /api/accounts/:id/drafts/:uid`.
    pub async fn remove_draft(&self, account_id: &str, uid: &str) -> Result<(), Error> {
        // as NCMail's Number(): what isn't a number removes nothing
        let Ok(uid) = uid.trim().parse::<u32>() else {
            return Err(Error::Refused(Refusal::Unavailable, "The mail server refused the request".into()));
        };
        self.delete_draft(account_id, uid).await
    }

    /// `POST /api/accounts/:id/drafts`: saves a draft in Drafts, replacing an earlier version.
    pub async fn save_draft(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let identity = i.uuid("identityId");
        let replaces = i.int("replacesUid");
        let m = mail_in(&mut i, true);
        let security = security_in(&mut i, false);
        i.done()?;
        self.account_servers(account_id).await?;
        let from = self.sender(account_id, identity.as_deref()).await?;
        let (fid, path) = self.drafts_folder(account_id).await?;
        let message_id = compose::new_message_id(&from.email);
        let mut raw = self.build_raw(&from, &m, true, Some(message_id.clone())).await?;
        // a draft of a message to be encrypted is stored encrypted to your own key, when you have one
        let mut encrypted = false;
        if let Some(sec) = security.filter(|s| s.encrypt)
            && let Some(sealed) = self.encrypt_draft(&raw, &from.email, sec.protocol).await?
        {
            raw = sealed;
            encrypted = true;
        }
        let kept = self.kept_uidvalidity(fid).await?;
        let (imap, _) = self.account_servers(account_id).await?;
        let mut s = self.imap_session_to_save(&imap).await.map_err(crate::sync::refused)?;
        let mid = message_id.clone();
        let r = async {
            let appended = self.imap_append(&imap, &mut s, &path, &["\\Draft", "\\Seen"], &raw).await?;
            let sel = s.select(&path).await?;
            let uid = match appended {
                Some(u) => Some(u),
                // a server without UIDPLUS: found by its Message-ID
                None => s.uids_with_message_id(&mid).await?.last().copied(),
            };
            // the earlier version's UID is from before: if Drafts was renumbered since, it may be another message's,
            // so the earlier version stays (the new one is saved all the same)
            let mut replaced = false;
            if let Some(old) = replaces {
                if sel.same_uids(kept) {
                    s.delete(old as u32).await?;
                    replaced = true;
                } else {
                    crate::note!("kept the earlier version of a draft: Drafts has a new UIDVALIDITY on the server");
                }
            }
            Ok::<_, crate::mail::imap::ImapError>((uid, replaced))
        }
        .await;
        self.imap_done(&imap, s).await;
        let (uid, replaced) = r.map_err(crate::sync::refused)?;
        if let Some(old) = replaces.filter(|_| replaced) {
            self.read(move |c| c.execute("delete from messages where folder_id = ?1 and uid = ?2", params![fid, old]))
                .await?;
        }
        let uid = match uid {
            Some(u) => Some(u as i64),
            None => {
                // neither said nor found: Drafts is brought in and it's looked for there, so the next save can replace it
                let _ = self.sync_folder(&fid.to_string()).await;
                self.read(move |c| c.query_row("select uid from messages where folder_id = ?1 and message_id = ?2 and uid > 0 order by uid desc limit 1", params![fid, message_id], |r| r.get(0)).optional())
                    .await?
            }
        };
        if uid.is_some() {
            self.sync_soon(fid);
        }
        Ok(json!({ "uid": uid, "encrypted": encrypted }))
    }

    /// `GET /api/messages/:id/draft`: a draft back in the composer's shape (Bcc and attachments included).
    pub async fn load_draft(&self, id: &str) -> Result<Value, Error> {
        let m = self.load_message(id).await?;
        if m.folder_special.as_deref() != Some("\\Drafts") {
            return Err(bad("Not a draft"));
        }
        let uid = m.uid;
        let raw = self
            .in_folder(&m, false, async |s| s.fetch_raw(uid).await)
            .await?
            .ok_or_else(|| Error::Refused(Refusal::NotFound, "The message is no longer on the mail server".into()))?;
        let (raw, encrypted) = self.open_draft(raw).await?;
        let r2 = raw.clone();
        let (f, b, files) = crate::blocking(move || {
            (compose::draft_fields(&r2), body::parse(&r2), body::attachments(&r2, None).unwrap_or_default())
        })
        .await?;
        let a = m.account_id.clone();
        let from = f.from.clone();
        let identity: Option<String> = self
            .read(move |c| {
                c.query_row(
                    "select id from identities where account_id = ?1 and lower(email) = ?2",
                    params![a, from],
                    |r| r.get(0),
                )
                .optional()
            })
            .await?;
        let mut staged = Vec::new();
        // staged here, so reopening a draft never sends big files through the page; pictures in the text stay in the html
        for a in files {
            staged.push(self.stage_upload(&a.filename, &a.content_type, a.content).await?);
        }
        let join = |v: &[Recipient]| v.iter().map(compose::format_recipient).collect::<Vec<_>>().join(", ");
        // the Drafts folder can hold mail from anywhere
        let html = match b.html {
            Some(h) => Some(crate::blocking(move || sanitize::sanitize(&h, true).html).await?),
            None => None,
        };
        Ok(json!({
            "uid": uid, "accountId": m.account_id, "identityId": identity,
            "to": join(&f.to), "cc": join(&f.cc), "bcc": join(&f.bcc),
            "subject": f.subject, "text": b.text, "html": html,
            "inReplyTo": f.in_reply_to, "references": f.references,
            "attachments": staged, "readReceipt": f.read_receipt,
            // reopened with encryption on again, so the next save is encrypted too
            "security": encrypted.map(|p| json!({ "sign": false, "encrypt": true, "protocol": p.as_str() })),
        }))
    }

    /// `POST /api/messages/:id/receipt`: sends the read receipt, or declines; either way it isn't asked again.
    pub async fn answer_receipt(&self, id: &str, input: Value) -> Result<Value, Error> {
        let mut i = In::new(&input);
        let send = i.bool("send");
        if send.is_none() && i.issues.is_empty() {
            i.issue(&["send"], "Required");
        }
        i.done()?;
        let send = send.unwrap_or(false);
        let m = self.load_message(id).await?;
        let (b, _) = self.body_of(&m).await?;
        let h = &b.body.headers;
        let a = m.account_id.clone();
        let own: Vec<(String, String)> = self
            .read(move |c| {
                c.prepare("select id, lower(email) from identities where account_id = ?1")?
                    .query_map([&a], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let from_mine = own.iter().any(|(_, e)| *e == m.from_addr.to_lowercase());
        let to = mdn::receipt_offer(h.receipt.as_ref(), &m.flags, m.folder_special.as_deref(), from_mine)
            .ok_or_else(|| bad("This message does not ask for a read receipt, or it was already answered."))?;
        if send {
            let never: bool = self
                .read(|c| {
                    c.query_row("select read_receipts = 'never' from prefs where id = 1", [], |r| r.get(0)).optional()
                })
                .await?
                .unwrap_or(false);
            if never {
                return Err(bad("Read receipts are switched off in your settings."));
            }
            // from the address the message reached, like a reply
            let mut reached: Vec<String> = [&m.to, &m.cc]
                .iter()
                .filter_map(|v| v.as_array())
                .flatten()
                .filter_map(|a| a.get("address").and_then(Value::as_str))
                .map(str::to_lowercase)
                .collect();
            reached.extend(h.delivered_to.iter().map(|d| d.to_lowercase()));
            let mine = own.iter().find(|(_, e)| reached.contains(e)).map(|(id, _)| id.clone());
            let from = self.sender(&m.account_id, mine.as_deref()).await?;
            let raw = compose::build_mdn(&compose::Mdn {
                from_name: &from.name,
                from_email: &from.email,
                to: &to,
                subject: &m.subject,
                original_message_id: m.message_id.as_deref().or(h.message_id.as_deref()),
                original_date_ms: m.date,
                date_ms: store::now_ms(),
            });
            let (_, smtp_server) = self.account_servers(&m.account_id).await?;
            smtp::send(&smtp_server, &from.email, std::slice::from_ref(&to), &raw).await.map_err(smtp_refused)?;
        }
        let uid = m.uid;
        // the server may not keep keywords
        if let Err(e) = self.in_folder(&m, true, async |s| s.store_flags(uid, &[mdn::MDN_SENT], &[]).await).await {
            crate::note!("could not mark the receipt as answered: {e}");
        }
        let mid = m.id;
        self.read(move |c| {
            c.execute(
                "update messages set flags = json_insert(flags, '$[#]', ?2) where id = ?1 and not exists (select 1 from json_each(flags) where value = ?2)",
                params![mid, mdn::MDN_SENT],
            )
        })
        .await?;
        Ok(json!({ "ok": true, "sent": send }))
    }

    /// Unsubscribes by mail: one address, the subject the list asks for (else "unsubscribe") and our own fixed words
    /// (the link's body and other recipients aren't used), from the address the list writes to when that is one of yours.
    pub(crate) async fn unsubscribe_by_mail(
        &self,
        m: &crate::reading::Msg,
        to: &str,
        subject: Option<String>,
    ) -> Result<(), Error> {
        let rcpts: Vec<String> = [&m.to, &m.cc]
            .iter()
            .filter_map(|v| v.as_array())
            .flatten()
            .filter_map(|a| a.get("address").and_then(Value::as_str))
            .map(str::to_lowercase)
            .collect();
        let a = m.account_id.clone();
        let own: Vec<(String, String)> = self
            .read(move |c| {
                c.prepare("select id, lower(email) from identities where account_id = ?1")?
                    .query_map([&a], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .await?;
        let mine = own.iter().find(|(_, e)| rcpts.contains(e)).map(|(id, _)| id.clone());
        let from = self.sender(&m.account_id, mine.as_deref()).await?;
        let sender = Sender { name: from.name, email: from.email, ..Default::default() };
        let mail = Mail {
            to: vec![Recipient { name: String::new(), address: to.to_string() }],
            subject: subject.unwrap_or_else(|| "unsubscribe".into()),
            text: "unsubscribe".into(),
            ..Default::default()
        };
        let p = self.prepare(&sender, &mail, None).await?;
        self.deliver(&m.account_id, &p, async || Ok(())).await
    }
}

/// A template, as the page sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub subject: String,
    pub html: String,
}

fn template(r: &crate::store::rusqlite::Row) -> crate::store::rusqlite::Result<Template> {
    Ok(Template { id: r.get(0)?, name: r.get(1)?, subject: r.get(2)?, html: r.get(3)? })
}

/// A template's fields: all of them for a new one, only those sent for a change.
/// A template's name, subject and text, as given.
type TemplateFields = (Option<String>, Option<String>, Option<String>);

fn template_in(v: &Value, all: bool) -> Result<TemplateFields, Error> {
    let mut i = In::new(v);
    let name = i.string("name").map(|n| n.trim().to_string());
    match &name {
        None if all && i.issues.is_empty() => i.issue(&["name"], "Required"),
        Some(n) if n.is_empty() => i.issue(&["name"], "String must contain at least 1 character(s)"),
        Some(n) if n.chars().count() > 200 => i.issue(&["name"], "String must contain at most 200 character(s)"),
        _ => {}
    }
    let subject = i.string("subject");
    if subject.as_ref().is_some_and(|s| s.chars().count() > 998) {
        i.issue(&["subject"], "String must contain at most 998 character(s)");
    }
    let html = i.string("html");
    if html.as_ref().is_some_and(|s| s.chars().count() > 200_000) {
        i.issue(&["html"], "String must contain at most 200000 character(s)");
    }
    i.done()?;
    Ok((name, subject, html))
}

const TEMPLATE_COLS: &str = "id, name, subject, html";

impl Core {
    pub async fn templates(&self) -> Result<Vec<Template>, Error> {
        self.read(|c| {
            c.prepare(&format!("select {TEMPLATE_COLS} from templates order by name collate text, created_at"))?
                .query_map([], template)?
                .collect()
        })
        .await
    }

    pub async fn add_template(&self, input: Value) -> Result<Template, Error> {
        let (name, subject, html) = template_in(&input, true)?;
        let n: i64 = self.read(|c| c.query_row("select count(*) from templates", [], |r| r.get(0))).await?;
        if n >= 500 {
            return Err(bad("You already have 500 templates. Remove some first."));
        }
        let (id, now) = (store::new_id(), store::now_ms());
        self.read(move |c| {
            c.query_row(
                &format!("insert into templates (id, name, subject, html, created_at) values (?1, ?2, ?3, ?4, ?5) returning {TEMPLATE_COLS}"),
                params![id, name, subject.unwrap_or_default(), html.unwrap_or_default(), now],
                template,
            )
        })
        .await
    }

    pub async fn update_template(&self, id: &str, input: Value) -> Result<Template, Error> {
        let (name, subject, html) = template_in(&input, false)?;
        let id = id.to_string();
        self.read(move |c| {
            c.query_row(
                &format!(
                    "update templates set name = coalesce(?2, name), subject = coalesce(?3, subject), html = coalesce(?4, html) where id = ?1 returning {TEMPLATE_COLS}"
                ),
                params![id, name, subject, html],
                template,
            )
            .optional()
        })
        .await?
        .ok_or_else(|| Error::Refused(Refusal::NotFound, "Not found".into()))
    }

    pub async fn remove_template(&self, id: &str) -> Result<(), Error> {
        let id = id.to_string();
        let n = self.read(move |c| c.execute("delete from templates where id = ?1", [id])).await?;
        if n == 0 { Err(Error::Refused(Refusal::NotFound, "Not found".into())) } else { Ok(()) }
    }
}

/// The copy of a sent message that could not be kept anywhere: the folder it was meant for, why ("missing",
/// "rights", "failed"), and the server's or connection's error when there was one.
#[derive(Debug)]
pub(crate) struct Unsaved {
    pub(crate) folder: String,
    pub(crate) reason: &'static str,
    pub(crate) error: Option<String>,
}

/// A part of a delivery that went: the main transaction (To and Cc, or everyone), or the copy for one Bcc recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Main,
    Copy(String),
}

/// Said after a send that failed before anything went.
pub(crate) const NOT_SENT: &str = "The message was not sent.";
/// Said after a send that failed once some recipients had it (a Bcc copy of its own failed).
pub(crate) const PARTLY_SENT: &str =
    "It went to some of the recipients, but not all: check Sent before sending it again.";

/// A failed send in words that say whether the message went: nothing went (`went` false, and the outgoing server
/// didn't leave it in doubt), or only part.
pub(crate) fn not_sent(e: Error, went: bool) -> Error {
    match e {
        Error::Refused(why, m) if !m.contains(smtp::MAYBE_SENT) => {
            Error::Refused(why, format!("{} {}", m.trim_end(), if went { PARTLY_SENT } else { NOT_SENT }))
        }
        e => e,
    }
}

/// A send's result as the core's error. The outgoing server not reached with no network is waited for; but when the
/// incoming server's name (`imap_host`) can be looked up, the network is there, and the outgoing server's name may be
/// wrong (a typo would otherwise be waited for forever): then it is a failure that may pass, tried for a day.
async fn went(r: Result<(), smtp::SmtpError>, imap_host: &str) -> Result<(), Error> {
    match r {
        Ok(()) => Ok(()),
        Err(e) => Err(smtp_refused(offline_or_not(e, imap_host).await)),
    }
}

/// See [`went`]: an `Offline` failure is only that when `imap_host` can't be looked up either.
pub(crate) async fn offline_or_not(e: smtp::SmtpError, imap_host: &str) -> smtp::SmtpError {
    if e.1 != smtp::Failure::Offline {
        return e;
    }
    let found = tokio::time::timeout(std::time::Duration::from_secs(5), tokio::net::lookup_host((imap_host, 0)))
        .await
        .is_ok_and(|r| r.is_ok_and(|mut a| a.next().is_some()));
    if found { smtp::SmtpError(e.0, smtp::Failure::Temporary) } else { e }
}

/// An SMTP failure as the core's error: what may work later is `Lost`, no network `Offline` (the outbox tells them
/// apart from a refusal, which stops).
pub(crate) fn smtp_refused(e: smtp::SmtpError) -> Error {
    let why = match e.1 {
        smtp::Failure::Offline => Refusal::Offline,
        smtp::Failure::Temporary => Refusal::Lost,
        // it may have been delivered: never sent again by itself
        smtp::Failure::Permanent | smtp::Failure::MaybeSent => Refusal::Unavailable,
    };
    Error::Refused(why, e.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_hosts() {
        assert_eq!(eml_name("Re: Plans / May?"), "Re_ Plans _ May_.eml");
        assert_eq!(eml_name(""), "message.eml");
        // cut at 80 characters, with no space left before the extension
        assert_eq!(eml_name(&format!("{} tail", "x".repeat(79))), format!("{}.eml", "x".repeat(79)));
        assert!(auto_saves_sent("smtp.gmail.com"));
        assert!(!auto_saves_sent("mail.example.test"));
        let v = json!({ "to": ["Bo <bo@example.test>", "nope"], "delaySeconds": 5 });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, false);
        assert_eq!(m.to.len(), 1);
        assert_eq!(i.issues.len(), 1);
        // a subject longer than a header line may be is refused
        for (n, issues) in [(998, 0), (999, 1)] {
            let v = json!({ "to": ["bo@example.test"], "subject": "ö".repeat(n) });
            let mut i = In::new(&v);
            mail_in(&mut i, false);
            assert_eq!(i.issues.len(), issues, "{n}");
        }
    }

    /// The ids a reply carries come from the message replied to: one with a line break or white space in it, or
    /// more than one id in one, is left out (the reply is still sent), and the rest go on as they were.
    #[tokio::test]
    async fn a_reply_to_a_message_with_a_broken_id_goes_without_it() {
        let v = json!({
            "to": ["bo@example.test"], "text": "Hej",
            "inReplyTo": "<a@x.test\rX-Added: 1>",
            "references": ["<ok@x.test>", "<b@x.test\nBcc: evil@x.test>", "<c d@x.test>", "<e@x.test> <f@x.test>"],
        });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, false);
        i.done().unwrap();
        assert_eq!(m.in_reply_to, None);
        assert_eq!(m.references, vec!["<ok@x.test>".to_string()]);
        let v = json!({ "to": ["bo@example.test"], "inReplyTo": "<a@x.test>", "references": ["b@x.test"] });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, true);
        assert_eq!((m.in_reply_to.as_deref(), m.references), (Some("<a@x.test>"), vec!["<b@x.test>".to_string()]));
    }

    fn me() -> Sender {
        Sender {
            name: "Anna".into(),
            email: "anna@example.test".into(),
            signature_text: "Anna".into(),
            ..Default::default()
        }
    }

    /// A message written as plain text (no `html`) is sent as one text/plain part, its lines as typed.
    #[tokio::test]
    async fn plain_text_is_sent_as_text_plain_only() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let text = "Hej Bo,\n\nA line that is rather long, longer than the seventy-two characters mail used to wrap at, kept whole.\n\n-- \nAnna\n\nOn Monday, Bo wrote:\n> Hej";
        let v = json!({ "to": ["Bo <bo@example.test>"], "subject": "Plain", "text": text });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, false);
        i.done().unwrap();
        assert!(m.html.is_none());
        let raw = core.build_raw(&me(), &m, false, None).await.unwrap();
        let s = String::from_utf8(raw.clone()).unwrap();
        assert!(s.contains("Content-Type: text/plain; charset=utf-8\r\n"), "{s}");
        assert!(!s.contains("multipart") && !s.contains("text/html"), "{s}");
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(p.body_text(0).unwrap().replace("\r\n", "\n").trim_end(), text);
        assert!(p.body_html(0).is_none_or(|h| !h.contains("<p>")));

        // the same with html: both parts, as before
        let v = json!({ "to": ["bo@example.test"], "text": "Hej", "html": "<p>Hej</p>" });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, false);
        let s = String::from_utf8(core.build_raw(&me(), &m, false, None).await.unwrap()).unwrap();
        assert!(s.contains("multipart/alternative") && s.contains("text/html"), "{s}");
    }

    /// A plain-text draft has no HTML part, so it comes back (load_draft) with `html` null and opens as plain text;
    /// a rich one comes back with its HTML, its styles kept.
    #[tokio::test]
    async fn drafts_keep_their_format() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let v = json!({ "to": ["bo@example.test"], "subject": "Utkast", "text": "Hej\n> citat\n\n-- \nAnna" });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, true);
        let raw = core.build_raw(&me(), &m, true, None).await.unwrap();
        let b = body::parse(&raw);
        assert!(b.html.is_none());
        assert_eq!(b.text.trim_end(), "Hej\n> citat\n\n-- \nAnna");
        assert_eq!(compose::draft_fields(&raw).subject, "Utkast");

        let html = r#"<p style="text-align: center"><span style="font-family: Georgia, serif; font-size: 18px; color: #c0392b">Hej</span> <u>du</u></p>"#;
        let v = json!({ "to": ["bo@example.test"], "text": "Hej du", "html": html });
        let mut i = In::new(&v);
        let m = mail_in(&mut i, true);
        let raw = core.build_raw(&me(), &m, true, None).await.unwrap();
        let b = body::parse(&raw);
        let back = sanitize::sanitize(&b.html.unwrap(), true).html;
        assert!(back.contains("text-align:center") || back.contains("text-align: center"), "{back}");
        assert!(back.contains("font-family:Georgia, serif") || back.contains("font-family: Georgia, serif"), "{back}");
        assert!(back.contains("color:#c0392b") || back.contains("color: #c0392b"), "{back}");
        assert!(back.contains("font-size:18px") || back.contains("font-size: 18px"), "{back}");
        assert!(back.contains("<u>du</u>"), "{back}");
    }

    #[tokio::test]
    async fn an_outgoing_server_not_found_with_the_network_there_is_not_waited_for_forever() {
        let not_found = || {
            smtp::SmtpError(
                "The outgoing mail server address \"smtp.exmaple.test\" could not be found.".into(),
                smtp::Failure::Offline,
            )
        };
        // the incoming server's name can be looked up: the network is there, the outgoing server's name may be wrong
        let e = offline_or_not(not_found(), "localhost").await;
        assert_eq!(e.1, smtp::Failure::Temporary);
        assert!(matches!(smtp_refused(e), Error::Refused(Refusal::Lost, _)));
        // neither can: no network, wait for it
        assert_eq!(offline_or_not(not_found(), "imap.nowhere.invalid").await.1, smtp::Failure::Offline);
        // anything else is left as it is
        assert_eq!(
            offline_or_not(smtp::SmtpError("x".into(), smtp::Failure::Permanent), "localhost").await.1,
            smtp::Failure::Permanent
        );
    }
}
