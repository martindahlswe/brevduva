//! X.509 certificates, read with [`crate::der`], and shown the way Node's `X509Certificate` shows them (NCMail's
//! messages quote its subject and validity texts), and the signature algorithms S/MIME needs: RSA (PKCS#1 v1.5 and
//! PSS), ECDSA on P-256, P-384 and P-521, and Ed25519.

use sha1::Sha1;
use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};

use crate::der::{self, CONTEXT, Node, UNIVERSAL};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hash {
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub fn from_oid(oid: &str) -> Option<Hash> {
        Some(match oid {
            "1.3.14.3.2.26" => Hash::Sha1,
            "2.16.840.1.101.3.4.2.4" => Hash::Sha224,
            "2.16.840.1.101.3.4.2.1" => Hash::Sha256,
            "2.16.840.1.101.3.4.2.2" => Hash::Sha384,
            "2.16.840.1.101.3.4.2.3" => Hash::Sha512,
            _ => return None,
        })
    }
    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Hash::Sha1 => Sha1::digest(data).to_vec(),
            Hash::Sha224 => Sha224::digest(data).to_vec(),
            Hash::Sha256 => Sha256::digest(data).to_vec(),
            Hash::Sha384 => Sha384::digest(data).to_vec(),
            Hash::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
    fn pkcs1(self) -> rsa::Pkcs1v15Sign {
        match self {
            Hash::Sha1 => rsa::Pkcs1v15Sign::new::<Sha1>(),
            Hash::Sha224 => rsa::Pkcs1v15Sign::new::<Sha224>(),
            Hash::Sha256 => rsa::Pkcs1v15Sign::new::<Sha256>(),
            Hash::Sha384 => rsa::Pkcs1v15Sign::new::<Sha384>(),
            Hash::Sha512 => rsa::Pkcs1v15Sign::new::<Sha512>(),
        }
    }
    /// Checks an RSA-PSS signature over the digest `h` with this hash and salt length.
    fn verify_pss(self, k: &rsa::PublicKey, h: &[u8], sig: &[u8], salt: usize) -> bool {
        match self {
            Hash::Sha1 => k.verify(rsa::Pss::<Sha1>::new_with_salt(salt), h, sig),
            Hash::Sha224 => k.verify(rsa::Pss::<Sha224>::new_with_salt(salt), h, sig),
            Hash::Sha256 => k.verify(rsa::Pss::<Sha256>::new_with_salt(salt), h, sig),
            Hash::Sha384 => k.verify(rsa::Pss::<Sha384>::new_with_salt(salt), h, sig),
            Hash::Sha512 => k.verify(rsa::Pss::<Sha512>::new_with_salt(salt), h, sig),
        }
        .is_ok()
    }
}

/// A public key, as far as these checks need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublicKey {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
        pss: bool,
    },
    /// Curve OID and the uncompressed or compressed point.
    Ec {
        curve: String,
        point: Vec<u8>,
    },
    Ed25519(Vec<u8>),
    Other(String),
}

pub const P256: &str = "1.2.840.10045.3.1.7";
pub const P384: &str = "1.3.132.0.34";
pub const P521: &str = "1.3.132.0.35";

impl PublicKey {
    /// From a SubjectPublicKeyInfo.
    pub fn from_spki(spki: Node<'_>) -> der::Result<PublicKey> {
        let alg = spki.child(0)?;
        let oid = alg.child(0)?.oid()?;
        let bits = spki.child(1)?;
        let key = bits.body.get(1..).ok_or(der::DerError("empty key"))?;
        Ok(match oid.as_str() {
            "1.2.840.113549.1.1.1" | "1.2.840.113549.1.1.10" => {
                let k = der::parse(key)?;
                PublicKey::Rsa {
                    n: k.child(0)?.uint().to_vec(),
                    e: k.child(1)?.uint().to_vec(),
                    pss: oid.ends_with(".10"),
                }
            }
            "1.2.840.10045.2.1" => {
                PublicKey::Ec { curve: alg.child(1).and_then(|c| c.oid()).unwrap_or_default(), point: key.to_vec() }
            }
            "1.3.101.112" => PublicKey::Ed25519(key.to_vec()),
            o => PublicKey::Other(o.to_string()),
        })
    }

    /// Node's asymmetricKeyType.
    pub fn kind(&self) -> String {
        match self {
            PublicKey::Rsa { pss: false, .. } => "rsa".into(),
            PublicKey::Rsa { pss: true, .. } => "rsa-pss".into(),
            PublicKey::Ec { .. } => "ec".into(),
            PublicKey::Ed25519(_) => "ed25519".into(),
            PublicKey::Other(o) => match o.as_str() {
                "1.3.101.113" => "ed448".into(),
                "1.2.840.10040.4.1" => "dsa".into(),
                "1.2.840.10046.2.1" => "dh".into(),
                "1.3.101.110" => "x25519".into(),
                "1.3.101.111" => "x448".into(),
                _ => String::new(),
            },
        }
    }

    pub fn is_rsa(&self) -> bool {
        matches!(self, PublicKey::Rsa { .. })
    }

    /// "rsa 2048", "ec prime256v1", "ed25519", as NCMail shows the algorithm.
    pub fn describe(&self) -> String {
        match self {
            PublicKey::Rsa { n, .. } => {
                // saturating: an empty modulus (a broken key) is 0 bits, not 0 - 8
                let bits = (n.len() * 8).saturating_sub(n.first().map_or(8, |b| b.leading_zeros() as usize));
                format!("{} {bits}", self.kind())
            }
            PublicKey::Ec { curve, .. } => {
                let name = match curve.as_str() {
                    P256 => "prime256v1",
                    P384 => "secp384r1",
                    P521 => "secp521r1",
                    "1.3.132.0.10" => "secp256k1",
                    "1.3.36.3.3.2.8.1.1.7" => "brainpoolP256r1",
                    "1.3.36.3.3.2.8.1.1.11" => "brainpoolP384r1",
                    "1.3.36.3.3.2.8.1.1.13" => "brainpoolP512r1",
                    other => other,
                };
                format!("ec {name}")
            }
            _ => self.kind(),
        }
    }

