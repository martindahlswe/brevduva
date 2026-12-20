//! Autocrypt Level 1 (<https://autocrypt.org/level1.html>): the `Autocrypt:` header that carries the sender's public key
//! in every message, and the rules for keeping what it says about a peer (newest message wins, `last_seen`).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// One valid `Autocrypt:` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocryptHeader {
    /// The address it is for (lower case).
    pub addr: String,
    /// `prefer-encrypt=mutual`.
    pub prefer_encrypt: bool,
    /// The key, as binary OpenPGP packets.
    pub keydata: Vec<u8>,
}

/// Reads one header value (folded or not). None when it isn't valid: no `addr` or `keydata`, or an unknown attribute
/// that doesn't start with `_`.
pub fn parse(value: &str) -> Option<AutocryptHeader> {
    let mut addr = None;
    let mut prefer = false;
    let mut keydata = None;
    for attr in value.split(';') {
        let attr = attr.trim();
        if attr.is_empty() {
            continue;
        }
        let (name, v) = attr.split_once('=')?;
        let (name, v) = (name.trim().to_ascii_lowercase(), v.trim());
        match name.as_str() {
            "addr" => addr = Some(v.trim_matches(['<', '>']).to_lowercase()),
            "prefer-encrypt" => prefer = v.eq_ignore_ascii_case("mutual"),
            "keydata" => {
                let clean: String = v.chars().filter(|c| !c.is_whitespace()).collect();
                keydata = Some(STANDARD.decode(clean).ok()?);
            }
            n if n.starts_with('_') => {}
            _ => return None,
        }
    }
    let (addr, keydata) = (addr?, keydata?);
    if !addr.contains('@') || keydata.is_empty() {
        return None;
    }
    Some(AutocryptHeader { addr, prefer_encrypt: prefer, keydata })
}

/// The header that counts for a message from `from`: exactly one valid one for that address. Several (or one for
/// another address) count as none.
pub fn pick(values: &[&str], from: &str) -> Option<AutocryptHeader> {
    let from = from.trim().to_lowercase();
    let mut found: Vec<AutocryptHeader> = values.iter().filter_map(|v| parse(v)).filter(|h| h.addr == from).collect();
    if found.len() == 1 { found.pop() } else { None }
}

/// The header line (without the line break at its end), folded at 78 characters.
pub fn emit(addr: &str, prefer_encrypt: bool, keydata: &[u8]) -> String {
    let mut out = format!("Autocrypt: addr={}; ", addr.trim().to_lowercase());
    if prefer_encrypt {
        out.push_str("prefer-encrypt=mutual; ");
    }
    out.push_str("keydata=");
    let b64 = STANDARD.encode(keydata);
    for (i, chunk) in b64.as_bytes().chunks(76).enumerate() {
        if i > 0 || out.len() + chunk.len() > 78 {
            out.push_str("\r\n ");
        }
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
    }
    out
}

/// What is kept about a peer (Autocrypt's `peers[addr]`, without the key itself). Times are milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerState {
    pub last_seen: i64,
    pub autocrypt_timestamp: i64,
    pub prefer_encrypt: bool,
}

/// What a message changes about its sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerChange {
    /// Nothing (an older message, or no header and nothing kept).
    Nothing,
    /// A message without a header, newer than any seen: only `last_seen` moves.
    Seen(i64),
    /// A header newer than the one kept: this key and state replace what was there.
    Key(PeerState),
}

/// Autocrypt's update rules for one message from a peer, dated `effective` (the Date header, never later than now).
pub fn update(old: Option<&PeerState>, header: Option<&AutocryptHeader>, effective: i64) -> PeerChange {
    // "If the message's effective date is older than the peers[from-addr].last_seen, then no changes are required"
    if old.is_some_and(|o| effective < o.last_seen) {
        return PeerChange::Nothing;
    }
    match (old, header) {
        (_, Some(h)) if old.is_none_or(|o| effective > o.autocrypt_timestamp) => PeerChange::Key(PeerState {
            last_seen: effective,
            autocrypt_timestamp: effective,
            prefer_encrypt: h.prefer_encrypt,
        }),
        (Some(o), None) if effective > o.last_seen => PeerChange::Seen(effective),
        _ => PeerChange::Nothing,
    }
}

