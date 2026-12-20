//! Large mail without downloading all of it (NCMail's parts.ts). A message's attachments are usually most of its size,
//! and neither reading the text nor saving one attachment needs the others. The server's BODYSTRUCTURE says where each
//! MIME part is, and single parts can be fetched on their own. Whatever this can't do exactly as the full parse would (no
//! structure, signed or encrypted mail, attached messages, a server that answers differently than its structure said),
//! it leaves to the full download: the functions answer `None`, and the caller downloads the whole message.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;

use imap_next::imap_types::body::{BodyStructure, Disposition, SpecificFields};
use imap_next::imap_types::command::CommandBody;
use imap_next::imap_types::core::{IString, NString, Vec1};
use imap_next::imap_types::fetch::{MacroOrMessageDataItemNames, MessageDataItem, MessageDataItemName, Part, Section};
use imap_next::imap_types::response::Data;
use imap_next::imap_types::sequence::SequenceSet;
use mail_parser::Encoding;

use crate::body::{self, AttachmentMeta, Body, secure_kind};
use crate::imap::{ImapError, Session};

/// Messages larger than this (the size the server reported) are opened part by part when no copy of their body is kept.
pub const LARGE_MESSAGE_BYTES: i64 = 2 * 1024 * 1024;

/// One MIME part as the server describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// The IMAP part number ("1", "2.1"); "" for the message itself.
    pub part: String,
    /// type/subtype, lowercased
    pub content_type: String,
    pub params: Vec<(String, String)>,
    pub id: Option<String>,
    pub disposition: Option<String>,
    pub encoding: String,
    pub size: u32,
    pub children: Vec<Node>,
}

const TEXT_TYPES: [&str; 3] = ["text/plain", "text/html", "message/delivery-status"];

fn s(v: &IString<'_>) -> String {
    String::from_utf8_lossy(v.as_ref()).into_owned()
}

fn ns(v: &NString<'_>) -> Option<String> {
    v.0.as_ref().map(s)
}

fn params(list: &[(IString<'_>, IString<'_>)]) -> Vec<(String, String)> {
    list.iter().map(|(k, v)| (s(k).to_ascii_lowercase(), s(v))).collect()
}

fn disposition(d: Option<&Disposition<'_>>) -> Option<String> {
    d.and_then(|d| d.disposition.as_ref()).map(|(kind, _)| s(kind).to_ascii_lowercase())
}

/// The server's structure as a tree of [`Node`]s, numbered as IMAP numbers parts.
pub fn node_of(b: &BodyStructure<'_>) -> Node {
    fn go(b: &BodyStructure<'_>, part: String) -> Node {
        let child = |i: usize| if part.is_empty() { format!("{}", i + 1) } else { format!("{part}.{}", i + 1) };
        match b {
            BodyStructure::Single { body, extension_data } => {
                let content_type = match &body.specific {
                    SpecificFields::Basic { r#type, subtype } => format!("{}/{}", s(r#type), s(subtype)),
                    SpecificFields::Text { subtype, .. } => format!("text/{}", s(subtype)),
                    SpecificFields::Message { .. } => "message/rfc822".into(),
                }
                .to_ascii_lowercase();
                Node {
                    // a message that isn't multipart has one part: 1
                    part: if part.is_empty() { "1".into() } else { part },
                    content_type,
                    params: params(&body.basic.parameter_list),
                    id: ns(&body.basic.id),
                    disposition: disposition(extension_data.as_ref().and_then(|e| e.tail.as_ref())),
                    encoding: s(&body.basic.content_transfer_encoding).to_ascii_lowercase(),
                    size: body.basic.size,
                    children: Vec::new(),
                }
            }
            BodyStructure::Multi { bodies, subtype, extension_data } => Node {
                children: bodies.as_ref().iter().enumerate().map(|(i, b)| go(b, child(i))).collect(),
                part,
                content_type: format!("multipart/{}", s(subtype)).to_ascii_lowercase(),
                params: extension_data.as_ref().map(|e| params(&e.parameter_list)).unwrap_or_default(),
                id: None,
                disposition: disposition(extension_data.as_ref().and_then(|e| e.tail.as_ref())),
                encoding: String::new(),
                size: 0,
            },
        }
    }
    go(b, String::new())
}

impl Node {
    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn is_multi(&self) -> bool {
        !self.children.is_empty()
    }
    /// mailparser's rule: a part is an attachment unless it is text shown inline.
    fn is_attachment(&self) -> bool {
        !TEXT_TYPES.contains(&self.content_type.as_str()) || self.disposition.as_deref().is_some_and(|d| d != "inline")
    }
    fn leaves(&self) -> Vec<&Node> {
        if self.is_multi() { self.children.iter().flat_map(Node::leaves).collect() } else { vec![self] }
    }
    fn has_attached_message(&self) -> bool {
        self.content_type == "message/rfc822" || self.children.iter().any(Node::has_attached_message)
    }
    fn multiparts<'n>(&'n self, root: &Node, out: &mut Vec<&'n Node>) {
        if self.is_multi() {
            if !std::ptr::eq(self, root) {
                out.push(self);
            }
            for c in &self.children {
                c.multiparts(root, out);
            }
        }
    }
    /// About the decoded size from the size on the server: base64 lines are 76 characters (57 bytes) and CRLF.
    fn decoded_size(&self) -> usize {
        let size = self.size as i64;
        if self.encoding == "base64" {
            ((size - 2 * ((size + 77) / 78)).max(0) * 3 / 4) as usize
        } else {
            size as usize
        }
    }
    fn encoding(&self) -> Encoding {
        match self.encoding.as_str() {
            "base64" => Encoding::Base64,
            "quoted-printable" => Encoding::QuotedPrintable,
            _ => Encoding::None,
        }
    }
}

