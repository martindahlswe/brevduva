//! Small text helpers as NCMail writes them: `encodeURIComponent`, and iCalendar/vCard values and lines.

/// JavaScript's `encodeURIComponent`: everything but A–Z a–z 0–9 and `-_.!~*'()` percent-encoded as UTF-8.
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// JavaScript's `decodeURIComponent`, leaving a malformed sequence as it is (where JavaScript would throw).
pub fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// A text value for a vCard or iCalendar property (NCMail's `escText`): `\\ ; ,` escaped, every kind of line break
/// written as `\\n`, and other control characters removed.
pub fn esc_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' | ';' | ',' => {
                out.push('\\');
                out.push(c);
            }
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                out.push_str("\\n");
            }
            '\n' | '\u{85}' | '\u{2028}' | '\u{2029}' => out.push_str("\\n"),
            c if ('\u{0}'..='\u{8}').contains(&c)
                || ('\u{b}'..='\u{1f}').contains(&c)
                || ('\u{7f}'..='\u{9f}').contains(&c) => {}
            c => out.push(c),
        }
    }
    out
}

/// A content line folded at 74 octets per line, continuation lines starting with a space (NCMail's `fold`).
pub fn fold(line: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in line.chars() {
        if cur.len() + ch.len_utf8() > 74 {
            out.push(std::mem::take(&mut cur));
            cur.push(' ');
        }
        cur.push(ch);
    }
    out.push(cur);
    out.join("\r\n")
}

/// A one-component calendar object (VTODO or VEVENT) with these properties, as NCMail writes it.
pub fn ics(kind: &str, props: &[(String, String)]) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//NCMail//EN".into(),
        format!("BEGIN:{kind}"),
    ];
    lines.extend(props.iter().map(|(k, v)| format!("{k}:{v}")));
    lines.push(format!("END:{kind}"));
    lines.push("END:VCALENDAR".into());
    lines.iter().map(|l| fold(l)).collect::<Vec<_>>().join("\r\n") + "\r\n"
}

/// "@" written as the full-width "＠", so text taken from a mail can't mention (and notify) people in Talk.
pub fn no_mentions(s: &str) -> String {
    s.replace('@', "\u{FF20}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_javascript_and_ncmail() {
        assert_eq!(enc("a b/ä!*'()~"), "a%20b%2F%C3%A4!*'()~");
        assert_eq!(dec("a%20b%2F%C3%A4"), "a b/ä");
        assert_eq!(dec("100%"), "100%");
        assert_eq!(esc_text("a;b,c\\d\r\ne\nf\u{7}"), "a\\;b\\,c\\\\d\\ne\\nf");
        let long = "DESCRIPTION:".to_string() + &"å".repeat(40);
        let folded = fold(&long);
        assert!(folded.split("\r\n").all(|l| l.len() <= 74));
        assert_eq!(folded.replace("\r\n ", ""), long);
    }
}
