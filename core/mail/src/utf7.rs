//! IMAP's modified UTF-7 for folder names (RFC 3501 5.1.3): "&" starts base64 of UTF-16 (with "," for "/"), "-" ends
//! it, "&-" is "&".

use base64::Engine;
use base64::alphabet::Alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

fn engine() -> GeneralPurpose {
    let alphabet =
        Alphabet::new("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,").expect("a valid alphabet");
    GeneralPurpose::new(
        &alphabet,
        GeneralPurposeConfig::new()
            .with_encode_padding(false)
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    )
}

/// Put before a character of a server's name that is kept exactly as the server sent it (see [`decode`]); left out
/// when the name is shown ([`display`]). A private-use character, which no real folder name holds.
const KEEP: char = '\u{E000}';

/// The text of one shift's base64, when it is how [`encode`] itself would have written it: valid UTF-16 with no
/// printable ASCII inside (that is sent as itself).
fn shift_text(b64: &str) -> Option<String> {
    let bytes = engine().decode(b64).ok()?;
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16(&units).ok()?;
    if text.is_empty() || text.chars().any(|c| (' '..='~').contains(&c)) || engine().encode(&bytes) != b64 {
        return None;
    }
    Some(text)
}

/// A name as the server sends it, decoded. Brevduva keeps folders by this decoded name and encodes it again for
/// every command, so the two must give back exactly what the server sent: a name some other program wrote in a way
/// [`encode`] would write differently (an "&" without its "-", base64 that isn't UTF-16, printable letters or two
/// shifts in a row in base64, raw 8-bit text) keeps those parts as they came, each character marked with [`KEEP`].
/// `encode(&decode(x)) == x` for every name.
pub fn decode(s: &str) -> String {
    let mut out = String::new();
    let keep = |out: &mut String, part: &str| {
        for c in part.chars() {
            if c == '&' || c == KEEP || !(' '..='~').contains(&c) {
                out.push(KEEP);
            }
            out.push(c);
        }
    };
    let mut rest = s;
    // the last thing taken was a shift: one right after it is not how a single run is written
    let mut after_shift = false;
    while let Some(c) = rest.chars().next() {
        if c != '&' {
            let n = c.len_utf8();
            keep(&mut out, &rest[..n]);
            rest = &rest[n..];
            after_shift = false;
            continue;
        }
        let Some(end) = rest[1..].find('-') else {
            keep(&mut out, rest);
            break;
        };
        let b64 = &rest[1..1 + end];
        let whole = &rest[..end + 2];
        if b64.is_empty() {
            out.push('&');
            after_shift = false;
        } else {
            match shift_text(b64).filter(|_| !after_shift) {
                Some(text) => {
                    out.push_str(&text);
                    after_shift = true;
                }
                None => {
                    keep(&mut out, whole);
                    after_shift = false;
                }
            }
        }
        rest = &rest[end + 2..];
    }
    out
}

/// A name as the server wants it. Characters [`decode`] kept as they came go back unchanged.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    let mut pending: Vec<u16> = Vec::new();
    let flush = |pending: &mut Vec<u16>, out: &mut String| {
        if !pending.is_empty() {
            let bytes: Vec<u8> = pending.iter().flat_map(|u| u.to_be_bytes()).collect();
            out.push('&');
            out.push_str(&engine().encode(bytes));
            out.push('-');
            pending.clear();
        }
    };
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == KEEP {
            flush(&mut pending, &mut out);
            out.extend(chars.next());
        } else if (' '..='~').contains(&c) {
            flush(&mut pending, &mut out);
            if c == '&' { out.push_str("&-") } else { out.push(c) }
        } else {
            let mut buf = [0u16; 2];
            pending.extend_from_slice(c.encode_utf16(&mut buf));
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// A decoded name as it is shown: without the marks of [`decode`].
pub fn display(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == KEEP {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_both_ways() {
        for (raw, name) in [
            ("INBOX", "INBOX"),
            ("Skr&AOQ-p", "Skräp"),
            ("Tom &- Jerry", "Tom & Jerry"),
            ("&ZeVnLIqe-", "日本語"),
            ("Sent", "Sent"),
        ] {
            assert_eq!(decode(raw), name);
            assert_eq!(encode(name), raw);
            assert_eq!(display(name), name);
        }
        // a character outside the basic plane (U+1F600) is a surrogate pair in one shift; runs stay in one shift
        assert_eq!(decode("&2D3eAA-"), "\u{1F600}");
        assert_eq!(encode("\u{1F600}"), "&2D3eAA-");
        assert_eq!(encode("åäö"), "&AOUA5AD2-");
    }

    /// Names some other program wrote in a way this one never would still go back to the server exactly as they
    /// came, so the folder can be opened; they show as close to what the server sent as possible.
    #[test]
    fn odd_names_go_back_unchanged() {
        for (raw, shown) in [
            // "&" without its "-"
            ("Tom & Jerry", "Tom & Jerry"),
            ("Foo&bar", "Foo&bar"),
            // base64 that isn't UTF-16: an odd number of bytes, a lone surrogate, bad characters
            ("&AO-", "&AO-"),
            ("&2D0-", "&2D0-"),
            ("&A*Q-", "&A*Q-"),
            // printable ASCII in base64 ("a"), and two shifts in a row
            ("&AGE-", "&AGE-"),
            ("&AOQ-&AOQ-", "\u{e4}&AOQ-"),
            // raw 8-bit text from a server that doesn't encode
            ("Räkningar", "Räkningar"),
            ("Tab\there", "Tab\there"),
            // the mark itself, sent raw
            ("x\u{E000}y", "x\u{E000}y"),
        ] {
            let d = decode(raw);
            assert_eq!(encode(&d), raw, "{raw:?} -> {d:?}");
            assert_eq!(display(&d), shown, "{raw:?}");
        }
    }

    /// encode(decode(x)) == x for many made-up names: every pairing of a set of tricky pieces.
    #[test]
    fn every_name_goes_back_unchanged() {
        let pieces = [
            "a",
            "&",
            "-",
            "&-",
            "&AOQ-",
            "&AGE-",
            "&2D3eAA-",
            "&2D0-",
            "&ZeVnLIqe-",
            "ä",
            "/",
            "&x",
            "\u{E000}",
            "&A",
            " ",
        ];
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    let raw = format!("{a}{b}{c}");
                    assert_eq!(encode(&decode(&raw)), raw, "{raw:?}");
                }
            }
        }
        // and names written here go there and back too
        for name in ["Skräp", "Tom & Jerry", "日本語/Ärenden", "\u{1F600} fun", "a-b&c"] {
            assert_eq!(decode(&encode(name)), name);
        }
    }
}
