//! The MIME handling signing and encryption need (NCMail's secure/mime.ts): split a message into headers and body,
//! wrap the content in multipart/signed, multipart/encrypted or S/MIME's application/pkcs7-mime, and take such
//! wrappers apart again. Signatures cover exact bytes, so everything works on bytes with CRLF line ends and nothing is
//! re-encoded.

use base64::Engine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
    /// The header as it was, folded lines included, for writing it out again.
    pub raw: String,
}

const CRLF: &str = "\r\n";

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

/// Bytes from a string of chars below 256 (what [`latin1`] made).
pub fn latin1_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u32 as u8).collect()
}

fn crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut prev_cr = false;
    for c in s.chars() {
        if c == '\n' && !prev_cr {
            out.push('\r');
        }
        out.push(c);
        prev_cr = c == '\r';
    }
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The header block (as Latin-1 text) and the body.
pub fn split_message(raw: &[u8]) -> (String, &[u8]) {
    let crlf2 = find(raw, b"\r\n\r\n");
    let lf2 = find(raw, b"\n\n");
    let use_cr = crlf2.is_some() && (lf2.is_none() || crlf2 <= lf2);
    let at = if use_cr { crlf2 } else { lf2 };
    match at {
        None => (latin1(raw), &raw[raw.len()..]),
        Some(at) => (latin1(&raw[..at]), &raw[at + if use_cr { 4 } else { 2 }..]),
    }
}

/// Header block -> headers; folded lines join into one value, and `raw` keeps the original text.
pub fn parse_headers(head: &str) -> Vec<Header> {
    let mut out: Vec<Header> = Vec::new();
    for line in head.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        if (line.starts_with(' ') || line.starts_with('\t'))
            && let Some(h) = out.last_mut()
        {
            h.value.push(' ');
            h.value.push_str(js_trim(line));
            h.raw.push_str(CRLF);
            h.raw.push_str(line);
            continue;
        }
        if let Some(i) = line.find(':')
            && i > 0
        {
            out.push(Header {
                name: js_trim(&line[..i]).to_string(),
                value: js_trim(&line[i + 1..]).to_string(),
                raw: line.to_string(),
            });
        }
    }
    out
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

pub fn header_value<'a>(hs: &'a [Header], name: &str) -> Option<&'a str> {
    hs.iter().find(|h| h.name.to_lowercase() == name).map(|h| h.value.as_str())
}

