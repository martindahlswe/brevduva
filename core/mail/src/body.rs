//! A message's body as the reader shows it, from its raw source: the HTML (with `cid:` pictures written into it), the
//! text, the attachment list and the headers the reader needs. The rules are mailparser's (what NCMail's service uses),
//! so a message reads the same and its attachments keep their numbers (`idx`, which the download addresses use).

use std::collections::HashSet;

use mail_parser::{MessageParser, MessagePart, PartKind};

/// HTML as plain text (mail-parser's).
pub use mail_parser::decoders::html::html_to_text;
use serde::{Deserialize, Serialize};

use crate::auth::{AuthResult, parse_auth};
use crate::listunsub::{Unsubscribe, parse_list_post, parse_unsubscribe};
use crate::mdn::{ReceiptRequest, parse_receipt_request};
use crate::shown;

/// Bumped when the cached headers gain something (9: names without invisible direction characters); older cached bodies are parsed again.
pub const HEADERS_VERSION: u32 = 9;

/// Pictures written into the HTML, in bytes, at most (a small message could name one picture thousands of times).
const INLINE_BUDGET: usize = 20 * 1024 * 1024;
/// A picture larger than this stays a `cid:` reference.
const INLINE_MAX: usize = 1_500_000;

/// One attachment. `idx` is its place among the message's attachments (what download addresses name); `part` its IMAP part
/// number, so it can be fetched alone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentMeta {
    pub idx: usize,
    pub filename: String,
    pub content_type: String,
    pub size: usize,
    pub inline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The size is the server's estimate: the content wasn't downloaded (a large message opened part by part).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approx: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Address {
    pub name: String,
    pub address: String,
}

/// The headers the reader needs, kept with a cached body.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BodyHeaders {
    pub message_id: Option<String>,
    pub references: Vec<String>,
    pub reply_to: Vec<Address>,
    pub delivered_to: Vec<String>,
    pub unsubscribe: Option<Unsubscribe>,
    pub list_post: Option<String>,
    pub receipt: Option<ReceiptRequest>,
    pub v: u32,
    /// What can be said about the sender's authenticity without knowing whose receiving server to trust: only
    /// Received-SPF's result. The reader works it out each time from `auth_results` (`parse_auth`), so a change of
    /// whom to trust holds for messages read before.
    pub auth: AuthResult,
    /// The Authentication-Results values, topmost first.
    #[serde(default)]
    pub auth_results: Vec<String>,
    #[serde(default)]
    pub received_spf: Option<String>,
    /// How many sender addresses the From headers name, together.
    #[serde(default)]
    pub from_count: usize,
    /// Signed or encrypted (S/MIME or OpenPGP): which kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secure: Option<String>,
    /// A server forwarded or redirected this message here from this address ([`forwarded_for`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarded_for: Option<String>,
}

/// What a message's source parses into.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Body {
    pub html: Option<String>,
    pub text: String,
    pub attachments: Vec<AttachmentMeta>,
    pub headers: BodyHeaders,
}

/// An attachment's content.
pub struct Attachment {
    pub idx: usize,
    pub filename: String,
    pub content_type: String,
    /// The Content-Type's `method` parameter, upper case ("" without one): what an iCalendar part is for (RFC 6047 §2.4).
    pub method: String,
    pub content: Vec<u8>,
}

const TEXT_TYPES: [&str; 3] = ["text/plain", "text/html", "message/delivery-status"];

/// A leaf of the MIME tree, in mailparser's terms.
struct Leaf<'m> {
    part: MessagePart<'m>,
    content_type: String,
    attachment: bool,
    /// inside multipart/alternative
    alternative: bool,
    /// inside multipart/related
    related: bool,
    root: bool,
    part_id: String,
}

fn type_of(part: &MessagePart<'_>, root: bool) -> String {
    match part.content_type() {
        Some(ct) => match ct.subtype() {
            Some(sub) => format!("{}/{}", ct.ctype(), sub).to_ascii_lowercase(),
            None => ct.ctype().to_ascii_lowercase(),
        },
        None if root => "text/plain".into(),
        // a part without a type in a multipart is text/plain too (RFC 2045), as mailparser reads it
        None => "text/plain".into(),
    }
}

