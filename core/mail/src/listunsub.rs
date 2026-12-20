//! Unsubscribing from mailing lists (List-Unsubscribe, RFC 2369, and one-click, RFC 8058), and List-Post for "Reply to
//! list". One click is offered only when a DKIM signature that passed covers both List-Unsubscribe headers and is the
//! one-click address's or the sender's domain. Mail in Junk gets no offer. As NCMail's `listunsub.ts`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Signature {
    pub d: String,
    pub covers: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Unsubscribe {
    pub http: Option<String>,
    pub mailto: Option<String>,
    pub one_click: bool,
    #[serde(default)]
    pub signatures: Vec<Signature>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Offer {
    /// "one-click", "link" or "mail"
    pub method: &'static str,
    pub target: String,
}

pub(crate) fn unfold(line: &str) -> String {
    let v = &line[line.find(':').map_or(0, |i| i + 1)..];
    let mut out = String::new();
    let mut lines = v.split('\n');
    if let Some(first) = lines.next() {
        out.push_str(first.trim_end_matches('\r'));
    }
    for l in lines {
        let l = l.trim_end_matches('\r');
        if l.starts_with([' ', '\t']) {
            out.push(' ');
            out.push_str(l.trim_start());
        } else {
            out.push_str(l);
        }
    }
    out.trim().to_string()
}

/// The `<...>` targets of a header value.
fn bracketed(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = v;
    while let Some(i) = rest.find('<') {
        let after = &rest[i + 1..];
        let Some(j) = after.find('>') else { break };
        let t = after[..j].trim();
        if !t.is_empty() && !t.contains(char::is_whitespace) {
            out.push(t.to_string());
        }
        rest = &after[j + 1..];
    }
    out
}

/// d= and h= of a DKIM-Signature header.
pub fn dkim_signature(line: &str) -> Signature {
    let mut d = String::new();
    let mut h = String::new();
    for t in unfold(line).split(';') {
        let Some((k, v)) = t.split_once('=') else { continue };
        let v: String = v.chars().filter(|c| !c.is_whitespace()).collect();
        match k.trim().to_ascii_lowercase().as_str() {
            "d" => d = v.to_ascii_lowercase().trim_end_matches('.').to_string(),
            "h" => h = v.to_ascii_lowercase(),
            _ => {}
        }
    }
    let names: Vec<&str> = h.split(':').collect();
    Signature { d, covers: names.contains(&"list-unsubscribe") && names.contains(&"list-unsubscribe-post") }
}

fn value(lines: &[(String, String)], key: &str) -> String {
    lines.iter().find(|(k, _)| k == key).map(|(_, l)| unfold(l)).unwrap_or_default()
}

fn is_http(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://")) && t.len() > 8
}

fn is_mailto(t: &str) -> bool {
    t.to_ascii_lowercase().starts_with("mailto:")
        && t[7..].split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
}

pub fn parse_unsubscribe(lines: &[(String, String)]) -> Option<Unsubscribe> {
    let targets = bracketed(&value(lines, "list-unsubscribe"));
    let http = targets.iter().find(|t| is_http(t)).cloned();
    let mailto = targets.iter().find(|t| is_mailto(t)).cloned();
    if http.is_none() && mailto.is_none() {
        return None;
    }
    let post = value(lines, "list-unsubscribe-post");
    let one_click = post.split([';', ' ', '\t']).any(|p| p.eq_ignore_ascii_case("List-Unsubscribe=One-Click"))
        && http.as_deref().is_some_and(|h| h.to_ascii_lowercase().starts_with("https:"));
    let signatures =
        lines.iter().filter(|(k, _)| k == "dkim-signature").take(10).map(|(_, l)| dkim_signature(l)).collect();
    Some(Unsubscribe {
        http: http.filter(|h| h.len() <= 2000),
        mailto: mailto.filter(|m| m.len() <= 2000),
        one_click,
        signatures,
    })
}

/// The one address a mailto: link names first; its subject, body and other recipients are not used.
pub fn mailto_address(mailto: Option<&str>) -> Option<String> {
    let m = mailto?;
    let rest = m.get(7..)?;
    let to = percent_decode(rest.split('?').next().unwrap_or(""))?;
    let to = to.split(',').next().unwrap_or("").trim().to_string();
    let bad = |c: char| c.is_whitespace() || "@,;:<>()\"\\".contains(c);
    let (local, domain) = to.split_once('@')?;
    let (host, tld) = domain.rsplit_once('.')?;
    (!local.is_empty()
        && !local.contains(bad)
        && !host.is_empty()
        && !host.contains(bad)
        && !tld.is_empty()
        && !tld.contains(bad))
    .then_some(to)
}

/// The subject a mailto: link asks for (`?subject=`), when it is one short line of text; None otherwise. Some lists
/// put a token in it to know who unsubscribes.
pub fn mailto_subject(mailto: Option<&str>) -> Option<String> {
    let query = mailto?.split_once('?')?.1;
    let value = query
        .split('&')
        .find_map(|p| p.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("subject")).map(|(_, v)| v))?;
    let s = percent_decode(value)?;
    let s = s.trim();
    (!s.is_empty()
        && s.chars().count() <= 200
        && !s.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}'))
    .then(|| s.to_string())
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn host_of(u: &str) -> Option<String> {
    url::Url::parse(u).ok()?.host_str().map(|h| h.to_ascii_lowercase())
}

fn under(host: &str, d: &str) -> bool {
    !d.is_empty() && (host == d || host.ends_with(&format!(".{d}")))
}

/// Whether one click may be used (see the module).
pub fn one_click_trusted(u: &Unsubscribe, dkim_pass: &[String], from_domain: &str) -> bool {
    let (true, Some(http)) = (u.one_click, u.http.as_deref()) else { return false };
    let Some(host) = host_of(http) else { return false };
    let sigs = &u.signatures;
    let domains: Vec<&str> = dkim_pass
        .iter()
        .flat_map(|p| -> Vec<&Signature> {
            if p.is_empty() {
                if dkim_pass.len() == 1 && sigs.len() == 1 { vec![&sigs[0]] } else { vec![] }
            } else {
                sigs.iter().filter(|s| s.d.trim_end_matches('.') == p).collect()
            }
        })
        .filter(|s| s.covers)
        .map(|s| s.d.as_str())
        .collect();
    domains.iter().any(|d| under(&host, d) || under(&from_domain.to_ascii_lowercase(), d))
}

/// What the reader may offer for a message.
pub fn offer(
    u: Option<&Unsubscribe>,
    dkim_pass: &[String],
    folder_special: Option<&str>,
    from_addr: &str,
) -> Option<Offer> {
    let u = u?;
    if folder_special == Some("\\Junk") {
        return None;
    }
    let from_domain = if from_addr.contains('@') { from_addr.rsplit('@').next().unwrap_or("") } else { "" };
    if one_click_trusted(u, dkim_pass, from_domain) {
        return Some(Offer { method: "one-click", target: host_of(u.http.as_deref()?)? });
    }
    if let Some(to) = mailto_address(u.mailto.as_deref()) {
        return Some(Offer { method: "mail", target: to });
    }
    u.http.as_ref().map(|h| Offer { method: "link", target: h.clone() })
}

/// One-click unsubscribing (RFC 8058): a POST to the list's https address, no redirects followed. The error is in words
/// for the user.
pub async fn one_click(url: &str) -> Result<(), String> {
    let host = host_of(url).unwrap_or_default();
    crate::tls::use_ring();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("Brevduva")
        .build()
        .map_err(|_| format!("{host} did not answer. Try again later."))?;
    let r = client
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|_| format!("{host} did not answer. Try again later."))?;
    if r.status().as_u16() >= 400 {
        return Err(format!("{host} refused the request ({}).", r.status().as_u16()));
    }
    Ok(())
}

