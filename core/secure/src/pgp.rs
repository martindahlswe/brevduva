//! OpenPGP (NCMail's secure/pgp.ts, which uses openpgp.js), on rPGP. rPGP leaves the judging of keys to its user, so
//! what openpgp.js decides on its own is decided here the same way: a key's expiry comes from its primary user's
//! self-signature, a subkey counts while its newest binding signature holds and it isn't expired or revoked, and the
//! key used for encrypting or signing is the newest subkey fit for it, else the primary key.

use std::io::{Cursor, Read};

use pgp::composed::{
    Deserializable, DetachedSignature, Message, MessageBuilder, PublicOrSecret, SignedPublicKey, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::{PublicKey, PublicSubkey};
use pgp::packet::{Signature, SignatureType};
use pgp::types::{KeyDetails, KeyVersion, Password, Tag};

use crate::types::{
    EncryptionInfo, EncryptionStatus, ParseResult, ParsedKey, Protocol, SignatureInfo, SignatureStatus, Signer,
    StoredKey, emails_in,
};

fn now_secs() -> i64 {
    brevduva_time::Timestamp::now().as_second()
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
const NOT_OPENPGP: &str =
    "Error during parsing. This message / key probably does not conform to a valid OpenPGP format.";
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
        && let Some(d) = s.key_expiration_time().and_then(|d| d.as_secs())
    {
        let t = created + i64::from(d);
        at = Some(at.map_or(t, |a| a.min(t)));
    }
    at
}

fn revoked(k: &SignedPublicKey) -> bool {
    k.details.revocation_signatures.iter().any(|s| s.verify_key(&k.primary_key).is_ok())
}

/// A revocation that leaves a signature made at `at` standing: a "soft" one (the key was superseded or retired) made
/// after it. Any other (compromised, or no reason given) voids every signature (RFC 9580 §5.2.3.31).
fn spares(rev: &Signature, at: i64) -> bool {
    use pgp::packet::RevocationCode;
    matches!(rev.revocation_reason_code(), Some(RevocationCode::KeySuperseded | RevocationCode::KeyRetired))
        && rev.created().map(secs).is_some_and(|r| r > at)
}

/// The key, or the subkey that signed, was revoked by its owner in a way that voids a signature made at `at`.
fn revoked_for(k: &SignedPublicKey, sub: Option<&pgp::composed::SignedPublicSubKey>, at: i64) -> bool {
    let primary =
        k.details.revocation_signatures.iter().any(|s| s.verify_key(&k.primary_key).is_ok() && !spares(s, at));
    let subkey = sub.is_some_and(|sub| {
        sub.signatures.iter().any(|s| {
            s.typ() == Some(SignatureType::SubkeyRevocation)
                && s.verify_subkey_binding(&k.primary_key, &sub.key).is_ok()
                && !spares(s, at)
        })
    });
    primary || subkey
}

/// Said of a signature by a revoked key, in place of the reason.
const REVOKED: &str = "revoked";
/// Said of a signature by a subkey the key never bound (or bound without its own consent).
const UNBOUND: &str = "the signing key is not part of the sender's key";
/// Said of a signature by a (sub)key that is not meant to sign.
const NOT_FOR_SIGNING: &str = "the key that made it is not meant for signing";

/// The primary key is valid at `at` (seconds): self-certified, not revoked, not expired, not made later.
fn primary_valid(k: &SignedPublicKey, at: i64) -> bool {
    primary_self_sig(k).is_some()
        && !revoked(k)
        && expires(k).is_none_or(|e| e > at)
        && secs(k.primary_key.created_at()) <= at
}

/// A subkey's newest binding signature, if it holds and the subkey isn't revoked or expired at `at`.
fn subkey_binding<'a>(
    k: &SignedPublicKey,
    sub: &'a pgp::composed::SignedPublicSubKey,
    at: i64,
) -> Option<&'a Signature> {
    let mut best: Option<&Signature> = None;
    for s in &sub.signatures {
        if s.typ() == Some(SignatureType::SubkeyRevocation) && s.verify_subkey_binding(&k.primary_key, &sub.key).is_ok()
        {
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
    if let Some(d) = b.key_expiration_time().and_then(|d| d.as_secs())
        && created + i64::from(d) <= at
    {
        return None;
    }
    Some(b)
}

fn flags_allow(sig: Option<&Signature>, encrypt: bool) -> bool {
    let Some(sig) = sig else { return true };
    let f = sig.key_flags();
    let none = !(f.certify()
        || f.sign()
        || f.encrypt_comms()
        || f.encrypt_storage()
        || f.authentication()
        || f.shared()
        || f.group());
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
    std::iter::once(hex(k.primary_key.legacy_key_id().as_ref()))
        .chain(k.public_subkeys.iter().map(|s| hex(s.key.legacy_key_id().as_ref())))
        .collect()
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
        let end_marker = ["-----END PGP PUBLIC KEY BLOCK-----", "-----END PGP PRIVATE KEY BLOCK-----"]
            .iter()
            .find(|m| tail.starts_with(*m));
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
            let (it, _) = PublicOrSecret::from_armor_many(Cursor::new(b.as_bytes().to_vec()))
                .map_err(|_| NOT_OPENPGP.to_string())?;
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
    k.primary_key.secret_params().is_encrypted()
        || k.secret_subkeys.iter().any(|s| s.key.secret_params().is_encrypted())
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
        // a revoked key is kept aside: it can't be added, but it marks a copy you have as revoked (RFC 9580 §5.2.1)
        let is_revoked = revoked(&public);
        if is_revoked {
            r.errors.push(format!("The key for {who} has been revoked"));
        }
        let can_encrypt = !is_revoked && encryption_key(&public, now).is_ok();
        let can_sign = !is_revoked && if private_data.is_some() { signing_key(&public, now).is_ok() } else { true };
        let public_data = match armor_public(&public) {
            Ok(a) => a,
            Err(e) => {
                r.errors.push(format!("Could not read a key ({e})"));
                continue;
            }
        };
        let into = if is_revoked { &mut r.revoked } else { &mut r.keys };
        into.push(ParsedKey {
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
            info: if is_revoked {
                serde_json::json!({ "algorithm": u8::from(public.primary_key.algorithm()).to_string(), "userIds": ids, "revoked": true })
            } else {
                serde_json::json!({ "algorithm": u8::from(public.primary_key.algorithm()).to_string(), "userIds": ids })
            },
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
    let mut rng = rand::rng();
    let sig = match which {
        Some(i) => {
            let fp = public.public_subkeys[i].key.fingerprint();
            let sub = sk
                .secret_subkeys
                .iter()
                .find(|s| s.key.fingerprint() == fp)
                .ok_or("the signing subkey has no secret part")?;
            DetachedSignature::sign_binary_data(&mut rng, &sub.key, &Password::empty(), HashAlgorithm::Sha256, data)
        }
        None => DetachedSignature::sign_binary_data(
            &mut rng,
            &sk.primary_key,
            &Password::empty(),
            HashAlgorithm::Sha256,
            data,
        ),
    }
    .map_err(err_text)?;
    sig.to_armored_string(Default::default()).map_err(err_text)
}

/// Encrypted to every recipient, armored.
pub fn pgp_encrypt(data: &[u8], recipients: &[StoredKey]) -> Result<String, String> {
    let now = now_secs();
    let keys: Vec<SignedPublicKey> = recipients
        .iter()
        .map(|r| read_public(&r.public_data).ok_or("a recipient's key cannot be read"))
        .collect::<Result<_, _>>()?;
    let mut rng = rand::rng();
    // SEIPDv2 only when every recipient reads it (RFC 9580 §5.13.2, §5.2.3.32): a v6 key always does, a v4 key when
    // its Features say so. GnuPG doesn't, so one such recipient means SEIPDv1, which v6 keys take too.
    let v2 = keys.iter().all(|k| {
        k.primary_key.version() == KeyVersion::V6
            || primary_self_sig(k).and_then(|s| s.features()).is_some_and(|f| f.seipd_v2())
    });
    if v2 {
        let mut b = MessageBuilder::from_bytes("", data.to_vec()).seipd_v2(
            &mut rng,
            SymmetricKeyAlgorithm::AES256,
            pgp::crypto::aead::AeadAlgorithm::Ocb,
            pgp::crypto::aead::ChunkSize::default(),
        );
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

type Known = (StoredKey, SignedPublicKey);
/// How checking a signature with one key went: the failure and whether the key had expired.
type Checked = Result<(), (String, bool)>;

/// The keys a signature names (by key ID) among those you have: your own first, then ones you imported, made or got
/// from their provider, then ones that only came with mail. A 64-bit key ID isn't unique (a key can be made to have
/// anyone's), so every key with it is a candidate.
fn find_signers<'a>(sig: &Signature, known: &'a [Known]) -> (String, Vec<&'a Known>) {
    let ids: Vec<String> = sig.issuer_key_id().iter().map(|i| hex(i.as_ref())).collect();
    let fp_ids: Vec<String> = sig
        .issuer_fingerprint()
        .iter()
        .map(|f| {
            let b = f.as_bytes();
            // v4: the key ID is the fingerprint's last 8 bytes; v6: its first 8
            if b.len() == 20 { hex(&b[12..]) } else { hex(&b[..8.min(b.len())]) }
        })
        .collect();
    let key_id = ids.first().or(fp_ids.first()).cloned().unwrap_or_default();
    let mut found: Vec<&Known> = known.iter().filter(|(s, _)| s.key_ids.contains(&key_id)).collect();
    found.sort_by_key(|(s, _)| (!s.has_private, s.from_mail_only()));
    (key_id, found)
}

/// Checks `sig` with each candidate in turn: the first key it verifies with, else the first whose signature was right
/// but that can't vouch (expired, revoked, not bound), else the first candidate with its failure. A key that merely
/// shares the ID never turns a good signature into a bad one.
fn check_signers<'a>(
    sig: &Signature,
    candidates: &[&'a Known],
    key_id: &str,
    verify: impl Fn(Vk<'_>) -> pgp::errors::Result<()>,
) -> Option<(&'a Known, Checked)> {
    let mut tried: Vec<(&Known, Checked)> = Vec::new();
    for k in candidates {
        let r = check_with(sig, &k.1, key_id, &verify);
        if r.is_ok() {
            return Some((k, r));
        }
        tried.push((k, r));
    }
    let best = tried.iter().position(|(_, r)| r.as_ref().is_err_and(|(e, _)| e != DIGEST)).unwrap_or(0);
    (!tried.is_empty()).then(|| tried.swap_remove(best))
}

/// The (sub)key a signature is checked with.
enum Vk<'a> {
    Primary(&'a PublicKey),
    Sub(&'a PublicSubkey),
}

/// Checks `sig` with the (sub)key of `k` it names: Ok, or the error and whether the key had expired.
fn check_with(
    sig: &Signature,
    k: &SignedPublicKey,
    key_id: &str,
    verify: &impl Fn(Vk<'_>) -> pgp::errors::Result<()>,
) -> Result<(), (String, bool)> {
    let at = sig.created().map(secs).unwrap_or_else(now_secs);
    let sub = k.public_subkeys.iter().find(|s| hex(s.key.legacy_key_id().as_ref()) == key_id);
    let r = match sub {
        Some(s) => verify(Vk::Sub(&s.key)),
        None => verify(Vk::Primary(&k.primary_key)),
    };
    r.map_err(|_| (DIGEST.to_string(), false))?;
    if revoked_for(k, sub, at) {
        return Err((REVOKED.into(), true));
    }
    // valid at the time it was made: the primary key, and the subkey that signed
    let expired = expires(k).is_some_and(|e| e <= at)
        || sub.is_some_and(|s| {
            subkey_binding(k, s, at).is_none() && subkey_binding(k, s, secs(s.key.created_at())).is_some()
        });
    if expired {
        return Err(("Primary key is expired".into(), true));
    }
    match sub {
        // a subkey speaks for the key only when the key bound it, for signing, and it agreed to that with a
        // signature of its own (the back-signature, RFC 9580 §5.2.1, §10.1.5): anyone can attach a subkey to a copy
        Some(s) => {
            let Some(b) = subkey_binding(k, s, at) else { return Err((UNBOUND.into(), false)) };
            if !flags_allow(Some(b), false) {
                return Err((NOT_FOR_SIGNING.into(), false));
            }
            let back = b.embedded_signature().is_some_and(|e| {
                e.typ() == Some(SignatureType::KeyBinding)
                    && e.verify_primary_key_binding(&s.key, &k.primary_key).is_ok()
            });
            if !back {
                return Err((UNBOUND.into(), false));
            }
        }
        None => {
            if primary_self_sig(k).is_none() || secs(k.primary_key.created_at()) > at {
                return Err((UNBOUND.into(), false));
            }
            if !flags_allow(primary_self_sig(k), false) {
                return Err((NOT_FOR_SIGNING.into(), false));
            }
        }
    }
    Ok(())
}

fn signer_of(k: &StoredKey) -> Signer {
    Signer {
        name: k.name.clone(),
        email: k.emails.first().cloned().unwrap_or_default(),
        fingerprint: k.fingerprint.clone(),
        emails: k.emails.clone(),
    }
}

/// What a signature says: `checked` is the key it was judged by and how that went (None: no key has its ID).
fn judge(sig: Option<&Signature>, checked: Option<(&Known, Checked)>, known: &[Known], from: &str) -> SignatureInfo {
    let Some(s) = sig else {
        return SignatureInfo::new(Protocol::Pgp, SignatureStatus::Invalid, "The signature is empty.");
    };
    let (key_id, _) = find_signers(s, known);
    let found = checked.as_ref().map(|(k, _)| *k);
    let result = match checked {
        None => Err((String::new(), false)),
        Some((_, r)) => r,
    };
    if let Err((e, expired)) = result {
        let Some((key, _)) = found else {
            return SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::UnknownKey,
                format!(
                    "Signed with a key you do not have ({}), so it cannot be checked. Import the sender's public key to check it.",
                    key_id.to_uppercase()
                ),
            );
        };
        let mut i = if expired && e == REVOKED {
            SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::Expired,
                "The signature is correct, but its owner has revoked the key, so it no longer vouches for anything.",
            )
        } else if expired {
            SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::Expired,
                "The signature is correct, but the key had expired.",
            )
        } else if e == UNBOUND || e == NOT_FOR_SIGNING {
            SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::Invalid,
                format!("The signature cannot be trusted: {e}."),
            )
        } else {
            SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::Invalid,
                format!("The signature does not match the message ({e}). It may have been altered."),
            )
        };
        i.signer = Some(signer_of(key));
        return i;
    }
    let (key, _) = found.expect("checked above");
    let sender = from.to_lowercase();
    // a key you imported, made or got from their provider, for this sender: only such a key vouches for them
    let vouched = |k: &StoredKey| !k.from_mail_only() && k.emails.contains(&sender);
    let mut i = if !key.emails.contains(&sender) {
        let who = if key.emails.is_empty() { "someone else".to_string() } else { key.emails.join(", ") };
        SignatureInfo::new(
            Protocol::Pgp,
            SignatureStatus::Mismatch,
            format!("The signature is correct, but the key belongs to {who}, not the sender ({from})."),
        )
    } else if !vouched(key) && known.iter().any(|(k, _)| vouched(k)) {
        // anyone can put a key in a mail header with any address: yours for the sender wins
        SignatureInfo::new(
            Protocol::Pgp,
            SignatureStatus::Mismatch,
            format!(
                "The signature is correct, but it was made with a key that came with a message, not the key you have for {from}."
            ),
        )
    } else if key.from_mail_only() {
        SignatureInfo::new(
            Protocol::Pgp,
            SignatureStatus::Untrusted,
            "The signature is correct, but the key only came with the sender's mail, so nothing shows it is theirs. Import their key to check their signatures.",
        )
    } else {
        SignatureInfo::new(
            Protocol::Pgp,
            SignatureStatus::Valid,
            "The signature is correct and the key is in your key list.",
        )
    };
    i.signer = Some(signer_of(key));
    i
}

fn parse_known(known: &[StoredKey]) -> Vec<(StoredKey, SignedPublicKey)> {
    known.iter().filter_map(|k| read_public(&k.public_data).map(|p| (k.clone(), p))).collect()
}

/// The most bytes a decrypted message may unpack to. A message can be compressed, and a few KB of compressed zeros
/// can unpack to gigabytes, which would use up the computer's memory and crash the app (a "decompression bomb").
/// Messages bigger than 100 MB aren't opened at all (BREVDUVA_MAX_MESSAGE_MB in core/src/reading.rs), and real mail
/// compresses by a few times at most, so 256 MB is far more than any real message needs.
const MAX_DECRYPTED_BYTES: u64 = 256 * 1024 * 1024;

/// How many compression layers (compressed data inside compressed data) a message may have. Mail programs compress
/// once; more layers only serve to multiply a bomb or to stack up readers. 2 leaves room for an odd sender.
const MAX_COMPRESSION_LAYERS: usize = 2;

/// Takes off the compression and reads the contents of a decrypted message: at most `max_bytes` bytes (the app uses
/// MAX_DECRYPTED_BYTES, tests a smaller number) and MAX_COMPRESSION_LAYERS layers. The message is handed back, read to
/// the end, so its signature can be checked.
fn unpack(mut m: Message<'_>, max_bytes: u64) -> Result<(Message<'_>, Vec<u8>), String> {
    let mut layers = 0;
    while m.is_compressed() {
        layers += 1;
        if layers > MAX_COMPRESSION_LAYERS {
            return Err(format!("it is compressed more than {MAX_COMPRESSION_LAYERS} times"));
        }
        m = m.decompress().map_err(err_text)?;
    }
    // read at most one byte more than allowed: getting that byte means the message is too big
    let mut data = Vec::new();
    (&mut m).take(max_bytes + 1).read_to_end(&mut data).map_err(err_text)?;
    if data.len() as u64 > max_bytes {
        return Err(format!("it unpacks to more than {} MB", max_bytes / 1024 / 1024));
    }
    Ok((m, data))
}

/// Decrypts with whichever of your private keys the message was encrypted to.
pub fn pgp_decrypt(armored: &str, mine: &[StoredKey], known: &[StoredKey], from: &str) -> PgpDecrypted {
    decrypt_limited(armored, mine, known, from, MAX_DECRYPTED_BYTES)
}

/// `pgp_decrypt`, refusing a message that unpacks to more than `max_bytes`.
fn decrypt_limited(armored: &str, mine: &[StoredKey], known: &[StoredKey], from: &str, max_bytes: u64) -> PgpDecrypted {
    let fail = |status, m: String| PgpDecrypted { data: None, info: enc(status, m), signature: None };
    let msg = match Message::from_string(armored) {
        Ok((m, _)) => m,
        Err(e) => {
            return fail(
                EncryptionStatus::Failed,
                format!("The encrypted part is damaged ({})", armor_error(armored, e)),
            );
        }
    };
    // every private key is offered: rPGP matches them to the recipients itself, by key ID (v3), by fingerprint (v6,
    // RFC 9580 §5.1.2), or any for a hidden recipient (§5.1.1)
    let secrets: Vec<SignedSecretKey> = mine
        .iter()
        .filter(|k| k.has_private && k.private_data.is_some())
        .filter_map(|k| read_private(k).ok())
        .collect();
    if secrets.is_empty() {
        return fail(EncryptionStatus::NoKey, "This message is encrypted for a key you do not have.".into());
    }
    let empty = Password::empty();
    // GnuPG 2.3+ encrypts with its own OCB packet (type 20) to keys that ask for it; the malleable SED of old stays out
    let ring = pgp::composed::TheRing {
        secret_keys: secrets.iter().collect(),
        key_passwords: secrets.iter().map(|_| &empty).collect(),
        decrypt_options: pgp::composed::DecryptionOptions::new().enable_gnupg_aead(),
        ..Default::default()
    };
    let opened = match msg.decrypt_the_ring(ring, true) {
        Ok((m, _)) => m,
        Err(pgp::errors::Error::MissingKey) => {
            return fail(EncryptionStatus::NoKey, "This message is encrypted for a key you do not have.".into());
        }
        Err(e) => return fail(EncryptionStatus::Failed, format!("Could not be decrypted ({})", err_text(e))),
    };
    let r = (|| -> Result<(Vec<u8>, Option<SignatureInfo>), String> {
        let (m, data) = unpack(opened, max_bytes)?;
        let mut signature = None;
        if let Message::Signed { reader, .. } = &m
            && reader.num_signatures().is_ok_and(|n| n > 0)
        {
            let known = parse_known(known);
            let sig = reader.signature(0).ok().flatten();
            let checked = sig.and_then(|s| {
                let (key_id, found) = find_signers(s, &known);
                check_signers(s, &found, &key_id, |vk| match vk {
                    Vk::Primary(p) => m.verify(p).map(|_| ()),
                    Vk::Sub(p) => m.verify(p).map(|_| ()),
                })
            });
            signature = Some(judge(sig, checked, &known, from));
        }
        Ok((data, signature))
    })();
    match r {
        Ok((data, signature)) => PgpDecrypted {
            data: Some(data),
            info: enc(EncryptionStatus::Decrypted, "Decrypted with your key."),
            signature,
        },
        Err(e) => fail(EncryptionStatus::Failed, format!("Could not be decrypted ({e})")),
    }
}

/// Checks a detached signature over `signed`.
pub fn pgp_verify(signed: &[u8], armored_signature: &str, known: &[StoredKey], from: &str) -> SignatureInfo {
    let sig = match DetachedSignature::from_string(armored_signature) {
        Ok((s, _)) => s,
        Err(e) => {
            return SignatureInfo::new(
                Protocol::Pgp,
                SignatureStatus::Invalid,
                format!("The signature could not be read ({})", armor_error(armored_signature, e)),
            );
        }
    };
    let known = parse_known(known);
    let s = &sig.signature;
    let (key_id, found) = find_signers(s, &known);
    let checked = check_signers(s, &found, &key_id, |vk| match vk {
        Vk::Primary(p) => s.verify(p, signed),
        Vk::Sub(p) => s.verify(p, signed),
    });
    judge(Some(s), checked, &known, from)
}

/// A key made here: as stored (unlocked; the app seals it), and the backup file (armored, locked with the passphrase).
pub struct Generated {
    pub key: ParsedKey,
    pub backup: String,
}

/// Makes an OpenPGP key for these addresses: an Ed25519 primary key that certifies and signs, and a Curve25519 subkey
/// that encrypts (v4, the kind every OpenPGP program reads). It doesn't expire. `passphrase` locks the backup copy.
pub fn pgp_generate(name: &str, emails: &[String], passphrase: &str) -> Result<Generated, String> {
    use pgp::composed::{EncryptionCaps, KeyType, SecretKeyParamsBuilder, SubkeyParamsBuilder};
    use pgp::crypto::ecc_curve::ECCCurve;
    use pgp::crypto::hash::HashAlgorithm as H;
    use pgp::crypto::sym::SymmetricKeyAlgorithm as S;
    if emails.is_empty() {
        return Err("A key needs at least one address".into());
    }
    if passphrase.chars().count() < 8 {
        return Err("Choose a passphrase of at least 8 characters".into());
    }
    let clean =
        |s: &str| s.chars().filter(|c| !c.is_control() && !"<>".contains(*c)).collect::<String>().trim().to_string();
    let name = clean(name);
    let uid = |e: &str| if name.is_empty() { format!("<{e}>") } else { format!("{name} <{e}>") };
    let mut enc = SubkeyParamsBuilder::default();
    enc.key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy)).can_encrypt(EncryptionCaps::All);
    let mut p = SecretKeyParamsBuilder::default();
    p.key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id(uid(&emails[0]))
        .user_ids(emails[1..].iter().map(|e| uid(e)).collect())
        .preferred_symmetric_algorithms([S::AES256, S::AES128].into_iter().collect())
        .preferred_hash_algorithms([H::Sha256, H::Sha512].into_iter().collect())
        .subkeys(vec![enc.build().map_err(err_text)?]);
    let params = p.build().map_err(err_text)?;
    let mut rng = rand::rng();
    let secret = params.generate(&mut rng).map_err(err_text)?;
    let plain = secret.to_armored_string(Default::default()).map_err(err_text)?;
    let mut locked = secret;
    let pw = Password::from(passphrase);
    locked.primary_key.set_password(&mut rng, &pw).map_err(err_text)?;
    for s in &mut locked.secret_subkeys {
        s.key.set_password(&mut rng, &pw).map_err(err_text)?;
    }
    let backup = locked.to_armored_string(Default::default()).map_err(err_text)?;
    let r = parse_pgp(plain.as_bytes(), None);
    let key = r.keys.into_iter().next().ok_or_else(|| r.errors.join("; "))?;
    Ok(Generated { key, backup })
}

