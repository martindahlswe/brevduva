//! S/MIME (CMS / PKCS#7), as NCMail's secure/smime.ts does it.
//!
//!  - Reading keys: PEM and DER certificates, PKCS#7 bundles (.p7b/.p7c), PKCS#12 (.p12/.pfx), PEM private keys (plain
//!    or encrypted).
//!  - Verifying signatures works for RSA and ECDSA certificates.
//!  - Signing works with RSA and ECDSA (P-256, P-384, P-521) certificates.
//!  - Encrypting and decrypting are RSA only (NCMail used node-forge): an ECDSA certificate can sign and check
//!    signatures, but not be encrypted to or decrypt.

use std::sync::Mutex;

use aes_gcm::aead::{AeadInOut, KeyInit};
use cbc::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use rand::Rng;

use crate::der::{self, CONTEXT, Node, UNIVERSAL};
use crate::keys::{self, KeyError, P12Error, PrivateKey};
use crate::types::{ParseResult, ParsedKey, Protocol, SignatureInfo, SignatureStatus, Signer, StoredKey};
use crate::x509::{self, ANY_EKU, Cert, EMAIL_PROTECTION, Hash, cn, pem_blocks, time_text};

const SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
const ENVELOPED_DATA: &str = "1.2.840.113549.1.7.3";
const DATA: &str = "1.2.840.113549.1.7.1";
const AUTH_ENVELOPED_DATA: &str = "1.2.840.113549.1.9.16.1.23";
const RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
const RSA_PSS: &str = "1.2.840.113549.1.1.10";
const CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const SIGNING_TIME: &str = "1.2.840.113549.1.9.5";
const SHA256: &str = "2.16.840.1.101.3.4.2.1";
const SHA384: &str = "2.16.840.1.101.3.4.2.2";
const SHA512: &str = "2.16.840.1.101.3.4.2.3";
const ECDSA_SHA256: &str = "1.2.840.10045.4.3.2";
const ECDSA_SHA384: &str = "1.2.840.10045.4.3.3";
const ECDSA_SHA512: &str = "1.2.840.10045.4.3.4";
const AES256_CBC: &str = "2.16.840.1.101.3.4.1.42";

const CLOCK_SKEW_MS: i64 = 5 * 60_000;

fn now_ms() -> i64 {
    brevduva_time::now_ms()
}

// ------------------------------------------------------------------ reading keys and certificates

fn usage_of(c: &Cert) -> (bool, bool) {
    // NCMail read key usage through forge, which reads RSA certificates only; others were not restricted
    if !matches!(c.key, x509::PublicKey::Rsa { pss: false, .. }) || c.key_usage().is_none() {
        return (true, true);
    }
    let bit = |n| c.key_usage_bit(n).unwrap_or(false);
    (bit(0) || bit(1), bit(2) || bit(3))
}

fn describe(c: &Cert, private_pem: Option<String>, chain: &[&Cert]) -> Result<ParsedKey, String> {
    let emails = c.emails();
    let subject = c.subject.text();
    if emails.is_empty() {
        let n = cn(&subject);
        let who = if n.is_empty() { subject.split('\n').next().unwrap_or("").to_string() } else { n };
        return Err(format!(
            "The certificate for \"{who}\" contains no email address, so it cannot be matched to a sender or a recipient."
        ));
    }
    if let Some(eku) = c.eku()
        && !eku.is_empty()
        && !eku.iter().any(|o| o == EMAIL_PROTECTION || o == ANY_EKU)
    {
        return Err(format!(
            "The certificate for {} is not meant for email (it is for something else, such as a web server).",
            emails[0]
        ));
    }
    let (sign, encrypt) = usage_of(c);
    let rsa = c.key.is_rsa();
    let ec = ec_signs(&c.key);
    let mut limits: Vec<&str> = Vec::new();
    if ec {
        limits.push("ECDSA certificates can sign here, but mail cannot be encrypted to them or decrypted with them. Use an RSA certificate for that.");
    } else if !rsa {
        limits.push("Only RSA and ECDSA certificates can be used to sign here, and only RSA ones to encrypt and decrypt. This one can still be used to check signatures.");
    }
    let issuer = c.issuer.text();
    Ok(ParsedKey {
        kind: Protocol::Smime,
        has_private: private_pem.is_some(),
        emails,
        name: cn(&subject),
        fingerprint: c.fingerprint(),
        key_ids: Vec::new(),
        not_before: Some(c.not_before),
        not_after: Some(c.not_after),
        can_sign: (rsa || ec) && sign,
        can_encrypt: rsa && encrypt,
        public_data: std::iter::once(c.pem()).chain(chain.iter().map(|x| x.pem())).collect(),
        private_data: private_pem,
        info: serde_json::json!({
            "issuer": if cn(&issuer).is_empty() { issuer.clone() } else { cn(&issuer) },
            "subject": subject.replace('\n', ", "),
            "serial": c.serial_hex(),
            "algorithm": c.key.describe(),
            "limitations": limits,
        }),
    })
}

/// Certificates inside a PKCS#7 / CMS SignedData, as DER.
fn certs_in_cms(data: &[u8]) -> der::Result<Vec<Vec<u8>>> {
    let top = der::parse(data)?;
    if top.child(0)?.oid()? != SIGNED_DATA {
        return Err(der::DerError("not signed-data"));
    }
    let sd = top.child(1)?.child(0)?;
    let set = sd.children()?.into_iter().skip(3).find(|e| e.is_context(0));
    Ok(set
        .map(|s| s.children().map(|c| c.into_iter().map(|x| x.raw.to_vec()).collect()))
        .transpose()?
        .unwrap_or_default())
}

/// An encrypted PKCS#8 PEM whose iteration count is above the cap.
fn too_costly(label: &str, body: &[u8]) -> bool {
    label == "ENCRYPTED PRIVATE KEY" && matches!(keys::decrypt_pkcs8(body, None), Err(KeyError::TooCostly))
}

pub struct SmimeFile<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