/// The list's posting address (List-Post's first mailto:), or None.
pub fn parse_list_post(lines: &[(String, String)]) -> Option<String> {
    let line = lines.iter().find(|(k, _)| k == "list-post")?.1.clone();
    let m = bracketed(&unfold(&line))
        .into_iter()
        .find(|t| t.to_ascii_lowercase().starts_with("mailto:") && t.len() <= 2000);
    mailto_address(m.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect()
    }

    #[test]
    fn one_click_needs_a_covering_signature() {
        let l = lines(&[
            ("list-unsubscribe", "List-Unsubscribe: <https://news.shop.test/u?x=1>, <mailto:u@shop.test?subject=bye>"),
            ("list-unsubscribe-post", "List-Unsubscribe-Post: List-Unsubscribe=One-Click"),
            (
                "dkim-signature",
                "DKIM-Signature: v=1; d=shop.test; h=from:list-unsubscribe:\r\n list-unsubscribe-post; b=x",
            ),
        ]);
        let u = parse_unsubscribe(&l).unwrap();
        assert!(u.one_click);
        assert_eq!(u.signatures, [Signature { d: "shop.test".into(), covers: true }]);
        assert_eq!(
            offer(Some(&u), &["shop.test".into()], None, "a@shop.test").unwrap(),
            Offer { method: "one-click", target: "news.shop.test".into() }
        );
        // no passing signature: the address to mail instead
        assert_eq!(
            offer(Some(&u), &[], None, "a@shop.test").unwrap(),
            Offer { method: "mail", target: "u@shop.test".into() }
        );
        assert!(offer(Some(&u), &[], Some("\\Junk"), "a@shop.test").is_none());
        assert_eq!(mailto_address(Some("mailto:a%40b.test")), Some("a@b.test".into()));
        // a line break written into the address is no address (it would add a header line to the mail sent)
        assert_eq!(mailto_address(Some("mailto:u@shop.test%0D%0ABcc:%20x@y.test")), None);
        assert_eq!(mailto_address(Some("mailto:u%0D@shop.test")), None);
        assert_eq!(
            parse_list_post(&lines(&[("list-post", "List-Post: <mailto:list@x.test>")])),
            Some("list@x.test".into())
        );
    }

    #[test]
    fn a_mailto_subject_is_used_when_it_is_one_short_line() {
        assert_eq!(mailto_subject(Some("mailto:u@shop.test?subject=bye")), Some("bye".into()));
        assert_eq!(
            mailto_subject(Some("mailto:u@shop.test?body=x&Subject=unsubscribe%3A%20ab12")),
            Some("unsubscribe: ab12".into())
        );
        assert_eq!(mailto_subject(Some("mailto:u@shop.test?subject=R%C3%A4kna%20bort")), Some("Räkna bort".into()));
        assert_eq!(mailto_subject(Some("mailto:u@shop.test")), None);
        assert_eq!(mailto_subject(Some("mailto:u@shop.test?body=unsubscribe")), None);
        assert_eq!(mailto_subject(Some("mailto:u@shop.test?subject=")), None);
        // a line break or other control character, or a very long one: not used
        assert_eq!(mailto_subject(Some("mailto:u@shop.test?subject=a%0D%0ABcc:%20x@y.test")), None);
        assert_eq!(mailto_subject(Some(&format!("mailto:u@shop.test?subject={}", "a".repeat(201)))), None);
        assert_eq!(mailto_subject(None), None);
        assert_eq!(parse_list_post(&lines(&[("list-post", "List-Post: NO")])), None);
    }
}
