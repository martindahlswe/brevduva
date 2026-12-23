//! Signing and encrypting outgoing mail, drafts kept encrypted, and opening protected mail (NCMail's
//! secure/protect.ts). The message's own headers stay readable (a mail server needs them to deliver it); the content is
//! wrapped as multipart/signed, multipart/encrypted (PGP/MIME) or application/pkcs7-mime (S/MIME).

use std::future::Future;
use std::pin::Pin;

use serde_json::{Value, json};

use crate::secure::mime::{self, Header, SignedPart};
use crate::secure::types::{
    EncryptionInfo, EncryptionStatus, Protocol, SecurityInfo, SignatureInfo, SignatureStatus, StoredKey, addr_of,
};
use crate::secure::{pgp, smime};
use crate::{Core, Error, Refusal};

/// What the composer asks for.
#[derive(Debug, Clone, Copy)]
pub struct SecurityRequest {
    pub sign: bool,
    pub encrypt: bool,
    pub protocol: Protocol,
}

fn bad(m: String) -> Error {
    Error::Refused(Refusal::BadInput, m)
}

fn label(p: Protocol) -> &'static str {
    if p == Protocol::Pgp { "PGP key" } else { "S/MIME certificate" }
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Refused(Refusal::BadInput, e.to_string())
}

/// The first address of a From header (as nodemailer's addressparser reads it).
pub(crate) fn from_address(v: &str) -> String {
    let block = format!("From: {v}\r\n\r\n");
    mail_parser::MessageParser::new()
        .parse_headers(block.as_bytes())
        .and_then(|m| m.from().and_then(|f| f.first()).and_then(|a| a.address()).map(str::to_string))
        .unwrap_or_default()
}

/// Header fields a signed or encrypted part may carry itself, so that they are protected too: these replace the
/// outer ones, which a sender may have hidden behind a placeholder such as "...".
const PROTECTED: &[&str] = &["subject", "to", "cc", "reply-to", "date", "message-id", "in-reply-to", "references"];

/// Outer headers kept when the others can't be told apart from what follows them.
const PLAIN_OUTER: &[&str] = &["from", "to", "cc", "subject", "date", "message-id"];

/// A header as every parser reads it, or None when it isn't one: a name of printable characters, and no line that some
/// would take for the empty one that ends the headers.
fn plain_header(h: &Header) -> Option<String> {
    let printable = |c: char| ('!'..='~').contains(&c) && c != ':';
    if h.name.is_empty() || !h.name.chars().all(printable) || !h.raw.starts_with(&h.name) {
        return None;
    }
    let raw: String = h.raw.replace("\r\n", "\n");
    let raw: String =
        raw.chars().map(|c| if c != '\n' && c != '\t' && (c < ' ' || c == '\u{7f}') { ' ' } else { c }).collect();
    let lines: Vec<&str> =
        raw.split('\n').enumerate().filter(|(i, l)| *i == 0 || !l.trim().is_empty()).map(|(_, l)| l).collect();
    Some(lines.join("\r\n"))
}

/// Where the body starts, as the parser of the shown message reads it.
fn body_start(message: &[u8]) -> Option<usize> {
    let m = mail_parser::MessageParser::new().parse_headers(message)?;
    Some(m.root().root_part().offset_body() as usize)
}

/// Header lines in front of a part (its own header fields and body): the part's body stays the body, whatever the
/// lines are. What was signed or encrypted is then what is shown, all of it and nothing else.
fn in_front(lines: &[Header], part: &[u8]) -> Vec<u8> {
    let own = match part {
        [b'\r', b'\n', ..] => Some(2),
        [b'\n', ..] => Some(1),
        _ => body_start(part),
    };
    let few = lines.iter().filter(|h| PLAIN_OUTER.contains(&h.name.to_ascii_lowercase().as_str())).cloned().collect();
    for kept in [lines.to_vec(), few] {
        let head: String = kept.iter().filter_map(plain_header).map(|h| h + "\r\n").collect();
        let mut out = mime::latin1_bytes(&head);
        let before = out.len();
        out.extend_from_slice(part);
        if before > 0 && own.is_some() && body_start(&out) == own.map(|n| before + n) {
            return out;
        }
    }
    let mut out = b"MIME-Version: 1.0\r\n".to_vec();
    out.extend_from_slice(part);
    out
}

/// The outer headers in front of a part opened from inside them, and whether the part carried header fields of its
/// own. Those win over the outer ones. A From inside is not taken: the sender shown stays the outer From, the address
/// the signature, the server's checks and the sender warnings are all judged against.
fn join(outer: &[Header], part: &[u8]) -> (Vec<u8>, bool) {
    // a part that starts with an empty line has no headers of its own
    let (inner, body): (Vec<Header>, &[u8]) = if part.starts_with(b"\r\n") || part.starts_with(b"\n") {
        (Vec::new(), part)
    } else {
        let (head, body) = mime::split_message(part);
        (mime::parse_headers(&head), body)
    };
    let named = |hs: &[Header], n: &str| hs.iter().any(|h| h.name.eq_ignore_ascii_case(n));
    let protected = PROTECTED.iter().any(|n| named(&inner, n));
    // what the content is, only the part itself says
    let outer: Vec<Header> =
        outer.iter().filter(|h| !h.name.to_ascii_lowercase().starts_with("content-")).cloned().collect();
    if !protected {
        return (in_front(&outer, part), false);
    }
    let lower = |h: &Header| h.name.to_ascii_lowercase();
    let kept_outer: Vec<Header> =
        outer.iter().filter(|h| !(PROTECTED.contains(&lower(h).as_str()) && named(&inner, &h.name))).cloned().collect();
    // the outer headers as the sender sent them (RFC 9788's HP-Outer) are only a record of what was outside
    let kept_inner = inner.iter().filter(|h| !matches!(lower(h).as_str(), "from" | "hp-outer"));
    let head: String = kept_inner.filter_map(plain_header).map(|h| h + "\r\n").collect();
    let mut own = mime::latin1_bytes(&(head + "\r\n"));
    own.extend_from_slice(body);
    (in_front(&kept_outer, &own), true)
}

