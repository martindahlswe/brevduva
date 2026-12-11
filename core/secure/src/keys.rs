//! Private keys for S/MIME: PKCS#8 (plain or password-protected), PKCS#1 and SEC1 PEM files (also with OpenSSL's old
//! "Proc-Type: 4,ENCRYPTED" headers), and PKCS#12 archives as node-forge reads them for NCMail.

use cbc::cipher::{BlockDecryptMut, InnerIvInit, KeyIvInit, block_padding::Pkcs7};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};

use crate::der::{self, Node, UNIVERSAL};
use crate::x509::{Cert, P256, P384, P521, PublicKey, to_pem};

/// Iteration counts above this are refused (NCMail's MAX_KDF_ITERATIONS).
pub const MAX_KDF_ITERATIONS: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    /// Protected, and no password was given.
    NeedsPassword,
    /// The password does not open it.
    WrongPassword,
    /// The key derivation asks for more iterations than allowed.
    TooCostly,
    /// Not a key that can be read.
    Unreadable,
}

/// A private key: its PKCS#8 encoding and the public key that goes with it.
#[derive(Debug, Clone)]
pub struct PrivateKey {
    pub pkcs8: Vec<u8>,
    pub public: PublicKey,
}

impl PrivateKey {
    pub fn pem(&self) -> String {
        to_pem("PRIVATE KEY", &self.pkcs8)
    }

    /// From an unencrypted PKCS#8 PrivateKeyInfo.
    pub fn from_pkcs8(der_bytes: &[u8]) -> Result<PrivateKey, KeyError> {
        let n = der::parse(der_bytes).map_err(|_| KeyError::Unreadable)?;
        let c = n.children().map_err(|_| KeyError::Unreadable)?;
        let alg = c.get(1).ok_or(KeyError::Unreadable)?;
        let oid = alg.child(0).and_then(|o| o.oid()).map_err(|_| KeyError::Unreadable)?;
        let inner = c.get(2).ok_or(KeyError::Unreadable)?.body;
        let public = match oid.as_str() {
            "1.2.840.113549.1.1.1" | "1.2.840.113549.1.1.10" => {
                let (n_, e) = rsa_public(inner)?;
                PublicKey::Rsa { n: n_, e, pss: oid.ends_with(".10") }
            }
            "1.2.840.10045.2.1" => {
                let curve = alg.child(1).and_then(|x| x.oid()).ok();
                let (curve, point) = sec1_public(inner, curve)?;
                PublicKey::Ec { curve, point }
            }
            "1.3.101.112" => {
                let seed = der::parse(inner).map_err(|_| KeyError::Unreadable)?;
                let s: [u8; 32] = seed.body.try_into().map_err(|_| KeyError::Unreadable)?;
                PublicKey::Ed25519(ed25519_dalek::SigningKey::from_bytes(&s).verifying_key().to_bytes().to_vec())
            }
            _ => return Err(KeyError::Unreadable),
        };
        Ok(PrivateKey { pkcs8: der_bytes.to_vec(), public })
    }

    /// From a PKCS#1 RSAPrivateKey.
    pub fn from_pkcs1(der_bytes: &[u8]) -> Result<PrivateKey, KeyError> {
        rsa_public(der_bytes)?;
        let p8 = der::seq(&[der::small_int(0), der::algorithm("1.2.840.113549.1.1.1", None), der::octet_string(der_bytes)]);
        PrivateKey::from_pkcs8(&p8)
    }

    /// From a SEC1 ECPrivateKey (its curve named inside).
    pub fn from_sec1(der_bytes: &[u8]) -> Result<PrivateKey, KeyError> {
        let (curve, _) = sec1_public(der_bytes, None)?;
        let p8 = der::seq(&[der::small_int(0), der::seq(&[der::oid("1.2.840.10045.2.1"), der::oid(&curve)]), der::octet_string(der_bytes)]);
        PrivateKey::from_pkcs8(&p8)
    }

    pub fn rsa(&self) -> Option<rsa::RsaPrivateKey> {
        use rsa::pkcs8::DecodePrivateKey;
        rsa::RsaPrivateKey::from_pkcs8_der(&self.pkcs8).ok()
    }
}

fn rsa_public(pkcs1: &[u8]) -> Result<(Vec<u8>, Vec<u8>), KeyError> {
    let k = der::parse(pkcs1).map_err(|_| KeyError::Unreadable)?;
    let c = k.children().map_err(|_| KeyError::Unreadable)?;
    if c.len() < 9 {
        return Err(KeyError::Unreadable);
    }
    Ok((c[1].uint().to_vec(), c[2].uint().to_vec()))
}

