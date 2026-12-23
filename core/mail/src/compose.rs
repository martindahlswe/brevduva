//! Building the messages Brevduva sends and saves as drafts (NCMail does this with nodemailer's MailComposer):
//!  - recipients: exactly one address each, passed on in one canonical form ([`parse_recipient`], recipients.ts)
//!  - plain text alone, or rich text as multipart/alternative with a plain-text version made from it (the signature's
//!    own plain text where it is unchanged, signature.ts); pictures in the text become inline parts (multipart/related,
//!    inlineImages.ts); attachments make it multipart/mixed
//!  - Bcc is kept only in drafts; sent mail must not show it
//!  - read receipts (RFC 8098) built by hand: [`build_mdn`] (mdn.ts)

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::body::html_to_text;

/// Longest rich-text body accepted (pictures in the text included).
pub const MAX_HTML: usize = 11_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub name: String,
    pub address: String,
}

fn email_ok(a: &str) -> bool {
    let bad = |c: char| c.is_whitespace() || "@<>\",;".contains(c);
    let Some((local, domain)) = a.split_once('@') else { return false };
    !local.is_empty()
        && !local.chars().any(bad)
        && domain
            .split_once('.')
            .is_some_and(|(d, tld)| !d.is_empty() && !tld.is_empty() && !d.chars().any(bad) && !tld.chars().any(bad))
}

fn looks_like_address(s: &str) -> bool {
    s.split_whitespace().any(|w| {
        w.split_once('@').is_some_and(|(l, d)| {
            !l.is_empty() && d.split_once('.').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        })
    })
}

/// The one address in `s`: "anna@example.org", "Anna <anna@example.org>" or "\"Anna, A.\" <anna@example.org>". None
/// when it holds none, several, a group, or a name with angle brackets or another address in it (it would show one
/// recipient while the mail goes to another). A name that is the address itself is dropped.
pub fn parse_recipient(s: &str) -> Option<Recipient> {
    if s.contains(['\r', '\n']) || s.matches('<').count() > 1 {
        return None;
    }
    let s = s.trim();
    let (name, address) = if let Some(open) = s.find('<') {
        let close = s[open..].find('>')? + open;
        if !s[close + 1..].trim().is_empty() {
            return None;
        }
        (unquote(s[..open].trim())?, s[open + 1..close].trim().to_string())
    } else {
        // a bare address; "Anna anna@example.org" reads as a name and an address, as nodemailer's parser has it
        let mut words: Vec<&str> = s.split_whitespace().collect();
        let address = words.pop()?.to_string();
        (words.join(" "), address)
    };
    // outside quotes, a comma or semicolon separates recipients, and a colon starts a group
    if !name.is_empty() && !s.trim_start().starts_with('"') && name.contains([',', ';', ':']) {
        return None;
    }
    if !email_ok(&address) || name.contains(['<', '>']) {
        return None;
    }
    // a name with another address in it would show one recipient while the mail goes to another; a name that is just
    // the address itself (Outlook and others write it so) is harmless and left out
    let name = name.trim();
    if name.eq_ignore_ascii_case(&address) {
        return Some(Recipient { name: String::new(), address });
    }
    if looks_like_address(name) {
        return None;
    }
    Some(Recipient { name: name.to_string(), address })
}

/// A display name with its quotes and escapes taken off.
fn unquote(s: &str) -> Option<String> {
    let Some(inner) = s.strip_prefix('"') else { return Some(s.to_string()) };
    let inner = inner.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '"' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// One recipient as header text every parser reads the same way.
pub fn format_recipient(r: &Recipient) -> String {
    if r.name.is_empty() || r.name.trim().eq_ignore_ascii_case(&r.address) {
        r.address.clone()
    } else {
        format!("\"{}\" <{}>", r.name.replace('\\', "\\\\").replace('"', "\\\""), r.address)
    }
}

/// The longest line a header line holding encoded words may have (RFC 2047 §2).
const ENCODED_LINE: usize = 76;
/// The longest a header line should be (RFC 5322 §2.1.1), and the longest it may be.
const LINE: usize = 78;
const MAX_LINE: usize = 998;

/// An RFC 2047 encoded word for header text that isn't plain ASCII, in pieces short enough for a header line. The first
/// piece is shorter, so that it fits after the header's name ("Subject: ", "From: ", ` name="`) on the first line.
pub fn encode_header_text(s: &str) -> String {
    if s.chars().all(|c| (' '..='~').contains(&c)) {
        return s.to_string();
    }
    encoded_words(s)
}

/// `s` as RFC 2047 encoded words (UTF-8, base64), one per line after the first, each line within 78 characters.
fn encoded_words(s: &str) -> String {
    let mut words = Vec::new();
    let mut chunk = String::new();
    for ch in s.chars() {
        // 39 bytes make a word of 64 characters, 45 bytes one of 72 (after the fold's space: 73)
        let room = if words.is_empty() { 39 } else { 45 };
        if chunk.len() + ch.len_utf8() > room {
            words.push(std::mem::take(&mut chunk));
        }
        chunk.push(ch);
    }
    if !chunk.is_empty() {
        words.push(chunk);
    }
    words.iter().map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w))).collect::<Vec<_>>().join("\r\n ")
}

/// A name and address for a header: the name encoded or quoted as needed (and its quotes and backslashes kept, escaped).
pub fn mailbox(name: &str, address: &str) -> String {
    let (name, address) = (one_line(name), one_line(address));
    let (name, address) = (name.trim(), address.trim());
    if name.is_empty() {
        return address.to_string();
    }
    if !name.is_ascii() {
        let n = encode_header_text(name);
        // the address on a line of its own when it won't fit after the last encoded word
        let last = n.rsplit("\r\n").next().unwrap_or(&n).len();
        let gap = if last + address.len() + 3 > ENCODED_LINE { "\r\n " } else { " " };
        return format!("{n}{gap}<{address}>");
    }
    let n = if name.chars().all(|c| c.is_ascii_alphanumeric() || " !#$%&'*+-/=?^_`{|}~".contains(c)) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    };
    format!("{n} <{address}>")
}

/// A header line folded at the separators so no line runs past about 76 characters. A piece already folded inside (an
/// encoded name) is measured by its own lines.
fn header(name: &str, items: &[String], sep: &str) -> String {
    let mut out = format!("{name}: ");
    let mut line = out.len();
    for (i, it) in items.iter().enumerate() {
        let piece = if i + 1 < items.len() { format!("{it}{sep}") } else { it.clone() };
        let first = piece.split("\r\n").next().unwrap_or("").len();
        if i > 0 && line + first > ENCODED_LINE {
            out.push_str("\r\n ");
            line = 1;
        }
        out.push_str(&piece);
        line = match piece.rsplit_once("\r\n") {
            Some((_, last)) => last.len(),
            None => line + piece.len(),
        };
    }
    out
}