fn part_spec(part: &str) -> Option<Part> {
    let nums: Option<Vec<NonZeroU32>> =
        part.split('.').map(|n| n.parse::<u32>().ok().and_then(NonZeroU32::new)).collect();
    Vec1::try_from(nums?).ok().map(Part)
}

fn part_name(p: &Part) -> String {
    p.0.as_ref().iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".")
}

/// What one FETCH of a single message is asked for.
enum Want {
    Mime(String),
    /// the part's content, at most this many bytes
    Content(String, u32),
    Whole(String),
}

impl Session {
    /// The server's structure of one message, and its header if asked.
    async fn structure(&mut self, uid: u32, header: bool) -> Result<Option<(Node, Option<Vec<u8>>)>, ImapError> {
        let mut items = vec![MessageDataItemName::Uid, MessageDataItemName::BodyStructure];
        if header {
            items.push(MessageDataItemName::BodyExt {
                section: Some(Section::Header(None)),
                partial: None,
                peek: true,
            });
        }
        let got = self.fetch_items(uid, items).await?;
        let mut node = None;
        let mut head = None;
        for i in got {
            match i {
                MessageDataItem::BodyStructure(b) | MessageDataItem::Body(b) => node = Some(node_of(&b)),
                MessageDataItem::BodyExt { section: Some(Section::Header(None)), data, .. } => head = ns_bytes(&data),
                _ => {}
            }
        }
        Ok(node.map(|n| (n, head)))
    }

    /// Sections of one message by name ("header", "1.2.mime", "1.2"); empty when the message is gone.
    async fn sections(&mut self, uid: u32, wants: &[Want]) -> Result<HashMap<String, Vec<u8>>, ImapError> {
        let mut items = vec![MessageDataItemName::Uid];
        for w in wants {
            let (section, partial) = match w {
                Want::Mime(p) => (part_spec(p).map(Section::Mime), None),
                Want::Content(p, max) => {
                    (part_spec(p).map(Section::Part), Some((0, NonZeroU32::new(*max).unwrap_or(NonZeroU32::MIN))))
                }
                Want::Whole(p) => (part_spec(p).map(Section::Part), None),
            };
            if section.is_none() {
                return Ok(HashMap::new());
            }
            items.push(MessageDataItemName::BodyExt { section, partial, peek: true });
        }
        let mut out = HashMap::new();
        for i in self.fetch_items(uid, items).await? {
            if let MessageDataItem::BodyExt { section, data, .. } = i {
                let key = match section {
                    Some(Section::Header(None)) => "header".to_string(),
                    Some(Section::Mime(p)) => format!("{}.mime", part_name(&p)),
                    Some(Section::Part(p)) => part_name(&p),
                    _ => continue,
                };
                out.insert(key, ns_bytes(&data).unwrap_or_default());
            }
        }
        Ok(out)
    }