/// The curve and public point of a SEC1 key, worked out from the private scalar when it isn't included.
fn sec1_public(sec1: &[u8], curve: Option<String>) -> Result<(String, Vec<u8>), KeyError> {
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    let k = der::parse(sec1).map_err(|_| KeyError::Unreadable)?;
    let c = k.children().map_err(|_| KeyError::Unreadable)?;
    let d = c.get(1).ok_or(KeyError::Unreadable)?.body;
    let curve = curve
        .or_else(|| c.iter().find(|x| x.is_context(0)).and_then(|x| x.child(0).ok()).and_then(|o| o.oid().ok()))
        .ok_or(KeyError::Unreadable)?;
    let point = match curve.as_str() {
        P256 => p256::SecretKey::from_slice(d).map_err(|_| KeyError::Unreadable)?.public_key().to_encoded_point(false).as_bytes().to_vec(),
        P384 => p384::SecretKey::from_slice(d).map_err(|_| KeyError::Unreadable)?.public_key().to_encoded_point(false).as_bytes().to_vec(),
        P521 => p521::SecretKey::from_slice(d).map_err(|_| KeyError::Unreadable)?.public_key().to_encoded_point(false).as_bytes().to_vec(),
        _ => c
            .iter()
            .find(|x| x.is_context(1))
            .and_then(|x| x.child(0).ok())
            .and_then(|b| b.body.get(1..).map(<[u8]>::to_vec))
            .ok_or(KeyError::Unreadable)?,
    };
    Ok((curve, point))
}

// ------------------------------------------------------------------ password-based decryption

fn cbc_decrypt(alg: &str, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    macro_rules! go {
        ($c:ty) => {
            cbc::Decryptor::<$c>::new_from_slices(key, iv).ok()?.decrypt_padded_vec_mut::<Pkcs7>(data).ok()
        };
    }
    match alg {
        "aes128" => go!(aes::Aes128),
        "aes192" => go!(aes::Aes192),
        "aes256" => go!(aes::Aes256),
        "des3" => go!(des::TdesEde3),
        "des" => go!(des::Des),
        _ => None,
    }
}

/// CBC content ciphers by OID: (name, key length).
pub fn cbc_cipher(oid: &str) -> Option<(&'static str, usize)> {
    Some(match oid {
        "2.16.840.1.101.3.4.1.2" => ("aes128", 16),
        "2.16.840.1.101.3.4.1.22" => ("aes192", 24),
        "2.16.840.1.101.3.4.1.42" => ("aes256", 32),
        "1.2.840.113549.3.7" => ("des3", 24),
        "1.3.14.3.2.7" => ("des", 8),
        _ => return None,
    })
}

pub fn cbc_open(cipher: &str, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    cbc_decrypt(cipher, key, iv, data)
}

fn pbkdf2(prf: &str, pw: &[u8], salt: &[u8], iter: u32, len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; len];
    match prf {
        "1.2.840.113549.2.7" => pbkdf2::pbkdf2_hmac::<Sha1>(pw, salt, iter, &mut out),
        "1.2.840.113549.2.8" => pbkdf2::pbkdf2_hmac::<Sha224>(pw, salt, iter, &mut out),
        "1.2.840.113549.2.9" => pbkdf2::pbkdf2_hmac::<Sha256>(pw, salt, iter, &mut out),
        "1.2.840.113549.2.10" => pbkdf2::pbkdf2_hmac::<Sha384>(pw, salt, iter, &mut out),
        "1.2.840.113549.2.11" => pbkdf2::pbkdf2_hmac::<Sha512>(pw, salt, iter, &mut out),
        _ => return None,
    }
    Some(out)
}

/// The PKCS#12 password: BMPString with a closing zero.
fn bmp_password(pw: &str) -> Vec<u8> {
    let mut out: Vec<u8> = pw.encode_utf16().flat_map(u16::to_be_bytes).collect();
    out.extend([0, 0]);
    out
}

