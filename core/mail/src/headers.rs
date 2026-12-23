//! A fetched message's headers as the mirror stores them (NCMail's `toRow`): the sender, recipients, subject and date
//! decoded, ids and references as they were sent, and a lower-case search text.

use serde::Serialize;

use crate::category::{Category, Signals, classify};
use crate::shown;

/// Indexed header values stay well below what an index entry may hold.
const MAX_HEADER_BYTES: usize = 1500;
/// Message-ID-like tokens longer than this aren't real ids; they're left out of threading.
pub const MAX_MSGID_BYTES: usize = 500;
const MAX_REFS: usize = 100;
const MAX_SEARCH_BYTES: usize = 16_000;

/// The header fields fetched for the mirror (six tell the kind of mail, [`crate::category::FIELDS`]; the receiving
/// server's Authentication-Results tell whether the sender's domain was confirmed, for the Screener and conversations).
pub const FIELDS: &[&str] = &[
    "DATE",
    "SUBJECT",
    "FROM",
    "TO",
    "CC",
    "MESSAGE-ID",
    "IN-REPLY-TO",
    "REFERENCES",
    "LIST-ID",
    "LIST-UNSUBSCRIBE",
    "PRECEDENCE",
    "AUTO-SUBMITTED",
    "RESENT-FROM",
    "X-MS-EXCHANGE-GENERATED-MESSAGE-SOURCE",
    "AUTHENTICATION-RESULTS",
];
/// At most this many Authentication-Results values are kept of one message (the receiving server's is the topmost).
const MAX_AUTH_RESULTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Addr {
    pub name: String,
    pub address: String,
}

/// One message for the mirror.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub uid: u32,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub refs: Vec<String>,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    /// Milliseconds since 1970.
    pub date: i64,
    /// When the server received it (INTERNALDATE, milliseconds), when it said. Not kept: it tells the Screener mail
    /// that newly came from mail moved in (a move keeps it).
    pub received: Option<i64>,
    pub flags: Vec<String>,
    pub size: u32,
    pub has_attachments: bool,
    /// A part may hold a calendar invitation ([`crate::invite`]).
    pub invite: bool,
    pub search_text: String,
    /// The kind of mail its headers say it is (before what only the mirror knows, as your own mail, is applied).
    pub category: Category,
    /// The body structure says the message is encrypted (set by the fetch; the headers alone don't tell).
    pub encrypted: bool,
    /// Its Authentication-Results values, topmost first (what any server on the way wrote: only the account's own
    /// receiving server's are believed, by its name, where the mirror stores the row).
    pub auth_results: Vec<String>,
    /// How many sender addresses its From headers name (more than one: the sender checks can't be about it).
    pub from_count: usize,
}

/// Cut to at most `max` UTF-8 bytes, on a character boundary.
pub fn cap_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn clean(s: &str) -> String {
    s.replace('\0', "")
}

fn header(s: &str) -> String {
    cap_bytes(&clean(s), MAX_HEADER_BYTES)
}

/// The raw value of header `name` in a header block, unfolded (None when it isn't there).
pub fn raw_header(block: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(block);
    let mut value: Option<String> = None;
    for line in text.split("\r\n").flat_map(|l| l.split('\n')) {
        if let Some(v) = &mut value {
            if line.starts_with(' ') || line.starts_with('\t') {
                v.push(' ');
                v.push_str(line.trim());
                continue;
            }
            break;
        }
        if let Some((n, v)) = line.split_once(':')
            && n.trim().eq_ignore_ascii_case(name)
        {
            value = Some(v.trim().to_string());
        }
    }
    value
}

/// Every value of header `name` in a header block, unfolded, in order (the topmost first).
pub fn raw_headers(block: &[u8], name: &str) -> Vec<String> {
    let text = String::from_utf8_lossy(block);
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for line in text.split("\r\n").flat_map(|l| l.split('\n')) {
        if open && (line.starts_with(' ') || line.starts_with('\t')) {
            if let Some(v) = out.last_mut() {
                v.push(' ');
                v.push_str(line.trim());
            }
            continue;
        }
        open = false;
        if let Some((n, v)) = line.split_once(':')
            && n.trim().eq_ignore_ascii_case(name)
        {
            out.push(v.trim().to_string());
            open = true;
        }
    }
    out
}