    async fn fetch_items(
        &mut self,
        uid: u32,
        items: Vec<MessageDataItemName<'static>>,
    ) -> Result<Vec<MessageDataItem<'static>>, ImapError> {
        let Some(n) = NonZeroU32::new(uid) else { return Ok(Vec::new()) };
        let (data, _) = self
            .run(CommandBody::Fetch {
                sequence_set: SequenceSet::from(n),
                macro_or_item_names: MacroOrMessageDataItemNames::MessageDataItemNames(items),
                uid: true,
                modifiers: Vec::new(),
            })
            .await?;
        for d in data {
            if let Data::Fetch { items, .. } = d {
                let items: Vec<MessageDataItem<'static>> = items.into_iter().collect();
                if items.iter().any(|i| matches!(i, MessageDataItem::Uid(u) if u.get() == uid)) {
                    return Ok(items);
                }
            }
        }
        Ok(Vec::new())
    }
}

fn ns_bytes(v: &NString<'_>) -> Option<Vec<u8>> {
    v.0.as_ref().map(|s| s.as_ref().to_vec())
}

/// A part's MIME header, ending in exactly one blank line.
fn head(b: &[u8]) -> Vec<u8> {
    let mut end = b.len();
    while end > 0 && matches!(b[end - 1], b'\r' | b'\n') {
        end -= 1;
    }
    let mut out = b[..end].to_vec();
    out.extend_from_slice(b"\r\n\r\n");
    out
}

