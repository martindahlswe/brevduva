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
    !local.is_empty() && !local.chars().any(bad) && domain.split_once('.').is_some_and(|(d, tld)| !d.is_empty() && !tld.is_empty() && !d.chars().any(bad) && !tld.chars().any(bad))
}

fn looks_like_address(s: &str) -> bool {
    s.split_whitespace().any(|w| w.split_once('@').is_some_and(|(l, d)| !l.is_empty() && d.split_once('.').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())))
}

/// The one address in `s`: "anna@example.org", "Anna <anna@example.org>" or "\"Anna, A.\" <anna@example.org>". None
/// when it holds none, several, a group, or a name with angle brackets or an address in it (it would show one
/// recipient while the mail goes to another).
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
    if !email_ok(&address) || name.contains(['<', '>']) || looks_like_address(&name) {
        return None;
    }
    Some(Recipient { name: name.trim().to_string(), address })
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
    if r.name.is_empty() {
        r.address.clone()
    } else {
        format!("\"{}\" <{}>", r.name.replace('\\', "\\\\").replace('"', "\\\""), r.address)
    }
}

/// An RFC 2047 encoded word for header text that isn't plain ASCII, in pieces short enough for a header line.
pub fn encode_header_text(s: &str) -> String {
    if s.chars().all(|c| (' '..='~').contains(&c)) {
        return s.to_string();
    }
    let mut words = Vec::new();
    let mut chunk = String::new();
    for ch in s.chars() {
        if chunk.len() + ch.len_utf8() > 45 {
            words.push(std::mem::take(&mut chunk));
        }
        chunk.push(ch);
    }
    if !chunk.is_empty() {
        words.push(chunk);
    }
    words.iter().map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w))).collect::<Vec<_>>().join("\r\n ")
}

/// A name and address for a header: the name encoded or quoted as needed.
fn mailbox(name: &str, address: &str) -> String {
    let (name, address) = (one_line(name), one_line(address));
    let (name, address) = (name.trim(), address.trim());
    if name.is_empty() {
        return address.to_string();
    }
    let n = if !name.is_ascii() {
        encode_header_text(name)
    } else if name.chars().all(|c| c.is_ascii_alphanumeric() || " !#$%&'*+-/=?^_`{|}~".contains(c)) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    };
    format!("{n} <{address}>")
}