    pub fn rsa(&self) -> Option<rsa::PublicKey> {
        match self {
            PublicKey::Rsa { n, e, .. } => {
                // public numbers, so variable time is fine; without DER's leading zero, so the size is the key's
                let num = |b: &[u8]| {
                    rsa::BoxedUint::from_be_slice_vartime(&b[b.iter().position(|&x| x != 0).unwrap_or(b.len())..])
                };
                rsa::PublicKey::new(num(n), num(e)).ok()
            }
            _ => None,
        }
    }

    /// Checks `sig` over `data`. `pss` asks for RSA-PSS with this salt length (also used whenever the key is an
    /// RSA-PSS key).
    pub fn verify(&self, hash: Hash, data: &[u8], sig: &[u8], pss: Option<usize>) -> bool {
        match self {
            PublicKey::Rsa { pss: pss_key, .. } => {
                let Some(k) = self.rsa() else { return false };
                let h = hash.digest(data);
                if pss.is_some() || *pss_key {
                    let salt = pss.unwrap_or(h.len());
                    hash.verify_pss(&k, &h, sig, salt) || (pss.is_none() && hash.verify_pss(&k, &h, sig, 0))
                } else {
                    k.verify(hash.pkcs1(), &h, sig).is_ok()
                }
            }
            PublicKey::Ec { curve, point } => {
                use ecdsa::signature::hazmat::PrehashVerifier;
                let h = hash.digest(data);
                match curve.as_str() {
                    P256 => {
                        let (Ok(k), Ok(s)) =
                            (p256::ecdsa::VerifyingKey::from_sec1_bytes(point), p256::ecdsa::Signature::from_der(sig))
                        else {
                            return false;
                        };
                        k.verify_prehash(&h, &s).is_ok()
                    }
                    P384 => {
                        let (Ok(k), Ok(s)) =
                            (p384::ecdsa::VerifyingKey::from_sec1_bytes(point), p384::ecdsa::Signature::from_der(sig))
                        else {
                            return false;
                        };
                        k.verify_prehash(&h, &s).is_ok()
                    }
                    P521 => {
                        let (Ok(k), Ok(s)) =
                            (p521::ecdsa::VerifyingKey::from_sec1_bytes(point), p521::ecdsa::Signature::from_der(sig))
                        else {
                            return false;
                        };
                        k.verify_prehash(&h, &s).is_ok()
                    }
                    _ => false,
                }
            }
            PublicKey::Ed25519(_) | PublicKey::Other(_) => false,
        }
    }

    /// Ed25519 over the message itself (no digest).
    pub fn verify_ed25519(&self, data: &[u8], sig: &[u8]) -> bool {
        let PublicKey::Ed25519(k) = self else { return false };
        let (Ok(k), Ok(s)) = (<[u8; 32]>::try_from(k.as_slice()), <[u8; 64]>::try_from(sig)) else { return false };
        let Ok(vk) = ed25519_dalek::VerifyingKey::from_bytes(&k) else { return false };
        vk.verify_strict(data, &ed25519_dalek::Signature::from_bytes(&s)).is_ok()
    }

    /// Compares keys by their material (a certificate and its private key).
    pub fn same_as(&self, other: &PublicKey) -> bool {
        match (self, other) {
            (PublicKey::Rsa { n: a, e: b, .. }, PublicKey::Rsa { n: c, e: d, .. }) => a == c && b == d,
            (PublicKey::Ec { curve: a, point: p }, PublicKey::Ec { curve: b, point: q }) => {
                a == b && uncompressed(a, p) == uncompressed(b, q)
            }
            (a, b) => a == b,
        }
    }
}

fn uncompressed(curve: &str, p: &[u8]) -> Option<Vec<u8>> {
    use p256::elliptic_curve::sec1::ToSec1Point;
    Some(match curve {
        P256 => p256::PublicKey::from_sec1_bytes(p).ok()?.to_sec1_point(false).as_bytes().to_vec(),
        P384 => p384::PublicKey::from_sec1_bytes(p).ok()?.to_sec1_point(false).as_bytes().to_vec(),
        P521 => p521::PublicKey::from_sec1_bytes(p).ok()?.to_sec1_point(false).as_bytes().to_vec(),
        _ => p.to_vec(),
    })
}

/// One attribute of a name: its type, ASN.1 string tag and value bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Atv {
    pub oid: String,
    pub tag: u32,
    pub value: Vec<u8>,
}

impl Atv {
    pub fn text(&self) -> String {
        Node { class: UNIVERSAL, constructed: false, tag: self.tag, raw: &[], body: &self.value }.text()
    }
}

/// A distinguished name: its RDNs in order, each a set of attributes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Name {
    pub rdns: Vec<Vec<Atv>>,
    pub raw: Vec<u8>,
}

fn short_name(oid: &str) -> Option<&'static str> {
    Some(match oid {
        "2.5.4.3" => "CN",
        "2.5.4.6" => "C",
        "2.5.4.7" => "L",
        "2.5.4.8" => "ST",
        "2.5.4.9" => "street",
        "2.5.4.10" => "O",
        "2.5.4.11" => "OU",
        "2.5.4.12" => "title",
        "2.5.4.13" => "description",
        "2.5.4.15" => "businessCategory",
        "2.5.4.17" => "postalCode",
        "2.5.4.4" => "SN",
        "2.5.4.5" => "serialNumber",
        "2.5.4.41" => "name",
        "2.5.4.42" => "GN",
        "2.5.4.43" => "initials",
        "2.5.4.44" => "generationQualifier",
        "2.5.4.46" => "dnQualifier",
        "2.5.4.65" => "pseudonym",
        "2.5.4.97" => "organizationIdentifier",
        "2.5.4.20" => "telephoneNumber",
        "2.5.4.16" => "postalAddress",
        "1.2.840.113549.1.9.1" => "emailAddress",
        "0.9.2342.19200300.100.1.25" => "DC",
        "0.9.2342.19200300.100.1.1" => "UID",
        "1.3.6.1.4.1.311.60.2.1.3" => "jurisdictionC",
        "1.3.6.1.4.1.311.60.2.1.2" => "jurisdictionST",
        "1.3.6.1.4.1.311.60.2.1.1" => "jurisdictionL",
        _ => return None,
    })
}