/// Of the signatures found in the layers of a message, the one that says the least good about it.
fn worst_signature(a: Option<SignatureInfo>, b: Option<SignatureInfo>) -> Option<SignatureInfo> {
    let rank = |s: &SignatureInfo| {
        let status = match s.status {
            SignatureStatus::Valid => 0,
            SignatureStatus::Untrusted => 1,
            SignatureStatus::Expired => 2,
            SignatureStatus::Mismatch => 3,
            SignatureStatus::UnknownKey => 4,
            SignatureStatus::Invalid => 5,
        };
        (status, s.revocation_unchecked)
    };
    match (a, b) {
        (Some(a), Some(b)) => Some(if rank(&b) > rank(&a) { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// The same for encryption: a layer that couldn't be opened, or that nothing vouches for, is said of the whole.
fn worst_encryption(a: Option<EncryptionInfo>, b: Option<EncryptionInfo>) -> Option<EncryptionInfo> {
    let rank = |e: &EncryptionInfo| {
        let status = match e.status {
            EncryptionStatus::Decrypted => 0,
            EncryptionStatus::NoKey => 1,
            EncryptionStatus::Failed => 2,
        };
        (status, e.authenticated == Some(false))
    };
    match (a, b) {
        (Some(a), Some(b)) => {
            let unverified = a.authenticated == Some(false) || b.authenticated == Some(false);
            let mut worst = if rank(&b) > rank(&a) { b } else { a };
            if unverified {
                worst.authenticated = Some(false);
            }
            Some(worst)
        }
        (a, b) => a.or(b),
    }
}

/// The message's subject once more inside, for the part that is encrypted, and "..." outside: (outer headers, entity).
fn hide_subject(raw: &[u8]) -> (Vec<Header>, Vec<u8>) {
    let (mut outer, mut entity) = mime::entity_of(raw);
    let Some(at) = outer.iter().position(|h| h.name.eq_ignore_ascii_case("subject")) else { return (outer, entity) };
    let subject = std::mem::replace(
        &mut outer[at],
        Header { name: "Subject".into(), value: HIDDEN_SUBJECT.into(), raw: format!("Subject: {HIDDEN_SUBJECT}") },
    );
    let (head, body) = mime::split_message(&entity);
    let mut lines: Vec<String> = mime::parse_headers(&head)
        .into_iter()
        .map(|h| match h.name.eq_ignore_ascii_case("content-type") {
            true => format!("{};\r\n protected-headers=\"v1\"", h.raw.trim_end().trim_end_matches(';')),
            false => h.raw,
        })
        .collect();
    lines.push(subject.raw);
    let mut inside = mime::latin1_bytes(&(lines.join("\r\n") + "\r\n\r\n"));
    inside.extend_from_slice(body);
    entity = inside;
    (outer, entity)
}

/// What stands outside for a subject that is only inside the encrypted part (as Thunderbird and others write it).
const HIDDEN_SUBJECT: &str = "...";

/// The content headers and the body again, as one entity (for S/MIME's application/pkcs7-mime).
fn content_entity(hs: &[Header], body: &[u8]) -> Vec<u8> {
    let head: Vec<&str> =
        hs.iter().filter(|h| h.name.to_lowercase().starts_with("content-")).map(|h| h.raw.as_str()).collect();
    let mut out = mime::latin1_bytes(&(head.join("\r\n") + "\r\n\r\n"));
    out.extend_from_slice(body);
    out
}

/// The view of the security info the reader gets: the signer's certificate stays here; the page learns it can be kept.
pub(crate) fn security_view(s: &SecurityInfo) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(sig) = v.get_mut("signature").and_then(Value::as_object_mut) {
        // the names in a certificate or key are its maker's words, as those in a message are
        if let Some(name) = sig.get_mut("signer").and_then(|s| s.get_mut("name"))
            && let Some(shown) = name.as_str().map(|n| crate::mail::shown::name(n).into_owned())
        {
            *name = json!(shown);
        }
        let can_save = sig.remove("signerData").is_some();
        sig.insert("canSave".into(), json!(can_save));
    }
    v
}

/// What `inspect_secure` comes back with: the message to show, and what was found.
type Opened<'a> = Pin<Box<dyn Future<Output = Result<(Vec<u8>, SecurityInfo), Error>> + Send + 'a>>;

impl Core {
    /// The encryption key for every recipient, or a 400 that names all recipients without one.
    pub(crate) async fn recipient_keys(
        &self,
        recipients: &[String],
        protocol: Protocol,
    ) -> Result<Vec<StoredKey>, Error> {
        let mut found = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for r in recipients.iter().map(|r| addr_of(r)) {
            if seen.contains(&r) {
                continue;
            }
            seen.push(r.clone());
            match self.encryption_key(&r, protocol).await? {
                Some(k) => found.push(k),
                None => missing.push(r),
            }
        }
        if !missing.is_empty() {
            return Err(bad(format!(
                "Cannot encrypt: no {} for {}. Import their {} under Settings > (account) > Encryption, or turn encryption off.",
                label(protocol),
                missing.join(", "),
                if protocol == Protocol::Pgp { "public key" } else { "certificate" }
            )));
        }
        Ok(found)
    }

    /// Whether an encrypted message must not show its subject outside: it answers or passes on one whose own subject
    /// was only inside the encryption, or continues a conversation with one. (The outer subject stays in the search
    /// text when the reader puts the inner one in the list.)
    async fn subject_is_secret(&self, raw: &[u8]) -> Result<bool, Error> {
        let (head, _) = mime::split_message(raw);
        let hs = mime::parse_headers(&head);
        let ids: Vec<String> = ["in-reply-to", "references"]
            .iter()
            .filter_map(|n| mime::header_value(&hs, n))
            .flat_map(|v| v.split_whitespace())
            .map(str::to_string)
            .collect();
        let fields = crate::mail::compose::draft_fields(raw);
        let subject = crate::threads::base_subject(&fields.subject);
        if fields.subject.trim().is_empty() {
            return Ok(false);
        }
        self.read(move |c| {
            // (lower() only knows ASCII: what it lets through too much is looked at below)
            let mut q = c.prepare(
                "select coalesce(message_id, ''), subject, search_text from messages
                 where subject = ?1 or substr(search_text, 1, length(subject)) <> lower(subject)",
            )?;
            let mut rows = q.query([HIDDEN_SUBJECT])?;
            while let Some(r) = rows.next()? {
                let (id, shown, outside): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
                let hidden = shown == HIDDEN_SUBJECT || !outside.starts_with(&shown.to_lowercase());
                if hidden
                    && (ids.contains(&id)
                        || (shown != HIDDEN_SUBJECT && crate::threads::base_subject(&shown) == subject))
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
    }

    /// Signs and/or encrypts a finished message. Signing happens first, so what gets encrypted is the signed message.
    pub(crate) async fn protect_message(
        &self,
        raw: &[u8],
        from: &str,
        recipients: &[String],
        req: SecurityRequest,
    ) -> Result<Vec<u8>, Error> {
        if !req.sign && !req.encrypt {
            return Ok(raw.to_vec());
        }
        let me = addr_of(from);
        let mut own = None;
        if req.sign {
            own = Some(self.signing_key(&me, req.protocol).await?.ok_or_else(|| {
                bad(format!("You have no valid {} for {me}, so this message cannot be signed. Add one under Settings > (account) > Encryption.", label(req.protocol)))
            })?);
        }
        let mut targets: Vec<StoredKey> = Vec::new();
        if req.encrypt {
            targets.extend(self.recipient_keys(recipients, req.protocol).await?);
            // so the copy in Sent stays readable to you
            if let Some(me_key) = self.encryption_key(&me, req.protocol).await?
                && !targets.iter().any(|t| t.id == me_key.id)
            {
                targets.push(me_key);
            }
        }
        let secret = req.encrypt && self.subject_is_secret(raw).await?;
        let raw = raw.to_vec();
        let protocol = req.protocol;
        let encrypt = req.encrypt;
        crate::blocking(move || -> Result<Vec<u8>, Error> {
            let (mut outer, mut entity) = if secret { hide_subject(&raw) } else { mime::entity_of(&raw) };
            let mut msg = raw.clone();
            if let Some(own) = own {
                let bytes = mime::trim_trailing_crlf(&entity).to_vec();
                msg = if protocol == Protocol::Pgp {
                    let sig = pgp::pgp_sign(&bytes, &own).map_err(failed)?;
                    mime::assemble_signed(
                        &outer,
                        &entity,
                        SignedPart {
                            protocol: "application/pgp-signature",
                            micalg: "pgp-sha256",
                            sig_type: "application/pgp-signature",
                            sig_name: "signature.asc",
                            signature: sig.as_bytes(),
                            base64: false,
                        },
                    )
                } else {
                    let sig = smime::smime_sign(&bytes, &own).map_err(failed)?;
                    let micalg = smime::smime_micalg(&own).map_err(failed)?;
                    mime::assemble_signed(
                        &outer,
                        &entity,
                        SignedPart {
                            protocol: "application/pkcs7-signature",
                            micalg,
                            sig_type: "application/pkcs7-signature",
                            sig_name: "smime.p7s",
                            signature: &sig,
                            base64: true,
                        },
                    )
                };
                (outer, entity) = mime::entity_of(&msg);
            }
            if encrypt {
                msg = if protocol == Protocol::Pgp {
                    mime::assemble_pgp_encrypted(&outer, &pgp::pgp_encrypt(&entity, &targets).map_err(failed)?)
                } else {
                    mime::assemble_smime_enveloped(&outer, &smime::smime_encrypt(&entity, &targets).map_err(failed)?)
                };
            }
            Ok(msg)
        })
        .await?
    }

    /// A draft of a message marked for encryption, encrypted to the sender's own key only, so the copy on the mail
    /// server is not readable there. None when the sender has no own key to decrypt it with again.
    pub(crate) async fn encrypt_draft(
        &self,
        raw: &[u8],
        from: &str,
        protocol: Protocol,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some(me) = self.own_encryption_key(&addr_of(from), protocol).await? else { return Ok(None) };
        let secret = self.subject_is_secret(raw).await?;
        let raw = raw.to_vec();
        crate::blocking(move || -> Result<Option<Vec<u8>>, Error> {
            let (outer, entity) = if secret { hide_subject(&raw) } else { mime::entity_of(&raw) };
            Ok(Some(if protocol == Protocol::Pgp {
                mime::assemble_pgp_encrypted(
                    &outer,
                    &pgp::pgp_encrypt(&entity, std::slice::from_ref(&me)).map_err(failed)?,
                )
            } else {
                mime::assemble_smime_enveloped(
                    &outer,
                    &smime::smime_encrypt(&entity, std::slice::from_ref(&me)).map_err(failed)?,
                )
            }))
        })
        .await?
    }

    /// Opens a draft saved by [`Core::encrypt_draft`]. Plain drafts come back unchanged; one that can't be decrypted
    /// is a 400.
    pub(crate) async fn open_draft(&self, raw: Vec<u8>) -> Result<(Vec<u8>, Option<Protocol>), Error> {
        let (head, _) = mime::split_message(&raw);
        let kind = mime::secure_kind_of(mime::header_value(&mime::parse_headers(&head), "content-type"));
        if kind != Some("pgp-encrypted") && kind != Some("smime-encrypted") {
            return Ok((raw, None));
        }
        let (inner, security) = self.inspect_secure(raw, 0, None).await?;
        if security.encryption.as_ref().map(|e| e.status) != Some(EncryptionStatus::Decrypted) {
            return Err(bad("This draft is encrypted with a key you do not have here, so it cannot be edited.".into()));
        }
        Ok((inner, Some(if kind == Some("pgp-encrypted") { Protocol::Pgp } else { Protocol::Smime })))
    }

    /// Opens a protected message: decrypts it if it is encrypted, checks any signature, and returns the message to show
    /// (the inner content, with the outer headers) together with what was found. Plain messages come back unchanged.
    /// `sender` is the address the reader shows for the message: a signature is judged against exactly that address.
    pub(crate) fn inspect_secure(&self, raw: Vec<u8>, depth: u32, sender: Option<String>) -> Opened<'_> {
        Box::pin(async move {
            let (head, body) = mime::split_message(&raw);
            let hs = mime::parse_headers(&head);
            let Some(kind) = mime::secure_kind_of(mime::header_value(&hs, "content-type")) else {
                return Ok((raw, SecurityInfo::default()));
            };
            if depth > 2 {
                return Ok((raw, SecurityInfo::default()));
            }
            let body = body.to_vec();
            let outer: Vec<Header> =
                hs.iter().filter(|h| !h.name.to_lowercase().starts_with("content-")).cloned().collect();
            let from = sender
                .unwrap_or_else(|| from_address(mime::header_value(&hs, "from").unwrap_or("")))
                .trim()
                .to_lowercase();
            let (_, params) = mime::parse_content_type(mime::header_value(&hs, "content-type"));
            let boundary = mime::param(&params, "boundary").unwrap_or("").to_string();
            let r: Result<(Vec<u8>, SecurityInfo), String> = async {
                match kind {
                    "pgp-signed" | "smime-signed" => {
                        let parts = mime::split_multipart(&body, &boundary);
                        if parts.len() < 2 {
                            return Err("the signature part is missing".to_string());
                        }
                        let known = self.known_keys().await.map_err(|e| e.to_string())?;
                        let want = if kind == "pgp-signed" { Protocol::Pgp } else { Protocol::Smime };
                        let known: Vec<StoredKey> = known.into_iter().filter(|k| k.kind == want).collect();
                        let (signed, sig_body) = (parts[0].clone(), mime::part_body(&parts[1]).1);
                        let f = from.clone();
                        let signature = crate::blocking(move || -> Result<SignatureInfo, String> {
                            if want == Protocol::Pgp {
                                Ok(pgp::pgp_verify(&signed, &String::from_utf8_lossy(&sig_body), &known, &f))
                            } else {
                                Ok(smime::read_signed(&sig_body)?.verify(Some(&signed), &known, &f))
                            }
                        })
                        .await
                        .map_err(|e| e.to_string())??;
                        let (joined, protected) = join(&outer, &parts[0]);
                        let (inner, mut sec) = self.inspect_secure(joined, depth + 1, Some(from.clone())).await.map_err(|e| e.to_string())?;
                        sec.signature = worst_signature(Some(signature), sec.signature);
                        sec.protected_headers |= protected;
                        Ok((inner, sec))
                    }
                    "smime-opaque-signed" => {
                        let der = mime::part_body(&content_entity(&hs, &body)).1;
                        let known: Vec<StoredKey> = self.known_keys().await.map_err(|e| e.to_string())?.into_iter().filter(|k| k.kind == Protocol::Smime).collect();
                        let f = from.clone();
                        let (content, signature) = crate::blocking(move || -> Result<(Vec<u8>, SignatureInfo), String> {
                            let cms = smime::read_signed(&der)?;
                            let sig = cms.verify(None, &known, &f);
                            Ok((cms.content.unwrap_or_default(), sig))
                        })
                        .await
                        .map_err(|e| e.to_string())??;
                        let (joined, protected) = join(&outer, &content);
                        let (inner, mut sec) = self.inspect_secure(joined, depth + 1, Some(from.clone())).await.map_err(|e| e.to_string())?;
                        sec.signature = worst_signature(Some(signature), sec.signature);
                        sec.protected_headers |= protected;
                        Ok((inner, sec))
                    }
                    "pgp-encrypted" => {
                        let parts = mime::split_multipart(&body, &boundary);
                        if parts.len() < 2 {
                            return Err("the encrypted part is missing".to_string());
                        }
                        let armored = String::from_utf8_lossy(&mime::part_body(&parts[1]).1).into_owned();
                        let mine = self.private_keys(Protocol::Pgp).await.map_err(|e| e.to_string())?;
                        let known: Vec<StoredKey> = self.known_keys().await.map_err(|e| e.to_string())?.into_iter().filter(|k| k.kind == Protocol::Pgp).collect();
                        let f = from.clone();
                        let d = crate::blocking(move || pgp::pgp_decrypt(&armored, &mine, &known, &f)).await.map_err(|e| e.to_string())?;
                        let Some(data) = d.data else {
                            return Ok((raw.clone(), SecurityInfo { encryption: Some(d.info), ..Default::default() }));
                        };
                        let (joined, protected) = join(&outer, &data);
                        let (inner, nested) = self.inspect_secure(joined, depth + 1, Some(from.clone())).await.map_err(|e| e.to_string())?;
                        Ok((
                            inner,
                            SecurityInfo {
                                encryption: worst_encryption(nested.encryption, Some(d.info)),
                                signature: worst_signature(nested.signature, d.signature),
                                protected_headers: protected || nested.protected_headers,
                            },
                        ))
                    }
                    _ => {
                        // smime-encrypted
                        let der = mime::part_body(&content_entity(&hs, &body)).1;
                        let mine = self.private_keys(Protocol::Smime).await.map_err(|e| e.to_string())?;
                        let plain = crate::blocking(move || smime::smime_decrypt(&der, &mine)).await.map_err(|e| e.to_string())??;
                        let plain = match plain {
                            smime::Decrypted::NoKey => {
                                return Ok((
                                    raw.clone(),
                                    SecurityInfo {
                                        encryption: Some(EncryptionInfo {
                                            protocol: Protocol::Smime,
                                            status: EncryptionStatus::NoKey,
                                            message: "This message is encrypted for a certificate you do not have.".into(),
                                            authenticated: None,
                                        }),
                                        ..Default::default()
                                    },
                                ));
                            }
                            smime::Decrypted::Data(d) => d,
                        };
                        let (joined, protected) = join(&outer, &plain);
                        let (inner, nested) = self.inspect_secure(joined, depth + 1, Some(from.clone())).await.map_err(|e| e.to_string())?;
                        // CMS enveloped data carries no integrity check: only a valid signature by the sender vouches for
                        // what was decrypted
                        let sig = nested.signature;
                        let authenticated = sig.as_ref().is_some_and(|s| {
                            s.status == SignatureStatus::Valid && !from.is_empty() && s.signer.as_ref().is_some_and(|x| x.emails.contains(&from))
                        });
                        let message = if authenticated {
                            "Decrypted with your certificate."
                        } else {
                            "Decrypted with your certificate, but it is not signed by the sender, so it may have been changed on the way. Remote content is not loaded."
                        };
                        Ok((
                            inner,
                            SecurityInfo {
                                encryption: worst_encryption(
                                    Some(EncryptionInfo { protocol: Protocol::Smime, status: EncryptionStatus::Decrypted, message: message.into(), authenticated: Some(authenticated) }),
                                    nested.encryption,
                                ),
                                signature: sig,
                                protected_headers: protected || nested.protected_headers,
                            },
                        ))
                    }
                }
            }
            .await;
            match r {
                Ok(x) => Ok(x),
                Err(e) => {
                    let protocol = if kind.starts_with("pgp") { Protocol::Pgp } else { Protocol::Smime };
                    let msg = format!(
                        "This {} message could not be processed ({e}).",
                        if protocol == Protocol::Pgp { "PGP" } else { "S/MIME" }
                    );
                    let sec = if kind.contains("encrypted") {
                        SecurityInfo {
                            encryption: Some(EncryptionInfo {
                                protocol,
                                status: EncryptionStatus::Failed,
                                message: msg,
                                authenticated: None,
                            }),
                            ..Default::default()
                        }
                    } else {
                        SecurityInfo {
                            signature: Some(SignatureInfo::new(protocol, SignatureStatus::Invalid, msg)),
                            ..Default::default()
                        }
                    };
                    Ok((raw, sec))
                }
            }
        })
    }

    /// Keeps the signer's certificate from a signed message (S/MIME certificates travel inside the signature). Trust
    /// is given for the sender's address only.
    pub async fn save_signer_key(&self, id: &str) -> Result<Value, Error> {
        let m = self.load_message(id).await?;
        let raw = self.fetch_raw(&m).await?;
        let (_, security) = self.inspect_secure(raw, 0, Some(m.from_addr.clone())).await?;
        let sig = security.signature;
        let Some(sig) = sig.filter(|s| s.signer_data.is_some() && s.protocol == Protocol::Smime) else {
            return Err(bad("This message carries no certificate to keep".into()));
        };
        // the verdict is worked out again here: only a correct signature that nothing vouches for yet can be trusted
        if sig.status != SignatureStatus::Untrusted {
            return Err(
                bad("Only a correct signature from a certificate you do not trust yet can be kept here".into()),
            );
        }
        let from = addr_of(&m.from_addr);
        let data = sig.signer_data.clone().unwrap_or_default().into_bytes();
        let r =
            crate::blocking(move || smime::parse_smime(&[smime::SmimeFile { name: "signature", data: &data }], None))
                .await?;
        let Some(mut key) = r.keys.into_iter().next() else {
            return Err(bad(r.errors.into_iter().next().unwrap_or_else(|| "Could not read the certificate".into())));
        };
        if Some(&key.fingerprint) != sig.signer.as_ref().map(|s| &s.fingerprint)
            || from.is_empty()
            || !key.emails.contains(&from)
        {
            return Err(bad("The certificate does not belong to the sender of this message".into()));
        }
        key.emails = vec![from];
        key.has_private = false;
        key.private_data = None;
        let (id, _) = self.save_key(&m.account_id, &key, true).await?;
        Ok(json!({ "id": id, "emails": key.emails }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{AccountInput, ServerInput};

    fn headers(raw: &str) -> Vec<Header> {
        mime::parse_headers(&mime::split_message(raw.as_bytes()).0)
    }

    fn values<'a>(hs: &'a [Header], name: &str) -> Vec<&'a str> {
        hs.iter().filter(|h| h.name.eq_ignore_ascii_case(name)).map(|h| h.value.as_str()).collect()
    }

    #[test]
    fn a_part_with_its_own_headers_wins_over_the_outer_ones() {
        let outer =
            headers("From: Ann <ann@example.net>\r\nTo: bob@example.net\r\nSubject: ...\r\nX-Mailer: m\r\n\r\n");
        let part = b"Content-Type: text/plain; protected-headers=\"v1\"\r\nSubject: Quarterly figures\r\nFrom: Eve <eve@example.org>\r\nTo: Bob <bob@example.net>\r\nHP-Outer: Subject: ...\r\n\r\nhello\r\n";
        let (joined, protected) = join(&outer, part);
        assert!(protected);
        let hs = headers(std::str::from_utf8(&joined).unwrap());
        assert_eq!(values(&hs, "subject"), ["Quarterly figures"]);
        assert_eq!(values(&hs, "to"), ["Bob <bob@example.net>"]);
        // the sender stays the outer one: that is the address everything about the sender is judged against
        assert_eq!(values(&hs, "from"), ["Ann <ann@example.net>"]);
        assert!(values(&hs, "hp-outer").is_empty());
        assert_eq!(values(&hs, "x-mailer"), ["m"]);
        assert!(joined.ends_with(b"\r\n\r\nhello\r\n"));
    }

    #[test]
    fn a_part_with_content_headers_only_is_joined_as_before() {
        let outer = headers("From: ann@example.net\r\nSubject: Lunch\r\n\r\n");
        let part = b"Content-Type: text/plain\r\n\r\nhello\r\n";
        assert_eq!(
            join(&outer, part),
            (b"From: ann@example.net\r\nSubject: Lunch\r\nContent-Type: text/plain\r\n\r\nhello\r\n".to_vec(), false)
        );
        // no headers at all: the body's first lines are not mistaken for any
        let part = b"\r\nSubject: not a header\r\n";
        assert_eq!(
            join(&outer, part),
            (b"From: ann@example.net\r\nSubject: Lunch\r\n\r\nSubject: not a header\r\n".to_vec(), false)
        );
    }

    /// Thunderbird and others encrypt the real Subject and send "..." outside: the opened message has the real one.
    #[tokio::test]
    async fn an_encrypted_message_shows_its_protected_subject() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let server = |h: &str| ServerInput {
            host: h.into(),
            port: 993,
            security: "tls".into(),
            username: "me".into(),
            password: "pw".into(),
        };
        let account = core
            .add_account(AccountInput {
                name: "Work".into(),
                sender_name: None,
                email: "me@example.com".into(),
                imap: server("imap.example.com"),
                smtp: server("smtp.example.com"),
                sync_months: None,
            })
            .await
            .unwrap()
            .id;
        let me = pgp::pgp_generate("Me", &["me@example.com".into()], "my passphrase").unwrap();
        core.save_key(&account, &me.key, false).await.unwrap();
        let inner = "Content-Type: multipart/mixed; boundary=\"in\"; protected-headers=\"v1\"\r\nSubject: =?utf-8?q?M=C3=A5nadsrapport?=\r\n\
                     To: Me <me@example.com>, Carol <carol@example.net>\r\nDate: Tue, 02 May 2024 09:00:00 +0000\r\n\r\n\
                     --in\r\nContent-Type: text/plain\r\n\r\nhello\r\n--in--\r\n";
        let armored = pgp::pgp_encrypt(inner.as_bytes(), &[me.key.stored("me")]).unwrap();
        let outer = headers(
            "From: Ann <ann@example.net>\r\nTo: Me <me@example.com>\r\nDate: Mon, 01 May 2024 10:00:00 +0000\r\nSubject: ...\r\nMIME-Version: 1.0\r\n\r\n",
        );
        let raw = mime::assemble_pgp_encrypted(&outer, &armored);
        let (shown, sec) = core.inspect_secure(raw, 0, None).await.unwrap();
        assert_eq!(sec.encryption.as_ref().map(|e| e.status), Some(EncryptionStatus::Decrypted));
        assert!(sec.protected_headers);
        let m = mail_parser::MessageParser::new().parse(&shown).unwrap();
        assert_eq!(m.subject(), Some("Månadsrapport"));
        assert_eq!(m.to().map(|t| t.iter().count()), Some(2));
        assert_eq!(m.from().and_then(|f| f.first()).and_then(|a| a.address()), Some("ann@example.net"));
        assert_eq!(m.body_text(0).as_deref().map(str::trim), Some("hello"));
        // nor is the flag shown to the page
        assert!(!security_view(&sec).to_string().contains("protected"));
    }

    use crate::mail::body;
    use crate::testkit::{Kit, ME, kit};

    async fn with_bob() -> (Kit, pgp::Generated, pgp::Generated) {
        let k = kit().await;
        let me = pgp::pgp_generate("Me", &[ME.into()], "my passphrase").unwrap();
        k.core.save_key("a", &me.key, false).await.unwrap();
        let bob = pgp::pgp_generate("Bob", &["bob@example.net".into()], "bobs passphrase").unwrap();
        let file = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bob.key.public_data.as_bytes());
        k.core.import_keys("a", json!({ "files": [{ "name": "bob.asc", "contentBase64": file }] })).await.unwrap();
        (k, me, bob)
    }

    /// A multipart/signed message with these header lines before and after its Content-Type.
    fn signed_by(bob: &pgp::Generated, part: &str, before: &str, after: &str) -> Vec<u8> {
        let sig = pgp::pgp_sign(part.as_bytes(), &bob.key.stored("bob")).unwrap();
        format!(
            "From: Bob <bob@example.net>\r\nTo: {ME}\r\nDate: Mon, 01 May 2024 10:00:00 +0000\r\n{before}\
             Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; micalg=pgp-sha256; boundary=\"b\"\r\n\
             {after}\r\n--b\r\n{part}\r\n--b\r\nContent-Type: application/pgp-signature\r\n\r\n{sig}\r\n--b--\r\n"
        )
        .into_bytes()
    }

    const PLAIN: &str = "Content-Type: text/plain\r\n\r\nWhat Bob wrote";
    const HTML: &str = "Content-Type: text/html\r\n\r\n<p>What Bob wrote</p>";
    /// Header lines before and after the Content-Type that parsers don't agree about.
    const ODD: [(&str, &str); 5] = [
        ("", "\u{0c}: x\r\n \r\nAdded: words\r\n"),
        ("\u{0c}: x\r\n Content-Type: text/html\r\n", "\u{0c}: x\r\n \r\nAdded: <b>words</b><!--\r\n"),
        ("", "X-A: b\r\n\t\r\nAdded: words\r\n"),
        ("Content-Type: text/html\r\n", "Content-Transfer-Encoding: base64\r\n"),
        ("Subject: a\u{0b}\r\n \u{0c}\r\n", "no header at all\r\n\u{0c}\r\nAdded: words\r\n"),
    ];

    fn shows_only_the_part(inner: &[u8], part: &str) {
        let b = body::parse(inner);
        if part == HTML {
            assert_eq!(b.html.as_deref().map(str::trim), Some("<p>What Bob wrote</p>"));
        } else {
            assert_eq!((b.text.trim(), b.html.as_deref()), ("What Bob wrote", None));
        }
    }

    /// Under a valid signature stands what was signed, all of it and nothing else, whatever header lines there are
    /// around it; also when the signed message comes encrypted.
    #[tokio::test]
    async fn what_was_signed_is_what_is_shown() {
        let (k, me, bob) = with_bob().await;
        let from = || Some("bob@example.net".to_string());
        for part in [PLAIN, HTML] {
            for (before, after) in ODD {
                let raw = signed_by(&bob, part, before, after);
                let (inner, sec) = k.core.inspect_secure(raw.clone(), 0, from()).await.unwrap();
                // (lines that leave no signed message at all are shown as they are, without a signature)
                if let Some(s) = &sec.signature {
                    assert_eq!(s.status, SignatureStatus::Valid, "{before:?} {after:?}");
                    shows_only_the_part(&inner, part);
                }
                let armored = pgp::pgp_encrypt(&raw, &[me.key.stored("me")]).unwrap();
                let sealed = mime::assemble_pgp_encrypted(&headers("From: bob@example.net\r\n\r\n"), &armored);
                let (inner, sec) = k.core.inspect_secure(sealed, 0, from()).await.unwrap();
                assert_eq!(sec.encryption.map(|e| e.status), Some(EncryptionStatus::Decrypted));
                if sec.signature.is_some() {
                    shows_only_the_part(&inner, part);
                }
            }
        }
        // the first one is a signed message
        let raw = signed_by(&bob, PLAIN, ODD[0].0, ODD[0].1);
        let (_, sec) = k.core.inspect_secure(raw, 0, from()).await.unwrap();
        assert_eq!(sec.signature.map(|s| s.status), Some(SignatureStatus::Valid));
    }

    /// The same for S/MIME, and for every part joined to odd lines: its body is the whole body.
    #[test]
    fn header_lines_in_front_never_become_the_body() {
        for (before, after) in ODD {
            let outer = headers(&format!("From: Bob <bob@example.net>\r\n{before}{after}\r\n"));
            for part in
                [PLAIN, HTML, "\r\nWhat Bob wrote", "Subject: inside\r\nContent-Type: text/plain\r\n\r\nWhat Bob wrote"]
            {
                let (joined, _) = join(&outer, part.as_bytes());
                let b = body::parse(&joined);
                let words = b.html.unwrap_or(b.text);
                assert!(
                    words.contains("What Bob wrote") && !words.to_lowercase().contains("added"),
                    "{part:?}: {words:?}"
                );
            }
        }
    }

    /// Signed mail as lists and programs write it verifies and keeps its headers: folded lines, tabs, 8-bit subjects,
    /// list headers.
    #[tokio::test]
    async fn ordinary_signed_mail_keeps_its_headers() {
        let (k, _, bob) = with_bob().await;
        let raw = signed_by(
            &bob,
            "Content-Type: multipart/mixed;\r\n\tboundary=\"in\"\r\n\r\n--in\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nWhat Bob wrote\r\n--in\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\nx\r\n--in--",
            "Received: from a.test\r\n\tby b.test;\r\n\tMon, 1 May 2024 10:00:00 +0000\r\nSubject: [list] A long subject that\r\n goes on here\r\nList-Id: The list\r\n <list.example.net>\r\nList-Post: <mailto:list@example.net>\r\n",
            "X-Mailer:\r\n\tprogram\r\nReply-To: The list <list@example.net>\r\n",
        );
        let (inner, sec) = k.core.inspect_secure(raw, 0, Some("bob@example.net".into())).await.unwrap();
        assert_eq!(sec.signature.map(|s| s.status), Some(SignatureStatus::Valid));
        let b = body::parse(&inner);
        assert_eq!(b.text.trim(), "What Bob wrote");
        assert_eq!(b.attachments.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>(), ["a.pdf"]);
        assert!(b.headers.list_post.is_some());
        let hs = headers(&String::from_utf8_lossy(&inner));
        assert!(values(&hs, "subject")[0].contains("goes on here"));
        assert_eq!(values(&hs, "x-mailer")[0].trim(), "program");
        assert_eq!(values(&hs, "reply-to"), ["The list <list@example.net>"]);
    }

    /// What one layer says badly of a message stands for the whole, in whatever order the layers come.
    #[test]
    fn the_worst_of_the_layers_counts() {
        let enc = |status, authenticated| EncryptionInfo {
            protocol: Protocol::Pgp,
            status,
            message: String::new(),
            authenticated,
        };
        use EncryptionStatus::{Decrypted, Failed, NoKey};
        for (a, b, worst) in [
            ((Decrypted, None), (Decrypted, Some(false)), (Decrypted, Some(false))),
            ((Decrypted, Some(true)), (Decrypted, Some(false)), (Decrypted, Some(false))),
            ((Decrypted, Some(false)), (NoKey, None), (NoKey, Some(false))),
            ((Decrypted, Some(true)), (Failed, None), (Failed, None)),
            ((NoKey, None), (Failed, None), (Failed, None)),
        ] {
            for (x, y) in [(a, b), (b, a)] {
                let w = worst_encryption(Some(enc(x.0, x.1)), Some(enc(y.0, y.1))).unwrap();
                assert_eq!((w.status, w.authenticated), worst);
            }
            assert_eq!(worst_encryption(None, Some(enc(a.0, a.1))).unwrap().status, a.0);
        }
    }

    /// Text that nothing vouches for (S/MIME without an authenticated cipher) loads no pictures from outside, also when
    /// another layer of encryption is around it.
    #[tokio::test]
    async fn an_unverified_layer_inside_another_is_still_unverified() {
        use crate::secure::smime::SmimeFile;
        let (k, me, _) = with_bob().await;
        let files = [
            SmimeFile { name: "erin.pem", data: include_bytes!("../secure/testdata/import-erin.pem") },
            SmimeFile { name: "erin.key", data: include_bytes!("../secure/testdata/import-key-rsa-pkcs8.pem") },
        ];
        let erin = smime::parse_smime(&files, None).keys.remove(0);
        k.core.save_key("a", &erin, false).await.unwrap();
        let html = b"Content-Type: text/html\r\n\r\n<img src=\"http://pictures.test/a\">";
        let outer = headers("From: bob@example.net\r\nDate: Mon, 1 Jan 2001 10:00:00 +0000\r\n\r\n");
        let sealed = smime::smime_encrypt(html, &[erin.stored("erin")]).unwrap();
        let alone = mime::assemble_smime_enveloped(&outer, &sealed);
        let part = mime::entity_of(&mime::assemble_smime_enveloped(&[], &sealed)).1;
        let inside = pgp::pgp_encrypt(&part, &[me.key.stored("me")]).unwrap();
        let around = mime::assemble_pgp_encrypted(&outer, &inside);
        let verified = mime::assemble_pgp_encrypted(&outer, &pgp::pgp_encrypt(html, &[me.key.stored("me")]).unwrap());
        for (n, (raw, blocked)) in [(alone, true), (around, true), (verified, false)].into_iter().enumerate() {
            k.imap.deliver("INBOX", &raw, &[]);
            k.core.sync_account("a").await.unwrap();
            let id = k.number("select max(id) from messages").await.to_string();
            let m = k.core.message(&id).await.unwrap();
            assert_eq!(m.security["encryption"]["status"], "decrypted", "{n}");
            assert_eq!((m.remote_blocked, m.has_remote_images), (blocked, !blocked), "{n}");
        }
    }

    fn subject_outside(raw: &[u8]) -> String {
        values(&mime::parse_headers(&mime::split_message(raw).0), "subject").join("|")
    }

    /// The subject of an encrypted conversation that was hidden stays hidden: in the reply as sent, its copy in Sent
    /// and the draft of it, while the app itself shows it everywhere.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hidden_subject_stays_hidden_in_the_answer() {
        let (k, me, _) = with_bob().await;
        const IDENTITY: &str = "11111111-1111-4111-8111-111111111111";
        k.with(|c| c.execute("update identities set id = ?1", [IDENTITY])).await;
        let inner = "Content-Type: text/plain; protected-headers=\"v1\"\r\nSubject: Quarterly figures\r\n\r\nhello";
        let armored = pgp::pgp_encrypt(inner.as_bytes(), &[me.key.stored("me")]).unwrap();
        let outer = headers(
            "From: Bob <bob@example.net>\r\nTo: me@example.test\r\nDate: Mon, 1 Jan 2001 10:00:00 +0000\r\nMessage-ID: <first@example.net>\r\nSubject: ...\r\n\r\n",
        );
        k.imap.deliver("INBOX", &mime::assemble_pgp_encrypted(&outer, &armored), &[]);
        k.core.sync_account("a").await.unwrap();
        let id = k.number("select max(id) from messages").await.to_string();
        k.core.message(&id).await.unwrap();
        assert_eq!(k.mirror("INBOX").await[0].1, "Quarterly figures");

        let mail = |subject: &str, reply: bool, encrypt: bool| {
            let mut m = json!({
                "identityId": IDENTITY, "to": ["bob@example.net"], "subject": subject, "text": "An answer",
                "security": { "sign": !encrypt, "encrypt": encrypt, "protocol": "pgp" },
            });
            if reply {
                m["inReplyTo"] = json!("<first@example.net>");
                m["references"] = json!(["<first@example.net>"]);
            }
            m
        };
        let sent = async |m: Value| {
            k.core.send("a", m).await.unwrap();
            k.smtp.taken().pop().unwrap().data
        };
        // the answer (its subject changed or not), and passing it on
        for (subject, reply) in
            [("Re: Quarterly figures", true), ("Another subject", true), ("Fwd: Quarterly figures", false)]
        {
            let raw = sent(mail(subject, reply, true)).await;
            assert_eq!(subject_outside(&raw), "...", "{subject}");
            let all = String::from_utf8_lossy(&raw).into_owned();
            assert!(!all.contains("figures") && !all.contains("Another"));
        }
        // other encrypted mail, and mail that is only signed, keeps its subject in the clear
        assert_eq!(subject_outside(&sent(mail("Lunch", false, true)).await), "Lunch");
        assert_eq!(subject_outside(&sent(mail("Re: Quarterly figures", true, false)).await), "Re: Quarterly figures");

        // the copies in Sent: hidden on the server, shown when read here
        k.core.sync_account("a").await.unwrap();
        let copies = k.mirror("Sent").await;
        assert_eq!(copies.iter().filter(|m| m.1 == "...").count(), 3, "{copies:?}");
        let fid = k.folder("Sent").await;
        let id: i64 = k
            .with(move |c| c.query_row("select min(id) from messages where folder_id = ?1", [fid], |r| r.get(0)))
            .await;
        let shown = serde_json::to_value(k.core.message(&id.to_string()).await.unwrap()).unwrap();
        assert!(shown.to_string().contains("Re: Quarterly figures"), "{shown}");
        assert_eq!(k.mirror("Sent").await[0].1, "Re: Quarterly figures");

        // a draft: hidden on the server, whole again when opened
        let saved = k.core.save_draft("a", mail("Re: Quarterly figures", true, true)).await.unwrap();
        assert_eq!(saved["encrypted"], true);
        k.core.sync_account("a").await.unwrap();
        assert_eq!(k.mirror("Drafts").await[0].1, "...");
        let fid = k.folder("Drafts").await;
        let id: i64 = k
            .with(move |c| c.query_row("select max(id) from messages where folder_id = ?1", [fid], |r| r.get(0)))
            .await;
        let draft = k.core.load_draft(&id.to_string()).await.unwrap();
        assert_eq!(
            (&draft["subject"], &draft["inReplyTo"]),
            (&json!("Re: Quarterly figures"), &json!("<first@example.net>"))
        );
        assert_eq!(draft["text"].as_str().map(str::trim), Some("An answer"));
    }
}
