//! OpenPGP (NCMail's secure/pgp.ts, which uses openpgp.js), on rPGP. rPGP leaves the judging of keys to its user, so
//! what openpgp.js decides on its own is decided here the same way: a key's expiry comes from its primary user's
//! self-signature, a subkey counts while its newest binding signature holds and it isn't expired or revoked, and the
//! key used for encrypting or signing is the newest subkey fit for it, else the primary key.

use std::io::Cursor;

use pgp::composed::{Deserializable, DetachedSignature, Message, MessageBuilder, PublicOrSecret, SignedPublicKey, SignedSecretKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::{Signature, SignatureType};
use pgp::packet::{PublicKey, PublicSubkey};
use pgp::types::{KeyDetails, KeyVersion, Password, Tag};

use crate::types::{EncryptionInfo, EncryptionStatus, ParseResult, ParsedKey, Protocol, SignatureInfo, SignatureStatus, Signer, StoredKey, emails_in};

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn secs(t: pgp::types::Timestamp) -> i64 {
    i64::from(t.as_secs())
}

fn err_text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// openpgp.js's wording for the failures people see, so messages read as they did in NCMail
const NOT_OPENPGP: &str = "Error during parsing. This message / key probably does not conform to a valid OpenPGP format.";
const BAD_ARMOR: &str = "Misformed armored text";
const DIGEST: &str = "Signed digest did not match";

/// Armored text that isn't readable is "Misformed armored text" in openpgp.js.
fn armor_error(text: &str, e: impl std::fmt::Display) -> String {
    if !text.contains("-----BEGIN PGP ") {
        return BAD_ARMOR.to_string();
    }
    // armor that reads, around packets that don't: openpgp.js has one wording for every such packet error
    let e = e.to_string();
    let l = e.to_lowercase();
    if ["armor", "base64", "checksum", "crc"].iter().any(|w| l.contains(w)) { e } else { NOT_OPENPGP.to_string() }
}

/// The user IDs as text.
fn user_ids(k: &SignedPublicKey) -> Vec<String> {
    k.details.users.iter().map(|u| String::from_utf8_lossy(u.id.id()).into_owned()).collect()
}

fn emails_of(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in ids.iter().flat_map(|u| emails_in(u)).map(|e| e.to_lowercase()) {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

/// "Name <a@b> (comment)" -> "Name": the first user ID without its address and comments.
fn name_of(ids: &[String]) -> String {
    let Some(first) = ids.first() else { return String::new() };
    // .replace(/<[^>]*>/, "") then .replace(/\(.*?\)/g, "")
    let mut s = first.clone();
    if let Some(a) = s.find('<')
        && let Some(b) = s[a..].find('>')
    {
        s.replace_range(a..a + b + 1, "");
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(a) = rest.find('(') {
        match rest[a..].find(')') {
            Some(b) => {
                out.push_str(&rest[..a]);
                rest = &rest[a + b + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// The primary user's newest valid self-certification (openpgp.js getPrimaryUser): primary-flagged users first, then
/// the newest.
fn primary_self_sig(k: &SignedPublicKey) -> Option<&Signature> {
    let mut best: Option<&Signature> = None;
    for u in &k.details.users {
        for s in &u.signatures {
            if !s.is_certification() || s.verify_certification(&k.primary_key, Tag::UserId, &u.id).is_err() {
                continue;
            }
            let better = match best {
                None => true,
                Some(b) => (s.is_primary(), s.created().map(secs)) > (b.is_primary(), b.created().map(secs)),
            };
            if better {
                best = Some(s);
            }
        }
    }
    best.or_else(|| k.details.direct_signatures.iter().find(|s| s.verify_key(&k.primary_key).is_ok()))
}

/// When the key stops being valid (seconds), or None when never.
fn expires(k: &SignedPublicKey) -> Option<i64> {
    let created = secs(k.primary_key.created_at());
    let mut at: Option<i64> = None;
    if let Some(days) = k.primary_key.legacy_v3_expiration_days().filter(|d| *d > 0) {
        at = Some(created + i64::from(days) * 86_400);
    }
    if let Some(s) = primary_self_sig(k)
        && let Some(d) = s.key_expiration_time().filter(|d| d.as_secs() != 0)
    {
        let t = created + i64::from(d.as_secs());
        at = Some(at.map_or(t, |a| a.min(t)));
    }
    at
}

fn revoked(k: &SignedPublicKey) -> bool {
    k.details.revocation_signatures.iter().any(|s| s.verify_key(&k.primary_key).is_ok())
}

/// The primary key is valid at `at` (seconds): self-certified, not revoked, not expired, not made later.
fn primary_valid(k: &SignedPublicKey, at: i64) -> bool {
    primary_self_sig(k).is_some() && !revoked(k) && expires(k).is_none_or(|e| e > at) && secs(k.primary_key.created_at()) <= at
}

/// A subkey's newest binding signature, if it holds and the subkey isn't revoked or expired at `at`.
fn subkey_binding<'a>(k: &SignedPublicKey, sub: &'a pgp::composed::SignedPublicSubKey, at: i64) -> Option<&'a Signature> {
    let mut best: Option<&Signature> = None;
    for s in &sub.signatures {
        if s.typ() == Some(SignatureType::SubkeyRevocation) && s.verify_subkey_binding(&k.primary_key, &sub.key).is_ok() {
            return None;
        }
        if s.typ() == Some(SignatureType::SubkeyBinding)
            && s.verify_subkey_binding(&k.primary_key, &sub.key).is_ok()
            && best.is_none_or(|b| s.created().map(secs) > b.created().map(secs))
        {
            best = Some(s);
        }
    }
    let b = best?;
    let created = secs(sub.key.created_at());
    if created > at {
        return None;
    }
    if let Some(d) = b.key_expiration_time().filter(|d| d.as_secs() != 0)
        && created + i64::from(d.as_secs()) <= at
    {
        return None;
    }
    Some(b)
}

fn flags_allow(sig: Option<&Signature>, encrypt: bool) -> bool {
    let Some(sig) = sig else { return true };
    let f = sig.key_flags();
    let none = !(f.certify() || f.sign() || f.encrypt_comms() || f.encrypt_storage() || f.authentication() || f.shared() || f.group());
    none || if encrypt { f.encrypt_comms() || f.encrypt_storage() } else { f.sign() }
}

/// Which key encrypts: the index of the newest fit subkey, or None for the primary key. Err when there is none.
fn encryption_key(k: &SignedPublicKey, at: i64) -> Result<Option<usize>, ()> {
    if !primary_valid(k, at) {
        return Err(());
    }
    let mut subs: Vec<(usize, i64)> = Vec::new();
    for (i, s) in k.public_subkeys.iter().enumerate() {
        if let Some(b) = subkey_binding(k, s, at)
            && s.key.algorithm().can_encrypt()
            && flags_allow(Some(b), true)
        {
            subs.push((i, secs(s.key.created_at())));
        }
    }
    if let Some((i, _)) = subs.iter().max_by_key(|(_, c)| *c) {
        return Ok(Some(*i));
    }
    if k.primary_key.algorithm().can_encrypt() && flags_allow(primary_self_sig(k), true) {
        return Ok(None);
    }
    Err(())
}

fn signing_key(k: &SignedPublicKey, at: i64) -> Result<Option<usize>, ()> {
    if !primary_valid(k, at) {
        return Err(());
    }
    let mut subs: Vec<(usize, i64)> = Vec::new();
    for (i, s) in k.public_subkeys.iter().enumerate() {
        if let Some(b) = subkey_binding(k, s, at)
            && s.key.algorithm().can_sign()
            && flags_allow(Some(b), false)
            && !b.key_flags().encrypt_comms()
        {
            subs.push((i, secs(s.key.created_at())));
        }
    }
    if let Some((i, _)) = subs.iter().max_by_key(|(_, c)| *c) {
        return Ok(Some(*i));
    }
    if k.primary_key.algorithm().can_sign() && flags_allow(primary_self_sig(k), false) {
        return Ok(None);
    }
    Err(())
}

fn key_ids(k: &SignedPublicKey) -> Vec<String> {
    std::iter::once(hex(k.primary_key.legacy_key_id().as_ref())).chain(k.public_subkeys.iter().map(|s| hex(s.key.legacy_key_id().as_ref()))).collect()
}

fn armor_public(k: &SignedPublicKey) -> Result<String, String> {
    k.to_armored_string(Default::default()).map_err(err_text)
}

/// The armored blocks in a text file, as openpgp.js is given them one by one.
fn armored_blocks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(a) = find_begin(rest) {
        let from = &rest[a..];
        let Some(e) = from.find("-----END PGP ") else { break };
        let tail = &from[e..];
        let end_marker = ["-----END PGP PUBLIC KEY BLOCK-----", "-----END PGP PRIVATE KEY BLOCK-----"].iter().find(|m| tail.starts_with(*m));
        match end_marker {
            Some(m) => {
                out.push(&from[..e + m.len()]);
                rest = &from[e + m.len()..];
            }
            None => rest = &from[e + 1..],
        }
    }
    out
}

fn find_begin(s: &str) -> Option<usize> {
    let a = s.find("-----BEGIN PGP PUBLIC KEY BLOCK-----");
    let b = s.find("-----BEGIN PGP PRIVATE KEY BLOCK-----");
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

fn is_armored(text: &str) -> bool {
    find_begin(text).is_some()
}

fn read_keys(data: &[u8]) -> Result<Vec<PublicOrSecret>, String> {
    let text = String::from_utf8_lossy(data);
    let mut out = Vec::new();
    if is_armored(&text) {
        for b in armored_blocks(&text) {
            let (it, _) = PublicOrSecret::from_armor_many(Cursor::new(b.as_bytes().to_vec())).map_err(|_| NOT_OPENPGP.to_string())?;
            for k in it {
                out.push(k.map_err(|_| NOT_OPENPGP.to_string())?);
            }
        }
    } else {
        let it = PublicOrSecret::from_bytes_many(Cursor::new(data.to_vec())).map_err(|_| NOT_OPENPGP.to_string())?;
        for k in it {
            out.push(k.map_err(|_| NOT_OPENPGP.to_string())?);
        }
    }
    if out.is_empty() {
        return Err(NOT_OPENPGP.to_string());
    }
    Ok(out)
}

fn secret_is_locked(k: &SignedSecretKey) -> bool {
    k.primary_key.secret_params().is_encrypted() || k.secret_subkeys.iter().any(|s| s.key.secret_params().is_encrypted())
}

fn unlock(k: &mut SignedSecretKey, pw: &str) -> Result<(), ()> {
    let pw = Password::from(pw);
    if k.primary_key.secret_params().is_encrypted() {
        k.primary_key.remove_password(&pw).map_err(|_| ())?;
    }
    for s in &mut k.secret_subkeys {
        if s.key.secret_params().is_encrypted() {
            s.key.remove_password(&pw).map_err(|_| ())?;
        }
    }
    Ok(())
}

/// Keys from an OpenPGP file: armored or binary, one key or a whole keyring.
pub fn parse_pgp(data: &[u8], passphrase: Option<&str>) -> ParseResult {
    let mut r = ParseResult::default();
    let list = match read_keys(data) {
        Ok(l) => l,
        Err(e) => {
            r.errors.push(format!("Not a readable OpenPGP key ({e})"));
            return r;
        }
    };
    // a public and a private block for the same key are one key
    let mut by_fp: Vec<(Vec<u8>, PublicOrSecret)> = Vec::new();
    for k in list {
        let fp = match &k {
            PublicOrSecret::Public(p) => p.fingerprint().as_bytes().to_vec(),
            PublicOrSecret::Secret(s) => s.primary_key.fingerprint().as_bytes().to_vec(),
        };
        match by_fp.iter_mut().find(|(f, _)| *f == fp) {
            Some(slot) => {
                if k.is_secret() {
                    slot.1 = k;
                }
            }
            None => by_fp.push((fp, k)),
        }
    }
    let now = now_secs();
    for (_, k) in by_fp {
        let (public, private) = match k {
            PublicOrSecret::Public(p) => (p, None),
            PublicOrSecret::Secret(s) => (s.to_public_key(), Some(s)),
        };
        let ids = user_ids(&public);
        let who = ids.first().cloned().unwrap_or_else(|| hex(public.fingerprint().as_bytes()));
        let mut private_data = None;
        if let Some(mut s) = private {
            if secret_is_locked(&s) {
                let Some(pw) = passphrase else {
                    r.needs_password = true;
                    r.errors.push(format!("The key for {who} is protected by a passphrase"));
                    continue;
                };
                if unlock(&mut s, pw).is_err() {
                    r.needs_password = true;
                    r.errors.push("The passphrase is not correct".into());
                    continue;
                }
            }
            match s.to_armored_string(Default::default()) {
                Ok(a) => private_data = Some(a),
                Err(e) => {
                    r.errors.push(format!("Could not read a key ({e})"));
                    continue;
                }
            }
        }
        if revoked(&public) {
            r.errors.push(format!("The key for {who} has been revoked"));
            continue;
        }
        let can_encrypt = encryption_key(&public, now).is_ok();
        let can_sign = if private_data.is_some() { signing_key(&public, now).is_ok() } else { true };
        let public_data = match armor_public(&public) {
            Ok(a) => a,
            Err(e) => {
                r.errors.push(format!("Could not read a key ({e})"));
                continue;
            }
        };
        r.keys.push(ParsedKey {
            kind: Protocol::Pgp,
            has_private: private_data.is_some(),
            emails: emails_of(&ids),
            name: name_of(&ids),
            fingerprint: hex(public.fingerprint().as_bytes()).to_uppercase(),
            key_ids: key_ids(&public),
            not_before: Some(secs(public.primary_key.created_at()) * 1000),
            not_after: expires(&public).map(|e| e * 1000),
            can_sign,
            can_encrypt,
            public_data,
            private_data,
            info: serde_json::json!({ "algorithm": u8::from(public.primary_key.algorithm()).to_string(), "userIds": ids }),
        });
    }
    r
}

fn read_public(armored: &str) -> Option<SignedPublicKey> {
    SignedPublicKey::from_string(armored).ok().map(|(k, _)| k)
}

fn read_private(k: &StoredKey) -> Result<SignedSecretKey, String> {
    let a = k.private_data.as_deref().ok_or("no private key")?;
    SignedSecretKey::from_string(a).map(|(k, _)| k).map_err(err_text)
}

/// A detached, armored signature over exactly these bytes.
pub fn pgp_sign(data: &[u8], key: &StoredKey) -> Result<String, String> {
    let sk = read_private(key)?;
    let public = sk.to_public_key();
    let which = signing_key(&public, now_secs()).map_err(|_| "This key cannot sign".to_string())?;
    let rng = rand::thread_rng();
    let sig = match which {
        Some(i) => {
            let fp = public.public_subkeys[i].key.fingerprint();
            let sub = sk.secret_subkeys.iter().find(|s| s.key.fingerprint() == fp).ok_or("the signing subkey has no secret part")?;
            DetachedSignature::sign_binary_data(rng, &sub.key, &Password::empty(), HashAlgorithm::Sha256, data)
        }
        None => DetachedSignature::sign_binary_data(rng, &sk.primary_key, &Password::empty(), HashAlgorithm::Sha256, data),
    }
    .map_err(err_text)?;
    sig.to_armored_string(Default::default()).map_err(err_text)
}

/// Encrypted to every recipient, armored.
pub fn pgp_encrypt(data: &[u8], recipients: &[StoredKey]) -> Result<String, String> {
    let now = now_secs();
    let keys: Vec<SignedPublicKey> = recipients.iter().map(|r| read_public(&r.public_data).ok_or("a recipient's key cannot be read")).collect::<Result<_, _>>()?;
    let mut rng = rand::thread_rng();
    let v6 = keys.iter().any(|k| k.primary_key.version() == KeyVersion::V6);
    if v6 {
        let mut b = MessageBuilder::from_bytes("", data.to_vec()).seipd_v2(&mut rng, SymmetricKeyAlgorithm::AES256, pgp::crypto::aead::AeadAlgorithm::Ocb, pgp::crypto::aead::ChunkSize::default());
        for k in &keys {
            match encryption_key(k, now).map_err(|_| "a recipient's key cannot encrypt".to_string())? {
                Some(i) => b.encrypt_to_key(&mut rng, &k.public_subkeys[i].key).map_err(err_text)?,
                None => b.encrypt_to_key(&mut rng, &k.primary_key).map_err(err_text)?,
            };
        }
        return b.to_armored_string(&mut rng, Default::default()).map_err(err_text);
    }
    let mut b = MessageBuilder::from_bytes("", data.to_vec()).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    for k in &keys {
        match encryption_key(k, now).map_err(|_| "a recipient's key cannot encrypt".to_string())? {
            Some(i) => b.encrypt_to_key(&mut rng, &k.public_subkeys[i].key).map_err(err_text)?,
            None => b.encrypt_to_key(&mut rng, &k.primary_key).map_err(err_text)?,
        };
    }
    b.to_armored_string(&mut rng, Default::default()).map_err(err_text)
}

pub struct PgpDecrypted {
    pub data: Option<Vec<u8>>,
    pub info: EncryptionInfo,
    pub signature: Option<SignatureInfo>,
}

fn enc(status: EncryptionStatus, message: impl Into<String>) -> EncryptionInfo {
    EncryptionInfo { protocol: Protocol::Pgp, status, message: message.into(), authenticated: None }
}

/// The key a signature names (by key ID) among those you have, with the (sub)key that made it.
fn find_signer<'a>(sig: &Signature, known: &'a [(StoredKey, SignedPublicKey)]) -> (String, Option<&'a (StoredKey, SignedPublicKey)>) {
    let ids: Vec<String> = sig.issuer_key_id().iter().map(|i| hex(i.as_ref())).collect();
    let fp_ids: Vec<String> = sig.issuer_fingerprint().iter().map(|f| {
        let b = f.as_bytes();
        // v4: the key ID is the fingerprint's last 8 bytes; v6: its first 8
        if b.len() == 20 { hex(&b[12..]) } else { hex(&b[..8.min(b.len())]) }
    }).collect();
    let key_id = ids.first().or(fp_ids.first()).cloned().unwrap_or_default();
    let found = known.iter().find(|(s, _)| s.key_ids.contains(&key_id));
    (key_id, found)
}

/// The (sub)key a signature is checked with.
enum Vk<'a> {
    Primary(&'a PublicKey),
    Sub(&'a PublicSubkey),
}

/// Checks `sig` with the (sub)key of `k` it names: Ok, or the error and whether the key had expired.
fn check_with(sig: &Signature, k: &SignedPublicKey, key_id: &str, verify: impl Fn(Vk<'_>) -> pgp::errors::Result<()>) -> Result<(), (String, bool)> {
    let at = sig.created().map(secs).unwrap_or_else(now_secs);
    let sub = k.public_subkeys.iter().find(|s| hex(s.key.legacy_key_id().as_ref()) == key_id);
    let r = match sub {
        Some(s) => verify(Vk::Sub(&s.key)),
        None => verify(Vk::Primary(&k.primary_key)),
    };
    r.map_err(|_| (DIGEST.to_string(), false))?;
    // valid at the time it was made: the primary key, and the subkey that signed
    let expired = expires(k).is_some_and(|e| e <= at) || sub.is_some_and(|s| subkey_binding(k, s, at).is_none() && subkey_binding(k, s, secs(s.key.created_at())).is_some());
    if expired {
        return Err(("Primary key is expired".into(), true));
    }
    Ok(())
}

fn signer_of(k: &StoredKey) -> Signer {
    Signer { name: k.name.clone(), email: k.emails.first().cloned().unwrap_or_default(), fingerprint: k.fingerprint.clone(), emails: k.emails.clone() }
}

fn judge(sig: Option<&Signature>, checked: Option<Result<(), (String, bool)>>, known: &[(StoredKey, SignedPublicKey)], from: &str) -> SignatureInfo {
    let Some(s) = sig else { return SignatureInfo::new(Protocol::Pgp, SignatureStatus::Invalid, "The signature is empty.") };
    let (key_id, found) = find_signer(s, known);
    let result = match (found, checked) {
        (None, _) => Err((String::new(), false)),
        (Some(_), Some(r)) => r,
        (Some(_), None) => Err(("no data".into(), false)),
    };
    if let Err((e, expired)) = result {
        let Some((key, _)) = found else {
            return SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::UnknownKey,
                format!("Signed with a key you do not have ({}), so it cannot be checked. Import the sender's public key to check it.", key_id.to_uppercase()),
            );
        };
        let mut i = if expired {
            SignatureInfo::new(Protocol::Pgp, SignatureStatus::Expired, "The signature is correct, but the key had expired.")
        } else {
            SignatureInfo::new(Protocol::Pgp, SignatureStatus::Invalid, format!("The signature does not match the message ({e}). It may have been altered."))
        };
        i.signer = Some(signer_of(key));
        return i;
    }
    let (key, _) = found.expect("checked above");
    let mut i = if !key.emails.iter().any(|e| *e == from.to_lowercase()) {
        let who = if key.emails.is_empty() { "someone else".to_string() } else { key.emails.join(", ") };
        SignatureInfo::new(Protocol::Pgp, SignatureStatus::Mismatch, format!("The signature is correct, but the key belongs to {who}, not the sender ({from})."))
    } else {
        SignatureInfo::new(Protocol::Pgp, SignatureStatus::Valid, "The signature is correct and the key is in your key list.")
    };
    i.signer = Some(signer_of(key));
    i
}

fn parse_known(known: &[StoredKey]) -> Vec<(StoredKey, SignedPublicKey)> {
    known.iter().filter_map(|k| read_public(&k.public_data).map(|p| (k.clone(), p))).collect()
}

/// Decrypts with whichever of your private keys the message was encrypted to.
pub fn pgp_decrypt(armored: &str, mine: &[StoredKey], known: &[StoredKey], from: &str) -> PgpDecrypted {
    let fail = |status, m: String| PgpDecrypted { data: None, info: enc(status, m), signature: None };
    let msg = match Message::from_string(armored) {
        Ok((m, _)) => m,
        Err(e) => return fail(EncryptionStatus::Failed, format!("The encrypted part is damaged ({})", armor_error(armored, e))),
    };
    let ids: Vec<String> = match &msg {
        Message::Encrypted { esk, .. } => esk
            .iter()
            .filter_map(|e| match e {
                pgp::composed::Esk::PublicKeyEncryptedSessionKey(p) => p.id().ok().map(|i| hex(i.as_ref())),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let candidates: Vec<&StoredKey> = mine.iter().filter(|k| k.has_private && k.private_data.is_some() && k.key_ids.iter().any(|id| ids.contains(id))).collect();
    if candidates.is_empty() {
        return fail(EncryptionStatus::NoKey, "This message is encrypted for a key you do not have.".into());
    }
    let secrets: Vec<SignedSecretKey> = candidates.iter().filter_map(|k| read_private(k).ok()).collect();
    let empty = Password::empty();
    let r = (|| -> Result<(Vec<u8>, Option<SignatureInfo>), String> {
        let mut m = msg.decrypt_with_keys(secrets.iter().map(|_| &empty).collect(), secrets.iter().collect()).map_err(err_text)?;
        while m.is_compressed() {
            m = m.decompress().map_err(err_text)?;
        }
        let data = m.as_data_vec().map_err(err_text)?;
        let mut signature = None;
        if let Message::Signed { reader, .. } = &m
            && reader.num_signatures() > 0
        {
            let known = parse_known(known);
            let sig = reader.signature(0);
            let checked = sig.map(|s| {
                let (key_id, found) = find_signer(s, &known);
                match found {
                    Some((_, k)) => check_with(s, k, &key_id, |vk| match vk {
                        Vk::Primary(p) => m.verify(p).map(|_| ()),
                        Vk::Sub(p) => m.verify(p).map(|_| ()),
                    }),
                    None => Err((String::new(), false)),
                }
            });
            signature = Some(judge(sig, checked, &known, from));
        }
        Ok((data, signature))
    })();
    match r {
        Ok((data, signature)) => PgpDecrypted { data: Some(data), info: enc(EncryptionStatus::Decrypted, "Decrypted with your key."), signature },
        Err(e) => fail(EncryptionStatus::Failed, format!("Could not be decrypted ({e})")),
    }
}

/// Checks a detached signature over `signed`.
pub fn pgp_verify(signed: &[u8], armored_signature: &str, known: &[StoredKey], from: &str) -> SignatureInfo {
    let sig = match DetachedSignature::from_string(armored_signature) {
        Ok((s, _)) => s,
        Err(e) => {
            return SignatureInfo::new(Protocol::Pgp, SignatureStatus::Invalid, format!("The signature could not be read ({})", armor_error(armored_signature, e)));
        }
    };
    let known = parse_known(known);
    let s = &sig.signature;
    let (key_id, found) = find_signer(s, &known);
    let checked = found.map(|(_, k)| check_with(s, k, &key_id, |vk| match vk {
        Vk::Primary(p) => s.verify(p, signed),
        Vk::Sub(p) => s.verify(p, signed),
    }));
    judge(Some(s), checked, &known, from)
}
