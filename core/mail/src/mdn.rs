//! Read receipts (RFC 8098): reading a request and deciding whether to offer an answer. As NCMail's `mdn.ts`; the answer
//! itself is built by [`crate::compose::build_mdn`].

use serde::{Deserialize, Serialize};

use crate::listunsub::unfold;

/// The keyword that marks a message whose request was answered (sent or declined).
pub const MDN_SENT: &str = "$MDNSent";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptRequest {
    /// Where the receipt should go.
    pub to: String,
    /// The envelope sender (Return-Path), "" for a null sender, None when there's none.
    pub return_path: Option<String>,
}

fn is_address(a: &str) -> bool {
    let bad = |c: char| c.is_whitespace() || "@<>()\",;:\\".contains(c);
    let Some((local, domain)) = a.split_once('@') else { return false };
    let Some((host, tld)) = domain.rsplit_once('.') else { return false };
    !local.is_empty()
        && !local.contains(bad)
        && !host.is_empty()
        && !host.contains(bad)
        && !tld.is_empty()
        && !tld.contains(bad)
}

/// The first address in a header value: inside <...>, else the first bare one.
fn first_address(value: &str) -> Option<String> {
    let mut plain = String::new();
    let mut depth = 0;
    for c in value.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => {
                depth -= 1;
                plain.push(' ');
            }
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let bracketed = plain.find('<').and_then(|i| {
        let rest = &plain[i + 1..];
        let j = rest.find('>')?;
        let t = rest[..j].trim();
        (!t.is_empty() && !t.contains(char::is_whitespace) && !t.contains('<')).then(|| t.to_string())
    });
    let a = bracketed.or_else(|| {
        plain.split(|c: char| c.is_whitespace() || c == ',' || c == ';').find(|t| t.contains('@')).map(str::to_string)
    })?;
    (a.len() <= 320 && is_address(&a) && a.bytes().all(|b| (0x21..=0x7e).contains(&b))).then_some(a)
}

pub fn parse_receipt_request(lines: &[(String, String)]) -> Option<ReceiptRequest> {
    let dnt = lines.iter().find(|(k, _)| k == "disposition-notification-to")?;
    let to = first_address(&unfold(&dnt.1))?;
    // only a Return-Path at the very top counts: the one added at final delivery
    let return_path = match lines.first() {
        Some((k, l)) if k == "return-path" => {
            let v = unfold(l);
            let empty = v.find('<').is_some_and(|i| v[i + 1..].trim_start().starts_with('>'));
            Some(if empty { String::new() } else { first_address(&v).unwrap_or_default() })
        }
        _ => None,
    };
    Some(ReceiptRequest { to, return_path })
}

fn domain_of(a: &str) -> String {
    a.rsplit('@').next().unwrap_or("").to_ascii_lowercase()
}

/// Where a receipt may be sent, or None: no request, answered already, mail in Junk, Sent or Drafts, your own mail, or a
/// receipt address in another domain than the envelope sender's.
pub fn receipt_offer(
    r: Option<&ReceiptRequest>,
    flags: &[String],
    folder_special: Option<&str>,
    from_mine: bool,
) -> Option<String> {
    let r = r?;
    let rp = r.return_path.as_deref().filter(|p| !p.is_empty())?;
    if flags.iter().any(|f| f == MDN_SENT) || from_mine {
        return None;
    }
    if matches!(folder_special, Some("\\Junk" | "\\Sent" | "\\Drafts")) {
        return None;
    }
    (domain_of(&r.to) == domain_of(rp)).then(|| r.to.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_to_the_envelope_senders_domain() {
        let l: Vec<(String, String)> = [
            ("return-path", "Return-Path: <bounce@a.test>"),
            ("disposition-notification-to", "Disposition-Notification-To: Anna (x) <anna@a.test>"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let r = parse_receipt_request(&l).unwrap();
        assert_eq!(r, ReceiptRequest { to: "anna@a.test".into(), return_path: Some("bounce@a.test".into()) });
        assert_eq!(receipt_offer(Some(&r), &[], None, false), Some("anna@a.test".into()));
        assert_eq!(receipt_offer(Some(&r), &[MDN_SENT.into()], None, false), None);
        assert_eq!(receipt_offer(Some(&r), &[], Some("\\Junk"), false), None);
        let other = ReceiptRequest { to: "x@evil.test".into(), return_path: Some("b@a.test".into()) };
        assert_eq!(receipt_offer(Some(&other), &[], None, false), None);
    }
}
