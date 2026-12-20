//! Private keys for S/MIME: PKCS#8 (plain or password-protected), PKCS#1 and SEC1 PEM files (also with OpenSSL's old
//! "Proc-Type: 4,ENCRYPTED" headers), and PKCS#12 archives as node-forge reads them for NCMail.

use cbc::cipher::{BlockModeDecrypt, InnerIvInit, KeyIvInit, block_padding::Pkcs7};
use hmac::{Hmac, KeyInit, Mac};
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
        let p8 =
            der::seq(&[der::small_int(0), der::algorithm("1.2.840.113549.1.1.1", None), der::octet_string(der_bytes)]);
        PrivateKey::from_pkcs8(&p8)
    }

    /// From a SEC1 ECPrivateKey (its curve named inside).
    pub fn from_sec1(der_bytes: &[u8]) -> Result<PrivateKey, KeyError> {
        let (curve, _) = sec1_public(der_bytes, None)?;
        let p8 = der::seq(&[
            der::small_int(0),
            der::seq(&[der::oid("1.2.840.10045.2.1"), der::oid(&curve)]),
            der::octet_string(der_bytes),
        ]);
        PrivateKey::from_pkcs8(&p8)
    }

    pub fn rsa(&self) -> Option<rsa::PrivateKey> {
        use rsa::pkcs8::DecodePrivateKey;
        rsa::PrivateKey::from_pkcs8_der(&self.pkcs8).ok()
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
    let k = der::parse(sec1).map_err(|_| KeyError::Unreadable)?;
    let c = k.children().map_err(|_| KeyError::Unreadable)?;
    let d = c.get(1).ok_or(KeyError::Unreadable)?.body;
    let curve = curve
        .or_else(|| c.iter().find(|x| x.is_context(0)).and_then(|x| x.child(0).ok()).and_then(|o| o.oid().ok()))
        .ok_or(KeyError::Unreadable)?;
    use p256::elliptic_curve::sec1::ToSec1Point;
    let point = match curve.as_str() {
        P256 => p256::SecretKey::from_slice(d)
            .map_err(|_| KeyError::Unreadable)?
            .public_key()
            .to_sec1_point(false)
            .as_bytes()
            .to_vec(),
        P384 => p384::SecretKey::from_slice(d)
            .map_err(|_| KeyError::Unreadable)?
            .public_key()
            .to_sec1_point(false)
            .as_bytes()
            .to_vec(),
        P521 => p521::SecretKey::from_slice(d)
            .map_err(|_| KeyError::Unreadable)?
            .public_key()
            .to_sec1_point(false)
            .as_bytes()
            .to_vec(),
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
            cbc::Decryptor::<$c>::new_from_slices(key, iv).ok()?.decrypt_padded_vec::<Pkcs7>(data).ok()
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
                Ok(d.decrypt_padded_vec::<Pkcs7>(data).ok())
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
        // by bytes, not by slicing the text: a letter outside ASCII would put a slice boundary inside it (a panic)
        let iv: Vec<u8> = iv_hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|p| std::str::from_utf8(p).ok().and_then(|h| u8::from_str_radix(h, 16).ok()))
            .collect();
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
                let mut h = <Hmac<$d> as KeyInit>::new_from_slice(&key).map_err(bad)?;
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
                let enc =
                    eci.children().map_err(bad)?.into_iter().find(|x| x.is_context(0)).ok_or(P12Error::Unreadable)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x509::pem_blocks;

    /// The password of every protected `import-*` file (see testdata/make-import-fixtures.sh).
    const PW: &str = "import-test-password";

    /// Erin's certificate: every key file in the import set holds the key that goes with it.
    fn erin() -> Cert {
        Cert::from_pem(include_str!("../testdata/import-erin.pem")).unwrap()
    }

    /// The first private key block of a PEM file, read with `password`.
    fn read_pem(text: &str, password: Option<&str>) -> Result<PrivateKey, KeyError> {
        let (label, body, block) =
            pem_blocks(text).into_iter().find(|b| b.0.contains("PRIVATE KEY")).expect("a key block");
        key_from_pem(&block, &label, &body, password)
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    // ---------------------------------------------------------------- PKCS#12 key derivation

    /// The PKCS#12 key derivation (RFC 7292 appendix B) against the published vectors that OpenSSL and Bouncy Castle
    /// test with: one iteration and a thousand, for a key (id 1) and an IV (id 2).
    #[test]
    fn pkcs12_kdf_matches_the_published_vectors() {
        let smeg = bmp_password("smeg");
        let salt = hex("0A58CF64530D823F");
        assert_eq!(
            pkcs12_kdf::<Sha1>(64, &smeg, &salt, 1, 1, 24),
            hex("8AAAE6297B6CB04642AB5B077851284EB7128F1A2A7FBCA3")
        );
        assert_eq!(pkcs12_kdf::<Sha1>(64, &smeg, &salt, 2, 1, 8), hex("79993DFE048D3B76"));
        let queeg = bmp_password("queeg");
        let salt = hex("1682C0FC5B3F7EC5");
        assert_eq!(
            pkcs12_kdf::<Sha1>(64, &queeg, &salt, 1, 1000, 24),
            hex("483DD6E919D7DE2E8E648BA8F862F3FBFBDC2BCB2C02957F")
        );
        assert_eq!(pkcs12_kdf::<Sha1>(64, &queeg, &salt, 2, 1000, 8), hex("9D461D1B00355C50"));
    }

    /// The password goes in as big-endian UTF-16 with a closing zero, so letters outside Latin-1 count too.
    #[test]
    fn pkcs12_password_is_utf16_with_a_closing_zero() {
        assert_eq!(bmp_password(""), vec![0, 0]);
        assert_eq!(bmp_password("aé€"), vec![0, 0x61, 0, 0xe9, 0x20, 0xac, 0, 0]);
    }

    /// Asking for more bytes than one digest gives runs the derivation's second round, and an empty salt and password
    /// (allowed by the RFC) still give a key of the length asked for.
    #[test]
    fn pkcs12_kdf_gives_any_length() {
        let long = pkcs12_kdf::<Sha1>(64, &bmp_password("pw"), b"salt", 1, 3, 100);
        assert_eq!(long.len(), 100);
        assert_eq!(&long[..20], &pkcs12_kdf::<Sha1>(64, &bmp_password("pw"), b"salt", 1, 3, 20)[..]);
        assert_eq!(pkcs12_kdf::<Sha256>(64, &[], &[], 3, 1, 32).len(), 32);
        assert_eq!(pkcs12_kdf::<Sha512>(128, &bmp_password("pw"), b"salt", 3, 2, 64).len(), 64);
    }

    // ---------------------------------------------------------------- PKCS#12 archives

    /// What a modern OpenSSL writes by default: PBES2 with AES-256 for the key and the certificates, an HMAC-SHA256
    /// MAC. The key, Erin's certificate and the CA all come out.
    #[test]
    fn pkcs12_with_aes256_and_its_chain_reads() {
        let (keys, certs) = read_pkcs12(include_bytes!("../testdata/import-aes256-chain.p12"), PW).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(certs.len(), 2);
        assert!(keys[0].public.same_as(&erin().key));
        assert!(certs.iter().any(|c| c.raw == erin().raw));
        assert!(certs.iter().any(|c| c.is_ca() && crate::x509::cn(&c.subject.text()) == "Brevduva Import Test CA"));
        // the key read back is a working RSA key
        assert!(keys[0].rsa().is_some());
        assert!(keys[0].pem().starts_with("-----BEGIN PRIVATE KEY-----\n"));
    }

    #[test]
    fn pkcs12_with_aes256_and_no_chain_reads() {
        let (keys, certs) = read_pkcs12(include_bytes!("../testdata/import-aes256.p12"), PW).unwrap();
        assert_eq!((keys.len(), certs.len()), (1, 1));
        assert_eq!(certs[0].raw, erin().raw);
    }

    /// The legacy kind older systems and `openssl pkcs12 -legacy` write: 3DES and a SHA-1 MAC.
    #[test]
    fn pkcs12_with_3des_reads() {
        let (keys, certs) = read_pkcs12(include_bytes!("../testdata/import-3des-chain.p12"), PW).unwrap();
        assert_eq!((keys.len(), certs.len()), (1, 2));
        assert!(keys[0].public.same_as(&erin().key));
    }

    /// 40-bit RC2 around the certificates (Windows XP, old Firefox), with the key under 3DES or under RC2 as well.
    #[test]
    fn pkcs12_with_40_bit_rc2_reads() {
        for p12 in
            [&include_bytes!("../testdata/import-rc2-40.p12")[..], include_bytes!("../testdata/import-rc2-40-key.p12")]
        {
            let (keys, certs) = read_pkcs12(p12, PW).unwrap();
            assert_eq!((keys.len(), certs.len()), (1, 1));
            assert!(keys[0].public.same_as(&certs[0].key));
        }
    }

    /// An archive without a MAC (its certificates then sit unencrypted) is read without a password check.
    #[test]
    fn pkcs12_without_a_mac_reads() {
        let (keys, certs) = read_pkcs12(include_bytes!("../testdata/import-aes256-nomac.p12"), PW).unwrap();
        assert_eq!((keys.len(), certs.len()), (1, 2));
        // with no MAC to catch it, the wrong password shows when the key bag won't open
        assert!(matches!(
            read_pkcs12(include_bytes!("../testdata/import-aes256-nomac.p12"), "wrong"),
            Err(P12Error::Password)
        ));
    }

    /// The wrong password, or none, is reported as a password problem for every kind, never as an unreadable file.
    #[test]
    fn pkcs12_with_the_wrong_password_says_so() {
        let all: [&[u8]; 5] = [
            include_bytes!("../testdata/import-aes256-chain.p12"),
            include_bytes!("../testdata/import-aes256.p12"),
            include_bytes!("../testdata/import-3des-chain.p12"),
            include_bytes!("../testdata/import-rc2-40.p12"),
            include_bytes!("../testdata/import-rc2-40-key.p12"),
        ];
        for p12 in all {
            assert!(matches!(read_pkcs12(p12, "not-the-password"), Err(P12Error::Password)));
            assert!(matches!(read_pkcs12(p12, ""), Err(P12Error::Password)));
        }
    }

    /// A changed byte inside the protected content breaks the MAC (a password error, as forge says it), and a
    /// file cut short or that isn't PKCS#12 at all is unreadable.
    #[test]
    fn damaged_pkcs12_is_refused() {
        let good = include_bytes!("../testdata/import-aes256-chain.p12");
        let mut changed = good.to_vec();
        let mid = changed.len() / 2;
        changed[mid] ^= 0x01;
        assert!(matches!(read_pkcs12(&changed, PW), Err(P12Error::Password)));
        assert!(matches!(read_pkcs12(&good[..good.len() - 10], PW), Err(P12Error::Unreadable)));
        assert!(matches!(read_pkcs12(b"", PW), Err(P12Error::Unreadable)));
        assert!(matches!(
            read_pkcs12(include_str!("../testdata/import-erin.pem").as_bytes(), PW),
            Err(P12Error::Unreadable)
        ));
        // a DER certificate is a SEQUENCE too, but not a PFX
        assert!(matches!(read_pkcs12(&erin().raw, PW), Err(P12Error::Unreadable)));
    }

    /// A MAC asking for more iterations than allowed is refused before any work is done.
    #[test]
    fn pkcs12_mac_with_too_many_iterations_is_refused() {
        let good = include_bytes!("../testdata/import-aes256.p12");
        let pfx = der::parse(good).unwrap();
        let f = pfx.children().unwrap();
        let mac = f[2].children().unwrap();
        for iter in [MAX_KDF_ITERATIONS + 1, u64::from(u32::MAX) + 1] {
            let costly_mac = der::seq(&[mac[0].raw.to_vec(), mac[1].raw.to_vec(), der::small_int(iter)]);
            let p12 = der::seq(&[f[0].raw.to_vec(), f[1].raw.to_vec(), costly_mac]);
            assert!(matches!(read_pkcs12(&p12, PW), Err(P12Error::TooCostly)), "{iter}");
        }
        // and none at all counts as a broken MAC
        let zero_mac = der::seq(&[mac[0].raw.to_vec(), mac[1].raw.to_vec(), der::small_int(0)]);
        let p12 = der::seq(&[f[0].raw.to_vec(), f[1].raw.to_vec(), zero_mac]);
        assert!(matches!(read_pkcs12(&p12, PW), Err(P12Error::Password)));
    }

    /// Every truncation of real archives, and a one-bit change in every byte of them, gives a result or an error,
    /// never a panic. These two use one iteration, so the loop stays quick; the bit changed moves along with the
    /// byte (bit 0 in byte 0, bit 1 in byte 1, …) so lengths, tags and contents all get hit within a few seconds.
    #[test]
    fn damaged_pkcs12_never_panics() {
        for p12 in [
            &include_bytes!("../testdata/import-aes256-nomac.p12")[..],
            include_bytes!("../testdata/import-rc2-40-iter1.p12"),
        ] {
            assert!(read_pkcs12(p12, PW).is_ok());
            for n in 0..p12.len() {
                let _ = read_pkcs12(&p12[..n], PW);
            }
            let mut data = p12.to_vec();
            for i in 0..data.len() {
                data[i] ^= 1 << (i % 8);
                let _ = read_pkcs12(&data, PW);
                data[i] ^= 1 << (i % 8);
            }
        }
    }

    // ---------------------------------------------------------------- PEM private keys

    #[test]
    fn plain_pkcs8_keys_read() {
        let rsa = read_pem(include_str!("../testdata/import-key-rsa-pkcs8.pem"), None).unwrap();
        assert!(rsa.public.same_as(&erin().key));
        assert!(rsa.rsa().is_some());
        let ec = read_pem(include_str!("../testdata/import-key-ec-pkcs8.pem"), None).unwrap();
        assert!(matches!(&ec.public, PublicKey::Ec { curve, .. } if curve == P256));
        assert!(ec.rsa().is_none());
        // a password given for a key that has none is not needed, and does no harm
        assert!(read_pem(include_str!("../testdata/import-key-rsa-pkcs8.pem"), Some("anything")).is_ok());
    }

    /// Encrypted PKCS#8 with PBES2 (AES-256 and PBKDF2-SHA256, 3DES and PBKDF2-SHA1) and with PKCS#12's own 3DES
    /// scheme: open with the password, ask for one without, and say a wrong one is wrong.
    #[test]
    fn encrypted_pkcs8_keys_need_the_right_password() {
        for pem in [
            include_str!("../testdata/import-key-rsa-pkcs8-aes256.pem"),
            include_str!("../testdata/import-key-rsa-pkcs8-des3.pem"),
            include_str!("../testdata/import-key-rsa-pkcs8-pkcs12-3des.pem"),
        ] {
            let k = read_pem(pem, Some(PW)).unwrap();
            assert!(k.public.same_as(&erin().key));
            assert_eq!(read_pem(pem, None).unwrap_err(), KeyError::NeedsPassword);
            assert_eq!(read_pem(pem, Some("wrong")).unwrap_err(), KeyError::WrongPassword);
        }
        let ec = read_pem(include_str!("../testdata/import-key-ec-pkcs8-aes256.pem"), Some(PW)).unwrap();
        let plain = read_pem(include_str!("../testdata/import-key-ec-pkcs8.pem"), None).unwrap();
        assert_eq!(ec.public, plain.public);
    }

    /// A key protected with two million PBKDF2 iterations is refused as too costly, before a password is asked for
    /// and whatever password is given: an attacker could otherwise make the app spin.
    #[test]
    fn encrypted_pkcs8_with_too_many_iterations_is_refused() {
        let pem = include_str!("../testdata/import-key-rsa-pkcs8-costly.pem");
        assert_eq!(read_pem(pem, None).unwrap_err(), KeyError::TooCostly);
        assert_eq!(read_pem(pem, Some(PW)).unwrap_err(), KeyError::TooCostly);
    }

    /// PKCS#1 and SEC1 keys, plain and with OpenSSL's old "Proc-Type: 4,ENCRYPTED" headers.
    #[test]
    fn traditional_openssl_keys_read() {
        let rsa = read_pem(include_str!("../testdata/import-key-rsa-pkcs1.pem"), None).unwrap();
        assert!(rsa.public.same_as(&erin().key));
        for pem in [
            include_str!("../testdata/import-key-rsa-pkcs1-aes256.pem"),
            include_str!("../testdata/import-key-rsa-pkcs1-des3.pem"),
        ] {
            assert!(pem.contains("Proc-Type: 4,ENCRYPTED"));
            assert_eq!(read_pem(pem, Some(PW)).unwrap().pkcs8, rsa.pkcs8);
            assert_eq!(read_pem(pem, None).unwrap_err(), KeyError::NeedsPassword);
            assert_eq!(read_pem(pem, Some("wrong")).unwrap_err(), KeyError::WrongPassword);
        }
        let ec = read_pem(include_str!("../testdata/import-key-ec-sec1.pem"), None).unwrap();
        let ec_pkcs8 = read_pem(include_str!("../testdata/import-key-ec-pkcs8.pem"), None).unwrap();
        assert_eq!(ec.public, ec_pkcs8.public);
        let ec_enc = read_pem(include_str!("../testdata/import-key-ec-sec1-aes128.pem"), Some(PW)).unwrap();
        assert_eq!(ec_enc.public, ec.public);
        assert_eq!(
            read_pem(include_str!("../testdata/import-key-ec-sec1-aes128.pem"), Some("wrong")).unwrap_err(),
            KeyError::WrongPassword
        );
    }

    /// Old-style encryption with a cipher this program doesn't know, or with the DEK-Info line missing, is unreadable.
    #[test]
    fn traditional_keys_with_an_unknown_cipher_are_unreadable() {
        let pem = include_str!("../testdata/import-key-rsa-pkcs1-aes256.pem");
        let camellia = pem.replace("AES-256-CBC", "CAMELLIA-256-CBC");
        assert_eq!(read_pem(&camellia, Some(PW)).unwrap_err(), KeyError::Unreadable);
        let no_info: String = pem.lines().filter(|l| !l.starts_with("DEK-Info")).map(|l| format!("{l}\n")).collect();
        assert_eq!(read_pem(&no_info, Some(PW)).unwrap_err(), KeyError::Unreadable);
        let no_comma = pem.replacen("AES-256-CBC,", "AES-256-CBC;", 1);
        assert_eq!(read_pem(&no_comma, Some(PW)).unwrap_err(), KeyError::Unreadable);
    }

    /// A DEK-Info line whose IV has a letter outside ASCII in it (a Latin-1 byte in an imported file becomes one)
    /// made the hex reading slice through the middle of that letter and panic. It is a wrong key now, like any IV
    /// that doesn't decrypt.
    #[test]
    fn traditional_key_with_a_non_ascii_iv_is_refused() {
        let pem = include_str!("../testdata/import-key-rsa-pkcs1-aes256.pem");
        let (_, iv) = pem.lines().find_map(|l| l.strip_prefix("DEK-Info: ")).unwrap().split_once(',').unwrap();
        for odd in
            [format!("0\u{e9}{}", &iv[3..]), format!("\u{e9}{}", &iv[2..]), format!("{}\u{20ac}", &iv[..iv.len() - 3])]
        {
            let damaged = pem.replace(iv, &odd);
            assert!(read_pem(&damaged, Some(PW)).is_err());
            assert_eq!(read_pem(&damaged, None).unwrap_err(), KeyError::NeedsPassword);
        }
    }

    /// Something that isn't a key, under a key label, is unreadable rather than a password problem.
    #[test]
    fn garbage_under_a_key_label_is_unreadable() {
        let body = b"not a key";
        assert_eq!(key_from_pem("", "PRIVATE KEY", body, None).unwrap_err(), KeyError::Unreadable);
        assert_eq!(key_from_pem("", "RSA PRIVATE KEY", body, None).unwrap_err(), KeyError::Unreadable);
        assert_eq!(key_from_pem("", "EC PRIVATE KEY", body, None).unwrap_err(), KeyError::Unreadable);
        assert_eq!(key_from_pem("", "ENCRYPTED PRIVATE KEY", body, Some(PW)).unwrap_err(), KeyError::Unreadable);
        // a certificate's DER under a key label
        assert_eq!(key_from_pem("", "PRIVATE KEY", &erin().raw, None).unwrap_err(), KeyError::Unreadable);
    }

    /// PBES2 with a key derivation other than PBKDF2, or a cipher or PRF this program doesn't know, is unreadable;
    /// so is an encryption scheme it doesn't know at all.
    #[test]
    fn unknown_password_schemes_are_unreadable() {
        let params = |kdf: &str, prf: &str, cipher: &str| {
            der::seq(&[
                der::oid("1.2.840.113549.1.5.13"),
                der::seq(&[
                    der::seq(&[
                        der::oid(kdf),
                        der::seq(&[der::octet_string(b"saltsalt"), der::small_int(1), der::algorithm(prf, None)]),
                    ]),
                    der::seq(&[der::oid(cipher), der::octet_string(&[0; 16])]),
                ]),
            ])
        };
        let run = |alg: &[u8]| pbe_decrypt(der::parse(alg).unwrap(), PW, &[0; 16]);
        // the known ones get as far as decrypting (and these zero bytes don't decrypt)
        assert_eq!(run(&params("1.2.840.113549.1.5.12", "1.2.840.113549.2.9", "2.16.840.1.101.3.4.1.42")), Ok(None));
        assert_eq!(run(&params("1.2.840.113549.1.5.12", "1.2.840.113549.2.11", "2.16.840.1.101.3.4.1.2")), Ok(None));
        // scrypt instead of PBKDF2
        assert_eq!(
            run(&params("1.3.6.1.4.1.11591.4.11", "1.2.840.113549.2.9", "2.16.840.1.101.3.4.1.42")),
            Err(KeyError::Unreadable)
        );
        // an unknown PRF
        assert_eq!(
            run(&params("1.2.840.113549.1.5.12", "1.2.3.4", "2.16.840.1.101.3.4.1.42")),
            Err(KeyError::Unreadable)
        );
        // an unknown cipher (AES-256-GCM)
        assert_eq!(
            run(&params("1.2.840.113549.1.5.12", "1.2.840.113549.2.9", "2.16.840.1.101.3.4.1.46")),
            Err(KeyError::Unreadable)
        );
        // PKCS#5 v1.5 MD5 with DES, long retired
        let old = der::seq(&[
            der::oid("1.2.840.113549.1.5.3"),
            der::seq(&[der::octet_string(b"saltsalt"), der::small_int(1)]),
        ]);
        assert_eq!(run(&old), Err(KeyError::Unreadable));
    }

    /// The iteration count: missing means one, above the cap or longer than four bytes is too costly.
    #[test]
    fn iteration_counts_are_capped() {
        let read = |enc: &[u8]| iterations(Some(der::parse(enc).unwrap()));
        assert_eq!(iterations(None), Ok(1));
        assert_eq!(read(&der::small_int(2048)), Ok(2048));
        assert_eq!(read(&der::small_int(MAX_KDF_ITERATIONS)), Ok(MAX_KDF_ITERATIONS));
        assert_eq!(read(&der::small_int(MAX_KDF_ITERATIONS + 1)), Err(KeyError::TooCostly));
        assert_eq!(read(&der::uint(&[1, 0, 0, 0, 0])), Err(KeyError::TooCostly));
    }
}
