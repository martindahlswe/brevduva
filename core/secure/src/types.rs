//! What keys, certificates and verdicts look like (NCMail's secure/types.ts).

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Pgp,
    Smime,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Pgp => "pgp",
            Protocol::Smime => "smime",
        }
    }
    pub fn parse(s: &str) -> Option<Protocol> {
        match s {
            "pgp" => Some(Protocol::Pgp),
            "smime" => Some(Protocol::Smime),
            _ => None,
        }
    }
}

/// A key or certificate as read from a file, before it is stored.
#[derive(Debug, Clone)]
pub struct ParsedKey {
    pub kind: Protocol,
    pub has_private: bool,
    /// Addresses it is issued for (lower case).
    pub emails: Vec<String>,
    pub name: String,
    pub fingerprint: String,
    pub key_ids: Vec<String>,
    /// Milliseconds since 1970.
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
    pub can_sign: bool,
    pub can_encrypt: bool,
    /// Armored public key, or PEM certificate followed by its chain.
    pub public_data: String,
    /// Armored (unlocked) private key, or PKCS#8 PEM. Stored sealed.
    pub private_data: Option<String>,
    pub info: Value,
}

#[derive(Debug, Clone, Default)]
pub struct ParseResult {
    pub keys: Vec<ParsedKey>,
    /// Keys their owner revoked: not to be added, but they mark a copy already kept as revoked.
    pub revoked: Vec<ParsedKey>,
    pub errors: Vec<String>,
    pub needs_password: bool,
}

/// A stored key as the engines need it.
#[derive(Debug, Clone)]
pub struct StoredKey {
    pub id: String,
    pub kind: Protocol,
    pub has_private: bool,
    pub emails: Vec<String>,
    pub name: String,
    pub fingerprint: String,
    pub key_ids: Vec<String>,
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
    pub can_sign: bool,
    pub can_encrypt: bool,
    pub public_data: String,
    pub private_data: Option<String>,
    /// Where a key the app found by itself came from (`info.origin`): "wkd" (their provider) or "autocrypt" (a header
    /// in their mail). None, "created" and the rest: imported or made here.
    pub origin: Option<String>,
}

impl StoredKey {
    /// Only came with someone's mail (Autocrypt): the From header that brought it is not authenticated, so nothing
    /// shows it is theirs. Fine to encrypt to by hand; never enough to vouch for a signature.
    pub fn from_mail_only(&self) -> bool {
        self.origin.as_deref() == Some("autocrypt")
    }

    /// Valid at `at` (milliseconds).
    pub fn usable_at(&self, at: i64) -> bool {
        self.not_before.is_none_or(|b| b <= at) && self.not_after.is_none_or(|a| a >= at)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureStatus {
    /// Checks out, and the signer is trusted or known to you.
    Valid,
    /// Checks out, but nothing vouches for who the signer is.
    Untrusted,
    /// Checks out, but the signer's address differs from the From address.
    Mismatch,
    /// Checks out, but the certificate or key was not valid at the time.
    Expired,
    /// Doesn't check out: altered, or the signature is broken.
    Invalid,
    /// Can't be checked: the signer's key isn't in your list.
    UnknownKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Signer {
    pub name: String,
    pub email: String,
    pub fingerprint: String,
    pub emails: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureInfo {
    pub protocol: Protocol,
    pub status: SignatureStatus,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer: Option<Signer>,
    /// The signer's certificate and chain (PEM), so it can be kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer_data: Option<String>,
    /// A Valid S/MIME signature whose certificate was not checked for revocation: nothing is asked over the network
    /// (that would tell the issuer when you read this sender's mail), and only macOS knows of revoked certificates
    /// without asking. True for a certificate you trust in your contacts, and off the Mac for every Valid one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub revocation_unchecked: bool,
}

impl SignatureInfo {
    pub fn new(protocol: Protocol, status: SignatureStatus, message: impl Into<String>) -> SignatureInfo {
        SignatureInfo {
            protocol,
            status,
            message: message.into(),
            signer: None,
            signer_data: None,
            revocation_unchecked: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EncryptionStatus {
    Decrypted,
    NoKey,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EncryptionInfo {
    pub protocol: Protocol,
    pub status: EncryptionStatus,
    pub message: String,
    /// S/MIME only: false when nothing proves the content came unchanged from the sender.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authenticated: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SecurityInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encryption: Option<EncryptionInfo>,
    /// The signed or encrypted part carried its own header fields (Subject and others, so that they are protected
    /// too): the opened message shows those instead of the outer ones.
    #[serde(skip)]
    pub protected_headers: bool,
}

/// The address in "Name <a@b>", or the text itself, trimmed and lower case.
pub fn addr_of(s: &str) -> String {
    let inner = match (s.find('<'), s.find('<').and_then(|i| s[i + 1..].find('>').map(|j| i + 1 + j))) {
        (Some(i), Some(j)) if j > i + 1 => &s[i + 1..j],
        _ => s,
    };
    inner.trim().to_lowercase()
}

/// Addresses in free text (user IDs), as `[^\s<>,;"()]+@[^\s<>,;"()]+\.[^\s<>,;"()]+` finds them: a run of other
/// characters with an '@' that has something before it and a "x.y" after it is one address, all of it.
pub fn emails_in(text: &str) -> Vec<String> {
    let stop = |c: char| c.is_whitespace() || "<>,;\"()".contains(c);
    text.split(stop)
        .filter(|w| {
            w.char_indices().any(|(i, c)| {
                c == '@' && i > 0 && {
                    let after = &w[i + 1..];
                    after.char_indices().any(|(j, d)| d == '.' && j > 0 && j + 1 < after.len())
                }
            })
        })
        .map(str::to_string)
        .collect()
}

impl ParsedKey {
    /// As stored, under this id.
    pub fn stored(&self, id: &str) -> StoredKey {
        StoredKey {
            id: id.to_string(),
            kind: self.kind,
            has_private: self.has_private,
            emails: self.emails.clone(),
            name: self.name.clone(),
            fingerprint: self.fingerprint.clone(),
            key_ids: self.key_ids.clone(),
            not_before: self.not_before,
            not_after: self.not_after,
            can_sign: self.can_sign,
            can_encrypt: self.can_encrypt,
            public_data: self.public_data.clone(),
            private_data: self.private_data.clone(),
            origin: origin_of(&self.info),
        }
    }
}

/// `info.origin` of a key, if it has one.
pub fn origin_of(info: &Value) -> Option<String> {
    info.get("origin").and_then(Value::as_str).map(str::to_string)
}