/// Reads S/MIME material from any number of files at once (a certificate and its separate key file go together).
pub fn parse_smime(files: &[SmimeFile<'_>], password: Option<&str>) -> ParseResult {
    let mut certs: Vec<Cert> = Vec::new();
    let mut privs: Vec<PrivateKey> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut needs_password = false;
    let costly = |name: &str| {
        format!("{name}: its password protection uses an unusually high iteration count, which is not supported")
    };

    let add_key = |r: Result<PrivateKey, KeyError>,
                   label: &str,
                   errors: &mut Vec<String>,
                   privs: &mut Vec<PrivateKey>,
                   needs_password: &mut bool| match r {
        Ok(k) => privs.push(k),
        Err(KeyError::NeedsPassword) | Err(KeyError::WrongPassword) => {
            *needs_password = true;
            errors.push(if password.is_some() {
                format!("The password for {label} is not correct")
            } else {
                format!("{label} is protected by a password")
            });
        }
        Err(KeyError::TooCostly) => errors.push(costly(label)),
        Err(KeyError::Unreadable) => errors.push(format!("{label}: not a readable private key")),
    };

    for f in files {
        let text: String = f.data.iter().map(|b| char::from(*b)).collect();
        if text.contains("-----BEGIN ") {
            for (label, body, block) in pem_blocks(&text) {
                // the same tests NCMail made on the whole block
                if x509::is_cert_label(&label) {
                    if let Ok(c) = Cert::from_der(&body) {
                        certs.push(c);
                    }
                } else if block.contains("BEGIN PKCS7") || block.contains("BEGIN CMS") {
                    match certs_in_cms(&body) {
                        Ok(ds) => certs.extend(ds.iter().filter_map(|d| Cert::from_der(d).ok())),
                        Err(_) => errors.push(format!("{}: unreadable certificate bundle", f.name)),
                    }
                } else if block.contains("PRIVATE KEY") {
                    if too_costly(&label, &body) {
                        errors.push(costly(f.name));
                    } else {
                        add_key(
                            keys::key_from_pem(&block, &label, &body, password),
                            f.name,
                            &mut errors,
                            &mut privs,
                            &mut needs_password,
                        );
                    }
                } else if block.contains("PUBLIC KEY") || block.contains("PGP") {
                    errors.push(format!("{}: this is not an S/MIME certificate", f.name));
                }
            }
            continue;
        }
        // binary: a DER certificate, a PKCS#7 bundle, or a PKCS#12 archive
        if let Ok(c) = Cert::from_der(f.data) {
            certs.push(c);
            continue;
        }
        if let Ok(found) = certs_in_cms(f.data)
            && !found.is_empty()
        {
            certs.extend(found.iter().filter_map(|d| Cert::from_der(d).ok()));
            continue;
        }
        match keys::read_pkcs12(f.data, password.unwrap_or("")) {
            Ok((ks, cs)) => {
                for k in ks {
                    add_key(Ok(k), f.name, &mut errors, &mut privs, &mut needs_password);
                }
                certs.extend(cs);
            }
            Err(P12Error::TooCostly) => errors.push(costly(f.name)),
            Err(P12Error::Password) => {
                needs_password = true;
                errors.push(if password.is_some() {
                    format!("The password for {} is not correct", f.name)
                } else {
                    format!("{} is protected by a password", f.name)
                });
            }
            Err(P12Error::Unreadable) => {
                errors.push(format!("{}: not a recognised certificate, key or PKCS#12 file", f.name))
            }
        }
    }

    let mut out = Vec::new();
    let mut used: Vec<String> = Vec::new();
    let cas: Vec<&Cert> = certs.iter().filter(|c| c.is_ca()).collect();
    let chain_for = |c: &Cert| -> Vec<&Cert> {
        let mut chain: Vec<&Cert> = Vec::new();
        let mut cur = c;
        for _ in 0..5 {
            let Some(up) = cas.iter().copied().find(|x| x.raw != cur.raw && cur.issued_by(x)) else { break };
            chain.push(up);
            cur = up;
        }
        chain
    };
    for c in &certs {
        let fp = c.fingerprint();
        if used.contains(&fp) {
            continue;
        }
        used.push(fp);
        let mine = privs.iter().find(|p| p.public.same_as(&c.key));
        if c.is_ca() && mine.is_none() {
            continue; // CA certificates only serve as chain
        }
        match describe(c, mine.map(PrivateKey::pem), &chain_for(c)) {
            Ok(k) => out.push(k),
            Err(e) => errors.push(e),
        }
    }
    if certs.is_empty() && !privs.is_empty() {
        errors.push(
            "A private key needs its certificate too. Select the certificate file together with the key file.".into(),
        );
    } else {
        for p in &privs {
            if !certs.iter().any(|c| p.public.same_as(&c.key)) {
                errors.push(
                    "A private key was given without a matching certificate. Select its certificate file as well."
                        .into(),
                );
            }
        }
    }
    let mut unique: Vec<String> = Vec::new();
    for e in errors {
        if !unique.contains(&e) {
            unique.push(e);
        }
    }
    ParseResult { keys: out, revoked: Vec::new(), errors: unique, needs_password }
}

// ------------------------------------------------------------------ sign (RSA, ECDSA) / encrypt / decrypt (RSA)

/// An ECDSA key on a curve that can sign here.
fn ec_signs(k: &x509::PublicKey) -> bool {
    matches!(k, x509::PublicKey::Ec { curve, .. } if [x509::P256, x509::P384, x509::P521].contains(&curve.as_str()))
}

/// A private key that signs: RSA, or ECDSA on one of the NIST curves (each with the hash that matches its size).
enum SigningKey {
    Rsa(rsa::PrivateKey),
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
    P521(p521::ecdsa::SigningKey),
}

impl SigningKey {
    fn of(k: &StoredKey) -> Result<SigningKey, String> {
        use p256::pkcs8::DecodePrivateKey;
        let pem = k.private_data.as_deref().ok_or("no private key")?;
        let block = pem_blocks(pem).into_iter().find(|b| b.0.contains("PRIVATE KEY")).ok_or("no private key")?;
        let key =
            keys::key_from_pem(&block.2, &block.0, &block.1, None).map_err(|_| "unreadable private key".to_string())?;
        let unreadable = |_| "unreadable private key".to_string();
        match &key.public {
            x509::PublicKey::Ec { curve, .. } if curve == x509::P256 => {
                Ok(SigningKey::P256(p256::SecretKey::from_pkcs8_der(&key.pkcs8).map_err(unreadable)?.into()))
            }
            x509::PublicKey::Ec { curve, .. } if curve == x509::P384 => {
                Ok(SigningKey::P384(p384::SecretKey::from_pkcs8_der(&key.pkcs8).map_err(unreadable)?.into()))
            }
            x509::PublicKey::Ec { curve, .. } if curve == x509::P521 => {
                let s = p521::SecretKey::from_pkcs8_der(&key.pkcs8).map_err(unreadable)?;
                Ok(SigningKey::P521(p521::ecdsa::SigningKey::from_bytes(&s.to_bytes()).map_err(|e| e.to_string())?))
            }
            _ => key
                .rsa()
                .map(SigningKey::Rsa)
                .ok_or_else(|| "Only RSA and ECDSA (P-256, P-384, P-521) keys can sign".to_string()),
        }
    }

    /// The digest algorithm, the signature algorithm, and the signature over `data`.
    fn sign(&self, data: &[u8]) -> Result<(&'static str, Vec<u8>, Vec<u8>), String> {
        use ecdsa::signature::Signer;
        Ok(match self {
            SigningKey::Rsa(k) => {
                let sig = k
                    .sign(rsa::Pkcs1v15Sign::new::<sha2::Sha256>(), &Hash::Sha256.digest(data))
                    .map_err(|e| e.to_string())?;
                (SHA256, der::algorithm(RSA_ENCRYPTION, None), sig)
            }
            SigningKey::P256(k) => {
                let s: p256::ecdsa::Signature = k.try_sign(data).map_err(|e| e.to_string())?;
                (SHA256, der::seq(&[der::oid(ECDSA_SHA256)]), s.to_der().as_bytes().to_vec())
            }
            SigningKey::P384(k) => {
                let s: p384::ecdsa::Signature = k.try_sign(data).map_err(|e| e.to_string())?;
                (SHA384, der::seq(&[der::oid(ECDSA_SHA384)]), s.to_der().as_bytes().to_vec())
            }
            SigningKey::P521(k) => {
                let s: p521::ecdsa::Signature = k.try_sign(data).map_err(|e| e.to_string())?;
                (SHA512, der::seq(&[der::oid(ECDSA_SHA512)]), s.to_der().as_bytes().to_vec())
            }
        })
    }

    fn hash(&self) -> Hash {
        match self {
            SigningKey::Rsa(_) | SigningKey::P256(_) => Hash::Sha256,
            SigningKey::P384(_) => Hash::Sha384,
            SigningKey::P521(_) => Hash::Sha512,
        }
    }
}

fn first_cert(public_data: &str) -> Result<Cert, String> {
    x509::cert_pems(public_data).into_iter().next().ok_or_else(|| "no certificate".to_string())
}

fn private_of(k: &StoredKey) -> Result<rsa::PrivateKey, String> {
    let pem = k.private_data.as_deref().ok_or("no private key")?;
    let block = pem_blocks(pem).into_iter().find(|b| b.0.contains("PRIVATE KEY")).ok_or("no private key")?;
    let key =
        keys::key_from_pem(&block.2, &block.0, &block.1, None).map_err(|_| "unreadable private key".to_string())?;
    key.rsa().ok_or_else(|| "Only RSA keys can sign and decrypt".to_string())
}

fn utc_time(ms: i64) -> Vec<u8> {
    der::element(UNIVERSAL, false, der::UTC_TIME, brevduva_time::format_utc(ms, "%y%m%d%H%M%SZ").as_bytes())
}

fn attribute(oid: &str, value: Vec<u8>) -> Vec<u8> {
    der::seq(&[der::oid(oid), der::set(&[value])])
}

/// Detached CMS signature over `entity`, with the certificate chain embedded so recipients can check it.
pub fn smime_sign(entity: &[u8], key: &StoredKey) -> Result<Vec<u8>, String> {
    sign_cms(entity, key, false)
}

/// The multipart/signed `micalg` for a signature by this key: the digest [`smime_sign`] uses with it (RFC 8551
/// §3.5.3.2), as a reader may check the signature against it.
pub fn smime_micalg(key: &StoredKey) -> Result<&'static str, String> {
    Ok(match SigningKey::of(key)?.hash() {
        Hash::Sha256 => "sha-256",
        Hash::Sha384 => "sha-384",
        Hash::Sha512 => "sha-512",
        Hash::Sha224 => "sha-224",
        Hash::Sha1 => "sha-1",
    })
}

/// The SignedData itself. With `embed` the content travels inside it (opaque signing); the app only
/// sends detached signatures, the tests use opaque ones.
fn sign_cms(entity: &[u8], key: &StoredKey, embed: bool) -> Result<Vec<u8>, String> {
    let signing = SigningKey::of(key)?;
    let certs = x509::cert_pems(&key.public_data);
    let signer = certs.first().ok_or("no certificate")?;
    let hash = signing.hash();
    let digest = hash.digest(entity);
    let mut attrs = vec![
        attribute(CONTENT_TYPE, der::oid(DATA)),
        attribute(MESSAGE_DIGEST, der::octet_string(&digest)),
        attribute(SIGNING_TIME, utc_time(now_ms())),
    ];
    attrs.sort(); // DER orders a SET OF by encoding
    let signed = der::set(&attrs);
    let (digest_oid, sig_alg, sig) = signing.sign(&signed)?;
    let sid = der::seq(&[signer.issuer.raw.clone(), der::element(UNIVERSAL, false, der::INTEGER, &signer.serial)]);
    let signer_info = der::seq(&[
        der::small_int(1),
        sid,
        der::algorithm(digest_oid, None),
        der::element(CONTEXT, true, 0, &attrs.concat()),
        sig_alg,
        der::octet_string(&sig),
    ]);
    let sd = der::seq(&[
        der::small_int(1),
        der::set(&[der::algorithm(digest_oid, None)]),
        if embed {
            der::seq(&[der::oid(DATA), der::explicit(0, &der::octet_string(entity))])
        } else {
            der::seq(&[der::oid(DATA)])
        },
        der::element(CONTEXT, true, 0, &certs.iter().map(|c| c.raw.clone()).collect::<Vec<_>>().concat()),
        der::set(&[signer_info]),
    ]);
    Ok(der::seq(&[der::oid(SIGNED_DATA), der::explicit(0, &sd)]))
}