/// The smallest form of a public key for an Autocrypt header (binary): the primary key, the user IDs for `addr` (or the
/// first one when none name it), and the subkeys that sign and encrypt now.
pub fn autocrypt_keydata(public_armored: &str, addr: &str) -> Result<Vec<u8>, String> {
    use pgp::ser::Serialize;
    let k = read_public(public_armored).ok_or("the key cannot be read")?;
    let now = now_secs();
    let addr = addr.trim().to_lowercase();
    let mut users: Vec<_> = k
        .details
        .users
        .iter()
        .filter(|u| String::from_utf8_lossy(u.id.id()).to_lowercase().contains(&addr))
        .cloned()
        .collect();
    if users.is_empty() {
        users.extend(k.details.users.first().cloned());
    }
    let keep: Vec<usize> =
        [encryption_key(&k, now).ok().flatten(), signing_key(&k, now).ok().flatten()].into_iter().flatten().collect();
    let small = SignedPublicKey {
        primary_key: k.primary_key.clone(),
        details: pgp::composed::SignedKeyDetails {
            revocation_signatures: k.details.revocation_signatures.clone(),
            direct_signatures: k.details.direct_signatures.clone(),
            users,
            user_attributes: Vec::new(),
        },
        public_subkeys: k
            .public_subkeys
            .iter()
            .enumerate()
            .filter(|(i, _)| keep.contains(i))
            .map(|(_, s)| s.clone())
            .collect(),
    };
    small.to_bytes().map_err(err_text)
}