/// Autocrypt's 35 days: a key that hasn't come with the peer's mail for longer than this (while their mail kept coming
/// without it) is no longer a reason to suggest encrypting.
pub const STALE_MS: i64 = 35 * 86_400_000;

/// Whether the kept key is still a good reason to encrypt (not "discourage").
pub fn encouraged(s: &PeerState) -> bool {
    s.last_seen <= s.autocrypt_timestamp || s.last_seen - s.autocrypt_timestamp <= STALE_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &[u8] = b"\x98\x33not-really-a-key-but-bytes";

    #[test]
    fn parses_and_emits() {
        let line = emit("Alice@Example.org", true, KEY);
        assert!(line.starts_with("Autocrypt: addr=alice@example.org; prefer-encrypt=mutual; keydata="));
        assert!(line.split("\r\n").all(|l| l.len() <= 78));
        let value = line.trim_start_matches("Autocrypt:").replace("\r\n", "");
        let h = parse(&value).unwrap();
        assert_eq!(
            h,
            AutocryptHeader { addr: "alice@example.org".into(), prefer_encrypt: true, keydata: KEY.to_vec() }
        );
        // a long key is folded
        let long = emit("a@b.se", false, &[7u8; 600]);
        assert!(long.lines().count() > 5);
        assert_eq!(parse(&long.trim_start_matches("Autocrypt:").replace("\r\n", "")).unwrap().keydata, vec![7u8; 600]);
    }

    #[test]
    fn invalid_headers() {
        assert_eq!(parse("addr=a@b.se"), None, "no keydata");
        assert_eq!(parse("keydata=AAAA"), None, "no addr");
        assert_eq!(parse("addr=a@b.se; keydata=!!!"), None, "not base64");
        assert_eq!(parse("addr=a@b.se; type=1; keydata=AAAA"), None, "unknown critical attribute");
        assert!(parse("addr=a@b.se; _venue=x; keydata=AAAA").is_some(), "non-critical attributes are skipped");
        assert!(!parse("addr=a@b.se; prefer-encrypt=nopreference; keydata=AAAA").unwrap().prefer_encrypt);
    }

    #[test]
    fn picks_only_one_for_the_sender() {
        let a = "addr=a@b.se; keydata=AAAA";
        let b = "addr=a@b.se; keydata=BBBB";
        assert!(pick(&[a], "A@B.se").is_some());
        assert!(pick(&[a], "c@b.se").is_none(), "for someone else");
        assert!(pick(&[a, b], "a@b.se").is_none(), "two count as none");
        assert!(pick(&[a, "garbage"], "a@b.se").is_some());
    }

    #[test]
    fn store_rules() {
        let h = AutocryptHeader { addr: "a@b.se".into(), prefer_encrypt: true, keydata: KEY.to_vec() };
        // first header: kept
        let first = PeerState { last_seen: 100, autocrypt_timestamp: 100, prefer_encrypt: true };
        assert_eq!(update(None, Some(&h), 100), PeerChange::Key(first));
        // no header, nothing kept: nothing
        assert_eq!(update(None, None, 100), PeerChange::Nothing);
        // an older message changes nothing, with or without a header
        assert_eq!(update(Some(&first), Some(&h), 50), PeerChange::Nothing);
        assert_eq!(update(Some(&first), None, 50), PeerChange::Nothing);
        // a newer message without one moves last_seen only
        assert_eq!(update(Some(&first), None, 200), PeerChange::Seen(200));
        let seen = PeerState { last_seen: 200, ..first };
        // a newer header replaces the key (and prefer-encrypt)
        let nopref = AutocryptHeader { prefer_encrypt: false, ..h.clone() };
        assert_eq!(
            update(Some(&seen), Some(&nopref), 300),
            PeerChange::Key(PeerState { last_seen: 300, autocrypt_timestamp: 300, prefer_encrypt: false })
        );
        // a header older than the last message seen changes nothing either
        assert_eq!(update(Some(&seen), Some(&h), 150), PeerChange::Nothing);
        // stale: their mail kept coming without the key for more than 35 days
        assert!(encouraged(&first));
        assert!(encouraged(&PeerState { last_seen: 100 + STALE_MS, ..first }));
        assert!(!encouraged(&PeerState { last_seen: 101 + STALE_MS, ..first }));
    }
}