/// RFC 7292 appendix B key derivation.
fn pkcs12_kdf<D: Digest + Default>(block: usize, pw: &[u8], salt: &[u8], id: u8, iter: u64, len: usize) -> Vec<u8> {
    let u = <D as Digest>::output_size();
    let fill = |s: &[u8]| -> Vec<u8> {
        if s.is_empty() {
            return Vec::new();
        }
        let n = block * s.len().div_ceil(block);
        (0..n).map(|i| s[i % s.len()]).collect()
    };
    let mut i_buf = fill(salt);
    i_buf.extend(fill(pw));
    let mut out = Vec::new();
    while out.len() < len {
        let mut a = D::default();
        a.update(vec![id; block]);
        a.update(&i_buf);
        let mut ai = a.finalize().to_vec();
        for _ in 1..iter {
            ai = D::digest(&ai).to_vec();
        }
        out.extend_from_slice(&ai[..u.min(len - out.len())]);
        if out.len() >= len {
            break;
        }
        let b: Vec<u8> = (0..block).map(|k| ai[k % u]).collect();
        for chunk in i_buf.chunks_mut(block) {
            // chunk = (chunk + b + 1) mod 2^(8*block)
            let mut carry = 1u16;
            for k in (0..block).rev() {
                let s = u16::from(chunk[k]) + u16::from(b[k]) + carry;
                chunk[k] = s as u8;
                carry = s >> 8;
            }
        }
    }
    out
}

fn iterations(n: Option<Node<'_>>) -> Result<u64, KeyError> {
    let Some(n) = n else { return Ok(1) };
    if n.uint().len() > 4 {
        return Err(KeyError::TooCostly);
    }
    let v = n.small().ok_or(KeyError::Unreadable)?;
    if v > MAX_KDF_ITERATIONS {
        return Err(KeyError::TooCostly);
    }
    Ok(v)
}

/// Decrypts data protected with a password-based scheme (PBES2, or PKCS#12's 3DES and 40-bit RC2). None when the
/// password is wrong.
pub fn pbe_decrypt(alg: Node<'_>, password: &str, data: &[u8]) -> Result<Option<Vec<u8>>, KeyError> {
    let oid = alg.child(0).and_then(|o| o.oid()).map_err(|_| KeyError::Unreadable)?;
    let params = alg.child(1).map_err(|_| KeyError::Unreadable)?;
    let p = params.children().map_err(|_| KeyError::Unreadable)?;
    match oid.as_str() {
        "1.2.840.113549.1.5.13" => {
            let kdf = p.first().ok_or(KeyError::Unreadable)?;
            let enc = p.get(1).ok_or(KeyError::Unreadable)?;
            if kdf.child(0).and_then(|o| o.oid()).ok().as_deref() != Some("1.2.840.113549.1.5.12") {
                return Err(KeyError::Unreadable);
            }
            let kp = kdf.child(1).and_then(|x| x.children()).map_err(|_| KeyError::Unreadable)?;
            let salt = kp.first().ok_or(KeyError::Unreadable)?.body;
            let iter = iterations(kp.get(1).copied())?;
            let prf = kp
                .iter()
                .skip(2)
                .find(|x| x.is(UNIVERSAL, der::SEQUENCE))
                .and_then(|x| x.child(0).ok())
                .and_then(|o| o.oid().ok())
                .unwrap_or_else(|| "1.2.840.113549.2.7".into());
            let enc_oid = enc.child(0).and_then(|o| o.oid()).map_err(|_| KeyError::Unreadable)?;
            let (cipher, len) = cbc_cipher(&enc_oid).ok_or(KeyError::Unreadable)?;
            let iv = enc.child(1).map_err(|_| KeyError::Unreadable)?.body;
            let key = pbkdf2(&prf, password.as_bytes(), salt, iter as u32, len).ok_or(KeyError::Unreadable)?;
            Ok(cbc_decrypt(cipher, &key, iv, data))
        }
        "1.2.840.113549.1.12.1.3" | "1.2.840.113549.1.12.1.6" => {
            let salt = p.first().ok_or(KeyError::Unreadable)?.body;
            let iter = iterations(p.get(1).copied())?;
            let pw = bmp_password(password);
            let rc2 = oid.ends_with(".6");
            let klen = if rc2 { 5 } else { 24 };
            let key = pkcs12_kdf::<Sha1>(64, &pw, salt, 1, iter, klen);
            let iv = pkcs12_kdf::<Sha1>(64, &pw, salt, 2, iter, 8);
            if rc2 {
                let c = rc2::Rc2::new_with_eff_key_len(&key, 40);
                let d = cbc::Decryptor::<rc2::Rc2>::inner_iv_slice_init(c, &iv).map_err(|_| KeyError::Unreadable)?;
                Ok(d.decrypt_padded_vec_mut::<Pkcs7>(data).ok())
            } else {
                Ok(cbc_decrypt("des3", &key, &iv, data))
            }
        }
        _ => Err(KeyError::Unreadable),
    }
}