/// "multipart/signed; protocol=\"x\"; boundary=abc" -> (type, params).
pub fn parse_content_type(v: Option<&str>) -> (String, Vec<(String, String)>) {
    let v = v.unwrap_or("");
    let (t, rest) = v.split_once(';').unwrap_or((v, ""));
    let mut params = Vec::new();
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // a name of word characters or '-', then optional spaces, '=', spaces, and a quoted or bare value
        if b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'-' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'-') {
                i += 1;
            }
            let name = &rest[s..i];
            let mut j = i;
            while j < b.len() && (b[j] as char).is_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == b'=' {
                j += 1;
                while j < b.len() && (b[j] as char).is_whitespace() {
                    j += 1;
                }
                if j < b.len() && b[j] == b'"' {
                    if let Some(e) = rest[j + 1..].find('"') {
                        params.push((name.to_lowercase(), rest[j + 1..j + 1 + e].to_string()));
                        i = j + 2 + e;
                        continue;
                    }
                } else {
                    let s2 = j;
                    while j < b.len() && b[j] != b';' && !(b[j] as char).is_whitespace() {
                        j += 1;
                    }
                    if j > s2 {
                        params.push((name.to_lowercase(), rest[s2..j].to_string()));
                        i = j;
                        continue;
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    (js_trim(t).to_lowercase(), params)
}

pub fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    // a later duplicate wins, as in an object
    params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// Splits a multipart body at its boundary lines; each part is the exact bytes between the delimiters.
///
/// Only the start of each line is compared with the delimiter: looking for it anywhere and then checking for a line
/// start took time in the body's length times the boundary's (which the sender picks, of any length), so one message
/// could keep the reader busy for a long time. This way each byte is looked at about once.
pub fn split_multipart(body: &[u8], boundary: &str) -> Vec<Vec<u8>> {
    let text = body;
    let marker = format!("--{boundary}");
    let m = marker.as_bytes();
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let next_line =
        |from: usize| text.get(from..).and_then(|t| t.iter().position(|&b| b == b'\n')).map(|i| from + i + 1);
    let mut line = Some(0);
    while let Some(pos) = line {
        // a delimiter: at the start of the body or after a line break, then optional "--", spaces or tabs, then a
        // line break or the end
        if !text[pos..].starts_with(m) {
            line = next_line(pos);
            continue;
        }
        let mut e = pos + m.len();
        let close = text.get(e..e + 2) == Some(b"--");
        if close {
            e += 2;
        }
        while e < text.len() && (text[e] == b' ' || text[e] == b'\t') {
            e += 1;
        }
        let ends_line = e == text.len() || text[e] == b'\n' || text.get(e..e + 2) == Some(b"\r\n");
        if !ends_line {
            line = next_line(pos);
            continue;
        }
        // the match includes the line break before it
        let match_start = if pos == 0 {
            0
        } else if pos >= 2 && text[pos - 2] == b'\r' {
            pos - 2
        } else {
            pos - 1
        };
        if let Some(s) = start
            && match_start >= s
        {
            parts.push(text[s..match_start].to_vec());
        }
        if close {
            break;
        }
        start = Some(if text.get(e..e + 2) == Some(b"\r\n") {
            e + 2
        } else if text.get(e) == Some(&b'\n') {
            e + 1
        } else {
            e
        });
        line = next_line(e);
    }
    parts
}

/// The entity that gets signed or encrypted: the message minus its envelope headers. Returns (outer headers, entity).
pub fn entity_of(raw: &[u8]) -> (Vec<Header>, Vec<u8>) {
    let (head, body) = split_message(raw);
    let hs = parse_headers(&head);
    let is_content = |h: &Header| h.name.to_lowercase().starts_with("content-");
    let content: Vec<&Header> = hs.iter().filter(|h| is_content(h)).collect();
    let outer: Vec<Header> = hs.iter().filter(|h| !is_content(h)).cloned().collect();
    let entity_head = content.iter().map(|h| h.raw.as_str()).collect::<Vec<_>>().join(CRLF);
    let mut entity = latin1_bytes(&format!("{entity_head}{CRLF}{CRLF}"));
    entity.extend(latin1_bytes(&crlf(&latin1(body))));
    (outer, entity)
}

pub fn trim_trailing_crlf(b: &[u8]) -> &[u8] {
    let mut n = b.len();
    while n >= 2 && b[n - 2] == 13 && b[n - 1] == 10 {
        n -= 2;
    }
    &b[..n]
}

fn boundary() -> String {
    let mut r = [0u8; 12];
    getrandom::fill(&mut r).expect("random bytes");
    format!("ncmail-{}", r.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn head_block(outer: &[Header]) -> String {
    outer.iter().map(|h| h.raw.as_str()).collect::<Vec<_>>().join(CRLF) + CRLF
}

fn b64_lines(b: &[u8]) -> String {
    let s = base64::engine::general_purpose::STANDARD.encode(b);
    s.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect::<Vec<_>>().join(CRLF)
}

/// A signature to put next to the signed content.
pub struct SignedPart<'a> {
    pub protocol: &'a str,
    pub micalg: &'a str,
    pub sig_type: &'a str,
    pub sig_name: &'a str,
    pub signature: &'a [u8],
    pub base64: bool,
}

/// Line ends to CRLF and no line breaks at the end.
fn tidy_lines(s: &str) -> String {
    let mut t = crlf(&s.replace("\r\n", "\n"));
    while t.ends_with("\r\n") {
        t.truncate(t.len() - 2);
    }
    t
}

/// multipart/signed around `entity`, with the detached signature over the entity's bytes.
pub fn assemble_signed(outer: &[Header], entity: &[u8], o: SignedPart<'_>) -> Vec<u8> {
    let b = boundary();
    let signed = trim_trailing_crlf(entity);
    let sig_part = if o.base64 { b64_lines(o.signature) } else { tidy_lines(&latin1(o.signature)) };
    let mut out = latin1_bytes(&format!(
        "{}Content-Type: multipart/signed; protocol=\"{}\"; micalg={}; boundary=\"{b}\"{CRLF}{CRLF}",
        head_block(outer),
        o.protocol,
        o.micalg
    ));
    out.extend(latin1_bytes(&format!(
        "This is a cryptographically signed message in MIME format.{CRLF}{CRLF}--{b}{CRLF}"
    )));
    out.extend_from_slice(signed);
    out.extend(latin1_bytes(&format!(
        "{CRLF}--{b}{CRLF}Content-Type: {}; name=\"{}\"{CRLF}Content-Disposition: attachment; filename=\"{}\"{CRLF}{}{CRLF}{sig_part}{CRLF}--{b}--{CRLF}",
        o.sig_type,
        o.sig_name,
        o.sig_name,
        if o.base64 { format!("Content-Transfer-Encoding: base64{CRLF}") } else { String::new() }
    )));
    out
}

/// RFC 3156: multipart/encrypted with a control part and the armored ciphertext.
pub fn assemble_pgp_encrypted(outer: &[Header], armored: &str) -> Vec<u8> {
    let b = boundary();
    latin1_bytes(&format!(
        "{}Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"{b}\"{CRLF}{CRLF}\
         This is an OpenPGP/MIME encrypted message (RFC 4880 and 3156){CRLF}{CRLF}--{b}{CRLF}\
         Content-Type: application/pgp-encrypted{CRLF}Content-Description: PGP/MIME version identification{CRLF}{CRLF}Version: 1{CRLF}{CRLF}--{b}{CRLF}\
         Content-Type: application/octet-stream; name=\"encrypted.asc\"{CRLF}Content-Description: OpenPGP encrypted message{CRLF}Content-Disposition: inline; filename=\"encrypted.asc\"{CRLF}{CRLF}\
         {}{CRLF}--{b}--{CRLF}",
        head_block(outer),
        tidy_lines(armored)
    ))
}

/// S/MIME enveloped data: the whole body is one base64 PKCS#7 blob.
pub fn assemble_smime_enveloped(outer: &[Header], der: &[u8]) -> Vec<u8> {
    latin1_bytes(&format!(
        "{}Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=\"smime.p7m\"{CRLF}Content-Transfer-Encoding: base64{CRLF}\
         Content-Disposition: attachment; filename=\"smime.p7m\"{CRLF}{CRLF}{}{CRLF}",
        head_block(outer),
        b64_lines(der)
    ))
}

/// A MIME part (headers and body) to its body bytes, base64 and quoted-printable undone.
pub fn part_body(part: &[u8]) -> (Vec<Header>, Vec<u8>) {
    let (head, body) = split_message(part);
    let headers = parse_headers(&head);
    let enc = header_value(&headers, "content-transfer-encoding").unwrap_or("7bit").to_lowercase();
    if enc == "base64" {
        let clean: Vec<u8> =
            body.iter().copied().filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')).collect();
        return (headers, node_base64(&clean));
    }
    if enc == "quoted-printable" {
        let mut out = Vec::with_capacity(body.len());
        let mut i = 0;
        while i < body.len() {
            if body[i] == b'=' {
                if body.get(i + 1..i + 3) == Some(b"\r\n") {
                    i += 3;
                    continue;
                }
                if body.get(i + 1) == Some(&b'\n') {
                    i += 2;
                    continue;
                }
                if let Some(h) = body.get(i + 1..i + 3)
                    && h.iter().all(u8::is_ascii_hexdigit)
                {
                    out.push(u8::from_str_radix(std::str::from_utf8(h).unwrap_or("0"), 16).unwrap_or(0));
                    i += 3;
                    continue;
                }
            }
            out.push(body[i]);
            i += 1;
        }
        return (headers, out);
    }
    (headers, body.to_vec())
}

/// Base64 as Node's Buffer.from(s, "base64") reads it: stops at the first '=' and ignores leftover bits.
pub fn node_base64(s: &[u8]) -> Vec<u8> {
    let end = s.iter().position(|c| *c == b'=').unwrap_or(s.len());
    let lenient = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let mut t = s[..end].to_vec();
    // a lone character left over is dropped (6 bits make no byte)
    if t.len() % 4 == 1 {
        t.pop();
    }
    lenient.decode(&t).unwrap_or_default()
}

/// What kind of protected message this is, from its Content-Type.
pub fn secure_kind_of(content_type: Option<&str>) -> Option<&'static str> {
    let (t, params) = parse_content_type(content_type);
    let p = |k: &str| param(&params, k).unwrap_or("").to_lowercase();
    match t.as_str() {
        "multipart/signed" => {
            let proto = p("protocol");
            if proto.contains("pgp-signature") {
                Some("pgp-signed")
            } else if proto.contains("pkcs7-signature") {
                Some("smime-signed")
            } else {
                None
            }
        }
        "multipart/encrypted" if p("protocol").contains("pgp-encrypted") => Some("pgp-encrypted"),
        "application/pkcs7-mime" | "application/x-pkcs7-mime" => {
            Some(if p("smime-type") == "signed-data" { "smime-opaque-signed" } else { "smime-encrypted" })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_wraps() {
        let raw = b"From: a@x.test\r\nSubject: Hej\r\nContent-Type: text/plain\r\n\r\nHello\nWorld\n";
        let (outer, entity) = entity_of(raw);
        assert_eq!(outer.len(), 2);
        assert_eq!(entity, b"Content-Type: text/plain\r\n\r\nHello\r\nWorld\r\n");
        let signed = assemble_signed(
            &outer,
            &entity,
            SignedPart {
                protocol: "application/pgp-signature",
                micalg: "pgp-sha256",
                sig_type: "application/pgp-signature",
                sig_name: "signature.asc",
                signature: b"SIG\n",
                base64: false,
            },
        );
        let (head, body) = split_message(&signed);
        let hs = parse_headers(&head);
        assert_eq!(secure_kind_of(header_value(&hs, "content-type")), Some("pgp-signed"));
        let (_, params) = parse_content_type(header_value(&hs, "content-type"));
        let parts = split_multipart(body, param(&params, "boundary").unwrap());
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], b"Content-Type: text/plain\r\n\r\nHello\r\nWorld");
        assert_eq!(part_body(&parts[1]).1, b"SIG");
        assert_eq!(node_base64(b"aGk=x"), b"hi");
    }

    #[test]
    fn delimiters_count_only_at_the_start_of_a_line() {
        let body = b"preamble --b not here\r\n--b\r\none --b\r\n--bx\r\nstill one\n--b  \ntwo\r\n--b--\r\nepilogue";
        let parts = split_multipart(body, "b");
        assert_eq!(parts, vec![b"one --b\r\n--bx\r\nstill one".to_vec(), b"two".to_vec()]);
        assert_eq!(split_multipart(b"--b\r\nonly\r\n--b--", "b"), vec![b"only".to_vec()]);
        assert!(split_multipart(b"", "b").is_empty());
    }

    #[test]
    fn a_long_boundary_is_split_in_time_that_grows_with_the_body_only() {
        let boundary = format!("{}x", "-".repeat(200_000));
        let body = vec![b'-'; 4_000_000];
        let start = std::time::Instant::now();
        assert!(split_multipart(&body, &boundary).is_empty());
        assert!(start.elapsed() < std::time::Duration::from_secs(1), "took {:?}", start.elapsed());
    }
}
