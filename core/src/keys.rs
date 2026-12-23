//! PGP keys and S/MIME certificates (NCMail's secure/store.ts and secure/routes.ts): importing them from files,
//! listing them per sender address, removing them, and finding the right one to sign, encrypt or decrypt with.
//! Private key material is sealed like account passwords.

use serde_json::{Value, json};

use crate::compose::In;
use crate::encryption::{Reach, suggestion};
use crate::secure::pgp;
use crate::secure::smime::{self, SmimeFile};
use crate::secure::types::{ParsedKey, Protocol, StoredKey, addr_of};
use crate::store::rusqlite::{self, OptionalExtension, Row, params};
use crate::store::{self, iso, now_ms};
use crate::{Core, Error};

const COLS: &str = "id, kind, has_private, emails, name, fingerprint, key_ids, not_before, not_after, can_sign, can_encrypt, public_data, private_enc, info, created_at";

/// A stored row: the key, its sealed private part, its info and when it was added.
struct KeyRow {
    key: StoredKey,
    private_enc: Option<String>,
    info: Value,
}

fn list_of(s: String) -> Vec<String> {
    serde_json::from_str(&s).unwrap_or_default()
}

fn key_row(r: &Row<'_>) -> rusqlite::Result<KeyRow> {
    let kind: String = r.get(1)?;
    let info: Value = serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or(Value::Null);
    Ok(KeyRow {
        key: StoredKey {
            id: r.get(0)?,
            kind: Protocol::parse(&kind).unwrap_or(Protocol::Pgp),
            has_private: r.get(2)?,
            emails: list_of(r.get(3)?),
            name: r.get(4)?,
            fingerprint: r.get(5)?,
            key_ids: list_of(r.get(6)?),
            not_before: r.get(7)?,
            not_after: r.get(8)?,
            can_sign: r.get(9)?,
            can_encrypt: r.get(10)?,
            public_data: r.get(11)?,
            private_data: None,
            origin: crate::secure::types::origin_of(&info),
        },
        private_enc: r.get(12)?,
        info,
    })
}

/// OpenPGP packets start with a byte whose top bit is set; DER (certificates, PKCS#7/12) starts with 0x30.
fn looks_pgp(data: &[u8]) -> bool {
    let head: String = data.iter().take(4096).map(|b| char::from(*b)).collect();
    if head.contains("-----BEGIN PGP ") {
        return true;
    }
    if head.contains("-----BEGIN ") {
        return false;
    }
    data.first().is_some_and(|b| *b != 0x30 && b & 0x80 != 0)
}

/// What the key list shows of a key.
fn view(k: &KeyRow, now: i64) -> Value {
    let s = &k.key;
    let status = if k.info.get("revoked").and_then(Value::as_bool) == Some(true) {
        "revoked"
    } else if !s.usable_at(now) {
        if s.not_after.is_some_and(|a| a < now) { "expired" } else { "not-yet-valid" }
    } else {
        "valid"
    };
    // the sealed backup of a key made here stays here; the page learns there is one
    let mut info = k.info.clone();
    let has_backup = info.as_object_mut().is_some_and(|o| o.remove("backupEnc").is_some());
    json!({
        "id": s.id, "kind": s.kind.as_str(), "hasPrivate": s.has_private, "name": s.name, "emails": s.emails,
        "fingerprint": s.fingerprint, "notBefore": s.not_before.map(iso), "notAfter": s.not_after.map(iso),
        "canSign": s.can_sign, "canEncrypt": s.can_encrypt, "status": status, "info": info, "hasBackup": has_backup,
    })
}

/// The import body as zod checks it: 1 to 50 files of name and base64 content, and maybe a password.
/// Files to import, as (name, base64 content), and the password, if one was given.
type ImportIn = (Vec<(String, String)>, Option<String>);