/// An EncryptedPrivateKeyInfo, opened with the password.
pub fn decrypt_pkcs8(der_bytes: &[u8], password: Option<&str>) -> Result<PrivateKey, KeyError> {
    let n = der::parse(der_bytes).map_err(|_| KeyError::Unreadable)?;
    let alg = n.child(0).map_err(|_| KeyError::Unreadable)?;
    let data = n.child(1).map_err(|_| KeyError::Unreadable)?.body;
    // the cost is checked before asking for a password, as NCMail looks at it before trying the key
    let probe = pbe_decrypt(alg, "", &[]);
    if probe == Err(KeyError::TooCostly) {
        return Err(KeyError::TooCostly);
    }
    let Some(pw) = password else { return Err(KeyError::NeedsPassword) };
    match pbe_decrypt(alg, pw, data)? {
        Some(p8) => PrivateKey::from_pkcs8(&p8).map_err(|_| KeyError::WrongPassword),
        None => Err(KeyError::WrongPassword),
    }
}

/// OpenSSL's EVP_BytesToKey with MD5 and one round (old encrypted PEM files).
fn bytes_to_key(pw: &[u8], salt: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev: Vec<u8> = Vec::new();
    while out.len() < len {
        let mut h = md5::Md5::new();
        h.update(&prev);
        h.update(pw);
        h.update(salt);
        prev = h.finalize().to_vec();
        out.extend_from_slice(&prev);
    }
    out.truncate(len);
    out
}

/// A private key PEM block (whole text, label and decoded body).
pub fn key_from_pem(block: &str, label: &str, body: &[u8], password: Option<&str>) -> Result<PrivateKey, KeyError> {
    if label == "ENCRYPTED PRIVATE KEY" {
        return decrypt_pkcs8(body, password);
    }
    let mut body = body.to_vec();
    if block.contains("Proc-Type: 4,ENCRYPTED") {
        let info = block.lines().find_map(|l| l.strip_prefix("DEK-Info:")).ok_or(KeyError::Unreadable)?;
        let (alg, iv_hex) = info.trim().split_once(',').ok_or(KeyError::Unreadable)?;
        let iv: Vec<u8> = (0..iv_hex.len() / 2).filter_map(|i| u8::from_str_radix(&iv_hex[2 * i..2 * i + 2], 16).ok()).collect();
        let (cipher, len) = match alg {
            "AES-128-CBC" => ("aes128", 16),
            "AES-192-CBC" => ("aes192", 24),
            "AES-256-CBC" => ("aes256", 32),
            "DES-EDE3-CBC" => ("des3", 24),
            _ => return Err(KeyError::Unreadable),
        };
        let Some(pw) = password else { return Err(KeyError::NeedsPassword) };
        let key = bytes_to_key(pw.as_bytes(), iv.get(..8).ok_or(KeyError::Unreadable)?, len);
        body = cbc_decrypt(cipher, &key, &iv, &body).ok_or(KeyError::WrongPassword)?;
        let r = match label {
            "RSA PRIVATE KEY" => PrivateKey::from_pkcs1(&body),
            "EC PRIVATE KEY" => PrivateKey::from_sec1(&body),
            _ => PrivateKey::from_pkcs8(&body),
        };
        return r.map_err(|_| KeyError::WrongPassword);
    }
    match label {
        "RSA PRIVATE KEY" => PrivateKey::from_pkcs1(&body),
        "EC PRIVATE KEY" => PrivateKey::from_sec1(&body),
        _ => PrivateKey::from_pkcs8(&body),
    }
}

// ------------------------------------------------------------------ PKCS#12

#[derive(Debug)]
pub enum P12Error {
    TooCostly,
    /// The MAC doesn't match (forge: "PKCS#12 MAC could not be verified. Invalid password?").
    Password,
    Unreadable,
}

impl From<KeyError> for P12Error {
    fn from(e: KeyError) -> P12Error {
        match e {
            KeyError::TooCostly => P12Error::TooCostly,
            KeyError::NeedsPassword | KeyError::WrongPassword => P12Error::Password,
            KeyError::Unreadable => P12Error::Unreadable,
        }
    }
}

fn bad<T>(_: T) -> P12Error {
    P12Error::Unreadable
}