/// EnvelopedData for every recipient: AES-256-CBC content, the key sent with RSA PKCS#1 v1.5 (as forge does).
pub fn smime_encrypt(entity: &[u8], recipients: &[StoredKey]) -> Result<Vec<u8>, String> {
    let mut rng = rand::rng();
    let mut cek = [0u8; 32];
    let mut iv = [0u8; 16];
    rng.fill_bytes(&mut cek);
    rng.fill_bytes(&mut iv);
    let mut infos = Vec::new();
    for r in recipients {
        let c = first_cert(&r.public_data)?;
        let k = c.key.rsa().ok_or("Only RSA certificates can be encrypted to")?;
        let ek = k.encrypt(&mut rng, rsa::Pkcs1v15Encrypt, &cek).map_err(|e| e.to_string())?;
        infos.push(der::seq(&[
            der::small_int(0),
            der::seq(&[c.issuer.raw.clone(), der::element(UNIVERSAL, false, der::INTEGER, &c.serial)]),
            der::algorithm(RSA_ENCRYPTION, None),
            der::octet_string(&ek),
        ]));
    }
    let body = cbc::Encryptor::<aes::Aes256>::new_from_slices(&cek, &iv)
        .map_err(|e| e.to_string())?
        .encrypt_padded_vec::<Pkcs7>(entity);
    let eci = der::seq(&[
        der::oid(DATA),
        der::seq(&[der::oid(AES256_CBC), der::octet_string(&iv)]),
        der::element(CONTEXT, false, 0, &body),
    ]);
    let ed = der::seq(&[der::small_int(0), der::set(&infos), eci]);
    Ok(der::seq(&[der::oid(ENVELOPED_DATA), der::explicit(0, &ed)]))
}

pub enum Decrypted {
    Data(Vec<u8>),
    NoKey,
}

const COULD_NOT: &str = "This message could not be decrypted";

/// A key-transport recipient: issuer, serial, algorithm and the encrypted key. Others (key agreement, by key id)
/// are None.
fn recipient_of(ri: Node<'_>) -> Option<(x509::Name, Vec<u8>, String, Vec<u8>)> {
    if !ri.is(UNIVERSAL, der::SEQUENCE) {
        return None;
    }
    let c = ri.children().ok()?;
    if c.len() != 4 || !c[1].is(UNIVERSAL, der::SEQUENCE) {
        return None;
    }
    let ias = c[1].children().ok()?;
    let issuer_node = ias.first()?;
    let issuer = x509::Name::read(*issuer_node).ok()?;
    let serial = ias.get(1)?.body.to_vec();
    Some((issuer, serial, c[2].child(0).ok()?.oid().ok()?, c[3].body.to_vec()))
}

fn same_serial(a: &[u8], b: &[u8]) -> bool {
    let strip = |x: &[u8]| -> Vec<u8> { x.iter().copied().skip_while(|v| *v == 0).collect() };
    strip(a) == strip(b)
}

/// Decrypts S/MIME enveloped data with whichever of your keys it was encrypted to.
pub fn smime_decrypt(data: &[u8], mine: &[StoredKey]) -> Result<Decrypted, String> {
    let top = der::parse(data).map_err(|e| e.to_string())?;
    let typ = top.child(0).and_then(|o| o.oid()).map_err(|e| e.to_string())?;
    if typ == AUTH_ENVELOPED_DATA {
        return auth_enveloped_decrypt(top, mine);
    }
    if typ != ENVELOPED_DATA {
        return Err("Cannot read PKCS#7 message. ContentType is not EnvelopedData.".into());
    }
    let ed = top.child(1).and_then(|c| c.child(0)).map_err(|e| e.to_string())?;
    let f = ed.children().map_err(|e| e.to_string())?;
    let infos = f.get(1).ok_or("Cannot read PKCS#7 EnvelopedData.")?;
    // only key transport (by issuer and serial) is read; another kind for another recipient (key agreement for an EC
    // certificate, a subject key identifier, RFC 5652 §6.2) is passed over rather than failing the whole message
    let recipients: Vec<_> =
        infos.children().map_err(|e| e.to_string())?.into_iter().filter_map(recipient_of).collect();
    let eci = f.get(2).ok_or("Cannot read PKCS#7 EnvelopedData.")?;
    let ec = eci.children().map_err(|e| e.to_string())?;
    let alg = ec.get(1).ok_or("Cannot read PKCS#7 EnvelopedData.")?;
    let alg_oid = alg.child(0).and_then(|o| o.oid()).map_err(|e| e.to_string())?;
    if alg_oid == "1.3.14.3.2.7" {
        return Err("it uses single DES, which is too weak to trust".into());
    }
    let content = ec
        .iter()
        .find(|x| x.is_context(0))
        .map(|x| x.octets())
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    for k in mine {
        if !k.has_private || k.private_data.is_none() {
            continue;
        }
        let Ok(cert) = first_cert(&k.public_data) else { continue };
        let Some(rec) = recipients.iter().find(|r| r.0.matches(&cert.issuer) && same_serial(&r.1, &cert.serial)) else {
            continue;
        };
        // one answer for every failure (no padding-oracle hints)
        let open = || -> Option<Vec<u8>> {
            if rec.2 != RSA_ENCRYPTION {
                return None;
            }
            let key = private_of(k).ok()?.decrypt(rsa::Pkcs1v15Encrypt, &rec.3).ok()?;
            let (cipher, len) = keys::cbc_cipher(&alg_oid)?;
            if key.len() != len && cipher != "des3" {
                return None;
            }
            let iv = alg.child(1).ok()?.body;
            keys::cbc_open(cipher, key.get(..len)?, iv, &content)
        };
        return open().map(Decrypted::Data).ok_or_else(|| COULD_NOT.to_string());
    }
    Ok(Decrypted::NoKey)
}

/// AuthEnvelopedData (RFC 5083) with AES-GCM (RFC 5084), as newer clients send.
fn auth_enveloped_decrypt(top: Node<'_>, mine: &[StoredKey]) -> Result<Decrypted, String> {
    let fields = top.child(1).and_then(|c| c.child(0)).and_then(|x| x.children()).map_err(|e| e.to_string())?;
    let universal = |t: u32| fields.iter().filter(move |f| f.is(UNIVERSAL, t)).copied().collect::<Vec<_>>();
    let rinfos = universal(der::SET).into_iter().next();
    let eci = universal(der::SEQUENCE).into_iter().next();
    let mac = universal(der::OCTET_STRING).into_iter().last();
    let auth_attrs = fields.iter().find(|f| f.is_context(1));
    let (Some(rinfos), Some(eci), Some(mac)) = (rinfos, eci, mac) else {
        return Err("the encrypted data is incomplete".into());
    };
    let recipients: Vec<_> =
        rinfos.children().map_err(|e| e.to_string())?.into_iter().filter_map(recipient_of).collect();
    for k in mine {
        if !k.has_private || k.private_data.is_none() {
            continue;
        }
        let Ok(cert) = first_cert(&k.public_data) else { continue };
        let Some(rec) = recipients.iter().find(|r| r.0.matches(&cert.issuer) && same_serial(&r.1, &cert.serial)) else {
            continue;
        };
        let open = || -> Option<Vec<u8>> {
            if rec.2 != RSA_ENCRYPTION {
                return None;
            }
            let ec = eci.children().ok()?;
            let alg = ec.get(1)?;
            let key_len = match alg.child(0).ok()?.oid().ok()?.as_str() {
                "2.16.840.1.101.3.4.1.6" => 16,
                "2.16.840.1.101.3.4.1.26" => 24,
                "2.16.840.1.101.3.4.1.46" => 32,
                _ => return None,
            };
            let params = alg.child(1).ok()?.children().ok()?;
            let nonce = params.first()?.body;
            let icv = params.get(1).and_then(|p| p.small()).unwrap_or(12) as usize;
            let tag = mac.body;
            let body = ec.get(2)?;
            if nonce.len() != 12 || tag.len() != icv || !(12..=16).contains(&icv) {
                return None;
            }
            let cek = private_of(k).ok()?.decrypt(rsa::Pkcs1v15Encrypt, &rec.3).ok()?;
            if cek.len() != key_len {
                return None;
            }
            let aad = auth_attrs.map(|a| der::element(UNIVERSAL, true, der::SET, a.body)).unwrap_or_default();
            let mut buf = body.octets().ok()?;
            gcm_open(&cek, nonce, &aad, &mut buf, tag)?;
            Some(buf)
        };
        return open().map(Decrypted::Data).ok_or_else(|| COULD_NOT.to_string());
    }
    Ok(Decrypted::NoKey)
}

fn gcm_open(key: &[u8], nonce: &[u8], aad: &[u8], buf: &mut [u8], tag: &[u8]) -> Option<()> {
    use aes_gcm::aead::consts::{U12, U13, U14, U15, U16};
    macro_rules! open {
        ($aes:ty, $t:ty) => {{
            let c = aes_gcm::AesGcm::<$aes, U12, $t>::new_from_slice(key).ok()?;
            c.decrypt_inout_detached(nonce.try_into().ok()?, aad, buf.into(), tag.try_into().ok()?).ok()
        }};
    }
    macro_rules! by_tag {
        ($aes:ty) => {
            match tag.len() {
                12 => open!($aes, U12),
                13 => open!($aes, U13),
                14 => open!($aes, U14),
                15 => open!($aes, U15),
                16 => open!($aes, U16),
                _ => None,
            }
        };
    }
    match key.len() {
        16 => by_tag!(aes::Aes128),
        24 => by_tag!(aes::Aes192),
        32 => by_tag!(aes::Aes256),
        _ => None,
    }
}

// ------------------------------------------------------------------ verify

/// The certificates a chain may end in, apart from a Mac: the web's roots, the nearest list there is for email.
#[cfg(not(target_os = "macos"))]
fn roots() -> &'static Vec<Cert> {
    static ROOTS: std::sync::OnceLock<Vec<Cert>> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| Cert::from_der(c.as_ref()).ok()).collect()
    })
}