fn walk<'m>(part: MessagePart<'m>, id: String, alternative: bool, related: bool, root: bool, out: &mut Vec<Leaf<'m>>) {
    let ct = type_of(&part, root);
    if part.is_multipart() {
        let alt = alternative || ct == "multipart/alternative";
        let rel = related || ct == "multipart/related";
        for (i, child) in part.children().enumerate() {
            let cid = if root && id.is_empty() { format!("{}", i + 1) } else { format!("{id}.{}", i + 1) };
            walk(child, cid, alt, rel, false, out);
        }
        return;
    }
    let disposition = part.content_disposition().map(|d| d.ctype().to_ascii_lowercase());
    let disposition = match disposition.as_deref() {
        Some("attachment") | Some("inline") => disposition,
        Some(_) => Some("attachment".into()),
        None => None,
    };
    let text_type = TEXT_TYPES.contains(&ct.as_str());
    let disposition = match disposition {
        None if !text_type => "attachment".to_string(),
        None => "inline".to_string(),
        Some(d) => d,
    };
    let attachment = !text_type || disposition != "inline";
    let part_id = if id.is_empty() { "1".into() } else { id };
    out.push(Leaf { part, content_type: ct, attachment, alternative, related, root, part_id });
}

/// The decoded content of an attachment: an attached message is kept as its source.
fn content_of(part: &MessagePart<'_>) -> Vec<u8> {
    if let PartKind::Message(_) = part.kind() {
        return part.decoded().into_owned();
    }
    part.decoded().into_owned()
}

/// The file name mailparser gives: from Content-Disposition or Content-Type, else none. As it is shown and saved.
fn filename_of(part: &MessagePart<'_>) -> Option<String> {
    part.attachment_name().map(|s| shown::name(s).into_owned()).filter(|s| !s.is_empty())
}

/// mailparser names a generic type by the file's extension.
fn guess_type(ct: &str, filename: Option<&str>) -> String {
    if ct != "application/octet-stream" {
        return ct.to_string();
    }
    let ext = filename.and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let t = match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "ics" => "text/calendar",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "json" => "application/json",
        "xml" => "application/xml",
        _ => ct,
    };
    t.to_string()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Plain text as HTML, as mailparser makes it for a text part next to HTML ones.
fn text_to_html(s: &str) -> String {
    format!("<p>{}</p>", escape(s).replace("\r\n", "\n").replace('\n', "<br/>"))
}

/// Raw header lines, mailparser-style: the lower-cased name and the whole line as written.
pub fn header_lines(raw: &[u8]) -> Vec<(String, String)> {
    let Some(m) = MessageParser::default().parse(raw) else { return Vec::new() };
    let root = m.root();
    root.headers()
        .iter()
        .map(|h| {
            let name = h.raw_name().to_string();
            let value = String::from_utf8_lossy(h.raw_value()).trim_end_matches(['\r', '\n']).to_string();
            (name.to_ascii_lowercase(), format!("{name}:{value}"))
        })
        .collect()
}

fn header_values(lines: &[(String, String)], key: &str) -> Vec<String> {
    lines
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, l)| {
            l[l.find(':').map_or(0, |i| i + 1)..]
                .replace("\r\n ", " ")
                .replace("\r\n\t", " ")
                .replace("\n ", " ")
                .replace("\n\t", " ")
                .trim()
                .to_string()
        })
        .collect()
}

/// Who a header block says a message went to: the addresses the server delivered it to (Delivered-To, X-Original-To,
/// Envelope-To), then those in To and Cc. Lower case, each once in its list.
pub fn recipients_in_headers(block: &[u8]) -> (Vec<String>, Vec<String>) {
    let lines = header_lines(block);
    let collect = |keys: &[&str]| {
        let mut out: Vec<String> = Vec::new();
        for key in keys {
            for v in header_values(&lines, key) {
                for a in emails_in(&v) {
                    if !out.contains(&a) {
                        out.push(a);
                    }
                }
            }
        }
        out
    };
    (collect(&["delivered-to", "x-original-to", "envelope-to"]), collect(&["to", "cc"]))
}

