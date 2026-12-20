//! The Web Key Directory (draft-koch-openpgp-webkey-service): where a mail provider publishes its users' OpenPGP keys,
//! and the Web Key Service address a key is sent to for publishing. Only the addresses are worked out here; fetching
//! them is the core's (brevduva-core, `encryption.rs`).
//!
//! A key for `Joe.Doe@Example.ORG` is at
//!  - the advanced method: `https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/<hash>?l=Joe.Doe`
//!  - the direct method, used when there is no `openpgpkey.` host: `https://example.org/.well-known/openpgpkey/hu/<hash>?l=Joe.Doe`
//!
//! where `<hash>` is the SHA-1 of the lower-case local part in z-base-32.

use sha1::{Digest, Sha1};

const ZBASE32: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";

/// z-base-32 (as GnuPG writes it: no padding, the last group cut to the bits there are).
pub fn zbase32(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 8 / 5 + 1);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in data {
        acc = (acc << 8) | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ZBASE32[((acc >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(ZBASE32[((acc << (5 - bits)) & 31) as usize]));
    }
    out
}

/// The `hu` name of a local part: z-base-32 of the SHA-1 of its lower-case form.
pub fn wkd_hash(local: &str) -> String {
    zbase32(&Sha1::digest(local.to_lowercase().as_bytes()))
}

/// Percent-encoding for a query value (everything but the unreserved characters).
fn query_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The two places a key may be published, for an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WkdUrls {
    pub advanced: String,
    pub direct: String,
}

/// Splits `local@domain` into its parts (the domain in lower case), or None when it isn't an address a key could be
/// published for.
pub fn split_address(addr: &str) -> Option<(String, String)> {
    let addr = addr.trim();
    let (local, domain) = addr.rsplit_once('@')?;
    let domain = domain.trim_end_matches('.').to_lowercase();
    let host_ok = !domain.is_empty()
        && domain.contains('.')
        && domain.split('.').all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    if local.is_empty() || !host_ok || local.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some((local.to_string(), domain))
}

/// Where the key of `addr` would be, by either method.
pub fn wkd_urls(addr: &str) -> Option<WkdUrls> {
    let (local, domain) = split_address(addr)?;
    let (hash, l) = (wkd_hash(&local), query_escape(&local));
    Some(WkdUrls {
        advanced: format!("https://openpgpkey.{domain}/.well-known/openpgpkey/{domain}/hu/{hash}?l={l}"),
        direct: format!("https://{domain}/.well-known/openpgpkey/hu/{hash}?l={l}"),
    })
}

/// Where a provider that runs a Web Key Service names its submission address (advanced, then direct).
pub fn submission_address_urls(domain: &str) -> [String; 2] {
    let d = domain.trim().trim_end_matches('.').to_lowercase();
    [
        format!("https://openpgpkey.{d}/.well-known/openpgpkey/{d}/submission-address"),
        format!("https://{d}/.well-known/openpgpkey/submission-address"),
    ]
}

/// The submission address file's content: its first line, when that is an address.
pub fn read_submission_address(body: &str) -> Option<String> {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty())?;
    split_address(line).map(|_| line.to_lowercase())
}

/// Domains that are reserved for examples and tests (RFC 2606, RFC 6761): nothing is ever published there, so they
/// are never looked up.
pub fn reserved_domain(domain: &str) -> bool {
    let d = domain.trim_end_matches('.').to_lowercase();
    let tld = d.rsplit('.').next().unwrap_or("");
    ["test", "example", "invalid", "localhost", "local"].contains(&tld)
        || ["example.com", "example.net", "example.org"].iter().any(|e| d == *e || d.ends_with(&format!(".{e}")))
}

/// The fields of a Web Key Service message (`application/vnd.gnupg.wks`): `name: value` lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WksMessage {
    pub kind: String,
    pub sender: String,
    pub address: String,
    pub fingerprint: String,
    pub nonce: String,
}

/// Reads a confirmation request (or any WKS message) from its text.
pub fn parse_wks(text: &str) -> Option<WksMessage> {
    let mut m = WksMessage::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim().to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "type" => m.kind = v,
            "sender" => m.sender = v.to_lowercase(),
            "address" => m.address = v.to_lowercase(),
            "fingerprint" => m.fingerprint = v.to_uppercase(),
            "nonce" => m.nonce = v,
            _ => {}
        }
    }
    (!m.kind.is_empty()).then_some(m)
}

/// The answer to a confirmation request, as its body.
pub fn confirmation_response(req: &WksMessage) -> String {
    format!(
        "type: confirmation-response\nsender: {}\naddress: {}\nfingerprint: {}\nnonce: {}\n",
        req.sender, req.address, req.fingerprint, req.nonce
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_the_drafts_example() {
        // draft-koch-openpgp-webkey-service, section 3.1
        assert_eq!(wkd_hash("Joe.Doe"), "iy9q119eutrkn8s1mk4r39qejnbu3n5q");
        assert_eq!(wkd_hash("joe.doe"), "iy9q119eutrkn8s1mk4r39qejnbu3n5q");
        assert_eq!(zbase32(&[]), "");
        // 20 bytes make 32 characters
        assert_eq!(wkd_hash("a").len(), 32);
    }

    #[test]
    fn urls_by_both_methods() {
        let u = wkd_urls("Joe.Doe@Example.ORG").unwrap();
        assert_eq!(
            u.advanced,
            "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
        assert_eq!(
            u.direct,
            "https://example.org/.well-known/openpgpkey/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
        let odd = wkd_urls("a+b c@x.se");
        assert!(odd.is_none(), "a space is no address");
        assert!(wkd_urls("a+b@x.se").unwrap().direct.ends_with("?l=a%2Bb"));
        assert!(wkd_urls("nobody").is_none());
        assert!(wkd_urls("a@localhost").is_none());
        assert!(wkd_urls("a@exa_mple.com").is_none());
    }

    #[test]
    fn submission_addresses() {
        assert_eq!(
            submission_address_urls("Example.org")[0],
            "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/submission-address"
        );
        assert_eq!(
            submission_address_urls("example.org")[1],
            "https://example.org/.well-known/openpgpkey/submission-address"
        );
        assert_eq!(
            read_submission_address("\n key-submission@Example.org\n").as_deref(),
            Some("key-submission@example.org")
        );
        assert_eq!(read_submission_address("<html>"), None);
        assert!(reserved_domain("example.com") && reserved_domain("mail.test") && reserved_domain("sub.example.org"));
        assert!(!reserved_domain("posteo.de"));
    }

    #[test]
    fn wks_messages() {
        let req = parse_wks("type: confirmation-request\nsender: key-submission@example.org\naddress: joe@example.org\nfingerprint: abcd\nnonce: 123\n").unwrap();
        assert_eq!(req.kind, "confirmation-request");
        assert_eq!(req.fingerprint, "ABCD");
        let back = confirmation_response(&req);
        assert!(back.starts_with("type: confirmation-response\n"));
        assert!(back.contains("nonce: 123\n") && back.contains("address: joe@example.org\n"));
        assert_eq!(parse_wks("hello"), None);
    }
}