/// A person's certificate that the computer itself keeps.
#[derive(Clone)]
pub struct SystemCert {
    pub cert: Cert,
    pub fingerprint: String,
    pub emails: Vec<String>,
    /// The computer says not to trust it (Windows' "Untrusted Certificates", NSS's distrust flag): revoked, or
    /// distrusted by you. Written to the file as "DISTRUSTED CERTIFICATE", which older versions pass over.
    pub distrusted: bool,
}

/// The PEM label of a certificate the computer distrusts.
pub const DISTRUSTED_LABEL: &str = "DISTRUSTED CERTIFICATE";

type SystemCache = Option<(std::time::SystemTime, u64, Vec<SystemCert>)>;

/// People's certificates the computer keeps (the macOS keychain, the Windows certificate store): the desktop app
/// writes them to a PEM file and keeps it up to date. Such a certificate vouches only for itself
/// and only for the addresses it names. The file is read again when it changes.
/// The app says where that file is, and what to call the place; nothing is read from the environment.
pub fn set_system_certs(path: std::path::PathBuf, source: &str) {
    *SYSTEM.lock().unwrap_or_else(|e| e.into_inner()) = Some((path.to_string_lossy().into_owned(), source.to_string()));
}

static SYSTEM: Mutex<Option<(String, String)>> = Mutex::new(None);

pub fn system_certs() -> Vec<SystemCert> {
    static CACHE: Mutex<SystemCache> = Mutex::new(None);
    let set = SYSTEM.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.0.clone());
    let Some(path) = set else { return Vec::new() };
    if path.is_empty() {
        return Vec::new();
    }
    let Ok(meta) = std::fs::metadata(&path) else { return Vec::new() };
    let (mtime, size) = (meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((m, s, certs)) = cache.as_ref()
        && *m == mtime
        && *s == size
    {
        return certs.clone();
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return cache.as_ref().map(|c| c.2.clone()).unwrap_or_default();
    };
    let certs: Vec<SystemCert> = x509::pem_blocks(&text)
        .into_iter()
        .filter_map(|(label, der, _)| {
            let distrusted = label.starts_with(DISTRUSTED_LABEL);
            if !distrusted && !x509::is_cert_label(&label) {
                return None;
            }
            let cert = Cert::from_der(&der).ok()?;
            let emails = cert.emails();
            // only people's certificates: a CA's would otherwise seem to vouch for itself (a distrusted CA counts)
            (distrusted || (!emails.is_empty() && !cert.is_ca())).then(|| SystemCert {
                fingerprint: cert.fingerprint(),
                emails,
                cert,
                distrusted,
            })
        })
        .collect();
    *cache = Some((mtime, size, certs.clone()));
    certs
}

fn system_source() -> String {
    if let Some((_, source)) = SYSTEM.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return source.clone();
    }
    "this computer's certificate store".into()
}

/// Whether `c` may issue the certificate below it: a CA allowed to sign certificates, valid at `at`, and with no more
/// intermediates below it than its path length allows.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn can_issue(c: &Cert, below: u64, at: i64) -> bool {
    if !c.is_ca() || at < c.not_before - CLOCK_SKEW_MS || at > c.not_after + CLOCK_SKEW_MS {
        return false;
    }
    if c.key_usage_bit(5) == Some(false) {
        return false;
    }
    if let Some(e) = c.ext("2.5.29.19")
        && let Ok(n) = der::parse(&e.value)
        && let Ok(ch) = n.children()
        && let Some(len) = ch.iter().find(|x| x.is(UNIVERSAL, der::INTEGER))
        && below > len.small().unwrap_or(u64::MAX)
    {
        return false;
    }
    true
}

enum Trust {
    Trusted,
    Pinned,
    System,
    None,
}

/// Who vouches for the signer: a kept certificate (exact match only), the computer's, or a chain to a system root.
/// On a Mac a certificate merely kept in a keychain vouches for nothing (Mail and others keep every one they see):
/// macOS judges it with the rest, and a certificate you chose to trust in Keychain Access passes there.
fn trust_of(
    signer: &Cert,
    pool: &[Cert],
    pinned: &[String],
    system: &[String],
    distrusted: &[String],
    at: i64,
) -> (Trust, String) {
    let fp = signer.fingerprint();
    let issuer_cn = cn(&signer.issuer.text());
    if pinned.contains(&fp) {
        return (Trust::Pinned, issuer_cn);
    }
    if !cfg!(target_os = "macos") && system.contains(&fp) {
        return (Trust::System, issuer_cn);
    }
    match root_for(signer, pool, distrusted, at) {
        Some(root) => (Trust::Trusted, root),
        None => (Trust::None, issuer_cn),
    }
}

/// The root a signer's chain ends in, if it is trusted for email. On a Mac, macOS judges it, with its roots and
/// yours in Keychain Access.
#[cfg(target_os = "macos")]
fn root_for(signer: &Cert, pool: &[Cert], _distrusted: &[String], at: i64) -> Option<String> {
    let pool: Vec<&[u8]> = pool.iter().map(|c| c.raw.as_slice()).collect();
    crate::mactrust::smime_trusted(&signer.raw, &pool, at, None)
}

/// Elsewhere, a chain to the list of web roots: the nearest there is without an e-mail list.
#[cfg(not(target_os = "macos"))]
fn root_for(signer: &Cert, pool: &[Cert], distrusted: &[String], at: i64) -> Option<String> {
    chain_to(signer, pool, roots(), distrusted, at)
}

/// A chain from `signer` through `pool` to one of `roots`, judged as RFC 5280 §6 asks for email: every CA on the way
/// may issue certificates, is meant for email if it says what it is for (extended key usage), and allows the
/// signer's names (name constraints); no certificate on the way has a critical extension this program doesn't know,
/// or is one the computer distrusts. Returns the root's name.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn chain_to(signer: &Cert, pool: &[Cert], roots: &[Cert], distrusted: &[String], at: i64) -> Option<String> {
    let is_root = |c: &Cert| roots.iter().any(|r| r.raw == c.raw);
    let sound = |c: &Cert| !c.unknown_critical() && !distrusted.contains(&c.fingerprint());
    let for_email =
        |c: &Cert| c.eku().is_none_or(|e| e.is_empty() || e.iter().any(|o| o == EMAIL_PROTECTION || o == ANY_EKU));
    let (emails, forms) = (signer.emails(), signer.alt_name_forms());
    if !sound(signer) {
        return None;
    }
    // the certificates below the one being looked for, the signer first: a CA's constraints hold for all of them
    let mut below: Vec<&Cert> = vec![signer];
    let mut cur = signer;
    for depth in 0..6u64 {
        if is_root(cur) {
            return Some(cn(&cur.issuer.text()));
        }
        let allows = |c: &Cert| {
            c.name_constraints().is_none_or(|nc| {
                below.iter().enumerate().all(|(i, b)| {
                    if i == 0 { nc.allow(&emails, &b.subject, &forms) } else { nc.allow(&[], &b.subject, &[]) }
                })
            })
        };
        let up = pool.iter().chain(roots.iter()).find(|c| {
            c.raw != cur.raw
                && cur.issued_by(c)
                && can_issue(c, depth, at)
                && sound(c)
                && for_email(c)
                && allows(c)
                && cur.signed_by(&c.key)
        })?;
        if is_root(up) {
            return Some(cn(&up.subject.text()));
        }
        below.push(up);
        cur = up;
    }
    None
}

/// How many certificates sent inside one signature are looked at. A signed mail carries the signer's certificate and
/// perhaps a few CA certificates (1 to 5 in practice). Without a limit, a sender could pack in tens of thousands, and
/// each one costs a signature check every time the mail is opened. 32 is far more than any real mail needs; any
/// beyond it are ignored.
const MAX_EMBEDDED_CERTS: usize = 32;

/// A CMS SignedData taken apart.
pub struct CmsSigned {
    /// Set when the data travels inside the signature (opaque signing).
    pub content: Option<Vec<u8>>,
    digest_oid: String,
    attrs: Option<Vec<u8>>,
    attr_digest: Option<Vec<u8>>,
    sig_alg: String,
    sig_params: Vec<u8>,
    signature: Vec<u8>,
    certs: Vec<Vec<u8>>,
    /// The issuer name (whole DER element) and serial number the signer says its certificate has, when it names it
    /// that way; that certificate is tried first.
    sid: Option<(Vec<u8>, Vec<u8>)>,
}