/// The address a server forwarded or redirected this message from, when its headers say so: the newest Resent-From
/// (RFC 5322 §3.6.6, which Exchange adds when a mailbox rule or forwarding passes a message on), else
/// X-MS-Exchange-Inbox-Rules-Loop (the mailbox whose rule sent it), else X-Forwarded-For (Gmail and others put the
/// forwarding address first). Mailing lists pass mail on too, but say so with List-Id: none for them. Whether the
/// address is someone else's (not one of your own) is for the reader to tell.
pub fn forwarded_for(lines: &[(String, String)]) -> Option<String> {
    if header_values(lines, "list-id").iter().any(|v| !v.is_empty()) {
        return None;
    }
    ["resent-from", "x-ms-exchange-inbox-rules-loop", "x-forwarded-for"]
        .iter()
        .find_map(|key| header_values(lines, key).iter().find_map(|v| emails_in(v).into_iter().next()))
}

/// The addresses in a header value, wherever they are (Delivered-To and the like are written in many ways).
fn emails_in(v: &str) -> Vec<String> {
    v.split(|c: char| c.is_whitespace() || "<>\"',;".contains(c))
        .filter(|t| {
            let t = t.trim_start_matches(':');
            t.contains('@') && !t.starts_with('@') && !t.ends_with('@')
        })
        .map(|t| t.trim_start_matches(':').to_ascii_lowercase())
        .collect()
}

/// Which kind of signed or encrypted message the top-level Content-Type says this is, if any.
pub(crate) fn secure_kind(raw_type: &str, protocol: Option<&str>, smime_type: Option<&str>) -> Option<&'static str> {
    let p = protocol.unwrap_or("").to_ascii_lowercase();
    match raw_type {
        "multipart/signed" if p.contains("pgp-signature") => Some("pgp-signed"),
        "multipart/signed" if p.contains("pkcs7-signature") => Some("smime-signed"),
        "multipart/encrypted" if p.contains("pgp-encrypted") => Some("pgp-encrypted"),
        "application/pkcs7-mime" | "application/x-pkcs7-mime" => {
            if smime_type.unwrap_or("").eq_ignore_ascii_case("signed-data") {
                Some("smime-opaque-signed")
            } else {
                Some("smime-encrypted")
            }
        }
        _ => None,
    }
}

fn wrap_id(s: &str) -> String {
    let s = s.trim();
    if s.starts_with('<') { s.to_string() } else { format!("<{s}>") }
}

/// The name an attachment without one is shown under: a calendar part (an invitation sent the Outlook way, as one of
/// the message's alternatives) as "invite.ics", which is what it is, anything else as "attachment-N".
pub fn given_name(content_type: &str, idx: usize) -> String {
    if content_type.eq_ignore_ascii_case("text/calendar") {
        "invite.ics".to_string()
    } else {
        format!("attachment-{}", idx + 1)
    }
}