fn import_in(input: &Value) -> Result<ImportIn, Error> {
    let mut i = In::new(input);
    let files = i.array("files");
    let password = i.string("password");
    let mut out = Vec::new();
    if input.get("files").is_none() && input.is_object() {
        i.issue(&["files"], "Invalid input: expected array, received undefined");
    } else if input.get("files").is_some_and(Value::is_array) {
        if files.is_empty() {
            i.issue(&["files"], "Too small: expected array to have >=1 items");
        } else if files.len() > 50 {
            i.issue(&["files"], "Too big: expected array to have <=50 items");
        }
    }
    for (n, f) in files.iter().enumerate() {
        let idx = n.to_string();
        let Some(o) = f.as_object() else {
            i.issue(
                &["files", &idx],
                &format!("Invalid input: expected object, received {}", crate::reading::js_type(f)),
            );
            continue;
        };
        let mut field = |k: &str| match o.get(k) {
            Some(Value::String(s)) => Some(s.clone()),
            None => {
                i.issue(&["files", &idx, k], "Invalid input: expected string, received undefined");
                None
            }
            Some(v) => {
                i.issue(
                    &["files", &idx, k],
                    &format!("Invalid input: expected string, received {}", crate::reading::js_type(v)),
                );
                None
            }
        };
        let (name, content) = (field("name"), field("contentBase64"));
        if let (Some(name), Some(content)) = (name, content) {
            out.push((name, content));
        }
    }
    i.done()?;
    Ok((out, password))
}

impl Core {
    /// Takes in a key's revocation (`k`, as parsed with it) for the copy kept here, if there is one: it can no longer
    /// sign or encrypt, and says it was revoked. Returns whether there was a copy.
    pub(crate) async fn mark_revoked(&self, account_id: &str, k: &ParsedKey) -> Result<bool, Error> {
        let (a, kind, fp, public) =
            (account_id.to_string(), k.kind.as_str(), k.fingerprint.clone(), k.public_data.clone());
        let n = self
            .read(move |c| {
                c.execute(
                    "update crypto_keys set public_data = ?4, can_sign = 0, can_encrypt = 0, info = json_set(info, '$.revoked', json('true'))
                     where account_id = ?1 and kind = ?2 and fingerprint = ?3",
                    params![a, kind, fp, public],
                )
            })
            .await?;
        Ok(n > 0)
    }