/// An unstructured header (the Subject): plain ASCII folded at its spaces so lines stay within 78 characters where it
/// can, anything else (or a word too long to fold) as encoded words.
fn text_header(name: &str, text: &str) -> String {
    let text = one_line(text);
    let encoded = encode_header_text(&text);
    if encoded != text {
        return format!("{name}: {encoded}");
    }
    let mut out = format!("{name}:");
    let mut line = out.len();
    for (i, word) in text.split(' ').enumerate() {
        // folding goes before a space (unfolding takes only the line break away, so the text stays as it was), and
        // never so that a line holds only white space
        if i > 0 && !word.is_empty() && line + 1 + word.len() > LINE && line > name.len() + 1 {
            out.push_str("\r\n");
            line = 0;
        }
        if i > 0 || !word.is_empty() {
            out.push(' ');
            line += 1;
        }
        out.push_str(word);
        line += word.len();
    }
    if out.split("\r\n").any(|l| l.len() > MAX_LINE) {
        // one word longer than a line may be: as encoded words, which may be split anywhere
        let mut words = Vec::new();
        let mut chunk = String::new();
        for ch in text.chars() {
            if chunk.len() >= if words.is_empty() { 39 } else { 45 } {
                words.push(std::mem::take(&mut chunk));
            }
            chunk.push(ch);
        }
        words.push(chunk);
        return format!(
            "{name}: {}",
            words.iter().map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w))).collect::<Vec<_>>().join("\r\n ")
        );
    }
    out
}

/// Text for a header line with every line break and other control character made a space. Any value that comes from
/// a person or another server goes through this (or [`msg_id`]) before it is written into a header: a CR or LF in it
/// would end the line there and start a header line of its own.
pub fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c }).collect()
}

/// A Message-ID as a header carries it: exactly one `<id>`, its angle brackets added when it has none. None for
/// anything else (empty, white space, a line break or another control character, more than one id, very long), so a
/// strange id from a received message is left out of a reply rather than written into its headers.
pub fn msg_id(id: &str) -> Option<String> {
    let id = id.trim();
    let inner = match id.strip_prefix('<') {
        Some(rest) => rest.strip_suffix('>')?,
        None => id,
    };
    let ok = !inner.is_empty()
        && inner.len() <= 900
        && !inner.chars().any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>');
    ok.then(|| format!("<{inner}>"))
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the system's random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What of `s` may stand in a Message-ID: no white space, line breaks, control characters or angle brackets.
fn id_part(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && !c.is_control() && *c != '<' && *c != '>').collect()
}

/// A new Message-ID in the sender's domain.
pub fn new_message_id(from: &str) -> String {
    let domain = id_part(from.rsplit_once('@').map(|(_, d)| d).unwrap_or(""));
    let domain = if domain.is_empty() { "brevduva.local" } else { &domain };
    let h = random_hex(16);
    format!("<{}-{}-{}-{}-{}@{domain}>", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

fn crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
}

/// A text part's body and its Content-Transfer-Encoding: as it is when it's short ASCII lines, else quoted-printable.
fn text_body(s: &str) -> (&'static str, String) {
    let s = crlf(s);
    if s.is_ascii() && s.split("\r\n").all(|l| l.len() <= 76) {
        ("7bit", s)
    } else {
        ("quoted-printable", quoted_printable::encode_to_str(s.as_bytes()))
    }
}

fn base64_lines(b: &[u8]) -> String {
    let e = STANDARD.encode(b);
    e.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).expect("base64 is ASCII")).collect::<Vec<_>>().join("\r\n")
}

/// The longest file name written (in characters): a longer one is shortened, its extension kept.
const MAX_FILENAME: usize = 255;

fn short_filename(name: &str) -> String {
    let name = one_line(name);
    if name.chars().count() <= MAX_FILENAME {
        return name;
    }
    let ext =
        name.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && e.chars().count() <= 16 && !e.contains(' '));
    let keep = MAX_FILENAME - ext.map(|e| e.chars().count() + 1).unwrap_or(0);
    let stem: String = name.chars().take(keep).collect();
    match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem,
    }
}

/// Whether a file name can stand in a header as it is, in quotes.
fn plain_filename(name: &str) -> bool {
    name.chars().all(|c| (' '..='~').contains(&c) && c != '"' && c != '\\')
}

/// The `name` parameter of a file's Content-Type, on a line of its own: quoted as it is when it can be and fits the line,
/// else as RFC 2047 encoded words in the quotes, the form older Outlook and some webmails read (Thunderbird writes the same).
fn name_param(name: &str) -> String {
    if plain_filename(name) && " name=\"\";".len() + name.len() <= LINE {
        format!(";\r\n name=\"{name}\"")
    } else {
        format!(";\r\n name=\"{}\"", encoded_words(name))
    }
}

/// The `filename` parameter of a Content-Disposition, on a line of its own: quoted as it is when it can be and fits the
/// line, else RFC 2231 (UTF-8, percent-encoded), split into numbered pieces (`filename*0*=`, `filename*1*=`…) on lines
/// of their own when it is long, so no line runs past 78 characters.
fn filename_param(name: &str) -> String {
    if plain_filename(name) && " filename=\"\";".len() + name.len() <= LINE {
        return format!(";\r\n filename=\"{name}\"");
    }
    let enc: Vec<String> = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let whole = format!("utf-8''{}", enc.concat());
    // the parameter and the ";" after it on one line
    if " filename*=".len() + whole.len() < LINE {
        return format!(";\r\n filename*={whole}");
    }
    // pieces of at most 60 characters, cut only between whole %XX triplets
    let mut pieces = vec![String::from("utf-8''")];
    for e in enc {
        if pieces.last().is_some_and(|p| p.len() + e.len() > 60) {
            pieces.push(String::new());
        }
        pieces.last_mut().expect("one piece at least").push_str(&e);
    }
    pieces.iter().enumerate().map(|(i, p)| format!(";\r\n filename*{i}*={p}")).collect()
}

/// A Content-Type as given for a file: `type/subtype` (and a charset) when it is one, else application/octet-stream.
fn file_type(ct: &str) -> String {
    let token = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic() && !"()<>@,;:\\\"/[]?=".contains(c));
    let ct = one_line(ct);
    let mut parts = ct.split(';');
    let main = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let ok = main.split_once('/').is_some_and(|(t, s)| token(t) && token(s));
    if !ok {
        return "application/octet-stream".into();
    }
    let charset = parts
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
        .map(|(_, v)| v.trim().trim_matches('"').to_string())
        .filter(|v| token(v));
    match charset {
        Some(c) => format!("{main}; charset={c}"),
        None => main,
    }
}

/// A file attached to a message, or a picture shown in its text (with a `cid`).
#[derive(Debug, Clone)]
pub struct Attachment {
    pub filename: String,
    pub content_type: String,
    pub content: Vec<u8>,
    pub cid: Option<String>,
}