/// Parses a message's source into what the reader shows.
pub fn parse(raw: &[u8]) -> Body {
    let Some(m) = MessageParser::default().parse(raw) else {
        return Body {
            html: None,
            text: String::from_utf8_lossy(raw).into_owned(),
            attachments: Vec::new(),
            headers: BodyHeaders { v: HEADERS_VERSION, ..Default::default() },
        };
    };
    let root = m.root();
    let mut leaves = Vec::new();
    walk(root.root_part(), String::new(), false, false, true, &mut leaves);

    let has_html = leaves.iter().any(|l| !l.attachment && l.content_type == "text/html");
    let has_text = leaves.iter().any(|l| !l.attachment && l.content_type == "text/plain");
    let (mut text, mut html) = (Vec::<String>::new(), Vec::<String>::new());
    for l in leaves.iter().filter(|l| !l.attachment) {
        let content = l
            .part
            .text()
            .map(|c| c.into_owned())
            .unwrap_or_else(|| String::from_utf8_lossy(&l.part.decoded()).into_owned());
        if content.is_empty() {
            continue;
        }
        match l.content_type.as_str() {
            "text/plain" | "message/delivery-status" => {
                // line ends as mailparser gives them
                let content = content.replace("\r\n", "\n");
                if !l.alternative && has_html {
                    html.push(text_to_html(&content));
                }
                text.push(content);
            }
            "text/html" => {
                if (!l.alternative && has_text) || (l.root && !has_text) {
                    text.push(mail_parser::decoders::html::html_to_text(&content));
                }
                html.push(content);
            }
            _ => {}
        }
    }
    let mut html = html.join("<br/>\n");

    let mut attachments = Vec::new();
    let mut budget = INLINE_BUDGET;
    for (idx, l) in leaves.iter().filter(|l| l.attachment).enumerate() {
        let filename = filename_of(&l.part);
        let content_type = guess_type(&l.content_type, filename.as_deref());
        let size = l.part.decoded_len();
        let cid = l
            .part
            .content_id()
            .map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').to_string())
            .filter(|c| !c.is_empty());
        let mut inline = cid.is_some() && l.related;
        if let Some(cid) = &cid {
            let reference = format!("cid:{cid}");
            if html.contains(&reference) {
                inline = true;
                use base64::Engine;
                let data = format!(
                    "data:{content_type};base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(l.part.decoded())
                );
                let cost = html.matches(&reference).count() * data.len();
                if content_type.starts_with("image/") && size <= INLINE_MAX && cost <= budget {
                    html = html.replace(&reference, &data);
                    budget -= cost;
                }
            }
        }
        if content_type.contains("pkcs7-signature") || content_type.contains("pgp-signature") {
            inline = true; // the signature itself is not an attachment
        }
        attachments.push(AttachmentMeta {
            idx,
            filename: filename.unwrap_or_else(|| given_name(&content_type, idx)),
            content_type,
            size,
            inline,
            part: Some(l.part_id.clone()),
            approx: false,
        });
    }

    let lines = header_lines(raw);
    let rh = root.headers();
    let secure = root.content_type().and_then(|ct| {
        let t = format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("")).to_ascii_lowercase();
        secure_kind(&t, ct.attribute("protocol"), ct.attribute("smime-type")).map(str::to_string)
    });
    let mut delivered = Vec::new();
    let mut seen = HashSet::new();
    for key in ["delivered-to", "x-original-to", "envelope-to"] {
        for v in header_values(&lines, key) {
            for a in emails_in(&v) {
                if seen.insert(a.clone()) {
                    delivered.push(a);
                }
            }
        }
    }
    let reply_to = rh
        .reply_to()
        .map(|l| {
            l.mailboxes()
                .map(|a| Address {
                    name: shown::name(a.name().unwrap_or("")).into_owned(),
                    address: shown::name(a.address().unwrap_or("")).into_owned(),
                })
                .collect()
        })
        .unwrap_or_default();
    let references = rh.references().map(|t| t.iter().map(wrap_id).collect()).unwrap_or_default();
    let received_spf = header_values(&lines, "received-spf").into_iter().next();
    let headers = BodyHeaders {
        message_id: rh.message_id().map(wrap_id),
        references,
        reply_to,
        delivered_to: delivered,
        unsubscribe: parse_unsubscribe(&lines),
        list_post: parse_list_post(&lines),
        receipt: parse_receipt_request(&lines),
        v: HEADERS_VERSION,
        auth: parse_auth(&[], received_spf.as_deref(), &[]),
        auth_results: header_values(&lines, "authentication-results"),
        received_spf,
        from_count: rh.all("From").map(|h| h.value().as_address().map_or(0, |a| a.mailboxes().count())).sum(),
        secure,
        forwarded_for: forwarded_for(&lines),
    };
    Body { html: if html.is_empty() { None } else { Some(html) }, text: text.join("\n"), attachments, headers }
}