/// A header line folded at the separators so no line runs past about 76 characters.
fn header(name: &str, items: &[String], sep: &str) -> String {
    let mut out = format!("{name}: ");
    let mut line = out.len();
    for (i, it) in items.iter().enumerate() {
        let piece = if i + 1 < items.len() { format!("{it}{sep}") } else { it.clone() };
        if i > 0 && line + piece.len() > 76 {
            out.push_str("\r\n ");
            line = 1;
        }
        out.push_str(&piece);
        line += piece.len();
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
    let ok = !inner.is_empty() && inner.len() <= 900 && !inner.chars().any(|c| c.is_whitespace() || c.is_control() || c == '<' || c == '>');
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

/// A file name for a Content-Type / Content-Disposition parameter: plain when it can be, else RFC 2231 (UTF-8).
fn filename_param(key: &str, name: &str) -> String {
    let name = one_line(name);
    if name.chars().all(|c| (' '..='~').contains(&c) && c != '"' && c != '\\') {
        format!("{key}=\"{name}\"")
    } else {
        let enc: String = name
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect();
        format!("{key}*=utf-8''{enc}")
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

/// A MIME part: its headers and its body.
struct Part {
    headers: Vec<String>,
    body: String,
}

fn multipart(kind: &str, parts: Vec<Part>) -> Part {
    let boundary = format!("--_brevduva_{}", random_hex(12));
    let mut body = String::new();
    for p in parts {
        body.push_str(&format!("--{boundary}\r\n{}\r\n\r\n{}\r\n", p.headers.join("\r\n"), p.body));
    }
    body.push_str(&format!("--{boundary}--"));
    Part { headers: vec![format!("Content-Type: multipart/{kind};\r\n boundary=\"{boundary}\"")], body }
}

fn text_part(subtype: &str, s: &str) -> Part {
    let (cte, body) = text_body(s);
    Part { headers: vec![format!("Content-Type: text/{subtype}; charset=utf-8"), format!("Content-Transfer-Encoding: {cte}")], body }
}

fn file_part(a: &Attachment) -> Part {
    let ct = one_line(&a.content_type);
    let ct = if ct.trim().is_empty() { "application/octet-stream" } else { ct.trim() };
    let (disposition, id) = match &a.cid {
        Some(cid) => ("inline", vec![format!("Content-ID: <{}>", one_line(cid))]),
        None => ("attachment", vec![]),
    };
    // a whole message is attached as it is (message/rfc822 may not be base64-encoded)
    let (cte, body) = if ct.eq_ignore_ascii_case("message/rfc822") {
        let raw = String::from_utf8_lossy(&a.content).into_owned();
        (if raw.is_ascii() { "7bit" } else { "8bit" }, crlf(&raw))
    } else {
        ("base64", base64_lines(&a.content))
    };
    let mut headers = vec![
        format!("Content-Type: {ct}; {}", filename_param("name", &a.filename)),
        format!("Content-Transfer-Encoding: {cte}"),
        format!("Content-Disposition: {disposition}; {}", filename_param("filename", &a.filename)),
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
    head.push(format!("Subject: {}", encode_header_text(&one_line(&m.subject))));
    head.push(format!("Message-ID: {}", msg_id(&m.message_id).unwrap_or_else(|| new_message_id(&m.from_email))));
    // ids from a received message (the one replied to): one that isn't a single clean <id> is left out
    if let Some(r) = m.in_reply_to.as_deref().and_then(msg_id) {
        head.push(format!("In-Reply-To: {r}"));
    }
    let refs: Vec<String> = m.references.iter().filter_map(|r| msg_id(r)).collect();
    if !refs.is_empty() {
        head.push(header("References", &refs, " "));
    }
    if m.read_receipt {
        head.push(format!("Disposition-Notification-To: {}", one_line(&m.from_email).trim()));
    }
    let date = chrono::DateTime::from_timestamp_millis(m.date_ms).unwrap_or_default();
    head.push(format!("Date: {}", date.format("%a, %d %b %Y %H:%M:%S +0000")));
    head.push("MIME-Version: 1.0".into());

    let (inline, files): (Vec<&Attachment>, Vec<&Attachment>) = m.attachments.iter().partition(|a| a.cid.is_some());
    let mut content = match &m.html {
        None => text_part("plain", &m.text),
        Some(html) => {
            let mut rich = text_part("html", html);
            if !inline.is_empty() {
                rich = multipart("related", std::iter::once(rich).chain(inline.iter().map(|a| file_part(a))).collect());
            }
            multipart("alternative", vec![text_part("plain", &m.text), rich])
        }
    };
    if !files.is_empty() {
        content = multipart("mixed", std::iter::once(content).chain(files.iter().map(|a| file_part(a))).collect());
    }
    head.extend(content.headers);
    format!("{}\r\n\r\n{}\r\n", head.join("\r\n"), content.body).into_bytes()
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
        out.push_str(&if next.is_some_and(|c| c.is_ascii_whitespace() || c == b'/' || c == b'>') { inline_one(tag, domain, &mut images) } else { tag.to_string() });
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
        let Some(rest) = value.get(..5).filter(|p| p.eq_ignore_ascii_case("data:")).map(|_| &value[5..]) else { continue };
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
    while let Some(i) = lower[at..].find("<div").map(|i| i + at).into_iter().chain(lower[at..].find("</div").map(|i| i + at)).min() {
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
    let configured = if !signature_html.is_empty() { signature_html.to_string() } else if !signature_text.is_empty() { text_to_html(signature_text) } else { String::new() };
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
    let utc = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default();
    let subject = if o.subject.trim().is_empty() { "(no subject)".to_string() } else { o.subject.trim().to_string() };
    let field = |s: &str| s.replace(['\r', '\n'], " ").chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect::<String>();
    let human = [
        format!(
            "This is a read receipt for the message you sent to {} on {} with the subject \"{subject}\".",
            o.from_email,
            utc(o.original_date_ms).format("%a, %d %b %Y %H:%M:%S GMT")
        ),
        String::new(),
        "It means the message was shown on the recipient's screen. It does not mean it was read or understood.".into(),
        String::new(),
    ]
    .join("\r\n");
    let mut report = vec![format!("Reporting-UA: {domain}; Brevduva"), format!("Final-Recipient: rfc822; {}", field(o.from_email))];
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
        format!("Date: {}", utc(o.date_ms).format("%a, %d %b %Y %H:%M:%S +0000")),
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
    fn recipients() {
        let r = |s: &str| parse_recipient(s).map(|r| format_recipient(&r));
        assert_eq!(r("anna@example.org").as_deref(), Some("anna@example.org"));
        assert_eq!(r("Anna <anna@example.org>").as_deref(), Some("\"Anna\" <anna@example.org>"));
        assert_eq!(r("\"Berg, Anna\" <anna@example.org>").as_deref(), Some("\"Berg, Anna\" <anna@example.org>"));
        assert_eq!(r("x <evil@x.test> <friend@y.test>"), None);
        assert_eq!(r("friend@y.test <evil@x.test>"), None);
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
            Attachment { filename: "a.png".into(), content_type: "image/png".into(), content: vec![1, 2], cid: Some("c1@example.test".into()) },
            Attachment { filename: "räkning.pdf".into(), content_type: "application/pdf".into(), content: b"%PDF".to_vec(), cid: None },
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
        for bad in ["", "<>", "<a\rX-Added: 1>", "<a\n@x.test>", "<a b@x.test>", "<a@x.test> <b@x.test>", "<a@x.test", "<a\u{0}@x.test>", "<a\u{85}@x.test>"] {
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
            references: vec!["<ok@x.test>".into(), "<b@x.test\nBcc: evil@x.test>".into(), "<c d@x.test>".into(), "<e@x.test> <f@x.test>".into()],
            date_ms: 1_765_000_000_000,
            ..Default::default()
        };
        let raw = build(&m);
        let lines = header_lines(&raw);
        assert!(!lines.iter().any(|l| l.starts_with("X-Added") || l.starts_with("Bcc") || l.starts_with("In-Reply-To")), "{lines:?}");
        assert!(lines.contains(&"References: <ok@x.test>".to_string()), "{lines:?}");
        // a bad Message-ID of its own is made anew
        let raw = build(&Outgoing { message_id: "<x\r\nX-Evil: 1>".into(), ..m });
        let lines = header_lines(&raw);
        assert!(lines.iter().any(|l| l.starts_with("Message-ID: <") && l.ends_with("@example.test>")) && !lines.iter().any(|l| l.starts_with("X-Evil")), "{lines:?}");
    }

    #[test]
    fn a_line_break_in_a_name_address_or_file_cannot_add_a_header_line() {
        let m = Outgoing {
            from_name: "Anna\r\nX-Evil: 1".into(),
            from_email: "anna@x.test\rX-Evil: 2".into(),
            reply_to: Some("r@x.test\nX-Evil: 3".into()),
            to: vec![Recipient { name: "Bo\rX-Evil: 4".into(), address: "bo@x.test" .into() }],
            cc: vec![Recipient { name: String::new(), address: "cc@x.test\r\nX-Evil: 5".into() }],
            subject: "Hi\rX-Evil: 6".into(),
            message_id: "<x@x.test>".into(),
            read_receipt: true,
            attachments: vec![
                Attachment { filename: "a\r\nX-Evil: 7.txt".into(), content_type: "text/plain\r\nX-Evil: 8".into(), content: b"hi".to_vec(), cid: None },
                Attachment { filename: "p.png".into(), content_type: "image/png".into(), content: vec![1], cid: Some("c@x.test>\r\nX-Evil: 9".into()) },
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

    #[test]
    fn pictures_and_signatures() {
        let png = STANDARD.encode([137u8, 80, 78, 71]);
        let html = format!("<p><img src=\"data:image/png;base64,{png}\"> and <img alt=x src='data:image/png;base64,{png}'></p>");
        let (out, imgs) = extract_inline_images(&html, "example.test");
        assert_eq!(imgs.len(), 1);
        assert_eq!(out.matches("cid:").count(), 2);
        assert!(!out.contains("data:"));
        let sig = "<div data-signature=\"true\"><p>Åsa</p></div>";
        assert_eq!(plain_text(&format!("<p>Hej</p>{sig}"), "<p>Åsa</p>", "Åsa\nBrevduva").trim(), "Hej\n-- \nÅsa\nBrevduva");
        assert!(plain_text(&format!("<p>Hej</p>{}", sig.replace("Åsa", "Bo")), "<p>Åsa</p>", "Åsa\nBrevduva").contains("-- \nBo"));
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
        l.map(|l| l.mailboxes().map(|x| Recipient { name: x.name().unwrap_or("").to_string(), address: x.address().unwrap_or("").to_string() }).collect())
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