/// RSA keys and certificates in a PKCS#12 archive (forge skips the other kinds).
pub fn read_pkcs12(data: &[u8], password: &str) -> Result<(Vec<PrivateKey>, Vec<Cert>), P12Error> {
    let pfx = der::parse(data).map_err(bad)?;
    let f = pfx.children().map_err(bad)?;
    let auth = f.get(1).ok_or(P12Error::Unreadable)?;
    if auth.child(0).and_then(|o| o.oid()).map_err(bad)? != "1.2.840.113549.1.7.1" {
        return Err(P12Error::Unreadable);
    }
    let content = auth.child(1).and_then(|c| c.child(0)).map_err(bad)?;
    if !content.is(UNIVERSAL, der::OCTET_STRING) {
        return Err(P12Error::Unreadable);
    }
    let content = content.octets().map_err(bad)?;
    if let Some(mac) = f.get(2) {
        let m = mac.children().map_err(bad)?;
        let di = m.first().ok_or(P12Error::Unreadable)?;
        let alg = di.child(0).and_then(|a| a.child(0)).and_then(|o| o.oid()).map_err(bad)?;
        let digest = di.child(1).map_err(bad)?.body;
        let salt = m.get(1).ok_or(P12Error::Unreadable)?.body;
        let iter = iterations(m.get(2).copied())?;
        if iter < 1 {
            return Err(P12Error::Password);
        }
        let pw = bmp_password(password);
        macro_rules! check {
            ($d:ty, $block:expr) => {{
                let key = pkcs12_kdf::<$d>($block, &pw, salt, 3, iter, <$d as Digest>::output_size());
                let mut h = <Hmac<$d> as Mac>::new_from_slice(&key).map_err(bad)?;
                h.update(&content);
                h.verify_slice(digest).is_ok()
            }};
        }
        let ok = match alg.as_str() {
            "1.3.14.3.2.26" => check!(Sha1, 64),
            "2.16.840.1.101.3.4.2.1" => check!(Sha256, 64),
            "2.16.840.1.101.3.4.2.2" => check!(Sha384, 128),
            "2.16.840.1.101.3.4.2.3" => check!(Sha512, 128),
            "1.2.840.113549.2.5" => check!(md5::Md5, 64),
            _ => false,
        };
        if !ok {
            return Err(P12Error::Password);
        }
    }
    let mut keys = Vec::new();
    let mut certs = Vec::new();
    let safes = der::parse(&content).map_err(bad)?;
    for ci in safes.children().map_err(bad)? {
        let typ = ci.child(0).and_then(|o| o.oid()).map_err(bad)?;
        let bags: Vec<u8> = match typ.as_str() {
            "1.2.840.113549.1.7.1" => ci.child(1).and_then(|c| c.child(0)).and_then(|o| o.octets()).map_err(bad)?,
            "1.2.840.113549.1.7.6" => {
                let ed = ci.child(1).and_then(|c| c.child(0)).map_err(bad)?;
                let eci = ed.child(1).map_err(bad)?;
                let alg = eci.child(1).map_err(bad)?;
                let enc = eci.children().map_err(bad)?.into_iter().find(|x| x.is_context(0)).ok_or(P12Error::Unreadable)?;
                let enc = enc.octets().map_err(bad)?;
                pbe_decrypt(alg, password, &enc)?.ok_or(P12Error::Unreadable)?
            }
            _ => return Err(P12Error::Unreadable),
        };
        if bags.is_empty() {
            continue;
        }
        for bag in der::parse(&bags).map_err(bad)?.children().map_err(bad)? {
            let id = bag.child(0).and_then(|o| o.oid()).map_err(bad)?;
            let value = bag.child(1).and_then(|v| v.child(0)).map_err(bad)?;
            match id.as_str() {
                "1.2.840.113549.1.12.10.1.2" => {
                    let alg = value.child(0).map_err(bad)?;
                    let data = value.child(1).map_err(bad)?.body;
                    let p8 = pbe_decrypt(alg, password, data)?.ok_or(P12Error::Password)?;
                    if let Ok(k) = PrivateKey::from_pkcs8(&p8)
                        && k.public.is_rsa()
                    {
                        keys.push(k);
                    }
                }
                "1.2.840.113549.1.12.10.1.1" => {
                    if let Ok(k) = PrivateKey::from_pkcs8(value.raw)
                        && k.public.is_rsa()
                    {
                        keys.push(k);
                    }
                }
                "1.2.840.113549.1.12.10.1.3" => {
                    if value.child(0).and_then(|o| o.oid()).map_err(bad)? != "1.2.840.113549.1.9.22.1" {
                        return Err(P12Error::Unreadable);
                    }
                    let der_cert = value.child(1).and_then(|v| v.child(0)).and_then(|o| o.octets()).map_err(bad)?;
                    if let Ok(c) = Cert::from_der(&der_cert)
                        && c.key.is_rsa()
                    {
                        certs.push(c);
                    }
                }
                _ => return Err(P12Error::Unreadable),
            }
        }
    }
    Ok((keys, certs))
}