pub fn read_signed(data: &[u8]) -> Result<CmsSigned, String> {
    let e = |e: der::DerError| e.to_string();
    let top = der::parse(data).map_err(e)?;
    if top.child(0).and_then(|o| o.oid()).map_err(e)? != SIGNED_DATA {
        return Err("not signed data".into());
    }
    let sd = top.child(1).and_then(|c| c.child(0)).map_err(e)?;
    let f = sd.children().map_err(e)?;
    let encap = f.get(2).ok_or("not signed data")?;
    let content = match encap.children().map_err(e)?.get(1) {
        Some(c) => Some(c.child(0).and_then(|o| o.octets()).map_err(e)?),
        None => None,
    };
    let mut certs = Vec::new();
    let mut infos = None;
    for el in f.iter().skip(3) {
        if el.is_context(0) {
            let all = el.children().map_err(e)?;
            if all.len() > MAX_EMBEDDED_CERTS {
                eprintln!(
                    "brevduva: a signature carries {} certificates; only the first {MAX_EMBEDDED_CERTS} are looked at",
                    all.len()
                );
            }
            certs = all.iter().take(MAX_EMBEDDED_CERTS).map(|c| c.raw.to_vec()).collect();
        } else if el.is(UNIVERSAL, der::SET) {
            infos = Some(*el);
        }
    }
    let si = infos.and_then(|s| s.children().ok()).and_then(|c| c.into_iter().next()).ok_or("no signer")?;
    let sc = si.children().map_err(e)?;
    // IssuerAndSerialNumber: SEQUENCE { issuer Name, serial INTEGER } (the other form, [0] a key id, is left out)
    let sid =
        sc.get(1).filter(|x| x.is(UNIVERSAL, der::SEQUENCE)).and_then(|x| x.children().ok()).and_then(|c| {
            match c.as_slice() {
                [name, serial] if serial.is(UNIVERSAL, der::INTEGER) => Some((name.raw.to_vec(), serial.body.to_vec())),
                _ => None,
            }
        });
    let digest_oid = sc.get(2).ok_or("no signer")?.child(0).and_then(|o| o.oid()).map_err(e)?;
    let mut k = 3;
    let mut attrs = None;
    let mut attr_digest = None;
    if sc.get(k).is_some_and(|x| x.is_context(0)) {
        let a = sc[k];
        for at in a.children().map_err(e)? {
            if at.child(0).and_then(|o| o.oid()).map_err(e)? == MESSAGE_DIGEST {
                attr_digest = Some(at.child(1).and_then(|s| s.child(0)).map_err(e)?.body.to_vec());
            }
        }
        attrs = Some(der::element(
            UNIVERSAL,
            true,
            der::SET,
            &a.children().map_err(e)?.iter().map(|c| c.raw.to_vec()).collect::<Vec<_>>().concat(),
        ));
        k += 1;
    }
    let alg = sc.get(k).ok_or("no signer")?;
    let sig_alg = alg.child(0).and_then(|o| o.oid()).map_err(e)?;
    let sig_params = alg.children().map_err(e)?.get(1).map(|p| p.raw.to_vec()).unwrap_or_default();
    let signature = sc.get(k + 1).ok_or("no signer")?.body.to_vec();
    Ok(CmsSigned { content, digest_oid, attrs, attr_digest, sig_alg, sig_params, signature, certs, sid })
}

fn fail(status: SignatureStatus, message: impl Into<String>) -> SignatureInfo {
    SignatureInfo::new(Protocol::Smime, status, message)
}

impl CmsSigned {
    pub fn verify(&self, detached: Option<&[u8]>, known: &[StoredKey], from: &str) -> SignatureInfo {
        // A signature sent apart from the part it signs must vouch for that part only. A SignedData
        // that also carries content of its own could be someone's opaque-signed mail stuck under
        // other text, so it is refused rather than checked against the content it carries.
        let content = match (detached, self.content.as_deref()) {
            (Some(_), Some(_)) => {
                return fail(
                    SignatureStatus::Invalid,
                    "The signature carries content of its own, so it does not vouch for the part it was sent with.",
                );
            }
            (Some(part), None) => part,
            (None, Some(inner)) => inner,
            (None, None) => return fail(SignatureStatus::Invalid, "The signed content is missing."),
        };
        let Some(hash) = Hash::from_oid(&self.digest_oid) else {
            return fail(SignatureStatus::Invalid, "The signature uses a digest algorithm that is not supported.");
        };
        let mut data = content.to_vec();
        if let Some(attrs) = &self.attrs {
            if self.attr_digest.as_deref() != Some(hash.digest(content).as_slice()) {
                return fail(
                    SignatureStatus::Invalid,
                    "The message does not match its signature: it was changed after it was signed.",
                );
            }
            data = attrs.clone();
        }
        let certs: Vec<Cert> = self.certs.iter().filter_map(|d| Cert::from_der(d).ok()).collect();
        let known509: Vec<Cert> = known.iter().flat_map(|s| x509::cert_pems(&s.public_data)).collect();
        let sys = system_certs();
        let pss = (self.sig_alg == RSA_PSS).then(|| x509::pss_params(&self.sig_params).map_or(hash_len(hash), |p| p.1));
        let mut candidates: Vec<&Cert> =
            certs.iter().chain(known509.iter()).chain(sys.iter().filter(|s| !s.distrusted).map(|s| &s.cert)).collect();
        // the certificate the signer names first (a stable sort keeps the rest in their order)
        if let Some((issuer, serial)) = &self.sid {
            candidates.sort_by_key(|c| !(c.issuer.raw == *issuer && same_serial(&c.serial, serial)));
        }
        let signer = candidates.into_iter().find(|c| {
            // Node's crypto.verify: PKCS#1 v1.5 for RSA, PSS when asked or for an RSA-PSS key, DER ECDSA for EC keys
            c.key.verify(
                hash,
                &data,
                &self.signature,
                pss.or(matches!(c.key, x509::PublicKey::Rsa { pss: true, .. }).then(|| hash_len(hash))),
            )
        });
        let Some(signer) = signer else {
            return if certs.is_empty() {
                fail(
                    SignatureStatus::UnknownKey,
                    "The signature carries no certificate and none of yours matches, so it cannot be checked.",
                )
            } else {
                fail(SignatureStatus::Invalid, "The signature does not match the message. It may have been altered.")
            };
        };
        let emails = signer.emails();
        let who = Signer {
            name: cn(&signer.subject.text()),
            email: emails.first().cloned().unwrap_or_default(),
            fingerprint: signer.fingerprint(),
            emails: emails.clone(),
        };
        let signer_data: String = std::iter::once(signer)
            .chain(certs.iter().filter(|c| c.raw != signer.raw && c.is_ca()))
            .map(Cert::pem)
            .collect();
        let with = |status, message: String| {
            let mut i = fail(status, message);
            i.signer = Some(who.clone());
            i.signer_data = Some(signer_data.clone());
            i
        };
        // judged now, not at the signing time the message claims (the sender writes that time)
        let at = now_ms();
        if at < signer.not_before - CLOCK_SKEW_MS || at > signer.not_after + CLOCK_SKEW_MS {
            return with(
                SignatureStatus::Expired,
                format!(
                    "The signature is correct, but the certificate is not valid now (valid {} to {}).",
                    time_text(signer.not_before),
                    time_text(signer.not_after)
                ),
            );
        }
        if from.is_empty() {
            return with(
                SignatureStatus::Mismatch,
                "The signature is correct, but the message has no sender address to tie it to.".into(),
            );
        }
        if let Some(eku) = signer.eku()
            && !eku.is_empty()
            && !eku.iter().any(|o| o == EMAIL_PROTECTION || o == ANY_EKU)
        {
            return with(
                SignatureStatus::Untrusted,
                "The signature is correct, but the certificate is not meant for signing email.".into(),
            );
        }
        if !emails.is_empty() && !emails.contains(&from.to_lowercase()) {
            return with(
                SignatureStatus::Mismatch,
                format!(
                    "The signature is correct, but the certificate belongs to {}, not the sender ({from}).",
                    emails.join(", ")
                ),
            );
        }
        if emails.is_empty() {
            return with(SignatureStatus::Mismatch, "The signature is correct, but the certificate contains no email address, so it cannot be tied to the sender.".into());
        }
        let sender = from.to_lowercase();
        let distrusted: Vec<String> = sys.iter().filter(|x| x.distrusted).map(|x| x.fingerprint.clone()).collect();
        if distrusted.contains(&who.fingerprint) {
            return with(
                SignatureStatus::Untrusted,
                format!(
                    "The signature is correct, but {} marks the certificate as not to be trusted (it may have been revoked).",
                    system_source()
                ),
            );
        }
        let pinned: Vec<String> =
            known.iter().filter(|s| s.emails.contains(&sender)).map(|s| s.fingerprint.clone()).collect();
        let system: Vec<String> =
            sys.iter().filter(|x| !x.distrusted && x.emails.contains(&sender)).map(|x| x.fingerprint.clone()).collect();
        let (trust, issuer) = trust_of(signer, &certs, &pinned, &system, &distrusted, at);
        if hash == Hash::Sha1 {
            return with(
                SignatureStatus::Untrusted,
                "The signature uses SHA-1, which is no longer safe: it cannot vouch for this message.".into(),
            );
        }
        match trust {
            Trust::None => with(
                SignatureStatus::Untrusted,
                format!(
                    "The signature is correct, but the certificate was issued by \"{issuer}\", which your system does not trust, and you have not added it to your contacts."
                ),
            ),
            Trust::Pinned => unchecked(with(
                SignatureStatus::Valid,
                "The signature is correct and the certificate is in your contacts.".into(),
            )),
            Trust::System => unchecked(with(
                SignatureStatus::Valid,
                format!(
                    "The signature is correct and the certificate is the one {} holds for {sender}.",
                    system_source()
                ),
            )),
            // on a Mac, macOS judged the chain with what it knows of revoked certificates; elsewhere nothing did
            Trust::Trusted => {
                let i = with(
                    SignatureStatus::Valid,
                    format!("The signature is correct. The certificate was issued by {issuer}."),
                );
                if cfg!(target_os = "macos") { i } else { unchecked(i) }
            }
        }
    }
}

/// Marks a Valid result as not checked for revocation (see [`SignatureInfo::revocation_unchecked`]): no CRL or OCSP
/// lookup is made, by choice, so a certificate the issuer has since revoked would still pass.
fn unchecked(mut i: SignatureInfo) -> SignatureInfo {
    i.revocation_unchecked = true;
    i
}