/// The content of attachments by `idx` (all that aren't inline pictures with `None`).
pub fn attachments(raw: &[u8], which: Option<usize>) -> Option<Vec<Attachment>> {
    let m = MessageParser::default().parse(raw)?;
    let root = m.root();
    let mut leaves = Vec::new();
    walk(root.root_part(), String::new(), false, false, true, &mut leaves);
    let metas = parse(raw).attachments;
    let mut out = Vec::new();
    for (idx, l) in leaves.iter().filter(|l| l.attachment).enumerate() {
        let wanted = match which {
            Some(i) => i == idx,
            None => !metas.get(idx).is_some_and(|m| m.inline),
        };
        if wanted {
            let meta = &metas[idx];
            let method = l
                .part
                .content_type()
                .and_then(|ct| ct.attribute("method"))
                .map(|m| m.trim().to_ascii_uppercase())
                .unwrap_or_default();
            out.push(Attachment {
                idx,
                filename: meta.filename.clone(),
                content_type: meta.content_type.clone(),
                method,
                content: content_of(&l.part),
            });
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forwarded(head: &str) -> Option<String> {
        parse(
            format!(
                "{head}From: Erik Holm <erik@corp.example>\r\nSubject: Hi\r\nContent-Type: text/plain\r\n\r\nHello\r\n"
            )
            .as_bytes(),
        )
        .headers
        .forwarded_for
    }

    #[test]
    fn a_server_forwarding_names_whom_it_came_from() {
        // an Exchange mailbox rule redirecting to an outside address
        let exchange = "Delivered-To: me@example.test\r\nTo: Sara <sara@partner.example>, Anna Lind <anna@corp.example>\r\n\
            X-MS-Exchange-Inbox-Rules-Loop: anna@corp.example\r\nResent-From: <Anna@Corp.example>\r\nauto-submitted: auto-generated\r\n\
            x-ms-exchange-generated-message-source: Mailbox Rules Agent\r\n";
        assert_eq!(forwarded(exchange).as_deref(), Some("anna@corp.example"));
        // only the rule's own header
        assert_eq!(
            forwarded("X-MS-Exchange-Inbox-Rules-Loop: anna@corp.example\r\n").as_deref(),
            Some("anna@corp.example")
        );
        // a generic server (Gmail-style): the original destination first
        assert_eq!(forwarded("X-Forwarded-To: me@example.test\r\nX-Forwarded-For: jonas@old.example me@example.test\r\nTo: jonas@old.example\r\n").as_deref(), Some("jonas@old.example"));
        // forwarded twice: the newest Resent-From (the topmost) is the hop that reached you
        assert_eq!(
            forwarded("Resent-From: second@b.example\r\nResent-From: first@a.example\r\n").as_deref(),
            Some("second@b.example")
        );
    }

    #[test]
    fn lists_and_plain_copies_are_not_forwards() {
        // a mailing list passes mail on too, and says so
        assert_eq!(
            forwarded(
                "Resent-From: <dev@lists.example>\r\nList-Id: Developers <dev.lists.example>\r\nTo: dev@lists.example\r\n"
            ),
            None
        );
        // a Bcc (or an alias, a Sieve redirect) leaves no forwarding mark
        assert_eq!(forwarded("Delivered-To: me@example.test\r\nTo: orders@shop.example\r\n"), None);
        assert_eq!(
            forwarded("Return-Path: <SRS0=abc=XY=corp.example=erik@fwd.example>\r\nTo: other@corp.example\r\n"),
            None
        );
    }

    #[test]
    fn recipients_from_a_header_block() {
        let block = b"To: \"Support\" <Support@Example.test>, bo@x.test\r\nCc: ann@y.test\r\nDelivered-To: support@example.test\r\nX-Original-To: <SUPPORT@example.test>\r\n\r\n";
        let (delivered, to) = recipients_in_headers(block);
        assert_eq!(delivered, ["support@example.test"]);
        assert_eq!(to, ["support@example.test", "bo@x.test", "ann@y.test"]);
        assert_eq!(recipients_in_headers(b"\r\n"), (Vec::new(), Vec::new()));
    }

    /// The cached headers hold no verdict drawn from Authentication-Results (whom to believe is decided each time a
    /// message is read), only the values themselves, and how many senders the message names.
    #[test]
    fn auth_results_are_kept_not_judged() {
        let raw = b"Authentication-Results: mx.example.test; dmarc=pass header.from=bank.test\r\nAuthentication-Results: evil.test; dmarc=pass\r\n\
            From: a@bank.test, b@evil.test\r\nFrom: c@evil.test\r\nSubject: hi\r\n\r\nhello\r\n";
        let h = parse(raw).headers;
        assert!(!h.auth.present && h.auth.dmarc.is_empty());
        assert_eq!(h.auth_results, ["mx.example.test; dmarc=pass header.from=bank.test", "evil.test; dmarc=pass"]);
        assert!(h.from_count >= 2, "{}", h.from_count);
        assert_eq!(parse(b"From: a@bank.test\r\n\r\nhi\r\n").headers.from_count, 1);
    }

    /// An invitation sent the Outlook way has its calendar as one of the alternatives, with no file name: it is listed as
    /// "invite.ics", not "attachment-1".
    #[test]
    fn a_calendar_alternative_is_named_invite_ics() {
        let raw = "From: a@example.test\r\nSubject: Invitation\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/plain\r\n\r\nYou are invited.\r\n\
--b\r\nContent-Type: text/calendar; method=REQUEST\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n--b--\r\n";
        let b = parse(raw.as_bytes());
        assert_eq!(b.attachments.len(), 1);
        assert_eq!(b.attachments[0].filename, "invite.ics");
        assert_eq!(given_name("application/pdf", 0), "attachment-1");
    }

    const MIXED: &str = "From: A <a@example.test>\r\nTo: b@example.test\r\nSubject: Hi\r\nMessage-ID: <m1@example.test>\r\n\
References: <r1@x> <r2@x>\r\nReply-To: Lists <list@example.test>\r\nDelivered-To: b@example.test\r\n\
List-Unsubscribe: <mailto:leave@example.test>, <https://example.test/leave>\r\nDisposition-Notification-To: a@example.test\r\n\
MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
--b1\r\nContent-Type: multipart/related; boundary=\"b2\"\r\n\r\n\
--b2\r\nContent-Type: multipart/alternative; boundary=\"b3\"\r\n\r\n\
--b3\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHej d\u{e5}\r\n\
--b3\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hej <img src=\"cid:pic1\"></p>\r\n--b3--\r\n\
--b2\r\nContent-Type: image/png\r\nContent-ID: <pic1>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b2--\r\n\
--b1\r\nContent-Type: application/octet-stream; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQK\r\n--b1--\r\n";

    #[test]
    fn reads_a_message_as_mailparser_does() {
        let b = parse(MIXED.as_bytes());
        assert_eq!(b.text, "Hej då");
        let html = b.html.unwrap();
        assert!(html.contains("data:image/png;base64,iVBORw0KGgo="), "{html}");
        assert_eq!(b.attachments.len(), 2);
        assert!(b.attachments[0].inline);
        assert_eq!(b.attachments[0].part.as_deref(), Some("1.2"));
        assert_eq!(b.attachments[1].filename, "report.pdf");
        assert_eq!(b.attachments[1].content_type, "application/pdf");
        assert!(!b.attachments[1].inline);
        assert_eq!(b.attachments[1].size, 9);
        assert_eq!(b.headers.message_id.as_deref(), Some("<m1@example.test>"));
        assert_eq!(b.headers.references, ["<r1@x>", "<r2@x>"]);
        assert_eq!(b.headers.reply_to, [Address { name: "Lists".into(), address: "list@example.test".into() }]);
        assert_eq!(b.headers.delivered_to, ["b@example.test"]);
        let u = b.headers.unsubscribe.unwrap();
        assert_eq!(u.mailto.as_deref(), Some("mailto:leave@example.test"));
        assert_eq!(u.http.as_deref(), Some("https://example.test/leave"));
        assert!(b.headers.receipt.is_some());
        let all = attachments(MIXED.as_bytes(), None).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].content, b"%PDF-1.4\n");
    }

    #[test]
    fn html_only_gets_text_and_plain_gets_no_html() {
        let b = parse(b"Subject: x\r\nContent-Type: text/html\r\n\r\n<p>One</p><p>Two</p>");
        assert!(b.text.contains("One") && b.text.contains("Two"));
        assert!(b.html.is_some());
        let b = parse(b"Subject: x\r\n\r\nJust text");
        assert_eq!(b.text, "Just text");
        assert!(b.html.is_none() && b.attachments.is_empty());
    }

    /// File names are shown without characters that turn the text around or can't be seen, however they were written
    /// and also in a message inside the message; names in other scripts stay whole.
    #[test]
    fn attachment_names_are_shown_as_they_are() {
        let named = |head: &str| {
            let raw = format!(
                "From: a@b.test\r\nReply-To: =?utf-8?q?Bo_=E2=80=AEb?= <bo@b.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                 --b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\n{head}\r\n\r\ndata\r\n--b--\r\n"
            );
            let b = parse(raw.as_bytes());
            assert!(!serde_json::to_string(&b).unwrap().contains('\u{202e}'));
            b.attachments[0].filename.clone()
        };
        for head in [
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename*=UTF-8''bill%E2%80%AEfdp.exe",
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"=?utf-8?q?bill=E2=80=AEfdp.exe?=\"",
            "Content-Type: application/pdf; name=\"=?utf-8?q?bill=E2=81=A6fdp.exe?=\"",
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename*0*=UTF-8''bill%E2%80%AE; filename*1=fdp.exe",
        ] {
            assert_eq!(named(head), "billfdp.exe", "{head}");
        }
        let hebrew = "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename*=UTF-8''%D7%A9%D7%9C%D7%95%D7%9D.pdf";
        assert_eq!(named(hebrew), "שלום.pdf");
    }
}