/// A MIME part: its headers and its body (bytes: an attached message is carried exactly as it is).
struct Part {
    headers: Vec<String>,
    body: Vec<u8>,
}

/// A multipart part; `params` are more parameters after the boundary (each starting "; ").
fn multipart(kind: &str, params: &str, parts: Vec<Part>) -> Part {
    let boundary = format!("--_brevduva_{}", random_hex(12));
    let mut body = Vec::new();
    for p in parts {
        body.extend_from_slice(format!("--{boundary}\r\n{}\r\n\r\n", p.headers.join("\r\n")).as_bytes());
        body.extend_from_slice(&p.body);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--").as_bytes());
    Part { headers: vec![format!("Content-Type: multipart/{kind};\r\n boundary=\"{boundary}\"{params}")], body }
}

fn text_part(subtype: &str, s: &str) -> Part {
    let (cte, body) = text_body(s);
    Part {
        headers: vec![
            format!("Content-Type: text/{subtype}; charset=utf-8"),
            format!("Content-Transfer-Encoding: {cte}"),
        ],
        body: body.into_bytes(),
    }
}

/// Bytes with every line break made CRLF (a lone CR or LF too), nothing else changed.
fn crlf_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() + b.len() / 50);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' => {
                out.extend_from_slice(b"\r\n");
                i += if b.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
            }
            b'\n' => {
                out.extend_from_slice(b"\r\n");
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn file_part(a: &Attachment) -> Part {
    let mut ct = file_type(&a.content_type);
    let mut filename = short_filename(&a.filename);
    let (disposition, id) = match &a.cid {
        Some(cid) => ("inline", vec![format!("Content-ID: <{}>", one_line(cid))]),
        None => ("attachment", vec![]),
    };
    // a whole message is attached byte for byte as it is (message/rfc822 may not be base64-encoded); one that can't go
    // as text (a NUL, a line longer than mail allows) is attached as a file instead
    let mut message = None;
    if ct == "message/rfc822" {
        let raw = crlf_bytes(&a.content);
        if !raw.contains(&0) && raw.split(|b| *b == b'\n').all(|l| l.len() <= MAX_LINE + 1) {
            message = Some(raw);
        } else {
            ct = "application/octet-stream".into();
            if !filename.to_ascii_lowercase().ends_with(".eml") {
                filename.push_str(".eml");
            }
        }
    }
    let (cte, body) = match message {
        Some(raw) => (if raw.is_ascii() { "7bit" } else { "8bit" }, raw),
        None => ("base64", base64_lines(&a.content).into_bytes()),
    };
    let mut headers = vec![
        format!("Content-Type: {ct}{}", name_param(&filename)),
        format!("Content-Transfer-Encoding: {cte}"),
        format!("Content-Disposition: {disposition}{}", filename_param(&filename)),
    ];
    headers.extend(id);
    Part { headers, body }
}

/// Everything a message is built from.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub from_name: String,
    pub from_email: String,
    /// Only when replies should go somewhere else than the From address.
    pub reply_to: Option<String>,
    pub to: Vec<Recipient>,
    pub cc: Vec<Recipient>,
    pub bcc: Vec<Recipient>,
    pub subject: String,
    /// The plain text (used alone when there's no `html`).
    pub text: String,
    /// The rich text, pictures already turned into `cid:` references ([`extract_inline_images`]).
    pub html: Option<String>,
    pub message_id: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Ask for a read receipt (Disposition-Notification-To: the sender).
    pub read_receipt: bool,
    /// Pictures in the text (with a cid) and attached files.
    pub attachments: Vec<Attachment>,
    /// Drafts keep Bcc; sent mail must not show it.
    pub keep_bcc: bool,
    /// Milliseconds since 1970.
    pub date_ms: i64,
}

/// How many of a long thread's References are kept: the first (the thread's start) and the latest ones.
const MAX_REFERENCES: usize = 21;

/// A Date header line for `ms` (milliseconds since 1970), in UTC.
pub fn date_line(ms: i64) -> String {
    format!("Date: {}", brevduva_time::format_utc(ms, "%a, %d %b %Y %H:%M:%S +0000"))
}

