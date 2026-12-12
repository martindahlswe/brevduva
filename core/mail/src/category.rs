//! What kind of mail a message is, from its headers alone, for the split inbox: written by a person, a newsletter or
//! mailing list, or a notification sent by a machine.
//!  - a notification says so (Auto-Submitted other than "no", RFC 3834), or comes from an address nobody reads
//!    (noreply@, notifications@, mailer-daemon@ and the like)
//!  - a newsletter or mailing list carries a List-Unsubscribe or List-Id (RFC 2369, 2919), or Precedence bulk, list
//!    or junk
//!  - anything else is from a person
//!
//! What the headers can't tell is decided where the mail is stored: your own mail, and replies in a conversation you
//! took part in, are always from a person; a sender you filed as a newsletter stays one (core/src/screener.rs).

use serde::Serialize;

/// The kind of a message, as stored (`messages.category`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    People,
    Newsletter,
    Notification,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::People => "people",
            Category::Newsletter => "newsletter",
            Category::Notification => "notification",
        }
    }
}

/// The header fields the kind is told from (fetched with the rest of [`crate::headers::FIELDS`]).
pub const FIELDS: &[&str] = &["LIST-ID", "LIST-UNSUBSCRIBE", "PRECEDENCE", "AUTO-SUBMITTED"];

/// What the headers say, raw (unfolded) values or None when the header isn't there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signals {
    pub list_id: Option<String>,
    pub list_unsubscribe: Option<String>,
    pub precedence: Option<String>,
    pub auto_submitted: Option<String>,
}

impl Signals {
    /// The signals in a header block.
    pub fn of(block: &[u8]) -> Signals {
        let h = |n| crate::headers::raw_header(block, n);
        Signals { list_id: h("List-Id"), list_unsubscribe: h("List-Unsubscribe"), precedence: h("Precedence"), auto_submitted: h("Auto-Submitted") }
    }
}

/// The start of an address nobody reads (before the @, with any +tag left off).
const NO_REPLY: &[&str] = &[
    "noreply",
    "no-reply",
    "no_reply",
    "donotreply",
    "do-not-reply",
    "do_not_reply",
    "notification",
    "notifications",
    "notify",
    "mailer-daemon",
    "postmaster",
    "bounce",
    "bounces",
    "alerts",
];

/// True when `addr` looks like an address that sends and never reads: noreply@, notifications@, mailer-daemon@…
pub fn is_no_reply(addr: &str) -> bool {
    let Some((local, _)) = addr.trim().rsplit_once('@') else { return false };
    let local = local.to_ascii_lowercase();
    let base = local.split('+').next().unwrap_or("");
    NO_REPLY.contains(&base) || base.starts_with("noreply") || base.starts_with("no-reply") || base.starts_with("donotreply") || base.starts_with("do-not-reply")
}

/// The kind of a message from its sender's address and its headers.
pub fn classify(from_addr: &str, s: &Signals) -> Category {
    let present = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.trim().is_empty());
    let auto = s.auto_submitted.as_deref().map(|v| v.trim().to_ascii_lowercase());
    // "no" (or a value that starts with it, as "no; comment") means sent by a person
    if auto.as_deref().is_some_and(|v| !v.is_empty() && v.split([';', ' ']).next() != Some("no")) || is_no_reply(from_addr) {
        return Category::Notification;
    }
    let precedence = s.precedence.as_deref().map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    if present(&s.list_unsubscribe) || present(&s.list_id) || ["bulk", "list", "junk"].contains(&precedence.as_str()) {
        return Category::Newsletter;
    }
    Category::People
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(f: impl FnOnce(&mut Signals)) -> Signals {
        let mut s = Signals::default();
        f(&mut s);
        s
    }

    #[test]
    fn a_person_writing_is_people() {
        assert_eq!(classify("anna@example.test", &Signals::default()), Category::People);
        // Auto-Submitted: no is a person, as is a header left empty
        assert_eq!(classify("anna@example.test", &with(|s| s.auto_submitted = Some("no".into()))), Category::People);
        assert_eq!(classify("anna@example.test", &with(|s| s.list_id = Some("  ".into()))), Category::People);
        assert_eq!(classify("anna@example.test", &with(|s| s.precedence = Some("first-class".into()))), Category::People);
        // a name that only starts like a no-reply word is a person
        assert_eq!(classify("notifyme.anna@example.test", &Signals::default()), Category::People);
    }

    #[test]
    fn machines_are_notifications() {
        for auto in ["auto-generated", "auto-replied", "Auto-Notified; owner-email=\"x@y\""] {
            assert_eq!(classify("anna@example.test", &with(|s| s.auto_submitted = Some(auto.into()))), Category::Notification, "{auto}");
        }
        for addr in ["noreply@shop.test", "no-reply@github.test", "DoNotReply@bank.test", "do-not-reply@x.test", "notifications@github.test",
            "notification@x.test", "MAILER-DAEMON@mx.test", "postmaster@x.test", "noreply+abc@x.test", "noreply-billing@x.test"]
        {
            assert_eq!(classify(addr, &Signals::default()), Category::Notification, "{addr}");
        }
        // a notification wins over the list headers it often carries too
        assert_eq!(classify("noreply@shop.test", &with(|s| s.list_unsubscribe = Some("<https://x.test/u>".into()))), Category::Notification);
    }

    #[test]
    fn lists_and_bulk_mail_are_newsletters() {
        assert_eq!(classify("news@shop.test", &with(|s| s.list_unsubscribe = Some("<mailto:u@shop.test>".into()))), Category::Newsletter);
        assert_eq!(classify("anna@example.test", &with(|s| s.list_id = Some("Rust users <users.rust.test>".into()))), Category::Newsletter);
        for p in ["bulk", "List", " junk "] {
            assert_eq!(classify("news@shop.test", &with(|s| s.precedence = Some(p.into()))), Category::Newsletter, "{p}");
        }
    }

    #[test]
    fn signals_come_from_the_header_block() {
        let block = b"From: News <news@shop.test>\r\nList-Unsubscribe: <https://shop.test/u?x=1>,\r\n <mailto:u@shop.test>\r\nPrecedence: bulk\r\n\r\n";
        let s = Signals::of(block);
        assert_eq!(s.list_unsubscribe.as_deref(), Some("<https://shop.test/u?x=1>, <mailto:u@shop.test>"));
        assert_eq!(s.precedence.as_deref(), Some("bulk"));
        assert_eq!((s.list_id, s.auto_submitted), (None, None));
    }
}