fn msg_id(s: Option<String>) -> Option<String> {
    let v = clean(s?.trim());
    (!v.is_empty() && v.len() <= MAX_MSGID_BYTES).then_some(v)
}

/// Everything in angle brackets.
fn bracketed(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        let after = &rest[i + 1..];
        let Some(j) = after.find('>') else { break };
        let inner = &after[..j];
        if !inner.is_empty() && !inner.contains('<') {
            out.push(format!("<{inner}>"));
        }
        rest = &after[j + 1..];
    }
    out
}

/// What was fetched of one message.
pub struct Fetched<'a> {
    pub uid: u32,
    pub flags: Vec<String>,
    pub size: u32,
    pub has_attachments: bool,
    pub invite: bool,
    /// INTERNALDATE, in milliseconds.
    pub internal_date: Option<i64>,
    /// The header fields in [`FIELDS`], as the server sent them.
    pub header_block: &'a [u8],
}

pub fn to_row(f: Fetched<'_>) -> Row {
    let parsed = mail_parser::MessageParser::new().parse_headers(f.header_block);
    let addrs = |list: Option<mail_parser::AddressList<'_>>| -> Vec<Addr> {
        list.map(|l| {
            l.mailboxes()
                .map(|m| Addr {
                    name: shown::name(m.name().unwrap_or("")).into_owned(),
                    address: shown::name(m.address().unwrap_or("")).into_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
    };
    let from_count = parsed.as_ref().map_or(0, |m| {
        m.headers().all("From").map(|h| h.value().as_address().map_or(0, |a| a.mailboxes().count())).sum()
    });
    let (subject, from, to, cc, date) = match &parsed {
        Some(m) => (
            shown::subject(m.subject().unwrap_or("")).into_owned(),
            addrs(m.from()).into_iter().next(),
            addrs(m.to()),
            addrs(m.cc()),
            m.date().map(|d| d.to_timestamp() * 1000),
        ),
        None => (String::new(), None, Vec::new(), Vec::new(), None),
    };
    let from = from.unwrap_or(Addr { name: String::new(), address: String::new() });
    let (subject, from_name, from_addr) = (header(&subject), header(&from.name), header(&from.address));
    let refs: Vec<String> = raw_header(f.header_block, "References")
        .map(|r| bracketed(&r))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| msg_id(Some(r)))
        .collect();
    let refs = refs[refs.len().saturating_sub(MAX_REFS)..].to_vec();
    let mut words = vec![subject.clone(), from_name.clone(), from_addr.clone()];
    for a in to.iter().chain(cc.iter()) {
        words.push(a.name.clone());
        words.push(a.address.clone());
    }
    let category = classify(&from_addr, &Signals::of(f.header_block));
    let search_text = cap_bytes(
        &words.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").to_lowercase(),
        MAX_SEARCH_BYTES,
    );
    Row {
        uid: f.uid,
        message_id: msg_id(raw_header(f.header_block, "Message-ID")),
        in_reply_to: msg_id(raw_header(f.header_block, "In-Reply-To")),
        refs,
        subject,
        from_name,
        from_addr,
        to,
        cc,
        date: date.or(f.internal_date).unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
        }),
        received: f.internal_date,
        flags: f.flags.iter().map(|x| clean(x)).collect(),
        size: f.size,
        has_attachments: f.has_attachments,
        invite: f.invite,
        search_text,
        category,
        encrypted: false,
        auth_results: raw_headers(f.header_block, "Authentication-Results")
            .into_iter()
            .take(MAX_AUTH_RESULTS)
            .map(|v| cap_bytes(&clean(&v), MAX_HEADER_BYTES * 2))
            .collect(),
        from_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_authentication_result_is_kept_topmost_first() {
        let block = b"From: a@bank.test\r\nAuthentication-Results: mx.example.net;\r\n dkim=pass header.d=bank.test\r\nSubject: x\r\nAuthentication-Results: other.test; dmarc=pass\r\n\r\n";
        let r = to_row(Fetched {
            uid: 1,
            flags: vec![],
            size: 1,
            has_attachments: false,
            invite: false,
            internal_date: None,
            header_block: block,
        });
        assert_eq!(
            r.auth_results,
            vec!["mx.example.net; dkim=pass header.d=bank.test".to_string(), "other.test; dmarc=pass".to_string()]
        );
        assert_eq!(r.from_count, 1);
        let two = b"From: a@bank.test, b@else.test\r\n\r\n";
        let r = to_row(Fetched {
            uid: 2,
            flags: vec![],
            size: 1,
            has_attachments: false,
            invite: false,
            internal_date: None,
            header_block: two,
        });
        assert!(r.auth_results.is_empty());
        assert_eq!(r.from_count, 2);
    }

    #[test]
    fn headers_decoded_ids_as_sent() {
        let block = b"Date: Thu, 10 Dec 2026 09:30:00 +0000\r\nSubject: =?utf-8?q?R=C3=A4kning?= nr 5\r\nFrom: =?utf-8?q?=C3=85sa?= <asa@example.test>\r\nTo: a@example.test, Bo <bo@example.test>\r\nMessage-ID: <m1@example.test>\r\nReferences: <r1@x>\r\n <r2@x>\r\n\r\n";
        let r = to_row(Fetched {
            uid: 7,
            flags: vec!["\\Seen".into()],
            size: 99,
            has_attachments: false,
            invite: false,
            internal_date: None,
            header_block: block,
        });
        assert_eq!(r.subject, "Räkning nr 5");
        assert_eq!((r.from_name.as_str(), r.from_addr.as_str()), ("Åsa", "asa@example.test"));
        assert_eq!(
            r.to,
            vec![
                Addr { name: "".into(), address: "a@example.test".into() },
                Addr { name: "Bo".into(), address: "bo@example.test".into() }
            ]
        );
        assert_eq!(r.message_id.as_deref(), Some("<m1@example.test>"));
        assert_eq!(r.refs, vec!["<r1@x>", "<r2@x>"]);
        assert_eq!(r.date, 1_796_895_000_000);
        assert_eq!(r.search_text, "räkning nr 5 åsa asa@example.test a@example.test bo bo@example.test");
        assert_eq!(r.category, Category::People);
        let block = b"From: Shop <news@shop.test>\r\nList-Unsubscribe: <https://shop.test/u>\r\n\r\n";
        let r = to_row(Fetched {
            uid: 8,
            flags: vec![],
            size: 1,
            has_attachments: false,
            invite: false,
            internal_date: Some(0),
            header_block: block,
        });
        assert_eq!(r.category, Category::Newsletter);
    }

    /// Names and subjects are kept without the characters that turn the text after them around; right-to-left names and
    /// joined letters and emoji stay as they are.
    #[test]
    fn names_never_turn_the_text_around() {
        let row = |name: &str| {
            let block = format!(
                "From: \"{name}\" <bo@example.test>\r\nTo: \"{name}\" <me@example.test>\r\nSubject: {name}\r\n\r\n"
            );
            to_row(Fetched {
                uid: 1,
                flags: vec![],
                size: 0,
                has_attachments: false,
                invite: false,
                internal_date: Some(0),
                header_block: block.as_bytes(),
            })
        };
        let r = row("Bank\u{202e}moc\u{2069}\u{200f}");
        assert_eq!(r.from_name, "Bankmoc");
        assert!(!format!("{:?}", r.to).contains("202e") && !r.subject.contains(['\u{202e}', '\u{2069}']));
        for name in ["דוד לוי", "محمد", "می\u{200c}خواهم", "👩\u{200d}💻 Ann"] {
            assert_eq!(row(name).from_name, name);
        }
    }
}