/// A finished message with its top-level Date set to `ms` (the time it is actually sent): the Date line replaced, or
/// added when there is none. Nothing else changes, and a signature or encryption never covers the top-level headers.
pub fn with_date(raw: &[u8], ms: i64) -> Vec<u8> {
    let end = if raw.starts_with(b"\r\n") {
        0
    } else {
        raw.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 2).unwrap_or(raw.len())
    };
    let (head, rest) = raw.split_at(end);
    let mut out = Vec::with_capacity(raw.len() + 40);
    let mut replaced = false;
    let mut skipping = false;
    for line in head.split_inclusive(|b| *b == b'\n') {
        let folded = line.first().is_some_and(|b| *b == b' ' || *b == b'\t');
        if skipping && folded {
            continue;
        }
        skipping = false;
        if !replaced && line.len() >= 5 && line[..5].eq_ignore_ascii_case(b"date:") {
            out.extend_from_slice(date_line(ms).as_bytes());
            out.extend_from_slice(b"\r\n");
            replaced = true;
            skipping = true;
            continue;
        }
        out.extend_from_slice(line);
    }
    if !replaced {
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(date_line(ms).as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(rest);
    out
}

/// The finished message (RFC 5322).
pub fn build(m: &Outgoing) -> Vec<u8> {
    let list = |v: &[Recipient]| v.iter().map(|r| mailbox(&r.name, &r.address)).collect::<Vec<_>>();
    let mut head = vec![format!("From: {}", mailbox(&m.from_name, &m.from_email))];
    if let Some(r) = m.reply_to.as_deref().filter(|r| !r.trim().is_empty()) {
        head.push(format!("Reply-To: {}", one_line(r).trim()));
    }
    for (name, v) in [("To", &m.to), ("Cc", &m.cc)] {
        if !v.is_empty() {
            head.push(header(name, &list(v), ", "));
        }
    }
    if m.keep_bcc && !m.bcc.is_empty() {
        head.push(header("Bcc", &list(&m.bcc), ", "));
    }
    head.push(text_header("Subject", &m.subject));
    head.push(format!("Message-ID: {}", msg_id(&m.message_id).unwrap_or_else(|| new_message_id(&m.from_email))));
    // ids from a received message (the one replied to): one that isn't a single clean <id> is left out
    if let Some(r) = m.in_reply_to.as_deref().and_then(msg_id) {
        head.push(format!("In-Reply-To: {r}"));
    }
    let mut refs: Vec<String> = m.references.iter().filter_map(|r| msg_id(r)).collect();
    if refs.len() > MAX_REFERENCES {
        // a very long thread: its first message and the latest ones, so the header stays a sensible size
        refs.drain(1..refs.len() - (MAX_REFERENCES - 1));
    }
    if !refs.is_empty() {
        head.push(header("References", &refs, " "));
    }
    if m.read_receipt {
        head.push(format!("Disposition-Notification-To: {}", one_line(&m.from_email).trim()));
    }
    head.push(date_line(m.date_ms));
    head.push("MIME-Version: 1.0".into());

    let (inline, files): (Vec<&Attachment>, Vec<&Attachment>) = m.attachments.iter().partition(|a| a.cid.is_some());
    let mut content = match &m.html {
        None => text_part("plain", &m.text),
        Some(html) => {
            let mut rich = text_part("html", html);
            if !inline.is_empty() {
                // the type parameter names the part shown first (RFC 2387 §3.1)
                rich = multipart(
                    "related",
                    ";\r\n type=\"text/html\"",
                    std::iter::once(rich).chain(inline.iter().map(|a| file_part(a))).collect(),
                );
            }
            multipart("alternative", "", vec![text_part("plain", &m.text), rich])
        }
    };
    if !files.is_empty() {
        content = multipart("mixed", "", std::iter::once(content).chain(files.iter().map(|a| file_part(a))).collect());
    }
    head.extend(content.headers);
    let mut out = format!("{}\r\n\r\n", head.join("\r\n")).into_bytes();
    out.extend_from_slice(&content.body);
    out.extend_from_slice(b"\r\n");
    out
}

/// The pictures kept in the text as data: URLs become inline parts referenced as cid:, the same picture once.
pub fn extract_inline_images(html: &str, domain: &str) -> (String, Vec<Attachment>) {
    let mut images: Vec<(String, Attachment)> = Vec::new();
    let lower = html.to_ascii_lowercase();
    let (mut out, mut at) = (String::with_capacity(html.len()), 0);
    while let Some(start) = lower[at..].find("<img").map(|i| i + at) {
        let Some(end) = html[start..].find('>').map(|i| i + start) else { break };
        let tag = &html[start..=end];
        out.push_str(&html[at..start]);
        let next = lower.as_bytes().get(start + 4).copied();
        out.push_str(&if next.is_some_and(|c| c.is_ascii_whitespace() || c == b'/' || c == b'>') {
            inline_one(tag, domain, &mut images)
        } else {
            tag.to_string()
        });
        at = end + 1;
    }
    out.push_str(&html[at..]);
    (out, images.into_iter().map(|(_, a)| a).collect())
}

/// One <img> tag with a data: picture in its src turned into a cid: reference.
fn inline_one(tag: &str, domain: &str, images: &mut Vec<(String, Attachment)>) -> String {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("src=").map(|i| i + from) {
        from = i + 4;
        if i == 0 || !lower.as_bytes()[i - 1].is_ascii_whitespace() {
            continue;
        }
        let Some(q) = tag[i + 4..].chars().next().filter(|c| *c == '"' || *c == '\'') else { continue };
        let v_start = i + 5;
        let Some(v_end) = tag[v_start..].find(q).map(|e| e + v_start) else { continue };
        let value = &tag[v_start..v_end];
        let Some(rest) = value.get(..5).filter(|p| p.eq_ignore_ascii_case("data:")).map(|_| &value[5..]) else {
            continue;
        };
        let Some((mime, b64)) = rest.split_once(";base64,") else { continue };
        let mime = mime.to_ascii_lowercase();
        let ext = match mime.as_str() {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            _ => continue,
        };
        let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        if !clean.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)) {
            continue;
        }
        let Ok(content) = STANDARD.decode(&clean) else { continue };
        let hash: String = Sha256::digest(&content).iter().take(12).map(|b| format!("{b:02x}")).collect();
        let cid = format!("{hash}@{domain}");
        if !images.iter().any(|(h, _)| *h == hash) {
            let content_type = if mime == "image/jpg" { "image/jpeg".to_string() } else { mime.clone() };
            let filename = format!("image-{}.{ext}", images.len() + 1);
            images.push((hash, Attachment { filename, content_type, content, cid: Some(cid.clone()) }));
        }
        return format!("{}{q}cid:{cid}{q}{}", &tag[..i + 4], &tag[v_end + 1..]);
    }
    tag.to_string()
}

/// The signature block of a message: the editor's (data-signature="true") or one entered as HTML ("html"), found with
/// its closing tag counted: (start, end, inner, as html).
fn find_signature(html: &str) -> Option<(usize, usize, &str, bool)> {
    let lower = html.to_ascii_lowercase();
    let (open, as_html) = [("<div data-signature=\"true\">", false), ("<div data-signature=\"html\">", true)]
        .into_iter()
        .filter_map(|(t, h)| lower.find(t).map(|i| ((i, i + t.len()), h)))
        .min_by_key(|((i, _), _)| *i)?;
    let (start, inner_start) = open;
    let (mut depth, mut at) = (1, inner_start);
    while let Some(i) =
        lower[at..].find("<div").map(|i| i + at).into_iter().chain(lower[at..].find("</div").map(|i| i + at)).min()
    {
        let closing = lower[i..].starts_with("</div");
        let gt = lower[i..].find('>').map(|g| g + i)?;
        if closing {
            if lower[i + 5..gt].trim().is_empty() {
                depth -= 1;
            }
        } else if lower.as_bytes().get(i + 4).is_some_and(|c| c.is_ascii_whitespace() || *c == b'>') {
            depth += 1;
        }
        at = gt + 1;
        if depth == 0 {
            return Some((start, at, &html[inner_start..i], as_html));
        }
    }
    None
}

fn norm(h: &str) -> String {
    let mut s = String::new();
    let mut prev_space = false;
    for c in h.chars() {
        if c.is_whitespace() {
            prev_space = true;
        } else {
            if prev_space && !s.is_empty() && !(s.ends_with('>') && c == '<') {
                s.push(' ');
            }
            prev_space = false;
            s.push(c);
        }
    }
    s
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Plain text as the composer's HTML (must match the page's textToHtml, so a plain-only signature compares equal).
pub fn text_to_html(t: &str) -> String {
    if t.trim().is_empty() {
        return "<p></p>".into();
    }
    // split at two or more line breaks, as the page's t.split(/\n{2,}/)
    let t = t.replace("\r\n", "\n");
    let mut paras = Vec::new();
    let mut rest = t.as_str();
    while let Some(i) = rest.find("\n\n") {
        paras.push(&rest[..i]);
        rest = rest[i..].trim_start_matches('\n');
    }
    paras.push(rest);
    paras.iter().map(|p| format!("<p>{}</p>", esc(p).replace('\n', "<br>"))).collect()
}