/// A value escaped as OpenSSL's RFC 2253 printing does (and control characters as \XX).
fn escape(v: &str) -> String {
    let chars: Vec<char> = v.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        let edge_space = *c == ' ' && (i == 0 || i == chars.len() - 1);
        if matches!(c, ',' | '+' | '"' | '\\' | '<' | '>' | ';') || (i == 0 && *c == '#') || edge_space {
            out.push('\\');
            out.push(*c);
        } else if (*c as u32) < 0x20 || *c as u32 == 0x7f {
            out.push_str(&format!("\\{:02X}", *c as u32));
        } else {
            out.push(*c);
        }
    }
    out
}

impl Name {
    pub fn read(n: Node<'_>) -> der::Result<Name> {
        let mut rdns = Vec::new();
        for set in n.children()? {
            let mut atvs = Vec::new();
            for atv in set.children()? {
                let v = atv.child(1)?;
                atvs.push(Atv { oid: atv.child(0)?.oid()?, tag: v.tag, value: v.body.to_vec() });
            }
            rdns.push(atvs);
        }
        Ok(Name { rdns, raw: n.raw.to_vec() })
    }

    /// As Node prints it: one RDN per line, "type=value", several values in one RDN joined by " + ".
    pub fn text(&self) -> String {
        self.rdns
            .iter()
            .map(|rdn| {
                rdn.iter()
                    .map(|a| {
                        format!(
                            "{}={}",
                            short_name(&a.oid).map(str::to_string).unwrap_or_else(|| a.oid.clone()),
                            escape(&a.text())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" + ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The same name, as OpenSSL compares names: strings case-folded with runs of spaces made one.
    fn canonical(&self) -> Vec<Vec<(String, String)>> {
        self.rdns
            .iter()
            .map(|rdn| {
                let mut v: Vec<(String, String)> = rdn
                    .iter()
                    .map(|a| {
                        let t = a.text();
                        (a.oid.clone(), t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase())
                    })
                    .collect();
                v.sort();
                v
            })
            .collect()
    }

    pub fn matches(&self, other: &Name) -> bool {
        self.raw == other.raw || self.canonical() == other.canonical()
    }
}

/// "CN=..." from a printed name (NCMail's `cn`).
pub fn cn(name: &str) -> String {
    name.split('\n').find_map(|l| l.strip_prefix("CN=")).map(|v| v.trim().to_string()).unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct Extension {
    pub oid: String,
    pub critical: bool,
    pub value: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Cert {
    pub raw: Vec<u8>,
    pub tbs: Vec<u8>,
    pub serial: Vec<u8>,
    pub issuer: Name,
    pub subject: Name,
    /// Milliseconds since 1970.
    pub not_before: i64,
    pub not_after: i64,
    pub key: PublicKey,
    pub extensions: Vec<Extension>,
    pub sig_alg: String,
    pub sig_params: Vec<u8>,
    pub signature: Vec<u8>,
}

fn time_of(n: Node<'_>) -> der::Result<i64> {
    let s = String::from_utf8_lossy(n.body).to_string();
    let bad = der::DerError("bad time");
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    let (year, rest) = match n.tag {
        der::UTC_TIME => {
            let y: i16 = digits.get(0..2).ok_or(bad.clone())?.parse().map_err(|_| bad.clone())?;
            (if y < 50 { 2000 + y } else { 1900 + y }, &digits[2..])
        }
        _ => (digits.get(0..4).ok_or(bad.clone())?.parse().map_err(|_| bad.clone())?, &digits[4..]),
    };
    let num = |r: std::ops::Range<usize>| -> i8 { rest.get(r).and_then(|x| x.parse().ok()).unwrap_or(0) };
    // from the calendar, so that 99991231235959Z (no end, RFC 5280 4.1.2.5) is read too; a leap second is not a time
    let t = brevduva_time::DateTime::new(year, num(0..2), num(2..4), num(4..6), num(6..8), num(8..10), 0)
        .map_err(|_| bad)?;
    Ok(brevduva_time::utc_wall_ms(t))
}

/// "Sep  1 00:00:00 2009 GMT", as OpenSSL prints a time.
pub fn time_text(ms: i64) -> String {
    brevduva_time::utc_datetime(ms).map(|_| brevduva_time::format_utc(ms, "%b %e %H:%M:%S %Y GMT")).unwrap_or_default()
}

/// The extensions this program reads, or may pass over even when critical: basic constraints, key usage, extended
/// key usage, subject and issuer alternative names, name constraints, key identifiers, policies and their
/// constraints, CRL distribution points, authority information access.
const UNDERSTOOD_EXTENSIONS: &[&str] = &[
    "2.5.29.19",
    "2.5.29.15",
    "2.5.29.37",
    "2.5.29.17",
    "2.5.29.18",
    "2.5.29.30",
    "2.5.29.14",
    "2.5.29.35",
    "2.5.29.32",
    "2.5.29.33",
    "2.5.29.36",
    "2.5.29.54",
    "2.5.29.31",
    "1.3.6.1.5.5.7.1.1",
];

/// A CA's name constraints: the ones this program checks are on e-mail addresses (rfc822Name) and on the subject
/// (directoryName).
#[derive(Debug, Clone, Default)]
pub struct NameConstraints {
    /// The kinds of names constrained (GeneralName tags: 1 rfc822Name, 2 dNSName, 4 directoryName, …).
    pub forms: Vec<u32>,
    pub permitted: Vec<String>,
    pub excluded: Vec<String>,
    pub permitted_dirs: Vec<Name>,
    pub excluded_dirs: Vec<Name>,
    /// Something in the extension could not be read: nothing under the CA should be accepted.
    pub unreadable: bool,
}

/// Whether `email` falls within the rfc822Name constraint `c` (RFC 5280 §4.2.1.10): a whole mailbox, every mailbox at
/// one host, or (starting with a dot) every mailbox at hosts within a domain.
pub fn email_within(c: &str, email: &str) -> bool {
    let email = email.to_lowercase();
    let Some((_, host)) = email.rsplit_once('@') else { return false };
    if c.contains('@') {
        c == email
    } else if c.starts_with('.') {
        host.ends_with(c)
    } else {
        host == c
    }
}

/// Whether `name` lies within the directoryName constraint `base`: it starts with the base's RDNs.
fn name_within(base: &Name, name: &Name) -> bool {
    let same = |a: &Vec<Atv>, b: &Vec<Atv>| {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(x, y)| x.oid == y.oid && x.text().trim().to_lowercase() == y.text().trim().to_lowercase())
    };
    base.rdns.len() <= name.rdns.len() && base.rdns.iter().zip(&name.rdns).all(|(a, b)| same(a, b))
}

impl NameConstraints {
    /// Whether a certificate with these e-mail addresses, this subject and these kinds of alternative names may be
    /// issued under these constraints. A kind of name constrained that this program doesn't check (DNS names, IP
    /// addresses, …) is refused when the certificate has names of that kind; an unreadable extension, always.
    pub fn allow(&self, emails: &[String], subject: &Name, alt_forms: &[u32]) -> bool {
        if self.unreadable || self.forms.iter().any(|f| *f != 1 && *f != 4 && alt_forms.contains(f)) {
            return false;
        }
        let emails_ok = emails.iter().all(|e| {
            (self.permitted.is_empty() || self.permitted.iter().any(|c| email_within(c, e)))
                && !self.excluded.iter().any(|c| email_within(c, e))
        });
        let dir_ok = subject.rdns.is_empty()
            || ((self.permitted_dirs.is_empty() || self.permitted_dirs.iter().any(|b| name_within(b, subject)))
                && !self.excluded_dirs.iter().any(|b| name_within(b, subject)));
        emails_ok && dir_ok
    }
}

const EMAIL_OID: &str = "1.2.840.113549.1.9.1";
pub const EMAIL_PROTECTION: &str = "1.3.6.1.5.5.7.3.4";
pub const ANY_EKU: &str = "2.5.29.37.0";

impl Cert {
    pub fn from_der(data: &[u8]) -> der::Result<Cert> {
        let top = der::parse(data)?;
        let parts = top.children()?;
        if parts.len() != 3 {
            return Err(der::DerError("not a certificate"));
        }
        let tbs = parts[0];
        let f = tbs.children()?;
        let at = usize::from(f.first().is_some_and(|x| x.is_context(0)));
        let get = |i: usize| f.get(at + i).copied().ok_or(der::DerError("short certificate"));
        let validity = get(3)?;
        let mut extensions = Vec::new();
        if let Some(e) = f.iter().find(|x| x.is_context(3)) {
            for ext in e.child(0)?.children()? {
                let c = ext.children()?;
                let critical = c.len() == 3 && c[1].body.first().is_some_and(|b| *b != 0);
                // an empty SEQUENCE has no OID: an error, not a panic (certificates come inside any signed mail)
                let oid = c.first().ok_or(der::DerError("empty extension"))?.oid()?;
                extensions.push(Extension {
                    oid,
                    critical,
                    value: c.last().map(|v| v.body.to_vec()).unwrap_or_default(),
                });
            }
        }
        let sig_alg = parts[1];
        Ok(Cert {
            raw: top.raw.to_vec(),
            tbs: tbs.raw.to_vec(),
            serial: get(0)?.body.to_vec(),
            issuer: Name::read(get(2)?)?,
            subject: Name::read(get(4)?)?,
            not_before: time_of(validity.child(0)?)?,
            not_after: time_of(validity.child(1)?)?,
            key: PublicKey::from_spki(get(5)?)?,
            extensions,
            sig_alg: sig_alg.child(0)?.oid()?,
            sig_params: sig_alg.children()?.get(1).map(|p| p.raw.to_vec()).unwrap_or_default(),
            signature: parts[2].body.get(1..).unwrap_or_default().to_vec(),
        })
    }

    /// A PEM certificate (the first in the text).
    pub fn from_pem(text: &str) -> der::Result<Cert> {
        let b = pem_blocks(text).into_iter().find(|b| is_cert_label(&b.0)).ok_or(der::DerError("no certificate"))?;
        Cert::from_der(&b.1)
    }

    pub fn pem(&self) -> String {
        to_pem("CERTIFICATE", &self.raw)
    }

    pub fn fingerprint(&self) -> String {
        hex_upper(&Sha256::digest(&self.raw))
    }

    pub fn ext(&self, oid: &str) -> Option<&Extension> {
        self.extensions.iter().find(|e| e.oid == oid)
    }

    /// basicConstraints cA.
    pub fn is_ca(&self) -> bool {
        self.basic_constraints().is_some_and(|(ca, _)| ca)
    }

    fn basic_constraints(&self) -> Option<(bool, Option<u64>)> {
        let e = self.ext("2.5.29.19")?;
        let n = der::parse(&e.value).ok()?;
        let c = n.children().ok()?;
        let ca = c.iter().any(|x| x.is(UNIVERSAL, 1) && x.body.first().is_some_and(|b| *b != 0));
        let len = c.iter().find(|x| x.is(UNIVERSAL, der::INTEGER)).and_then(|x| x.small());
        Some((ca, len))
    }

    /// The key usage bits (bit 0 = digitalSignature), when the extension is there.
    pub fn key_usage(&self) -> Option<u16> {
        let e = self.ext("2.5.29.15")?;
        let n = der::parse(&e.value).ok()?;
        let b = n.body.get(1..)?;
        Some(u16::from(*b.first().unwrap_or(&0)) | (u16::from(*b.get(1).unwrap_or(&0)) << 8))
    }

    /// Bit `n` of the key usage as numbered in RFC 5280 (0 digitalSignature … 5 keyCertSign).
    pub fn key_usage_bit(&self, n: u8) -> Option<bool> {
        self.key_usage().map(|bits| {
            let byte = (bits >> (8 * u16::from(n / 8))) as u8;
            byte & (0x80 >> (n % 8)) != 0
        })
    }

    /// The extended key usage OIDs (Node's `keyUsage`), when the extension is there.
    pub fn eku(&self) -> Option<Vec<String>> {
        let e = self.ext("2.5.29.37")?;
        let n = der::parse(&e.value).ok()?;
        Some(n.children().ok()?.iter().filter_map(|o| o.oid().ok()).collect())
    }

    /// Node's serialNumber: upper-case hex.
    pub fn serial_hex(&self) -> String {
        let mut b = self.serial.as_slice();
        while b.len() > 1 && b[0] == 0 {
            b = &b[1..];
        }
        let h = hex_upper(b);
        let t = h.trim_start_matches('0');
        if t.is_empty() {
            "0".into()
        } else if t.len() % 2 == 1 {
            format!("0{t}")
        } else {
            t.to_string()
        }
    }

    /// The certificate's own addresses: emailAddress attributes of the subject and rfc822Name entries of the subject
    /// alternative name (NCMail's certEmails).
    pub fn emails(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut add = |s: String| {
            let s = s.trim().to_lowercase();
            if !out.contains(&s) {
                out.push(s);
            }
        };
        for rdn in &self.subject.rdns {
            for a in rdn {
                if a.oid == EMAIL_OID {
                    add(a.text());
                }
            }
        }
        if let Some(e) = self.ext("2.5.29.17")
            && let Ok(n) = der::parse(&e.value)
            && let Ok(names) = n.children()
        {
            for g in names {
                if g.class == CONTEXT && g.tag == 1 {
                    add(String::from_utf8_lossy(g.body).into_owned());
                }
            }
        }
        let ok = |c: char| !(c.is_whitespace() || "@<>,;\"()".contains(c));
        out.into_iter()
            .filter(|e| {
                let Some((local, domain)) = e.split_once('@') else { return false };
                !local.is_empty()
                    && local.chars().all(ok)
                    && domain.chars().all(ok)
                    && domain.rfind('.').is_some_and(|d| d > 0 && d + 1 < domain.len())
            })
            .collect()
    }

    /// Whether the certificate has a critical extension this program doesn't know: such a certificate must not be
    /// relied on (RFC 5280 §4.2).
    pub fn unknown_critical(&self) -> bool {
        self.extensions.iter().any(|e| e.critical && !UNDERSTOOD_EXTENSIONS.contains(&e.oid.as_str()))
    }

    /// The name constraints of a CA certificate (RFC 5280 §4.2.1.10). None without the extension.
    pub fn name_constraints(&self) -> Option<NameConstraints> {
        let e = self.ext("2.5.29.30")?;
        let mut out = NameConstraints::default();
        let Ok(n) = der::parse(&e.value) else { return Some(NameConstraints { unreadable: true, ..out }) };
        for part in n.children().unwrap_or_default() {
            let excluded = part.is_context(1);
            if !part.is_context(0) && !excluded {
                out.unreadable = true;
                continue;
            }
            for subtree in part.children().unwrap_or_default() {
                let Some(base) =
                    subtree.children().ok().and_then(|c| c.into_iter().next()).filter(|b| b.class == CONTEXT)
                else {
                    out.unreadable = true;
                    continue;
                };
                if !out.forms.contains(&base.tag) {
                    out.forms.push(base.tag);
                }
                let (emails, dirs) = if excluded {
                    (&mut out.excluded, &mut out.excluded_dirs)
                } else {
                    (&mut out.permitted, &mut out.permitted_dirs)
                };
                match base.tag {
                    1 => emails.push(String::from_utf8_lossy(base.body).trim().to_lowercase()),
                    4 => match base.child(0).and_then(Name::read) {
                        Ok(name) => dirs.push(name),
                        Err(_) => out.unreadable = true,
                    },
                    _ => {}
                }
            }
        }
        Some(out)
    }

    /// The kinds of names (GeneralName tags) in the subject alternative name.
    pub fn alt_name_forms(&self) -> Vec<u32> {
        let Some(n) = self.ext("2.5.29.17").and_then(|e| der::parse(&e.value).ok()) else { return Vec::new() };
        let mut forms: Vec<u32> =
            n.children().unwrap_or_default().iter().filter(|g| g.class == CONTEXT).map(|g| g.tag).collect();
        forms.dedup();
        forms
    }

    /// Whether `issuer` could have issued this certificate (OpenSSL's X509_check_issued): the names match, the
    /// authority key identifier fits, and the issuer may sign certificates.
    pub fn issued_by(&self, issuer: &Cert) -> bool {
        if !issuer.subject.matches(&self.issuer) {
            return false;
        }
        if let Some(akid) = self.ext("2.5.29.35")
            && let Ok(n) = der::parse(&akid.value)
            && let Ok(c) = n.children()
        {
            if let Some(kid) = c.iter().find(|x| x.is_context(0))
                && let Some(skid) =
                    issuer.ext("2.5.29.14").and_then(|e| der::parse(&e.value).ok().map(|s| s.body.to_vec()))
                && kid.body != skid.as_slice()
            {
                return false;
            }
            if let Some(serial) = c.iter().find(|x| x.is_context(2))
                && serial.body != issuer.serial.as_slice()
            {
                return false;
            }
        }
        issuer.key_usage_bit(5) != Some(false)
    }

    /// Whether `key` made this certificate's signature. Not with SHA-1 (sha1WithRSA, ecdsa-with-SHA1, RSA-PSS over
    /// SHA-1): SHA-1 collisions can be made to order, so such a signature no longer shows who issued the certificate.
    pub fn signed_by(&self, key: &PublicKey) -> bool {
        let (hash, pss) = match self.sig_alg.as_str() {
            "1.2.840.113549.1.1.14" | "1.2.840.10045.4.3.1" => (Hash::Sha224, None),
            "1.2.840.113549.1.1.11" | "1.2.840.10045.4.3.2" => (Hash::Sha256, None),
            "1.2.840.113549.1.1.12" | "1.2.840.10045.4.3.3" => (Hash::Sha384, None),
            "1.2.840.113549.1.1.13" | "1.2.840.10045.4.3.4" => (Hash::Sha512, None),
            "1.2.840.113549.1.1.10" => match pss_params(&self.sig_params) {
                Some((h, salt)) => (h, Some(salt)),
                None => return false,
            },
            "1.3.101.112" => return key.verify_ed25519(&self.tbs, &self.signature),
            _ => return false,
        };
        if hash == Hash::Sha1 {
            return false;
        }
        let is_ec_alg = self.sig_alg.starts_with("1.2.840.10045.");
        if is_ec_alg != matches!(key, PublicKey::Ec { .. }) {
            return false;
        }
        key.verify(hash, &self.tbs, &self.signature, pss)
    }
}

/// RSASSA-PSS parameters: the hash and the salt length (defaults SHA-1 and 20).
pub fn pss_params(raw: &[u8]) -> Option<(Hash, usize)> {
    let mut hash = Hash::Sha1;
    let mut salt = 20;
    if raw.is_empty() {
        return Some((hash, salt));
    }
    let n = der::parse(raw).ok()?;
    if n.is(UNIVERSAL, der::NULL) {
        return Some((hash, salt));
    }
    for p in n.children().ok()? {
        if p.is_context(0) {
            hash = Hash::from_oid(&p.child(0).ok()?.child(0).ok()?.oid().ok()?)?;
        } else if p.is_context(2) {
            salt = p.child(0).ok()?.small()? as usize;
        }
    }
    Some((hash, salt))
}

pub fn hex_upper(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// NCMail's /BEGIN (X509 |TRUSTED )?CERTIFICATE/ on a block.
pub fn is_cert_label(l: &str) -> bool {
    l.starts_with("CERTIFICATE") || l.starts_with("X509 CERTIFICATE") || l.starts_with("TRUSTED CERTIFICATE")
}

/// PEM blocks: (label, decoded body, whole block text). Headers inside a block (Proc-Type…) are kept in the text only.
pub fn pem_blocks(text: &str) -> Vec<(String, Vec<u8>, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(a) = rest.find("-----BEGIN ") {
        let from = &rest[a..];
        let label_end = from[11..].find("-----").map(|i| i + 11);
        let Some(le) = label_end else { break };
        let label = &from[11..le];
        if !label.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ') || label.is_empty() {
            rest = &from[11..];
            continue;
        }
        let Some(e) = from[le..].find("-----END ") else { break };
        let e = le + e;
        let Some(ee) = from[e + 9..].find("-----") else { break };
        let end_label = &from[e + 9..e + 9 + ee];
        if !end_label.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ') || end_label.is_empty()
        {
            rest = &from[e + 9..];
            continue;
        }
        let whole = &from[..e + 9 + ee + 5];
        let inner = &from[le + 5..e];
        let b64: String = inner
            .lines()
            .filter(|l| !l.contains(':'))
            .collect::<String>()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        out.push((label.to_string(), crate::mime::node_base64(b64.as_bytes()), whole.to_string()));
        rest = &from[e + 9 + ee + 5..];
    }
    out
}

/// The certificates in a text, as PEM blocks (NCMail's certPems).
pub fn cert_pems(text: &str) -> Vec<Cert> {
    pem_blocks(text).into_iter().filter(|b| is_cert_label(&b.0)).filter_map(|b| Cert::from_der(&b.1).ok()).collect()
}

pub fn to_pem(label: &str, der: &[u8]) -> String {
    use base64::Engine;
    let s = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = s.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cert(pem: &str) -> Cert {
        Cert::from_pem(pem).unwrap()
    }

    fn erin() -> Cert {
        cert(include_str!("../testdata/import-erin.pem"))
    }

    fn ca() -> Cert {
        cert(include_str!("../testdata/import-ca.pem"))
    }

    fn ms(y: i16, m: i8, d: i8) -> i64 {
        brevduva_time::utc_wall_ms(brevduva_time::Date::new(y, m, d).unwrap().at(0, 0, 0, 0))
    }

    /// The certificates the tests take apart, as DER: RSA and EC, people and CAs, with and without extensions.
    fn samples() -> Vec<Vec<u8>> {
        let mut all: Vec<Vec<u8>> = [
            include_str!("../testdata/import-erin.pem"),
            include_str!("../testdata/import-ca.pem"),
            include_str!("../testdata/import-erin-future.pem"),
            include_str!("../testdata/ec-prime256v1.pem"),
            include_str!("../testdata/smime-dave.pem"),
        ]
        .iter()
        .map(|p| cert(p).raw)
        .collect();
        // the chain holds name constraints, a critical extension nobody knows and EKUs
        all.extend(cert_pems(include_str!("../testdata/smime-chain.pem")).into_iter().map(|c| c.raw));
        all
    }

    /// Everything a parsed certificate is asked for when it is imported, shown or checked.
    fn use_all_of(c: &Cert, other: &Cert) {
        let _ = (
            c.subject.text(),
            c.issuer.text(),
            c.emails(),
            c.eku(),
            c.is_ca(),
            c.serial_hex(),
            c.fingerprint(),
            c.pem(),
        );
        let _ =
            (c.name_constraints(), c.alt_name_forms(), c.unknown_critical(), c.issued_by(other), other.issued_by(c));
        let _ = (c.key.describe(), c.key.kind(), c.key.rsa(), time_text(c.not_before), time_text(c.not_after));
        let _ = (0..10).map(|n| c.key_usage_bit(n)).collect::<Vec<_>>();
        let _ = pss_params(&c.sig_params);
    }

    /// A certificate whose validity ended in 2021 reads, with its dates as written (UTCTime).
    #[test]
    fn expired_certificate_keeps_its_dates() {
        let c = cert(include_str!("../testdata/import-erin-expired.pem"));
        assert_eq!(c.not_before, ms(2020, 1, 1));
        assert_eq!(c.not_after, ms(2021, 1, 1));
        assert_eq!(time_text(c.not_after), "Jan  1 00:00:00 2021 GMT");
    }

    /// Dates from 2050 on are written as GeneralizedTime: a certificate valid only from 2125 reads as such.
    #[test]
    fn not_yet_valid_certificate_keeps_its_dates() {
        let c = cert(include_str!("../testdata/import-erin-future.pem"));
        assert_eq!(c.not_before, ms(2125, 1, 1));
        assert_eq!(c.not_after, ms(2126, 1, 1));
        assert!(c.not_before > brevduva_time::now_ms());
    }

    /// Two-digit years: 50 to 99 are the 1900s, 00 to 49 the 2000s (RFC 5280 §4.1.2.5.1); nonsense is an error.
    #[test]
    fn times_are_read_as_rfc_5280_says() {
        let utc = |s: &str| time_of(der::parse(&der::element(UNIVERSAL, false, der::UTC_TIME, s.as_bytes())).unwrap());
        let general = |s: &str| {
            time_of(der::parse(&der::element(UNIVERSAL, false, der::GENERALIZED_TIME, s.as_bytes())).unwrap())
        };
        assert_eq!(utc("500101000000Z"), Ok(ms(1950, 1, 1)));
        assert_eq!(utc("491231000000Z"), Ok(ms(2049, 12, 31)));
        assert_eq!(general("20500101000000Z"), Ok(ms(2050, 1, 1)));
        assert_eq!(utc("261219123456Z"), Ok(ms(2026, 12, 19) + ((12 * 60 + 34) * 60 + 56) * 1000));
        assert!(utc("261319000000Z").is_err(), "month 13");
        assert!(utc("260230000000Z").is_err(), "30 February");
        assert!(utc("261219250000Z").is_err(), "hour 25");
        assert!(utc("261219123460Z").is_err(), "a leap second");
        assert_eq!(general("99991231235959Z"), Ok(253_402_300_799_000), "no end (RFC 5280 4.1.2.5)");
        assert_eq!(general("00000101000000Z"), Ok(-62_167_219_200_000));
        assert_eq!(time_text(253_402_300_799_000), "Dec 31 23:59:59 9999 GMT");
        assert_eq!(time_text(1_251_763_200_000), "Sep  1 00:00:00 2009 GMT");
        assert_eq!(time_text(253_402_300_800_000), "");
        assert!(utc("2").is_err());
        assert!(general("202").is_err());
        assert!(utc("").is_err());
    }

    /// Key usage: Erin's ordinary certificate signs and encrypts, the signing-only one doesn't encrypt, and one
    /// without the extension says nothing (None), which callers take as no restriction.
    #[test]
    fn key_usage_is_read_or_missing() {
        let e = erin();
        assert_eq!((e.key_usage_bit(0), e.key_usage_bit(2), e.key_usage_bit(5)), (Some(true), Some(true), Some(false)));
        let s = cert(include_str!("../testdata/import-erin-sign-only.pem"));
        assert_eq!((s.key_usage_bit(0), s.key_usage_bit(2)), (Some(true), Some(false)));
        let none = cert(include_str!("../testdata/import-erin-no-key-usage.pem"));
        assert_eq!(none.key_usage(), None);
        assert_eq!(none.key_usage_bit(0), None);
        assert_eq!(none.eku(), None);
        // the CA signs certificates (bit 5) and CRLs (bit 6), and nothing else
        let c = ca();
        assert_eq!((c.key_usage_bit(0), c.key_usage_bit(5), c.key_usage_bit(6)), (Some(false), Some(true), Some(true)));
        // a key usage of nine bits: decipherOnly lives in the second byte
        let mut nine = e.clone();
        nine.extensions.retain(|x| x.oid != "2.5.29.15");
        nine.extensions.push(Extension { oid: "2.5.29.15".into(), critical: true, value: vec![3, 3, 7, 0x80, 0x80] });
        assert_eq!(
            (nine.key_usage_bit(0), nine.key_usage_bit(8), nine.key_usage_bit(1)),
            (Some(true), Some(true), Some(false))
        );
    }

    #[test]
    fn extended_key_usage_is_read() {
        assert_eq!(erin().eku(), Some(vec![EMAIL_PROTECTION.to_string()]));
        assert_eq!(
            cert(include_str!("../testdata/import-erin-web-only.pem")).eku(),
            Some(vec!["1.3.6.1.5.5.7.3.1".to_string()])
        );
    }

    /// The addresses come from the subject's emailAddress and the alternative name, each once, in lower case; a
    /// certificate for a web server has none.
    #[test]
    fn email_addresses_are_found() {
        assert_eq!(erin().emails(), vec!["erin@example.test".to_string()]);
        let web = cert(include_str!("../testdata/import-erin-no-email.pem"));
        assert!(web.emails().is_empty());
        assert_eq!(web.alt_name_forms(), vec![2]);
        assert_eq!(erin().alt_name_forms(), vec![1]);
    }

    /// Erin's certificate was issued and signed by the CA, and not the other way round; a key that isn't the CA's
    /// didn't sign it.
    #[test]
    fn issuer_and_signature_are_checked() {
        let (e, c) = (erin(), ca());
        assert!(e.issued_by(&c));
        assert!(e.signed_by(&c.key));
        assert!(c.signed_by(&c.key), "the CA is self-signed");
        assert!(!c.issued_by(&e));
        assert!(!e.signed_by(&e.key));
        let ec = cert(include_str!("../testdata/ec-prime256v1.pem"));
        assert!(!e.signed_by(&ec.key), "an EC key for an RSA signature");
        // a signature changed in one bit no longer checks
        let mut bad = e.clone();
        bad.signature[10] ^= 1;
        assert!(!bad.signed_by(&c.key));
        // a signature algorithm this program doesn't know never checks
        let mut odd = e.clone();
        odd.sig_alg = "1.2.3.4".into();
        assert!(!odd.signed_by(&c.key));
    }

    /// RSA-PSS: a signature with the salt it was made with checks, one changed in a bit doesn't, and a PSS key is
    /// checked as PSS without being told (its salt the digest's length).
    #[test]
    fn rsa_pss_signatures_are_checked() {
        use rsa::pkcs8::DecodePrivateKey;
        let pem = include_str!("../testdata/rsa-2048.pem");
        let c = cert(pem);
        let private = pem.find("-----BEGIN PRIVATE KEY-----").map(|i| &pem[i..]).unwrap();
        let k = rsa::PrivateKey::from_pkcs8_pem(private).unwrap();
        let data = b"signed with PSS";
        let h = Hash::Sha256.digest(data);
        let sig = k.sign_with_rng(&mut rand::rng(), rsa::Pss::<Sha256>::new_with_salt(32), &h).unwrap();
        assert!(c.key.verify(Hash::Sha256, data, &sig, Some(32)));
        assert!(!c.key.verify(Hash::Sha256, data, &sig, None), "PKCS#1 v1.5 was asked for");
        assert!(!c.key.verify(Hash::Sha384, data, &sig, Some(32)));
        let mut bad = sig.clone();
        bad[5] ^= 1;
        assert!(!c.key.verify(Hash::Sha256, data, &bad, Some(32)));
        let PublicKey::Rsa { n, e, .. } = c.key.clone() else { panic!("an RSA certificate") };
        let pss_key = PublicKey::Rsa { n, e, pss: true };
        assert!(pss_key.verify(Hash::Sha256, data, &sig, None));
        // and PKCS#1 v1.5 still checks on the same key
        let v15 = k.sign(rsa::Pkcs1v15Sign::new::<Sha256>(), &h).unwrap();
        assert!(c.key.verify(Hash::Sha256, data, &v15, None));
    }

    #[test]
    fn keys_are_described() {
        assert_eq!(erin().key.describe(), "rsa 2048");
        assert_eq!(cert(include_str!("../testdata/ec-prime256v1.pem")).key.describe(), "ec prime256v1");
        assert_eq!(PublicKey::Other("1.3.101.113".into()).describe(), "ed448");
        assert_eq!(PublicKey::Ec { curve: "1.3.132.0.10".into(), point: vec![] }.describe(), "ec secp256k1");
    }

    /// A certificate with an extension that is an empty SEQUENCE (no OID in it) made `Cert::from_der` index past the
    /// end and panic. Certificates come inside any signed mail, so a stranger could send one; it is an error now.
    #[test]
    fn certificate_with_an_empty_extension_is_an_error() {
        let c = erin();
        let tbs = der::parse(&c.tbs).unwrap();
        let empty_ext = der::explicit(3, &der::seq(&[der::seq(&[])]));
        let fields: Vec<Vec<u8>> = tbs
            .children()
            .unwrap()
            .iter()
            .map(|f| if f.is_context(3) { empty_ext.clone() } else { f.raw.to_vec() })
            .collect();
        let top = der::parse(&c.raw).unwrap().children().unwrap();
        let broken = der::seq(&[der::seq(&fields), top[1].raw.to_vec(), top[2].raw.to_vec()]);
        assert!(Cert::from_der(&broken).is_err());
        // the same certificate with its extensions as they were still reads
        let fields: Vec<Vec<u8>> = tbs.children().unwrap().iter().map(|f| f.raw.to_vec()).collect();
        assert!(Cert::from_der(&der::seq(&[der::seq(&fields), top[1].raw.to_vec(), top[2].raw.to_vec()])).is_ok());
    }

    /// An RSA key whose modulus is an empty INTEGER made `describe` take 8 from 0: a panic in a debug build, and a
    /// nonsense bit count ("rsa 18446744073709551608") in a release one. It is 0 bits now.
    #[test]
    fn rsa_key_with_an_empty_modulus_is_described() {
        let rsa_key = der::seq(&[der::element(UNIVERSAL, false, der::INTEGER, &[]), der::small_int(65537)]);
        let bits = der::element(UNIVERSAL, false, der::BIT_STRING, &[&[0u8][..], &rsa_key].concat());
        let spki = der::seq(&[der::algorithm("1.2.840.113549.1.1.1", None), bits]);
        let k = PublicKey::from_spki(der::parse(&spki).unwrap()).unwrap();
        assert_eq!(k.describe(), "rsa 0");
    }

    /// Serial numbers print as Node does: upper-case hex, an even number of digits, no leading zero bytes.
    #[test]
    fn serial_numbers_print_as_node_does() {
        let mut c = erin();
        for (serial, text) in
            [(vec![0x00, 0xab], "AB"), (vec![0x01, 0x02], "0102"), (vec![0x00], "0"), (vec![0x0f], "0F"), (vec![], "0")]
        {
            c.serial = serial;
            assert_eq!(c.serial_hex(), text);
        }
    }

    /// RSASSA-PSS parameters default to SHA-1 and 20 bytes of salt; given ones are read.
    #[test]
    fn pss_parameters_are_read() {
        assert_eq!(pss_params(&[]), Some((Hash::Sha1, 20)));
        assert_eq!(pss_params(&der::null()), Some((Hash::Sha1, 20)));
        let p = der::seq(&[
            der::explicit(0, &der::algorithm("2.16.840.1.101.3.4.2.1", None)),
            der::explicit(2, &der::small_int(32)),
        ]);
        assert_eq!(pss_params(&p), Some((Hash::Sha256, 32)));
        let unknown_hash = der::seq(&[der::explicit(0, &der::algorithm("1.2.3.4", None))]);
        assert_eq!(pss_params(&unknown_hash), None);
        assert_eq!(pss_params(&[0x30]), None);
    }

    /// PEM blocks: labels must be upper-case words, headers are left out of the body, and text around them is passed
    /// over.
    #[test]
    fn pem_blocks_are_found() {
        let erin_pem = include_str!("../testdata/import-erin.pem");
        let text =
            format!("Erin's certificate\n{erin_pem}\n-----BEGIN lower-----\nAAAA\n-----END lower-----\n{erin_pem}");
        let blocks = pem_blocks(&text);
        assert_eq!(blocks.len(), 2);
        assert!(blocks.iter().all(|b| b.0 == "CERTIFICATE" && b.1 == erin().raw));
        let key = include_str!("../testdata/import-key-rsa-pkcs1-aes256.pem");
        let b = &pem_blocks(key)[0];
        assert_eq!(b.0, "RSA PRIVATE KEY");
        assert!(b.2.contains("DEK-Info:"));
        // the body is the key's encrypted bytes, without the header lines
        assert_eq!(b.1.len() % 16, 0);
        assert!(pem_blocks("-----BEGIN CERTIFICATE-----\nAAAA\n").is_empty(), "no end line");
        assert!(cert_pems("no PEM here").is_empty());
        assert!(Cert::from_pem(key).is_err());
    }

    /// Every truncation of real certificates, and a one-bit change in every byte of them, gives a certificate or an
    /// error, and what comes out can be used: nothing panics. (A certificate arrives inside any signed mail, so this
    /// is input from strangers.)
    #[test]
    fn damaged_certificates_never_panic() {
        let other = erin();
        for good in samples() {
            let c = Cert::from_der(&good).unwrap();
            use_all_of(&c, &other);
            for n in 0..good.len() {
                assert!(Cert::from_der(&good[..n]).is_err());
            }
            // one bit per byte, moving along (bit 0 in byte 0, bit 1 in byte 1, …), keeps this to a few seconds
            let mut data = good.clone();
            for i in 0..data.len() {
                data[i] ^= 1 << (i % 8);
                if let Ok(c) = Cert::from_der(&data) {
                    use_all_of(&c, &other);
                }
                data[i] ^= 1 << (i % 8);
            }
        }
    }

    /// Damaged PEM text (cut short anywhere, a character changed, a letter outside ASCII put in) never panics.
    #[test]
    fn damaged_pem_text_never_panics() {
        let text = format!(
            "{}{}",
            include_str!("../testdata/import-key-rsa-pkcs1-aes256.pem"),
            include_str!("../testdata/import-erin.pem")
        );
        let text = &text[..text.len().min(2400)];
        for n in 0..text.len() {
            let _ = cert_pems(&text[..n]);
        }
        let mut chars: Vec<char> = text.chars().collect();
        for i in 0..chars.len() {
            let was = chars[i];
            for c in ['é', '-', '\n', ':', ' '] {
                chars[i] = c;
                let _ = cert_pems(&chars.iter().collect::<String>());
            }
            chars[i] = was;
        }
    }
}