/// The public key in `data` (armored or binary, maybe several) that can encrypt and, with `named`, has a user ID for
/// `addr`: what a Web Key Directory (named) or an Autocrypt header (the header says whose it is) gives. Only `addr` is
/// kept as its address.
pub fn public_key_for(data: &[u8], addr: &str, named: bool) -> Option<ParsedKey> {
    found_keys(data, addr, named).0
}

/// `public_key_for`, and the keys in `data` their owners revoked. A revocation is signed by the key itself, so it
/// counts wherever it came from: it marks a copy kept here as revoked (RFC 9580 §5.2.1).
pub fn found_keys(data: &[u8], addr: &str, named: bool) -> (Option<ParsedKey>, Vec<ParsedKey>) {
    let addr = addr.trim().to_lowercase();
    let r = parse_pgp(data, None);
    let k = r.keys.into_iter().find(|k| !k.has_private && k.can_encrypt && (!named || k.emails.contains(&addr))).map(
        |mut k| {
            k.emails = vec![addr];
            k
        },
    );
    (k, r.revoked.into_iter().filter(|k| !k.has_private).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(k: &ParsedKey) -> StoredKey {
        k.stored("x")
    }

    /// A v6 key (RFC 9580: Ed25519, with an X25519 subkey), unprotected.
    fn v6_key(email: &str) -> StoredKey {
        use pgp::composed::{EncryptionCaps, KeyType, SecretKeyParamsBuilder, SubkeyParamsBuilder};
        let sub = SubkeyParamsBuilder::default()
            .version(KeyVersion::V6)
            .key_type(KeyType::X25519)
            .can_encrypt(EncryptionCaps::All)
            .build()
            .unwrap();
        let p = SecretKeyParamsBuilder::default()
            .version(KeyVersion::V6)
            .key_type(KeyType::Ed25519)
            .can_certify(true)
            .can_sign(true)
            .primary_user_id(format!("<{email}>"))
            .subkey(sub)
            .build()
            .unwrap();
        let k = p.generate(&mut rand::rng()).unwrap();
        stored(&parse_pgp(k.to_armored_string(Default::default()).unwrap().as_bytes(), None).keys.remove(0))
    }

    /// Whether a message's session key went in v6 PKESKs (and so SEIPDv2, RFC 9580 §5.13.2).
    fn uses_v2(armored: &str) -> bool {
        let (m, _) = Message::from_string(armored).unwrap();
        let Message::Encrypted { esk, .. } = &m else { panic!("not encrypted") };
        esk.iter().all(|e| matches!(e, pgp::composed::Esk::PublicKeyEncryptedSessionKey(p) if p.version() == pgp::types::PkeskVersion::V6))
    }

    /// v6 keys open what is sent to them (by fingerprint, RFC 9580 §5.1.2); with a v4 key that doesn't take SEIPDv2
    /// (GnuPG's, or one made here) among the recipients, the message is SEIPDv1 and both can read it.
    #[test]
    fn v6_keys_and_mixed_recipients() {
        let nova = v6_key("nova@example.org");
        let old = stored(&pgp_generate("Old", &["old@example.org".into()], "a long passphrase").unwrap().key);
        let sealed = pgp_encrypt(b"to nova", std::slice::from_ref(&nova)).unwrap();
        assert!(uses_v2(&sealed));
        assert_eq!(pgp_decrypt(&sealed, std::slice::from_ref(&nova), &[], "").data.as_deref(), Some(&b"to nova"[..]));
        let sealed = pgp_encrypt(b"to both", &[nova.clone(), old.clone()]).unwrap();
        assert!(!uses_v2(&sealed));
        for k in [&nova, &old] {
            assert_eq!(pgp_decrypt(&sealed, std::slice::from_ref(k), &[], "").data.as_deref(), Some(&b"to both"[..]));
        }
        // with several keys of your own, the right one is found; with none of them it says so
        assert_eq!(
            pgp_decrypt(&sealed, &[v6_key("x@example.org"), old.clone()], &[], "").data.as_deref(),
            Some(&b"to both"[..])
        );
        assert_eq!(pgp_decrypt(&sealed, &[v6_key("x@example.org")], &[], "").info.status, EncryptionStatus::NoKey);
    }

    /// The key with a revocation signature by its owner, made at `at`, armored (public).
    fn revoked_copy(k: &StoredKey, code: pgp::packet::RevocationCode, at: i64) -> String {
        use pgp::packet::{SignatureConfig, Subpacket, SubpacketData};
        let sk = read_private(k).unwrap();
        let mut public = sk.to_public_key();
        let mut cfg =
            SignatureConfig::v4(SignatureType::KeyRevocation, sk.primary_key.algorithm(), HashAlgorithm::Sha256);
        cfg.hashed_subpackets = vec![
            Subpacket::regular(SubpacketData::SignatureCreationTime(pgp::types::Timestamp::from_secs(at as u32)))
                .unwrap(),
            Subpacket::regular(SubpacketData::IssuerFingerprint(sk.primary_key.fingerprint())).unwrap(),
            Subpacket::regular(SubpacketData::RevocationReason(code, "test".into())).unwrap(),
        ];
        let sig = cfg.sign_key(&sk.primary_key, &Password::empty(), &public.primary_key).unwrap();
        public.details.revocation_signatures.push(sig);
        public.to_armored_string(Default::default()).unwrap()
    }

    /// A revoked key is kept aside, can't sign or encrypt, and its signatures no longer count, except, for a key
    /// superseded or retired, those made before (RFC 9580 §5.2.3.31).
    #[test]
    fn revoked_keys_no_longer_vouch() {
        use pgp::packet::RevocationCode;
        let me = stored(&pgp_generate("Rev", &["rev@example.org".into()], "a long passphrase").unwrap().key);
        let sig = pgp_sign(b"signed", &me).unwrap();
        assert_eq!(
            pgp_verify(b"signed", &sig, std::slice::from_ref(&me), "rev@example.org").status,
            SignatureStatus::Valid
        );
        let later = now_secs() + 60;
        let r = parse_pgp(revoked_copy(&me, RevocationCode::KeyCompromised, later).as_bytes(), None);
        assert!(r.keys.is_empty() && r.errors.iter().any(|e| e.contains("revoked")));
        let k = &r.revoked[0];
        assert!(!k.can_sign && !k.can_encrypt && k.info["revoked"] == true && k.fingerprint == me.fingerprint);
        let copy = |armored: String| StoredKey { public_data: armored, ..me.clone() };
        let v = pgp_verify(b"signed", &sig, &[copy(k.public_data.clone())], "rev@example.org");
        assert_eq!(v.status, SignatureStatus::Expired);
        assert!(v.message.contains("revoked"), "{}", v.message);
        // superseded after the signature was made: it still stands; before it: not
        let v = pgp_verify(
            b"signed",
            &sig,
            &[copy(revoked_copy(&me, RevocationCode::KeySuperseded, later))],
            "rev@example.org",
        );
        assert_eq!(v.status, SignatureStatus::Valid);
        let v = pgp_verify(
            b"signed",
            &sig,
            &[copy(revoked_copy(&me, RevocationCode::KeySuperseded, now_secs() - 3600))],
            "rev@example.org",
        );
        assert_eq!(v.status, SignatureStatus::Expired);
    }

    /// A key whose primary key only certifies, with a subkey that signs (bound, with its back-signature).
    fn subkey_signer(email: &str) -> StoredKey {
        use pgp::composed::{KeyType, SecretKeyParamsBuilder, SubkeyParamsBuilder};
        let sub = SubkeyParamsBuilder::default().key_type(KeyType::Ed25519Legacy).can_sign(true).build().unwrap();
        let p = SecretKeyParamsBuilder::default()
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(false)
            .primary_user_id(format!("<{email}>"))
            .subkey(sub)
            .build()
            .unwrap();
        let k = p.generate(&mut rand::rng()).unwrap();
        stored(&parse_pgp(k.to_armored_string(Default::default()).unwrap().as_bytes(), None).keys.remove(0))
    }

    /// A signature by a subkey counts only when the key bound that subkey, for signing, and the subkey signed back:
    /// a subkey attached to a copy of someone's key, or bound only to encrypt, doesn't speak for its owner.
    #[test]
    fn only_bound_signing_subkeys_vouch() {
        use pgp::packet::KeyFlags;
        let me = subkey_signer("sub@example.org");
        let sig = pgp_sign(b"signed", &me).unwrap();
        let sk = read_private(&me).unwrap();
        let public = sk.to_public_key();
        let copy = |p: &SignedPublicKey| StoredKey {
            public_data: p.to_armored_string(Default::default()).unwrap(),
            ..me.clone()
        };
        let check = |p: &SignedPublicKey| pgp_verify(b"signed", &sig, &[copy(p)], "sub@example.org");
        assert_eq!(check(&public).status, SignatureStatus::Valid, "{}", check(&public).message);
        let back = public.public_subkeys[0].signatures[0].embedded_signature().cloned().expect("a back-signature");
        let rebind = |flags: KeyFlags, embedded: Option<Signature>| {
            let mut p = public.clone();
            let b = p.public_subkeys[0]
                .key
                .sign(&mut rand::rng(), &sk.primary_key, &p.primary_key, &Password::empty(), flags, embedded)
                .unwrap();
            p.public_subkeys[0].signatures = vec![b];
            p
        };
        let mut sign = KeyFlags::default();
        sign.set_sign(true);
        let mut encrypt = KeyFlags::default();
        encrypt.set_encrypt_comms(true);
        // the same binding made again is fine
        assert_eq!(check(&rebind(sign.clone(), Some(back.clone()))).status, SignatureStatus::Valid);
        // no binding at all (rPGP leaves such a subkey out when it reads the key)
        let mut unbound = public.clone();
        unbound.public_subkeys[0].signatures.clear();
        assert_eq!(check(&unbound).status, SignatureStatus::Invalid);
        // bound, but without the subkey's own back-signature
        let v = check(&rebind(sign, None));
        assert_eq!(v.status, SignatureStatus::Invalid);
        assert!(v.message.contains("not part of"), "{}", v.message);
        // bound only to encrypt
        let v = check(&rebind(encrypt, Some(back)));
        assert_eq!(v.status, SignatureStatus::Invalid);
        assert!(v.message.contains("not meant for signing"), "{}", v.message);
    }

    /// Another key with the same 64-bit key ID (one that came with mail, or even one of your own) doesn't make a good
    /// signature show as bad: every key with the ID is tried. A bad signature stays bad.
    #[test]
    fn a_key_sharing_the_id_does_not_spoil_a_signature() {
        let me = stored(&pgp_generate("Ida", &["ida@example.org".into()], "a long passphrase").unwrap().key);
        let other = stored(&pgp_generate("Ida", &["ida@example.org".into()], "a long passphrase").unwrap().key);
        let sig = pgp_sign(b"signed", &me).unwrap();
        // the other key, as if its ID were the same as mine
        let twin = |has_private: bool, origin: Option<&str>| StoredKey {
            key_ids: me.key_ids.clone(),
            has_private,
            origin: origin.map(str::to_string),
            ..other.clone()
        };
        let mine = StoredKey { has_private: false, ..me.clone() };
        for known in [
            vec![twin(false, Some("autocrypt")), mine.clone()],
            vec![twin(true, None), me.clone()],
            vec![me.clone(), twin(true, None)],
        ] {
            let v = pgp_verify(b"signed", &sig, &known, "ida@example.org");
            assert_eq!(v.status, SignatureStatus::Valid, "{}", v.message);
            assert_eq!(v.signer.unwrap().fingerprint, me.fingerprint);
        }
        let v = pgp_verify(b"signed, then changed", &sig, &[twin(true, None), me.clone()], "ida@example.org");
        assert_eq!(v.status, SignatureStatus::Invalid);
    }

    #[test]
    fn made_key_round_trip() {
        let g = pgp_generate(
            "Ada Lovelace",
            &["ada@example.org".into(), "ada@work.example".into()],
            "correct horse battery",
        )
        .unwrap();
        let k = &g.key;
        assert!(k.has_private && k.can_sign && k.can_encrypt);
        assert_eq!(k.emails, vec!["ada@example.org", "ada@work.example"]);
        assert_eq!(k.name, "Ada Lovelace");
        assert!(k.not_after.is_none(), "it doesn't expire");
        // encrypt to self, decrypt with the stored key
        let me = stored(k);
        let sealed = pgp_encrypt(b"hello me", std::slice::from_ref(&me)).unwrap();
        let open = pgp_decrypt(&sealed, std::slice::from_ref(&me), &[], "ada@example.org");
        assert_eq!(open.data.as_deref(), Some(&b"hello me"[..]));
        // the backup needs the passphrase, and with it gives the same key again
        assert!(g.backup.contains("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
        let locked = parse_pgp(g.backup.as_bytes(), None);
        assert!(locked.needs_password && locked.keys.is_empty());
        assert!(parse_pgp(g.backup.as_bytes(), Some("wrong")).keys.is_empty());
        let back = parse_pgp(g.backup.as_bytes(), Some("correct horse battery"));
        assert_eq!(back.keys.len(), 1);
        let again = stored(&back.keys[0]);
        assert_eq!(again.fingerprint, k.fingerprint);
        let open = pgp_decrypt(&sealed, std::slice::from_ref(&again), &[], "ada@example.org");
        assert_eq!(open.data.as_deref(), Some(&b"hello me"[..]));
        // and it signs
        let sig = pgp_sign(b"signed text", &me).unwrap();
        let v = pgp_verify(b"signed text", &sig, std::slice::from_ref(&me), "ada@example.org");
        assert_eq!(v.status, SignatureStatus::Valid);
        // short passphrases are refused
        assert!(pgp_generate("A", &["a@b.se".into()], "short").is_err());
    }

    /// An encrypted message whose compressed contents unpack to more than the limit is
    /// refused, without first reading it all into memory. The limit here is 16 MB instead of the app's 256 MB, so the
    /// test doesn't spend minutes compressing zeros; the code path is the same.
    #[test]
    fn decompression_bomb_is_refused() {
        const LIMIT: u64 = 16 * 1024 * 1024;
        let g = pgp_generate("Ada", &["ada@example.org".into()], "a long passphrase").unwrap();
        let me = g.key.stored("x");
        let public = read_public(&me.public_data).unwrap();
        let sub = &public.public_subkeys[encryption_key(&public, now_secs()).unwrap().unwrap()].key;
        // zeros, a little more than allowed, compressed (to a few hundred KB) and encrypted to the key
        let zeros = std::io::repeat(0).take(LIMIT + 1024 * 1024);
        let mut rng = rand::rng();
        let mut b = MessageBuilder::from_reader("", zeros).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
        b.compression(pgp::types::CompressionAlgorithm::ZLIB);
        b.encrypt_to_key(&mut rng, sub).unwrap();
        let bomb = b.to_armored_string(&mut rng, Default::default()).unwrap();
        assert!(bomb.len() < 256 * 1024, "the bomb itself is small: {} bytes", bomb.len());
        let open = decrypt_limited(&bomb, std::slice::from_ref(&me), &[], "ada@example.org", LIMIT);
        assert!(open.data.is_none(), "the bomb was opened");
        assert_eq!(open.info.status, EncryptionStatus::Failed);
        assert!(open.info.message.contains("unpacks to more than 16 MB"), "{}", open.info.message);
        // a normal compressed message still opens
        let mut b = MessageBuilder::from_bytes("", b"hello compressed".to_vec())
            .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
        b.compression(pgp::types::CompressionAlgorithm::ZLIB);
        b.encrypt_to_key(&mut rng, sub).unwrap();
        let fine = b.to_armored_string(&mut rng, Default::default()).unwrap();
        assert_eq!(
            pgp_decrypt(&fine, std::slice::from_ref(&me), &[], "").data.as_deref(),
            Some(&b"hello compressed"[..])
        );
    }

    /// Compressed data inside compressed data inside ... is refused past
    /// MAX_COMPRESSION_LAYERS. The layers here use the "uncompressed" method, so each costs only a few bytes.
    #[test]
    fn many_compression_layers_are_refused() {
        // an OpenPGP packet (new format) with this tag and contents
        fn packet(tag: u8, body: &[u8]) -> Vec<u8> {
            let mut p = vec![0xc0 | tag, 0xff];
            p.extend((body.len() as u32).to_be_bytes());
            p.extend_from_slice(body);
            p
        }
        // literal data: binary, no file name, no date, then the text
        let literal = packet(11, b"b\0\0\0\0\0hi");
        let layered =
            |n: usize| (0..n).fold(literal.clone(), |inner, _| packet(8, &[[0u8].as_slice(), &inner].concat()));
        let open = |data: Vec<u8>| {
            unpack(Message::from_bytes(Cursor::new(data)).unwrap(), MAX_DECRYPTED_BYTES).map(|(_, d)| d)
        };
        assert_eq!(open(layered(MAX_COMPRESSION_LAYERS)).unwrap(), b"hi");
        let e = open(layered(MAX_COMPRESSION_LAYERS + 1)).unwrap_err();
        assert!(e.contains("compressed more than"), "{e}");
        // thousands of layers fail the same way (and quickly), on a normal 2 MB stack
        let deep = layered(10_000);
        let r =
            std::thread::Builder::new().stack_size(2 << 20).spawn(move || open(deep).is_err()).unwrap().join().unwrap();
        assert!(r);
    }

    #[test]
    fn autocrypt_key_is_small_and_works() {
        let g = pgp_generate("Bo", &["bo@example.org".into(), "bo@other.example".into()], "a long passphrase").unwrap();
        let data = autocrypt_keydata(&g.key.public_data, "bo@other.example").unwrap();
        let k = public_key_for(&data, "bo@other.example", true).unwrap();
        assert_eq!(k.fingerprint, g.key.fingerprint);
        assert_eq!(k.emails, vec!["bo@other.example"]);
        assert_eq!(k.info["userIds"].as_array().map(Vec::len), Some(1), "only the user ID for that address");
        assert!(public_key_for(&data, "bo@example.org", true).is_none(), "the other address was left out");
        assert_eq!(
            public_key_for(&data, "Bo@Example.org", false).unwrap().emails,
            vec!["bo@example.org"],
            "an Autocrypt header names it"
        );
        // what was found encrypts
        let sealed = pgp_encrypt(b"x", &[k.stored("y")]).unwrap();
        assert_eq!(pgp_decrypt(&sealed, &[g.key.stored("z")], &[], "").data.as_deref(), Some(&b"x"[..]));
    }
}