    /// Stores a key. `from_message` marks a certificate kept from a signed message: it then only adds its addresses
    /// to an existing row, and an imported key for the same address keeps priority over it. Returns (id, created).
    pub(crate) async fn save_key(
        &self,
        account_id: &str,
        k: &ParsedKey,
        from_message: bool,
    ) -> Result<(String, bool), Error> {
        let sealed = k.private_data.as_deref().map(|p| self.secrets.seal(p)).transpose()?;
        let (a, k, now) = (account_id.to_string(), k.clone(), now_ms());
        self.read(move |c| {
            let tx = c.transaction()?;
            let found: Option<(String, String, bool)> = tx
                .query_row("select id, emails, from_message from crypto_keys where account_id = ?1 and kind = ?2 and fingerprint = ?3", params![a, k.kind.as_str(), k.fingerprint], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?;
            let emails = |list: &[String]| serde_json::to_string(list).unwrap_or_else(|_| "[]".into());
            let out = match found {
                None => {
                    let id = store::new_id();
                    tx.execute(
                        "insert into crypto_keys (id, account_id, kind, has_private, emails, name, fingerprint, key_ids, not_before, not_after, can_sign, can_encrypt, public_data, private_enc, info, from_message, created_at)
                         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                        params![
                            id, a, k.kind.as_str(), k.has_private, emails(&k.emails), k.name, k.fingerprint, emails(&k.key_ids), k.not_before, k.not_after,
                            k.can_sign, k.can_encrypt, k.public_data, sealed, k.info.to_string(), from_message, now
                        ],
                    )?;
                    (id, true)
                }
                Some((id, old_emails, was_from_message)) => {
                    let list = if from_message {
                        let mut l = list_of(old_emails);
                        for e in &k.emails {
                            if !l.contains(e) {
                                l.push(e.clone());
                            }
                        }
                        l
                    } else {
                        k.emails.clone()
                    };
                    tx.execute(
                        "update crypto_keys set has_private = has_private or ?2, private_enc = coalesce(?3, private_enc), emails = ?4, from_message = ?5,
                           name = ?6, public_data = ?7, info = ?8, can_sign = ?9, can_encrypt = ?10, not_before = ?11, not_after = ?12
                         where id = ?1 and json_extract(info, '$.revoked') is not 1",
                        params![
                            id, k.has_private, sealed, emails(&list), was_from_message && from_message, k.name, k.public_data, k.info.to_string(), k.can_sign,
                            k.can_encrypt, k.not_before, k.not_after
                        ],
                    )?; // (a key known to be revoked stays so: an older copy without the revocation changes nothing)
                    (id, false)
                }
            };
            tx.commit()?;
            Ok(out)
        })
        .await
    }

    async fn key_rows(&self, filter: &str, args: Vec<String>) -> Result<Vec<KeyRow>, Error> {
        let filter = filter.to_string();
        self.read(move |c| {
            c.prepare(&format!("select {COLS} from crypto_keys k where {filter}"))?
                .query_map(rusqlite::params_from_iter(args.iter()), key_row)?
                .collect()
        })
        .await
    }

    fn opened(&self, mut k: KeyRow) -> Result<StoredKey, Error> {
        if let Some(enc) = &k.private_enc {
            k.key.private_data = Some(self.secrets.open(enc)?);
        }
        Ok(k.key)
    }

    /// Your own usable key for sending as this address.
    pub(crate) async fn signing_key(&self, email: &str, kind: Protocol) -> Result<Option<StoredKey>, Error> {
        let rows = self
            .key_rows(
                "k.kind = ?1 and k.has_private and k.can_sign and exists (select 1 from json_each(k.emails) where value = ?2) order by k.created_at desc, k.rowid desc",
                vec![kind.as_str().into(), email.to_lowercase()],
            )
            .await?;
        let now = now_ms();
        rows.into_iter().find(|k| k.key.usable_at(now)).map(|k| self.opened(k)).transpose()
    }

    /// A key to encrypt to this address: someone's public key, or your own. One kept from a received message never
    /// outranks an imported one, and one found by itself (a provider's directory, then Autocrypt) neither.
    pub(crate) async fn encryption_key(&self, email: &str, kind: Protocol) -> Result<Option<StoredKey>, Error> {
        let rows = self
            .key_rows(
                &format!(
                    "k.kind = ?1 and k.can_encrypt and exists (select 1 from json_each(k.emails) where value = ?2)
                     order by k.has_private desc, k.from_message, {}, k.created_at desc, k.rowid desc",
                    crate::encryption::origin_rank("?2")
                ),
                vec![kind.as_str().into(), email.to_lowercase()],
            )
            .await?;
        let now = now_ms();
        Ok(rows.into_iter().find(|k| k.key.usable_at(now)).map(|k| k.key))
    }

    /// Your own key for this address that you can both encrypt to and decrypt with (for drafts kept encrypted).
    pub(crate) async fn own_encryption_key(&self, email: &str, kind: Protocol) -> Result<Option<StoredKey>, Error> {
        let rows = self
            .key_rows(
                "k.kind = ?1 and k.has_private and k.can_encrypt and exists (select 1 from json_each(k.emails) where value = ?2) order by k.created_at desc, k.rowid desc",
                vec![kind.as_str().into(), email.to_lowercase()],
            )
            .await?;
        let now = now_ms();
        Ok(rows.into_iter().find(|k| k.key.usable_at(now)).map(|k| k.key))
    }

    /// Everything that can check a signature (public parts only). Keys that only came with mail are in it, marked by
    /// their origin: pgp.rs judge never lets one vouch for a signature. (An address that only came with mail is left
    /// out of a key found in a directory for another one.)
    pub(crate) async fn known_keys(&self) -> Result<Vec<StoredKey>, Error> {
        let mut rows = self.key_rows("1 order by k.rowid", Vec::new()).await?;
        for k in &mut rows {
            let mail = crate::encryption::from_mail(&k.info);
            k.key.emails.retain(|e| !mail.contains(e));
        }
        Ok(rows.into_iter().map(|k| k.key).collect())
    }

    /// Your private keys, for decrypting.
    pub(crate) async fn private_keys(&self, kind: Protocol) -> Result<Vec<StoredKey>, Error> {
        self.key_rows("k.kind = ?1 and k.has_private order by k.rowid", vec![kind.as_str().into()])
            .await?
            .into_iter()
            .map(|k| self.opened(k))
            .collect()
    }

    /// Imports any number of files; PGP and S/MIME are told apart by content, not by file name.
    pub async fn import_keys(&self, account_id: &str, input: Value) -> Result<Value, Error> {
        let (files, password) = import_in(&input)?;
        let a = account_id.to_string();
        let ids: Vec<String> = self
            .read(move |c| {
                c.prepare("select email from identities where account_id = ?1 order by rowid")?
                    .query_map([&a], |r| r.get(0))?
                    .collect()
            })
            .await?;
        let mut mine: Vec<String> = Vec::new();
        for e in ids {
            let e = e.to_lowercase();
            if !mine.contains(&e) {
                mine.push(e);
            }
        }
        let files: Vec<(String, Vec<u8>)> =
            files.into_iter().map(|(n, c)| (n, crate::secure::mime::node_base64(c.as_bytes()))).collect();
        let pw = password.clone();
        let (parsed, revoked, mut errors, needs_password) = crate::blocking(move || {
            let mut parsed: Vec<ParsedKey> = Vec::new();
            let mut revoked: Vec<ParsedKey> = Vec::new();
            let mut errors: Vec<String> = Vec::new();
            let mut needs = false;
            for (name, data) in files.iter().filter(|f| looks_pgp(&f.1)) {
                let r = pgp::parse_pgp(data, pw.as_deref());
                parsed.extend(r.keys);
                revoked.extend(r.revoked);
                errors.extend(r.errors.into_iter().map(|e| format!("{name}: {e}")));
                needs |= r.needs_password;
            }
            let others: Vec<SmimeFile> =
                files.iter().filter(|f| !looks_pgp(&f.1)).map(|(n, d)| SmimeFile { name: n, data: d }).collect();
            if !others.is_empty() {
                let r = smime::parse_smime(&others, pw.as_deref());
                parsed.extend(r.keys);
                errors.extend(r.errors);
                needs |= r.needs_password;
            }
            (parsed, revoked, errors, needs)
        })
        .await?;
        // a revocation of a key kept here: the copy takes it, and is used no more (RFC 9580 §5.2.1)
        for k in &revoked {
            if self.mark_revoked(account_id, k).await? {
                errors.push(format!(
                    "Your copy of the key for {} is now marked as revoked and will not be used.",
                    if k.emails.is_empty() { &k.name } else { &k.emails[0] }
                ));
            }
        }
        let mut imported = Vec::new();
        for k in parsed {
            // your own key must belong to one of this account's sender addresses; keys for other people are always fine
            if k.has_private && !k.emails.iter().any(|e| mine.contains(e)) {
                let who = if k.emails.is_empty() { k.name.clone() } else { k.emails.join(", ") };
                errors.push(format!(
                    "The {} for {who} has a private key, but none of this account's sender addresses ({}) match. Add that address under Sender addresses first, or import only its public part as a contact.",
                    if k.kind == Protocol::Pgp { "key" } else { "certificate" },
                    mine.join(", ")
                ));
                continue;
            }
            let (id, created) = self.save_key(account_id, &k, false).await?;
            imported.push(json!({
                "id": id, "kind": k.kind.as_str(), "name": k.name, "emails": k.emails, "fingerprint": k.fingerprint,
                "hasPrivate": k.has_private, "created": created,
            }));
        }
        Ok(json!({ "imported": imported, "errors": errors, "needsPassword": needs_password }))
    }

    /// Your keys grouped under the sender address they are for, and other people's keys.
    pub async fn keys(&self, account_id: &str) -> Result<Value, Error> {
        let a = account_id.to_string();
        let ids: Vec<(String, String, String)> = self
            .read(move |c| {
                c.prepare(
                    "select id, name, email from identities where account_id = ?1 order by is_default desc, email",
                )?
                .query_map([&a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .await?;
        let keys = self
            .key_rows("k.account_id = ?1 order by k.created_at desc, k.rowid desc", vec![account_id.to_string()])
            .await?;
        let now = now_ms();
        let own: Vec<&KeyRow> = keys.iter().filter(|k| k.key.has_private).collect();
        let emails: Vec<String> = ids.iter().map(|i| i.2.to_lowercase()).collect();
        Ok(json!({
            "identities": ids.iter().map(|(id, name, email)| json!({
                "identityId": id, "name": name, "email": email,
                "keys": own.iter().filter(|k| k.key.emails.contains(&email.to_lowercase())).map(|k| view(k, now)).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "contacts": keys.iter().filter(|k| !k.key.has_private).map(|k| view(k, now)).collect::<Vec<_>>(),
            // keys whose address is no longer one of yours
            "hidden": own.iter().filter(|k| !k.key.emails.iter().any(|e| emails.contains(e))).count(),
        }))
    }

    /// Removes a key (204 whether or not it was there, as NCMail answers).
    pub async fn remove_key(&self, id: &str) -> Result<(), Error> {
        let id = id.to_string();
        self.read(move |c| c.execute("delete from crypto_keys where id = ?1", [id])).await?;
        Ok(())
    }

    /// What this message could use, asked while composing: signing and encrypted drafts for the sender, and which
    /// recipients have a key.
    pub async fn security(
        &self,
        account_id: &str,
        identity_id: Option<&str>,
        to: Option<&str>,
    ) -> Result<Value, Error> {
        let (a, i) = (account_id.to_string(), identity_id.map(str::to_string));
        let from: String = self
            .read(move |c| {
                c.query_row(
                    "select email from identities where account_id = ?1 and (?2 is null or id = ?2) order by is_default desc limit 1",
                    params![a, i],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            })
            .await?
            .unwrap_or_default()
            .to_lowercase();
        let mut sign = serde_json::Map::new();
        let mut drafts = serde_json::Map::new();
        for p in [Protocol::Pgp, Protocol::Smime] {
            sign.insert(p.as_str().into(), json!(self.signing_key(&from, p).await?.is_some()));
            drafts.insert(p.as_str().into(), json!(self.own_encryption_key(&from, p).await?.is_some()));
        }
        let mut recipients: Vec<String> = Vec::new();
        for r in to.unwrap_or("").split(',').map(addr_of).filter(|a| a.contains('@')) {
            if !recipients.contains(&r) {
                recipients.push(r);
            }
        }
        // OpenPGP keys that aren't here yet, or only came with mail (which anyone can write), are looked for in the
        // background (when the account looks keys up): the composer asks again while `looking`, and this never waits
        // for the network
        let mut missing: Vec<String> = Vec::new();
        let mut found = Vec::new();
        for r in &recipients {
            let (reach, origin) = self.pgp_reach(r).await?;
            let smime = self.encryption_key(r, Protocol::Smime).await?.is_some();
            if reach != Reach::Key {
                missing.push(r.clone());
            }
            found.push((reach, origin, smime));
        }
        self.find_keys(account_id, &missing).await;
        let pgp_reach: Vec<Reach> = found.iter().map(|f| f.0).collect();
        let smime_reach: Vec<Reach> = found.iter().map(|f| if f.2 { Reach::Key } else { Reach::None }).collect();
        let mut looking_any = false;
        let mut rcpt = Vec::new();
        for (r, (reach, origin, smime)) in recipients.iter().zip(found) {
            let looking = reach != Reach::Key && crate::encryption::looking(r);
            looking_any |= looking;
            rcpt.push(json!({
                "email": r, "pgp": reach != Reach::None, "smime": smime, "pgpFrom": origin, "pgpStale": reach == Reach::Stale,
                // only a key that came with their mail: shown as unverified, never suggested
                "pgpUnverified": matches!(reach, Reach::Unverified | Reach::Stale), "looking": looking,
            }));
        }
        let settings = self.encryption_settings(account_id).await?;
        Ok(json!({
            "from": from, "sign": sign, "drafts": drafts, "recipients": rcpt,
            // every recipient can get encrypted mail of this kind (OpenPGP first)
            "suggest": suggestion(&pgp_reach, &smime_reach).map(Protocol::as_str), "autoEncrypt": settings.auto_encrypt, "looking": looking_any,
        }))
    }
}