/// The plain-text version of a rich-text message. The signature uses its own plain text while it's the configured one
/// (an HTML signature can't be edited in a message, so its plain text always fits); otherwise what is in the message.
pub fn plain_text(html: &str, signature_html: &str, signature_text: &str) -> String {
    const MARK: &str = "@@NCSIG@@";
    let Some((start, end, inner, as_html)) = find_signature(html) else { return html_to_text(html) };
    let configured = if !signature_html.is_empty() {
        signature_html.to_string()
    } else if !signature_text.is_empty() {
        text_to_html(signature_text)
    } else {
        String::new()
    };
    let untouched = !signature_text.is_empty() && (as_html || norm(inner) == norm(&configured));
    let sig = if untouched { signature_text.trim().to_string() } else { html_to_text(inner).trim().to_string() };
    let body = html_to_text(&format!("{}<p>{MARK}</p>{}", &html[..start], &html[end..]));
    body.replacen(MARK, &format!("-- \n{sig}"), 1)
}

/// What a read receipt says and to whom.
pub struct Mdn<'a> {
    pub from_name: &'a str,
    pub from_email: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub original_message_id: Option<&'a str>,
    pub original_date_ms: i64,
    pub date_ms: i64,
}

/// A read receipt sent by hand (multipart/report; report-type=disposition-notification).
pub fn build_mdn(o: &Mdn) -> Vec<u8> {
    let domain = id_part(&o.from_email.rsplit_once('@').map(|(_, d)| d.to_lowercase()).unwrap_or_default());
    let boundary = format!("----=_mdn_{}", random_hex(12));
    let subject = if o.subject.trim().is_empty() { "(no subject)".to_string() } else { o.subject.trim().to_string() };
    let field = |s: &str| {
        s.replace(['\r', '\n'], " ").chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect::<String>()
    };
    let human = [
        format!(
            "This is a read receipt for the message you sent to {} on {} with the subject \"{subject}\".",
            o.from_email,
            brevduva_time::format_utc(o.original_date_ms, "%a, %d %b %Y %H:%M:%S GMT")
        ),
        String::new(),
        "It means the message was shown on the recipient's screen. It does not mean it was read or understood.".into(),
        String::new(),
    ]
    .join("\r\n");
    let mut report =
        vec![format!("Reporting-UA: {domain}; Brevduva"), format!("Final-Recipient: rfc822; {}", field(o.from_email))];
    if let Some(id) = o.original_message_id {
        report.push(format!("Original-Message-ID: {}", field(id)));
    }
    report.extend(["Disposition: manual-action/MDN-sent-manually; displayed".to_string(), String::new()]);
    let (from_name, from_email) = (one_line(o.from_name), one_line(o.from_email));
    let from = if from_name.is_empty() {
        from_email.clone()
    } else if !from_name.is_ascii() {
        format!("{} <{from_email}>", encode_header_text(&from_name))
    } else {
        format!("\"{}\" <{from_email}>", from_name.replace('\\', "\\\\").replace('"', "\\\""))
    };
    let mut head = vec![
        format!("From: {from}"),
        format!("To: {}", one_line(o.to)),
        format!("Subject: {}", encode_header_text(&format!("Read: {}", subject.replace(['\r', '\n'], " ")))),
        format!("Date: {}", brevduva_time::format_utc(o.date_ms, "%a, %d %b %Y %H:%M:%S +0000")),
        format!("Message-ID: <{}@{domain}>", random_hex(16)),
    ];
    if let Some(id) = o.original_message_id {
        head.push(format!("In-Reply-To: {}", field(id)));
        head.push(format!("References: {}", field(id)));
    }
    head.push("MIME-Version: 1.0".into());
    head.push(format!("Content-Type: multipart/report; report-type=disposition-notification; boundary=\"{boundary}\""));
    let parts = [
        head.join("\r\n"),
        String::new(),
        format!("--{boundary}"),
        "Content-Type: text/plain; charset=utf-8".into(),
        "Content-Transfer-Encoding: base64".into(),
        String::new(),
        base64_lines(human.as_bytes()),
        format!("--{boundary}"),
        "Content-Type: message/disposition-notification".into(),
        "Content-Transfer-Encoding: 7bit".into(),
        String::new(),
        report.join("\r\n"),
        format!("--{boundary}--"),
        String::new(),
    ];
    parts.join("\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_lines_are_in_utc() {
        assert_eq!(date_line(1_764_928_800_000), "Date: Fri, 05 Dec 2025 10:00:00 +0000");
        assert_eq!(date_line(0), "Date: Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(date_line(i64::MAX), "Date: Thu, 01 Jan 1970 00:00:00 +0000");
    }

    #[test]
    fn recipients() {
        let r = |s: &str| parse_recipient(s).map(|r| format_recipient(&r));
        assert_eq!(r("anna@example.org").as_deref(), Some("anna@example.org"));
        assert_eq!(r("Anna <anna@example.org>").as_deref(), Some("\"Anna\" <anna@example.org>"));
        assert_eq!(r("\"Berg, Anna\" <anna@example.org>").as_deref(), Some("\"Berg, Anna\" <anna@example.org>"));
        assert_eq!(r("x <evil@x.test> <friend@y.test>"), None);
        assert_eq!(r("friend@y.test <evil@x.test>"), None);
        // the address written as its own name, as Outlook does: kept, without the name
        assert_eq!(r("\"sandro@iver.example\" <Sandro@iver.example>").as_deref(), Some("Sandro@iver.example"));
        assert_eq!(r("\"friend@y.test\" <evil@x.test>"), None);
        assert_eq!(r("a@b.c, d@e.f"), None);
        assert_eq!(r("not an address"), None);
        assert_eq!(r("anna@example.org\r\nBcc: x@y.z"), None);
        assert_eq!(r("Team: a@b.c;"), None);
    }

    #[test]
    fn messages() {
        let mut m = Outgoing {
            from_name: "Åsa".into(),
            from_email: "asa@example.test".into(),
            to: vec![parse_recipient("Bo <bo@example.test>").unwrap()],
            bcc: vec![parse_recipient("hidden@example.test").unwrap()],
            subject: "Räkning".into(),
            text: "Hej\nBo".into(),
            message_id: "<x@example.test>".into(),
            references: vec!["a@example.test".into(), "<b@example.test>".into()],
            date_ms: 1_765_000_000_000,
            ..Default::default()
        };
        let raw = String::from_utf8(build(&m)).unwrap();
        assert!(raw.contains("From: =?UTF-8?B?w4VzYQ==?= <asa@example.test>\r\n"));
        assert!(raw.contains("References: <a@example.test> <b@example.test>\r\n"));
        assert!(!raw.contains("Bcc"));
        assert!(raw.contains("Hej\r\nBo"));
        let p = mail_parser::MessageParser::default().parse(raw.as_bytes()).unwrap();
        assert_eq!(p.subject(), Some("Räkning"));
        m.keep_bcc = true;
        m.html = Some("<p>Hej <img src=\"cid:c1@example.test\"></p>".into());
        m.attachments = vec![
            Attachment {
                filename: "a.png".into(),
                content_type: "image/png".into(),
                content: vec![1, 2],
                cid: Some("c1@example.test".into()),
            },
            Attachment {
                filename: "räkning.pdf".into(),
                content_type: "application/pdf".into(),
                content: b"%PDF".to_vec(),
                cid: None,
            },
        ];
        let raw = build(&m);
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(p.bcc().and_then(|b| b.first()).and_then(|a| a.address()), Some("hidden@example.test"));
        assert_eq!(p.body_html(0).as_deref(), Some("<p>Hej <img src=\"cid:c1@example.test\"></p>"));
        assert_eq!(p.attachments().count(), 2);
        assert!(p.attachments().any(|a| a.attachment_name() == Some("räkning.pdf")));
    }

    /// Every line of a message's header block, split at any CR or LF (as a lenient reader would).
    fn header_lines(raw: &[u8]) -> Vec<String> {
        let s = String::from_utf8_lossy(raw);
        let head = s.split("\r\n\r\n").next().unwrap_or("").to_string();
        head.split(['\r', '\n']).map(str::to_string).collect()
    }

    #[test]
    fn message_ids_are_one_clean_id_or_nothing() {
        assert_eq!(msg_id(" a@x.test ").as_deref(), Some("<a@x.test>"));
        assert_eq!(msg_id("<a@x.test>").as_deref(), Some("<a@x.test>"));
        for bad in [
            "",
            "<>",
            "<a\rX-Added: 1>",
            "<a\n@x.test>",
            "<a b@x.test>",
            "<a@x.test> <b@x.test>",
            "<a@x.test",
            "<a\u{0}@x.test>",
            "<a\u{85}@x.test>",
        ] {
            assert_eq!(msg_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_reply_leaves_out_ids_with_a_line_break_or_white_space() {
        let m = Outgoing {
            from_email: "asa@example.test".into(),
            to: vec![parse_recipient("bo@example.test").unwrap()],
            message_id: "<x@example.test>".into(),
            in_reply_to: Some("<a@x.test\rX-Added: 1>".into()),
            references: vec![
                "<ok@x.test>".into(),
                "<b@x.test\nBcc: evil@x.test>".into(),
                "<c d@x.test>".into(),
                "<e@x.test> <f@x.test>".into(),
            ],
            date_ms: 1_765_000_000_000,
            ..Default::default()
        };
        let raw = build(&m);
        let lines = header_lines(&raw);
        assert!(
            !lines.iter().any(|l| l.starts_with("X-Added") || l.starts_with("Bcc") || l.starts_with("In-Reply-To")),
            "{lines:?}"
        );
        assert!(lines.contains(&"References: <ok@x.test>".to_string()), "{lines:?}");
        // a bad Message-ID of its own is made anew
        let raw = build(&Outgoing { message_id: "<x\r\nX-Evil: 1>".into(), ..m });
        let lines = header_lines(&raw);
        assert!(
            lines.iter().any(|l| l.starts_with("Message-ID: <") && l.ends_with("@example.test>"))
                && !lines.iter().any(|l| l.starts_with("X-Evil")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_line_break_in_a_name_address_or_file_cannot_add_a_header_line() {
        let m = Outgoing {
            from_name: "Anna\r\nX-Evil: 1".into(),
            from_email: "anna@x.test\rX-Evil: 2".into(),
            reply_to: Some("r@x.test\nX-Evil: 3".into()),
            to: vec![Recipient { name: "Bo\rX-Evil: 4".into(), address: "bo@x.test".into() }],
            cc: vec![Recipient { name: String::new(), address: "cc@x.test\r\nX-Evil: 5".into() }],
            subject: "Hi\rX-Evil: 6".into(),
            message_id: "<x@x.test>".into(),
            read_receipt: true,
            attachments: vec![
                Attachment {
                    filename: "a\r\nX-Evil: 7.txt".into(),
                    content_type: "text/plain\r\nX-Evil: 8".into(),
                    content: b"hi".to_vec(),
                    cid: None,
                },
                Attachment {
                    filename: "p.png".into(),
                    content_type: "image/png".into(),
                    content: vec![1],
                    cid: Some("c@x.test>\r\nX-Evil: 9".into()),
                },
            ],
            html: Some("<p>Hi</p>".into()),
            date_ms: 1_765_000_000_000,
            ..Default::default()
        };
        let raw = String::from_utf8(build(&m)).unwrap();
        let evil: Vec<&str> = raw.split(['\r', '\n']).filter(|l| l.trim_start().starts_with("X-Evil")).collect();
        assert!(evil.is_empty(), "{evil:?}\n{raw}");
        // and every line break in it is a CRLF
        assert!(!raw.replace("\r\n", "").contains(['\r', '\n']), "{raw}");

        let receipt = String::from_utf8(build_mdn(&Mdn {
            from_name: "Anna\rX-Evil: 1",
            from_email: "anna@x.test\nX-Evil: 2",
            to: "bo@x.test\r\nX-Evil: 3",
            subject: "Hi\rX-Evil: 4",
            original_message_id: Some("<a@x.test\rX-Evil: 5>"),
            original_date_ms: 0,
            date_ms: 0,
        }))
        .unwrap();
        let evil: Vec<&str> = receipt.split(['\r', '\n']).filter(|l| l.trim_start().starts_with("X-Evil")).collect();
        assert!(evil.is_empty(), "{evil:?}\n{receipt}");
    }

    #[test]
    fn a_draft_with_a_broken_reply_id_opens_without_it() {
        let raw = b"From: a@x.test\r\nIn-Reply-To: <a@x.test\rX-Evil: 1>\r\nReferences: <ok@x.test> <b c@x.test>\r\nSubject: s\r\n\r\nhi\r\n";
        let f = draft_fields(raw);
        assert_eq!(f.in_reply_to, None);
        assert_eq!(f.references, vec!["<ok@x.test>".to_string()]);
    }

    /// The header block of a message, as lines (a folded header's lines each on their own).
    fn head_lines(raw: &[u8]) -> Vec<String> {
        let s = String::from_utf8_lossy(raw);
        s.split("\r\n\r\n").next().unwrap_or("").split("\r\n").map(str::to_string).collect()
    }

    /// Every header line of every part (lines before each blank line that follows a boundary), for line-length checks.
    fn all_header_lines(raw: &[u8]) -> Vec<String> {
        let s = String::from_utf8_lossy(raw);
        let mut out = Vec::new();
        let mut in_head = true;
        for l in s.split("\r\n") {
            if in_head {
                if l.is_empty() {
                    in_head = false;
                } else {
                    out.push(l.to_string());
                }
            } else if l.starts_with("--_brevduva_") {
                in_head = true;
            }
        }
        out
    }

    fn base() -> Outgoing {
        Outgoing {
            from_email: "asa@example.test".into(),
            to: vec![parse_recipient("bo@example.test").unwrap()],
            message_id: "<x@example.test>".into(),
            text: "Hej".into(),
            date_ms: 1_765_000_000_000,
            ..Default::default()
        }
    }

    #[test]
    fn a_long_file_name_is_split_over_lines_and_reads_back_whole() {
        for name in [
            "日本語のファイル名".repeat(15) + ".pdf",
            "Årsredovisning för föreningen Västra Göteborgs båtklubb, räkenskapsåret 2026 (slutlig version).pdf".into(),
            "plain name.txt".into(),
            "with \"quotes\".txt".into(),
            "Minutes of the annual general meeting of the sailing club, final version for the members.eml".into(),
        ] {
            let m = Outgoing {
                attachments: vec![Attachment {
                    filename: name.clone(),
                    content_type: "application/pdf".into(),
                    content: b"%PDF".to_vec(),
                    cid: None,
                }],
                ..base()
            };
            let raw = build(&m);
            for l in all_header_lines(&raw) {
                assert!(l.len() <= 78, "{} characters: {l}", l.len());
            }
            let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
            let a = p.attachments().next().unwrap();
            assert_eq!(a.attachment_name(), Some(name.as_str()));
            let s = String::from_utf8_lossy(&raw);
            if !name.is_ascii() {
                // the name in the Content-Type too, as encoded words, for readers that don't know RFC 2231
                assert!(s.contains(" name=\"=?UTF-8?B?"), "{s}");
            }
            if name.starts_with("日本語") {
                assert!(s.contains(" filename*0*=utf-8''%E6%97%A5") && s.contains(" filename*1*="), "{s}");
            }
        }
        // a name longer than 255 characters is shortened, its extension kept
        let m = Outgoing {
            attachments: vec![Attachment {
                filename: format!("{}.pdf", "a".repeat(400)),
                content_type: "application/pdf".into(),
                content: vec![1],
                cid: None,
            }],
            ..base()
        };
        let raw = build(&m);
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        let name = p.attachments().next().unwrap().attachment_name().unwrap().to_string();
        assert_eq!((name.chars().count(), name.ends_with(".pdf")), (255, true));
    }

    #[test]
    fn a_forwarded_message_keeps_its_bytes() {
        // an original in ISO-8859-1 (not UTF-8), with bare LF line ends
        let original = b"From: a@x.test\nSubject: caf\xe9\nContent-Type: text/plain; charset=iso-8859-1\nContent-Transfer-Encoding: 8bit\n\nV\xe4lkommen\n".to_vec();
        let m = Outgoing {
            attachments: vec![Attachment {
                filename: "fwd.eml".into(),
                content_type: "message/rfc822".into(),
                content: original.clone(),
                cid: None,
            }],
            ..base()
        };
        let raw = build(&m);
        let crlf = String::from_utf8_lossy(&original).replace('\n', "\r\n");
        let want: Vec<u8> =
            original.iter().flat_map(|b| if *b == b'\n' { vec![b'\r', b'\n'] } else { vec![*b] }).collect();
        assert!(
            raw.windows(want.len()).any(|w| w == want.as_slice()),
            "the original's bytes, line ends made CRLF: {crlf:?}"
        );
        assert!(
            String::from_utf8_lossy(&raw)
                .contains("Content-Type: message/rfc822;\r\n name=\"fwd.eml\"\r\nContent-Transfer-Encoding: 8bit")
        );
        assert!(!raw.windows(3).any(|w| w == "\u{FFFD}".as_bytes()));
        // one that can't go as text (a NUL) is attached as a file, its bytes base64-encoded
        let odd = b"From: a@x.test\r\n\r\nx\x00y\r\n".to_vec();
        let m = Outgoing {
            attachments: vec![Attachment {
                filename: "odd".into(),
                content_type: "message/rfc822".into(),
                content: odd.clone(),
                cid: None,
            }],
            ..base()
        };
        let raw = build(&m);
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        let a = p.attachments().next().unwrap();
        assert_eq!(a.content_type().map(|c| (c.ctype(), c.subtype())), Some(("application", Some("octet-stream"))));
        assert_eq!(a.attachment_name(), Some("odd.eml"));
        assert_eq!(&*a.decoded(), odd.as_slice());
    }

    #[test]
    fn lines_with_encoded_words_stay_within_76_characters() {
        let long = "Återträff för alla som gick ut från Ängelholms gymnasium läsåret 1996–1997, med respektive";
        let m = Outgoing {
            from_name: long.into(),
            to: vec![
                Recipient {
                    name: "Börje Östlund-Åkesson".into(),
                    address: "borje.ostlund-akesson@example.test".into(),
                },
                Recipient {
                    name: long.into(),
                    address: "a.very.long.address.for.testing@subdomain.example.test".into(),
                },
                Recipient { name: "Ö".into(), address: "o@example.test".into() },
            ],
            subject: long.into(),
            ..base()
        };
        let raw = build(&m);
        for l in head_lines(&raw).iter().filter(|l| l.contains("=?")) {
            assert!(l.len() <= 76, "{} characters: {l}", l.len());
        }
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(p.subject(), Some(long));
        assert_eq!(p.from().and_then(|f| f.first()).and_then(|a| a.name()), Some(long));
        let to: Vec<(String, String)> = p
            .to()
            .unwrap()
            .mailboxes()
            .map(|a| (a.name().unwrap_or("").to_string(), a.address().unwrap_or("").to_string()))
            .collect();
        assert_eq!(to.len(), 3);
        assert_eq!(to[1], (long.to_string(), "a.very.long.address.for.testing@subdomain.example.test".to_string()));
    }

    #[test]
    fn a_long_plain_subject_is_folded_and_reads_back_the_same() {
        let subject = "Re: The quarterly planning meeting for the infrastructure team  (moved to Thursday afternoon) and the agenda for it ";
        let raw = build(&Outgoing { subject: subject.into(), ..base() });
        let lines = head_lines(&raw);
        let i = lines.iter().position(|l| l.starts_with("Subject:")).unwrap();
        assert!(lines[i + 1].starts_with(' '), "folded: {lines:?}");
        for l in &lines {
            assert!(l.len() <= 78 && !l.trim().is_empty(), "{l:?}");
        }
        // unfolding (taking the line breaks away) gives the text back exactly, its spaces included
        let unfolded = lines[i..]
            .iter()
            .take_while(|l| l.starts_with("Subject:") || l.starts_with(' '))
            .cloned()
            .collect::<String>();
        assert_eq!(unfolded, format!("Subject: {subject}"));
        let subject = subject.replace("  ", " ");
        let raw = build(&Outgoing { subject: subject.clone(), ..base() });
        assert_eq!(mail_parser::MessageParser::default().parse(&raw).unwrap().subject(), Some(subject.trim()));
        // one word longer than a line may be: encoded, in pieces
        let word = "x".repeat(1200);
        let raw = build(&Outgoing { subject: word.clone(), ..base() });
        assert!(head_lines(&raw).iter().all(|l| l.len() <= 78));
        assert_eq!(mail_parser::MessageParser::default().parse(&raw).unwrap().subject(), Some(word.as_str()));
        // a short one stays on one line
        assert!(head_lines(&build(&Outgoing { subject: "Hi".into(), ..base() })).contains(&"Subject: Hi".to_string()));
    }

    #[test]
    fn pictures_in_the_text_name_the_part_shown_first() {
        let m = Outgoing {
            html: Some("<p><img src=\"cid:c1@example.test\"></p>".into()),
            attachments: vec![Attachment {
                filename: "a.png".into(),
                content_type: "image/png".into(),
                content: vec![1, 2],
                cid: Some("c1@example.test".into()),
            }],
            ..base()
        };
        let s = String::from_utf8(build(&m)).unwrap();
        let at = s.find("Content-Type: multipart/related;").unwrap();
        let header = &s[at..at + s[at..].find("\r\n\r\n").unwrap()];
        assert!(header.contains("\r\n type=\"text/html\""), "{header}");
    }

    #[test]
    fn a_file_type_is_one_type_and_subtype() {
        assert_eq!(file_type("application/pdf"), "application/pdf");
        assert_eq!(file_type("Text/Plain; charset=\"iso-8859-1\"; x=y"), "text/plain; charset=iso-8859-1");
        assert_eq!(file_type("text/plain\nX-Evil: 1"), "application/octet-stream");
        for bad in ["", "pdf", "text/", "/plain", "text/pla in", "text/plain/x", "te(x)t/plain"] {
            assert_eq!(file_type(bad), "application/octet-stream", "{bad:?}");
        }
    }

    #[test]
    fn a_long_thread_keeps_its_first_and_latest_references() {
        let refs: Vec<String> = (0..40).map(|n| format!("<m{n}@x.test>")).collect();
        let raw = build(&Outgoing { references: refs, ..base() });
        let p = mail_parser::MessageParser::default().parse(&raw).unwrap();
        let kept: Vec<String> = p.references().map(|l| l.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
        assert_eq!(kept.len(), 21);
        assert_eq!(kept[0], "m0@x.test");
        assert_eq!(kept[1], "m20@x.test");
        assert_eq!(kept[20], "m39@x.test");
    }

    #[test]
    fn the_date_is_set_when_it_goes() {
        let raw = build(&base());
        let later = 1_765_100_000_000;
        let out = String::from_utf8(with_date(&raw, later)).unwrap();
        assert_eq!(out.matches("\r\nDate: ").count(), 1);
        assert!(out.contains(&date_line(later)) && !out.contains(&date_line(base().date_ms)));
        assert_eq!(out.replace(&date_line(later), &date_line(base().date_ms)).into_bytes(), raw);
        // a folded Date, a lower-case one, the first line; none at all
        let out = with_date(b"date: Mon, 1 Jan 2024\r\n 10:00:00 +0100\r\nSubject: s\r\n\r\nDate: body\r\n", later);
        assert_eq!(out, format!("{}\r\nSubject: s\r\n\r\nDate: body\r\n", date_line(later)).into_bytes());
        let out = with_date(b"Subject: s\r\n\r\nbody\r\n", later);
        assert_eq!(out, format!("Subject: s\r\n{}\r\n\r\nbody\r\n", date_line(later)).into_bytes());
    }

    #[test]
    fn a_name_keeps_its_quotes() {
        assert_eq!(mailbox("Anna \"AJ\" Berg", "a@x.test"), "\"Anna \\\"AJ\\\" Berg\" <a@x.test>");
        assert_eq!(mailbox("Anna Berg", "a@x.test"), "Anna Berg <a@x.test>");
        let raw = format!("From: {}\r\n\r\nx", mailbox("Anna \"AJ\" Berg", "a@x.test"));
        let p = mail_parser::MessageParser::default().parse(raw.as_bytes()).unwrap();
        assert_eq!(p.from().and_then(|f| f.first()).and_then(|a| a.name()), Some("Anna \"AJ\" Berg"));
    }

    #[test]
    fn pictures_and_signatures() {
        let png = STANDARD.encode([137u8, 80, 78, 71]);
        let html = format!(
            "<p><img src=\"data:image/png;base64,{png}\"> and <img alt=x src='data:image/png;base64,{png}'></p>"
        );
        let (out, imgs) = extract_inline_images(&html, "example.test");
        assert_eq!(imgs.len(), 1);
        assert_eq!(out.matches("cid:").count(), 2);
        assert!(!out.contains("data:"));
        let sig = "<div data-signature=\"true\"><p>Åsa</p></div>";
        assert_eq!(
            plain_text(&format!("<p>Hej</p>{sig}"), "<p>Åsa</p>", "Åsa\nBrevduva").trim(),
            "Hej\n-- \nÅsa\nBrevduva"
        );
        assert!(
            plain_text(&format!("<p>Hej</p>{}", sig.replace("Åsa", "Bo")), "<p>Åsa</p>", "Åsa\nBrevduva")
                .contains("-- \nBo")
        );
        assert_eq!(text_to_html("a\nb\n\nc"), "<p>a<br>b</p><p>c</p>");
    }
}

/// A saved draft's fields, for the composer.
#[derive(Debug, Clone, Default)]
pub struct DraftFields {
    pub from: String,
    pub to: Vec<Recipient>,
    pub cc: Vec<Recipient>,
    pub bcc: Vec<Recipient>,
    pub subject: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub read_receipt: bool,
}

/// The headers of a draft's source.
pub fn draft_fields(raw: &[u8]) -> DraftFields {
    let Some(m) = mail_parser::MessageParser::default().parse_headers(raw) else { return DraftFields::default() };
    let list = |l: Option<mail_parser::AddressList<'_>>| -> Vec<Recipient> {
        l.map(|l| {
            l.mailboxes()
                .map(|x| Recipient {
                    name: crate::shown::name(x.name().unwrap_or("")).into_owned(),
                    address: crate::shown::name(x.address().unwrap_or("")).into_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
    };
    let lines = crate::body::header_lines(raw);
    let line = |k: &str| lines.iter().find(|(key, _)| key == k).map(|(_, l)| l.as_str());
    let ids = |k: &str| -> Vec<String> {
        let v = line(k).map(|l| l.split_once(':').map(|(_, v)| v).unwrap_or(l)).unwrap_or("");
        v.split('<').skip(1).filter_map(|p| p.split_once('>')).filter_map(|(id, _)| msg_id(id)).collect()
    };
    DraftFields {
        from: list(m.from()).first().map(|r| r.address.to_lowercase()).unwrap_or_default(),
        to: list(m.to()),
        cc: list(m.cc()),
        bcc: list(m.bcc()),
        subject: m.subject().unwrap_or("").to_string(),
        in_reply_to: ids("in-reply-to").into_iter().next(),
        references: ids("references"),
        read_receipt: line("disposition-notification-to").is_some(),
    }
}