/// The reader's body of a large message (as [`body::parse`] makes it), fetching only its header, the MIME headers of its
/// parts, its text and the pictures with a Content-ID (every one the HTML refers to is written into it, whatever its
/// size); the other parts' content is left out. The message is put back together from those pieces with the same
/// structure, so every part is numbered and treated exactly as in the full message, and parsed as usual. Attachments that
/// were left out get their size from the server, marked `approx`. `max` bounds what's downloaded.
pub async fn light_body(s: &mut Session, uid: u32, max: u64) -> Result<Option<Body>, ImapError> {
    let Some((bs, Some(header))) = s.structure(uid, true).await? else { return Ok(None) };
    if !bs.is_multi()
        || bs.has_attached_message()
        || secure_kind(&bs.content_type, bs.param("protocol"), bs.param("smime-type")).is_some()
    {
        return Ok(None);
    }
    let all = bs.leaves();
    let wanted: Vec<&Node> = all
        .iter()
        .copied()
        .filter(|n| !n.is_attachment() || (n.content_type.starts_with("image/") && n.id.is_some()))
        .collect();
    if wanted.iter().map(|n| n.size as u64).sum::<u64>() > max {
        return Ok(None);
    }
    let mut multiparts = Vec::new();
    bs.multiparts(&bs, &mut multiparts);
    let numbered = |n: &&Node| !n.part.is_empty() && n.part.split('.').all(|p| p.parse::<u32>().is_ok_and(|v| v > 0));
    if !all.iter().chain(multiparts.iter()).all(numbered) {
        return Ok(None);
    }
    // one more byte than the server said: a part that reaches it was bigger than its structure claimed
    let mut wants: Vec<Want> = all.iter().chain(multiparts.iter()).map(|n| Want::Mime(n.part.clone())).collect();
    wants.extend(wanted.iter().map(|n| Want::Content(n.part.clone(), n.size.saturating_add(1))));
    let got = s.sections(uid, &wants).await?;
    let keep: HashSet<&str> = wanted.iter().map(|n| n.part.as_str()).collect();

    fn build(
        n: &Node,
        header: Option<&Vec<u8>>,
        got: &HashMap<String, Vec<u8>>,
        keep: &HashSet<&str>,
        out: &mut Vec<u8>,
    ) -> bool {
        let Some(header) = header else { return false };
        out.extend_from_slice(&head(header));
        if n.is_multi() {
            let Some(boundary) = n.param("boundary") else { return false };
            for c in &n.children {
                out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                if !build(c, got.get(&format!("{}.mime", c.part)), got, keep, out) {
                    return false;
                }
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        } else if keep.contains(n.part.as_str()) {
            match got.get(&n.part) {
                Some(body) if body.len() <= n.size as usize => out.extend_from_slice(body),
                _ => return false,
            }
        }
        true
    }
    let mut source = Vec::new();
    if !build(&bs, Some(&header), &got, &keep, &mut source) {
        return Ok(None);
    }
    let mut body = body::parse(&source);
    if body.headers.secure.is_some() {
        return Ok(None);
    }
    let by_part: HashMap<&str, &Node> = all.iter().map(|n| (n.part.as_str(), *n)).collect();
    for a in &mut body.attachments {
        // every attachment must be a part of the structure, or the numbering isn't the server's
        let Some(n) = a.part.as_deref().and_then(|p| by_part.get(p)) else { return Ok(None) };
        if !keep.contains(n.part.as_str()) {
            a.size = n.decoded_size();
            a.approx = true;
        }
    }
    Ok(Some(body))
}

/// The content of these attachments (from a kept body: part number, type and size), each fetched on its own, decoded.
/// `None` when any of them can't be fetched this way, or comes back other than the parse said it is: the caller then
/// parses the whole message instead.
pub async fn download_attachments(
    s: &mut Session,
    uid: u32,
    metas: &[&AttachmentMeta],
    max: u64,
) -> Result<Option<Vec<Vec<u8>>>, ImapError> {
    if metas.is_empty() || metas.iter().any(|a| a.part.is_none()) {
        return Ok(None);
    }
    let Some((bs, _)) = s.structure(uid, false).await? else { return Ok(None) };
    if !bs.is_multi() {
        return Ok(None);
    }
    fn find<'n>(n: &'n Node, part: &str) -> Option<&'n Node> {
        if n.content_type == "message/rfc822" {
            return None; // parts of an attached message: left to the full parse
        }
        if n.part == part {
            return Some(n);
        }
        n.children
            .iter()
            .find(|c| part == c.part || part.starts_with(&format!("{}.", c.part)))
            .and_then(|c| find(c, part))
    }
    let mut out = Vec::new();
    for a in metas {
        let part = a.part.as_deref().unwrap_or_default();
        let Some(n) = find(&bs, part) else { return Ok(None) };
        // mailparser may name a generic type by the file name (application/octet-stream for "x.pdf" becomes application/pdf)
        if n.is_multi()
            || (n.content_type != a.content_type.to_ascii_lowercase() && n.content_type != "application/octet-stream")
        {
            return Ok(None);
        }
        if n.size as u64 > max.saturating_mul(2) {
            return Ok(None);
        }
        let got = s.sections(uid, &[Want::Whole(part.to_string())]).await?;
        let Some(raw) = got.get(part) else { return Ok(None) };
        // the bytes as they are in the message: no charset conversion, as in the parse
        let content = n.encoding().decode(raw).into_owned();
        if content.len() as u64 > max || (!a.approx && content.len() != a.size) {
            return Ok(None);
        }
        out.push(content);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(part: &str, t: &str, size: u32, enc: &str) -> Node {
        Node {
            part: part.into(),
            content_type: t.into(),
            params: vec![],
            id: None,
            disposition: None,
            encoding: enc.into(),
            size,
            children: vec![],
        }
    }

    #[test]
    fn small_rules() {
        let pdf = Node { disposition: Some("attachment".into()), ..leaf("2", "application/pdf", 1_000_000, "base64") };
        assert!(pdf.is_attachment());
        assert!(!leaf("1", "text/plain", 10, "7bit").is_attachment());
        assert!(Node { disposition: Some("attachment".into()), ..leaf("1", "text/plain", 10, "7bit") }.is_attachment());
        // 1,000,000 bytes of base64 in 78-byte lines hold about 730,000 bytes
        assert_eq!(pdf.decoded_size(), 730_768);
        assert_eq!(leaf("3", "text/plain", 500, "quoted-printable").decoded_size(), 500);
        assert_eq!(head(b"Content-Type: text/plain\r\n\r\n\r\n"), b"Content-Type: text/plain\r\n\r\n");
        assert_eq!(part_name(&part_spec("2.10.1").unwrap()), "2.10.1");
        assert!(part_spec("2.x").is_none() && part_spec("0").is_none());
    }
}