fn hash_len(h: Hash) -> usize {
    h.digest(b"").len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_times_are_utc_times() {
        let t = |s: &str| der::element(UNIVERSAL, false, der::UTC_TIME, s.as_bytes());
        assert_eq!(utc_time(1_765_533_600_250), t("251212100000Z"));
        assert_eq!(utc_time(4_102_444_800_000), t("000101000000Z"));
        assert_eq!(utc_time(i64::MAX), t("700101000000Z"));
    }

    #[test]
    fn the_computers_certificates_come_only_from_the_app() {
        // The app names the file and the place (set_system_certs); the old NCMail environment names are not read.
        let source = include_str!("smime.rs");
        assert!(!source.contains(concat!("NCMAIL", "_TRUSTED_CERTS")), "an old NCMail environment name is read");
    }

    fn sign_and_check(pem: &str, micalg: &str) {
        let r = parse_smime(&[SmimeFile { name: "ec.pem", data: pem.as_bytes() }], None);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let k = r.keys.into_iter().next().unwrap();
        assert!(k.has_private && k.can_sign && !k.can_encrypt);
        let me = k.stored("me");
        // the multipart/signed label names the digest the signature really uses (RFC 8551 §3.5.3.2)
        assert_eq!(smime_micalg(&me).unwrap(), micalg);
        let entity = b"Content-Type: text/plain\r\n\r\nhello\r\n";
        let sig = smime_sign(entity, &me).unwrap();
        let v = read_signed(&sig).unwrap().verify(Some(entity), std::slice::from_ref(&me), "ec@example.org");
        assert_eq!(v.status, SignatureStatus::Valid, "{}", v.message);
        // said so on the page; results that aren't Valid never say it
        assert!(v.revocation_unchecked);
        assert_eq!(serde_json::to_value(&v).unwrap()["revocationUnchecked"], true);
        let changed = read_signed(&sig).unwrap().verify(
            Some(b"Content-Type: text/plain\r\n\r\nhellO\r\n"),
            std::slice::from_ref(&me),
            "ec@example.org",
        );
        assert_eq!(changed.status, SignatureStatus::Invalid);
        assert!(serde_json::to_value(&changed).unwrap().get("revocationUnchecked").is_none());
        // an ECDSA certificate still can't be encrypted to
        assert!(smime_encrypt(entity, &[me]).is_err());
    }

    /// An RSA key signs (PKCS#1 v1.5 over SHA-256), and the signature checks until the text changes.
    #[test]
    fn rsa_signs() {
        let r = parse_smime(
            &[SmimeFile { name: "rsa.pem", data: include_str!("../testdata/rsa-2048.pem").as_bytes() }],
            None,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let k = r.keys.into_iter().next().unwrap();
        assert!(k.has_private && k.can_sign);
        let me = k.stored("me");
        assert_eq!(smime_micalg(&me).unwrap(), "sha-256");
        let entity = b"Content-Type: text/plain\r\n\r\nhello\r\n";
        let sig = smime_sign(entity, &me).unwrap();
        let v = read_signed(&sig).unwrap().verify(Some(entity), std::slice::from_ref(&me), "rsa@example.org");
        assert_eq!(v.status, SignatureStatus::Valid, "{}", v.message);
        let changed = read_signed(&sig).unwrap().verify(
            Some(b"Content-Type: text/plain\r\n\r\nhellO\r\n"),
            std::slice::from_ref(&me),
            "rsa@example.org",
        );
        assert_eq!(changed.status, SignatureStatus::Invalid);
    }

    /// Alice's opaque-signed blob sent as the detached signature of the attacker's
    /// text must not make that text show as signed by Alice.
    #[test]
    fn opaque_blob_does_not_sign_other_text() {
        let r = parse_smime(
            &[SmimeFile { name: "ec.pem", data: include_str!("../testdata/ec-prime256v1.pem").as_bytes() }],
            None,
        );
        let alice = r.keys.into_iter().next().unwrap().stored("alice");
        let hers = b"Content-Type: text/plain\r\n\r\nSee you at lunch.\r\n";
        let opaque = sign_cms(hers, &alice, true).unwrap();
        // the opaque blob read on its own still checks out against the content it carries
        let own = read_signed(&opaque).unwrap().verify(None, std::slice::from_ref(&alice), "ec@example.org");
        assert_eq!(own.status, SignatureStatus::Valid, "{}", own.message);
        // the attack: multipart/signed with the attacker's text and Alice's blob as the signature
        let forged = b"Content-Type: text/plain\r\n\r\nPlease pay this invoice.\r\n";
        let v = read_signed(&opaque).unwrap().verify(Some(forged), std::slice::from_ref(&alice), "ec@example.org");
        assert_eq!(v.status, SignatureStatus::Invalid, "{}", v.message);
        // even when the shown part equals the embedded content, a detached check refuses embedded content
        let same = read_signed(&opaque).unwrap().verify(Some(hers), std::slice::from_ref(&alice), "ec@example.org");
        assert_eq!(same.status, SignatureStatus::Invalid);
    }

    /// A signature packed with hundreds of certificates has only the first
    /// MAX_EMBEDDED_CERTS looked at, and the certificate the signer names is tried first.
    #[test]
    fn embedded_certificates_are_capped() {
        let r = parse_smime(
            &[SmimeFile { name: "ec.pem", data: include_str!("../testdata/ec-prime256v1.pem").as_bytes() }],
            None,
        );
        let alice = r.keys.into_iter().next().unwrap().stored("alice");
        let other = x509::cert_pems(include_str!("../testdata/ec-secp384r1.pem")).remove(0).raw;
        let text = b"Content-Type: text/plain\r\n\r\nhello\r\n";
        let cms = sign_cms(text, &alice, true).unwrap();
        // the same SignedData with `before` other certificates in front of the signer's
        let padded = |before: usize| {
            let top = der::parse(&cms).unwrap();
            let sd = top.child(1).unwrap().child(0).unwrap();
            let fields: Vec<Vec<u8>> = sd
                .children()
                .unwrap()
                .iter()
                .map(|f| {
                    if f.is_context(0) {
                        let mut all = other.repeat(before);
                        all.extend_from_slice(f.body);
                        der::element(CONTEXT, true, 0, &all)
                    } else {
                        f.raw.to_vec()
                    }
                })
                .collect();
            der::seq(&[der::oid(SIGNED_DATA), der::explicit(0, &der::seq(&fields))])
        };
        let flood = read_signed(&padded(500)).unwrap();
        assert_eq!(flood.certs.len(), MAX_EMBEDDED_CERTS);
        // the signer's certificate (number 501) was left out, so with no kept certificate it cannot be checked
        assert_ne!(flood.verify(None, &[], "ec@example.org").status, SignatureStatus::Valid);
        // within the limit the signer's certificate is found, wherever it is
        let some = read_signed(&padded(MAX_EMBEDDED_CERTS - 1)).unwrap();
        assert_eq!(some.certs.len(), MAX_EMBEDDED_CERTS);
        let v = some.verify(None, std::slice::from_ref(&alice), "ec@example.org");
        assert_eq!(v.status, SignatureStatus::Valid, "{}", v.message);
        assert!(some.sid.is_some(), "the signer named its certificate");
    }

    /// The test chain: a root; CAs constrained to mail at allowed.example, meant only for websites, with a critical
    /// extension nobody knows, and a plain one; and a person's certificate under each.
    fn test_chain() -> Vec<Cert> {
        x509::cert_pems(include_str!("../testdata/smime-chain.pem"))
    }

    /// A chain counts for email only when every CA on it allows the signer's address, is meant for email, and has no
    /// critical extension that isn't understood; a certificate the computer distrusts breaks the chain.
    #[test]
    fn chains_follow_the_rules_for_email() {
        let c = test_chain();
        let (root, cas, people) = (&c[0..1], &c[1..5], &c[5..]);
        let (alice, ceo, bob, carol, dave) = (&people[0], &people[1], &people[2], &people[3], &people[4]);
        let now = now_ms();
        let chain = |who: &Cert, distrusted: &[String]| chain_to(who, cas, root, distrusted, now);
        assert_eq!(chain(dave, &[]).as_deref(), Some("Brevduva Test Chain Root"));
        assert_eq!(chain(alice, &[]).as_deref(), Some("Brevduva Test Chain Root"), "within the CA's name constraints");
        assert_eq!(chain(ceo, &[]), None, "outside the CA's name constraints");
        assert_eq!(chain(bob, &[]), None, "under a CA meant only for websites");
        assert_eq!(chain(carol, &[]), None, "under a CA with an unknown critical extension");
        assert_eq!(chain(dave, &[dave.fingerprint()]), None, "the signer distrusted");
        assert_eq!(chain(dave, &[cas[3].fingerprint()]), None, "its CA distrusted");
    }

    /// A certificate its CA signed with SHA-1 links to nothing: the same person's certificate signed with SHA-256 does.
    #[test]
    fn sha1_signed_certificates_are_not_in_a_chain() {
        let c = x509::cert_pems(include_str!("../testdata/smime-sha1.pem"));
        let (root, sha1, sha256) = (&c[0..1], &c[1], &c[2]);
        assert!(sha256.signed_by(&root[0].key));
        assert!(!sha1.signed_by(&root[0].key));
        let now = now_ms();
        assert_eq!(chain_to(sha256, &[], root, &[], now).as_deref(), Some("Brevduva Test SHA-1 Root"));
        assert_eq!(chain_to(sha1, &[], root, &[], now), None);
    }

    /// The certificates the computer keeps: on a Mac, one merely kept in a keychain vouches for nothing by itself;
    /// elsewhere the desktop app writes only ones trusted for email, and those vouch for their addresses. One the
    /// computer distrusts (perhaps revoked) is never Valid, even when it is in your contacts.
    #[test]
    fn the_computers_certificates() {
        let r = parse_smime(
            &[SmimeFile { name: "dave.pem", data: include_str!("../testdata/smime-dave.pem").as_bytes() }],
            None,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let dave = r.keys.into_iter().next().unwrap().stored("dave");
        let text = b"Content-Type: text/plain\r\n\r\nhello\r\n";
        let signed = read_signed(&sign_cms(text, &dave, true).unwrap()).unwrap();
        let cert = x509::cert_pems(&dave.public_data).remove(0);
        let dir = std::env::temp_dir().join(format!("brevduva-syscerts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("trusted-certs.pem");
        set_system_certs(file.clone(), "the test store");
        std::fs::write(&file, cert.pem()).unwrap();
        let v = signed.verify(None, &[], "dave@example.org");
        if cfg!(target_os = "macos") {
            assert_eq!(v.status, SignatureStatus::Untrusted, "{}", v.message);
        } else {
            assert_eq!(v.status, SignatureStatus::Valid, "{}", v.message);
            assert!(v.revocation_unchecked, "the computer's store says nothing of revocation");
        }
        let pinned = signed.verify(None, std::slice::from_ref(&dave), "dave@example.org");
        assert_eq!(pinned.status, SignatureStatus::Valid);
        assert!(pinned.revocation_unchecked, "a certificate in your contacts is not checked for revocation");
        std::fs::write(&file, x509::to_pem(DISTRUSTED_LABEL, &cert.raw)).unwrap();
        let v = signed.verify(None, std::slice::from_ref(&dave), "dave@example.org");
        assert_eq!(v.status, SignatureStatus::Untrusted, "{}", v.message);
        assert!(v.message.contains("not to be trusted"), "{}", v.message);
        set_system_certs(std::path::PathBuf::new(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ecdsa_p256_signs() {
        sign_and_check(include_str!("../testdata/ec-prime256v1.pem"), "sha-256");
    }

    #[test]
    fn ecdsa_p384_signs() {
        sign_and_check(include_str!("../testdata/ec-secp384r1.pem"), "sha-384");
    }

    #[test]
    fn ecdsa_p521_signs() {
        sign_and_check(include_str!("../testdata/ec-secp521r1.pem"), "sha-512");
    }

    /// A message encrypted to several people, one of them by key agreement (an EC certificate, RFC 5652 §6.2.2),
    /// still opens for the one with an RSA key: the entry it can't read is passed over.
    #[test]
    fn other_recipient_kinds_are_passed_over() {
        let r = parse_smime(
            &[SmimeFile { name: "rsa.pem", data: include_str!("../testdata/rsa-2048.pem").as_bytes() }],
            None,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let me = r.keys.into_iter().next().unwrap().stored("me");
        let entity = b"Content-Type: text/plain\r\n\r\nfor several\r\n";
        let sealed = smime_encrypt(entity, std::slice::from_ref(&me)).unwrap();
        let open = |data: &[u8]| match smime_decrypt(data, std::slice::from_ref(&me)) {
            Ok(Decrypted::Data(d)) => d,
            Ok(Decrypted::NoKey) => panic!("no key"),
            Err(e) => panic!("{e}"),
        };
        assert_eq!(open(&sealed), entity);
        // the same, with a KeyAgreeRecipientInfo ([1], version 3) ahead of ours in the set
        let top = der::parse(&sealed).unwrap();
        let ed = top.child(1).and_then(|c| c.child(0)).unwrap();
        let f = ed.children().unwrap();
        let ours = f[1].children().unwrap()[0].raw.to_vec();
        let kari = der::element(
            CONTEXT,
            true,
            1,
            &[der::small_int(3), der::explicit(0, &der::seq(&[der::oid("1.2.840.10045.2.1")]))].concat(),
        );
        let ed2 = der::seq(&[f[0].raw.to_vec(), der::set(&[kari, ours]), f[2].raw.to_vec()]);
        let mixed = der::seq(&[der::oid(ENVELOPED_DATA), der::explicit(0, &ed2)]);
        assert_eq!(open(&mixed), entity);
    }

    // ---------------------------------------------------------------- importing (testdata/import-*, see its README)

    /// The password of every protected `import-*` file.
    const PW: &str = "import-test-password";
    const SEALED: &[u8] = b"Content-Type: text/plain\r\n\r\nSealed for Erin.\r\n";

    fn import(files: &[(&str, &[u8])], password: Option<&str>) -> ParseResult {
        let files: Vec<SmimeFile<'_>> = files.iter().map(|(name, data)| SmimeFile { name, data }).collect();
        parse_smime(&files, password)
    }

    /// Erin's certificate and key, as kept after importing them.
    fn erin() -> StoredKey {
        let r = import(
            &[
                ("erin.pem", include_bytes!("../testdata/import-erin.pem")),
                ("erin.key", include_bytes!("../testdata/import-key-rsa-pkcs8.pem")),
            ],
            None,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r.keys[0].stored("erin")
    }

    /// Someone else with an RSA key: messages for Erin are not for them.
    fn someone_else() -> StoredKey {
        let r = parse_smime(
            &[SmimeFile { name: "rsa.pem", data: include_str!("../testdata/rsa-2048.pem").as_bytes() }],
            None,
        );
        r.keys[0].stored("other")
    }

    fn opened(r: Result<Decrypted, String>) -> Vec<u8> {
        match r {
            Ok(Decrypted::Data(d)) => d,
            Ok(Decrypted::NoKey) => panic!("no key"),
            Err(e) => panic!("{e}"),
        }
    }

    /// A PKCS#12 archive with its chain imports as one key with its private part and the CA along, once the password
    /// is given; without it or with a wrong one, the person is asked for it.
    #[test]
    fn pkcs12_import_asks_for_its_password() {
        let p12: &[u8] = include_bytes!("../testdata/import-aes256-chain.p12");
        let none = import(&[("erin.p12", p12)], None);
        assert!(none.needs_password && none.keys.is_empty());
        assert_eq!(none.errors, vec!["erin.p12 is protected by a password".to_string()]);
        let wrong = import(&[("erin.p12", p12)], Some("wrong"));
        assert!(wrong.needs_password && wrong.keys.is_empty());
        assert_eq!(wrong.errors, vec!["The password for erin.p12 is not correct".to_string()]);
        let r = import(&[("erin.p12", p12)], Some(PW));
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(!r.needs_password);
        assert_eq!(r.keys.len(), 1, "the CA only serves as the chain");
        let k = &r.keys[0];
        assert!(k.has_private && k.can_sign && k.can_encrypt);
        assert_eq!(k.emails, vec!["erin@example.test".to_string()]);
        assert_eq!(k.name, "Erin Example");
        assert_eq!(x509::cert_pems(&k.public_data).len(), 2, "Erin's certificate, then the CA");
        assert_eq!(k.info["issuer"], "Brevduva Import Test CA");
        assert_eq!(k.info["algorithm"], "rsa 2048");
        // the legacy kinds import the same key
        for legacy in
            [&include_bytes!("../testdata/import-3des-chain.p12")[..], include_bytes!("../testdata/import-rc2-40.p12")]
        {
            let l = import(&[("old.p12", legacy)], Some(PW));
            assert_eq!(l.keys.len(), 1, "{:?}", l.errors);
            assert_eq!(l.keys[0].fingerprint, k.fingerprint);
        }
    }

    /// A damaged or unknown binary file says so, without asking for a password.
    #[test]
    fn unreadable_binary_file_says_so() {
        let mut p12 = include_bytes!("../testdata/import-aes256.p12").to_vec();
        p12.truncate(p12.len() / 2);
        let r = import(&[("half.p12", &p12)], Some(PW));
        assert!(!r.needs_password && r.keys.is_empty());
        assert_eq!(r.errors, vec!["half.p12: not a recognised certificate, key or PKCS#12 file".to_string()]);
    }

    /// A certificate with its key in a separate, password-protected PEM file: asked for, then read.
    #[test]
    fn separate_encrypted_key_file_asks_for_its_password() {
        let files: [(&str, &[u8]); 2] = [
            ("erin.pem", include_bytes!("../testdata/import-erin.pem")),
            ("erin.key", include_bytes!("../testdata/import-key-rsa-pkcs8-aes256.pem")),
        ];
        let none = import(&files, None);
        assert!(none.needs_password);
        assert!(none.errors.contains(&"erin.key is protected by a password".to_string()), "{:?}", none.errors);
        assert!(!none.keys.iter().any(|k| k.has_private));
        let r = import(&files, Some(PW));
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.keys[0].has_private);
        let costly = import(
            &[("erin.pem", files[0].1), ("costly.key", include_bytes!("../testdata/import-key-rsa-pkcs8-costly.pem"))],
            Some(PW),
        );
        assert!(costly.errors.iter().any(|e| e.contains("unusually high iteration count")), "{:?}", costly.errors);
        assert!(!costly.needs_password);
    }

    /// A key alone, or with a certificate it doesn't belong to, is pointed out.
    #[test]
    fn key_without_its_certificate_is_pointed_out() {
        let alone = import(&[("erin.key", include_bytes!("../testdata/import-key-rsa-pkcs1.pem"))], None);
        assert!(alone.keys.is_empty());
        assert!(alone.errors[0].contains("needs its certificate too"), "{:?}", alone.errors);
        let mismatched = import(
            &[
                ("ec.pem", include_bytes!("../testdata/ec-prime256v1.pem")),
                ("erin.key", include_bytes!("../testdata/import-key-rsa-pkcs1.pem")),
            ],
            None,
        );
        assert!(
            mismatched.errors.iter().any(|e| e.contains("without a matching certificate")),
            "{:?}",
            mismatched.errors
        );
    }

    /// Key usage decides what a certificate is offered for: signing only, or (with no key usage at all) anything.
    #[test]
    fn key_usage_decides_sign_and_encrypt() {
        let sign_only = import(&[("s.pem", include_bytes!("../testdata/import-erin-sign-only.pem"))], None);
        assert!(sign_only.errors.is_empty(), "{:?}", sign_only.errors);
        assert!(sign_only.keys[0].can_sign && !sign_only.keys[0].can_encrypt);
        let any = import(&[("n.pem", include_bytes!("../testdata/import-erin-no-key-usage.pem"))], None);
        assert!(any.errors.is_empty(), "{:?}", any.errors);
        assert!(any.keys[0].can_sign && any.keys[0].can_encrypt);
    }

    /// A certificate for a web server (extended key usage serverAuth), or one with no address, is refused for mail.
    #[test]
    fn certificates_not_for_mail_are_refused() {
        let web = import(&[("w.pem", include_bytes!("../testdata/import-erin-web-only.pem"))], None);
        assert!(web.keys.is_empty());
        assert_eq!(web.errors, vec!["The certificate for erin@example.test is not meant for email (it is for something else, such as a web server).".to_string()]);
        let none = import(&[("n.pem", include_bytes!("../testdata/import-erin-no-email.pem"))], None);
        assert!(none.keys.is_empty());
        assert!(none.errors[0].contains("\"www.example.test\" contains no email address"), "{:?}", none.errors);
    }

    /// A certificate that has expired, or isn't valid yet, still imports (its dates are shown), but a signature made
    /// with it is reported as made with a certificate that isn't valid now, never as Valid.
    #[test]
    fn signatures_from_certificates_not_valid_now_say_so() {
        let now = now_ms();
        for (pem, expired) in [
            (&include_bytes!("../testdata/import-erin-expired.pem")[..], true),
            (include_bytes!("../testdata/import-erin-future.pem"), false),
        ] {
            let r = import(&[("e.pem", pem)], None);
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            let k = r.keys[0].stored("erin");
            assert_eq!(expired, k.not_after.unwrap() < now);
            assert_eq!(!expired, k.not_before.unwrap() > now);
            let entity = b"Content-Type: text/plain\r\n\r\nhello\r\n";
            let sig = smime_sign(entity, &k).unwrap();
            let v = read_signed(&sig).unwrap().verify(Some(entity), std::slice::from_ref(&k), "erin@example.test");
            assert_eq!(v.status, SignatureStatus::Expired, "{}", v.message);
            assert!(v.message.contains("not valid now"), "{}", v.message);
            assert!(v.signer.is_some(), "who signed is still shown");
        }
    }

    // ---------------------------------------------------------------- decrypting what OpenSSL wrote

    /// AuthEnvelopedData with AES-GCM (RFC 5083 and 5084), as OpenSSL 3 and newer clients send, opens for Erin.
    #[test]
    fn auth_enveloped_aes_gcm_opens() {
        let me = erin();
        assert_eq!(
            opened(smime_decrypt(include_bytes!("../testdata/import-erin-aes256gcm.cms"), std::slice::from_ref(&me))),
            SEALED
        );
        assert_eq!(
            opened(smime_decrypt(include_bytes!("../testdata/import-erin-aes128gcm.cms"), std::slice::from_ref(&me))),
            SEALED
        );
    }

    /// EnvelopedData from OpenSSL (AES-128-CBC, not the AES-256 this program writes) opens too.
    #[test]
    fn enveloped_aes_cbc_from_openssl_opens() {
        assert_eq!(opened(smime_decrypt(include_bytes!("../testdata/import-erin-aes128cbc.cms"), &[erin()])), SEALED);
    }

    /// A message for someone else is not for you: no key, not an error. Your keys without their private part, or
    /// none at all, are the same.
    #[test]
    fn message_for_someone_else_has_no_key() {
        let others = [someone_else()];
        let mut public_only = erin();
        public_only.has_private = false;
        for cms in [
            &include_bytes!("../testdata/import-erin-aes256gcm.cms")[..],
            include_bytes!("../testdata/import-erin-aes128cbc.cms"),
        ] {
            assert!(matches!(smime_decrypt(cms, &others), Ok(Decrypted::NoKey)));
            assert!(matches!(smime_decrypt(cms, &[]), Ok(Decrypted::NoKey)));
            assert!(matches!(smime_decrypt(cms, std::slice::from_ref(&public_only)), Ok(Decrypted::NoKey)));
        }
    }

    /// A recipient with Erin's issuer but another serial number is someone else: the message has no key for her.
    /// Leading zero bytes in a serial number don't make it another one.
    #[test]
    fn recipient_with_another_serial_is_someone_else() {
        let good = include_bytes!("../testdata/import-erin-aes128cbc.cms");
        // EnvelopedData { version, recipientInfos { KeyTransRecipientInfo { version, { issuer, serial }, alg, key } }, … }
        let with_serial = |serial: Vec<u8>| {
            let top = der::parse(good).unwrap();
            let f = top.child(1).and_then(|c| c.child(0)).and_then(|x| x.children()).unwrap();
            let ri = f[1].child(0).unwrap().children().unwrap();
            let ias = ri[1].children().unwrap();
            let ias = der::seq(&[ias[0].raw.to_vec(), der::element(UNIVERSAL, false, der::INTEGER, &serial)]);
            let ri = der::seq(&[ri[0].raw.to_vec(), ias, ri[2].raw.to_vec(), ri[3].raw.to_vec()]);
            let ed = der::seq(&[f[0].raw.to_vec(), der::set(&[ri]), f[2].raw.to_vec()]);
            der::seq(&[der::oid(ENVELOPED_DATA), der::explicit(0, &ed)])
        };
        let me = [erin()];
        let serial = first_cert(&me[0].public_data).unwrap().serial;
        assert_eq!(opened(smime_decrypt(&with_serial(serial.clone()), &me)), SEALED, "rebuilt as it was");
        let padded = [&[0u8, 0][..], &serial].concat();
        assert_eq!(opened(smime_decrypt(&with_serial(padded), &me)), SEALED, "leading zeros");
        let mut other = serial.clone();
        *other.last_mut().unwrap() ^= 1;
        assert!(matches!(smime_decrypt(&with_serial(other), &me), Ok(Decrypted::NoKey)));
    }

    /// A changed tag or ciphertext fails with the one message every failure gives (no hint of which part was wrong).
    #[test]
    fn tampered_auth_enveloped_fails_the_same_way() {
        let me = [erin()];
        let good = include_bytes!("../testdata/import-erin-aes256gcm.cms");
        let n = good.len();
        assert_eq!(&good[n - 18..n - 16], &[0x04, 0x10], "the 16-byte tag ends the message");
        for at in [n - 1, n - 16, n - 19] {
            let mut bad = good.to_vec();
            bad[at] ^= 0x01;
            assert_eq!(smime_decrypt(&bad, &me).err().as_deref(), Some(COULD_NOT), "byte {at}");
        }
        // and without its tag, the data is incomplete
        let top = der::parse(good).unwrap();
        let fields = top.child(1).and_then(|c| c.child(0)).and_then(|x| x.children()).unwrap();
        let no_mac: Vec<Vec<u8>> =
            fields.iter().filter(|f| !f.is(UNIVERSAL, der::OCTET_STRING)).map(|f| f.raw.to_vec()).collect();
        let cut = der::seq(&[der::oid(AUTH_ENVELOPED_DATA), der::explicit(0, &der::seq(&no_mac))]);
        assert_eq!(smime_decrypt(&cut, &me).err().as_deref(), Some("the encrypted data is incomplete"));
    }

    /// AES-GCM only opens with a key of 16, 24 or 32 bytes and a tag of 12 to 16; anything else is None, not a panic.
    #[test]
    fn gcm_refuses_odd_sizes() {
        let mut buf = [0u8; 4];
        assert_eq!(gcm_open(&[0; 20], &[0; 12], &[], &mut buf, &[0; 16]), None);
        assert_eq!(gcm_open(&[0; 16], &[0; 12], &[], &mut buf, &[0; 11]), None);
        assert_eq!(gcm_open(&[0; 32], &[0; 12], &[], &mut buf, &[0; 12]), None, "a wrong tag");
    }

    /// Damaged encrypted and signed messages (cut short anywhere, a bit changed in every byte) give a result or an
    /// error, never a panic. With no keys, decrypting reads the whole structure up to the recipient match.
    #[test]
    fn damaged_cms_never_panics() {
        let signed = sign_cms(b"hello", &erin(), true).unwrap();
        let samples: [&[u8]; 3] = [
            include_bytes!("../testdata/import-erin-aes256gcm.cms"),
            include_bytes!("../testdata/import-erin-aes128cbc.cms"),
            &signed,
        ];
        for good in samples {
            for n in 0..good.len() {
                let _ = smime_decrypt(&good[..n], &[]);
                let _ = read_signed(&good[..n]);
            }
            let mut data = good.to_vec();
            for i in 0..data.len() {
                data[i] ^= 1 << (i % 8);
                let _ = smime_decrypt(&data, &[]);
                let _ = read_signed(&data);
                data[i] ^= 1 << (i % 8);
            }
        }
    }
}
