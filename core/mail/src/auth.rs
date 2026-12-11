//! Cues that a message may not be from who it says: what the receiving server concluded about SPF, DKIM and DMARC (its
//! Authentication-Results header), and whether the sender's domain looks like one you know but isn't. As NCMail's
//! `phishing.ts`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthResult {
    pub spf: String,
    pub dkim: String,
    pub dmarc: String,
    pub present: bool,
    /// One entry per DKIM signature that passed: its domain (header.d, else header.i's), "" when neither is given.
    pub dkim_pass: Vec<String>,
    pub from_domain: String,
    pub dkim_domain: String,
    pub spf_domain: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Warning {
    pub kind: &'static str,
    pub level: &'static str,
    pub message: String,
}

/// Text with (comments) taken out.
fn without_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(' ');
                }
            }
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn starts_at_boundary(s: &str, at: usize) -> bool {
    at == 0 || s[..at].ends_with([';', ' ', '\t', '\r', '\n'])
}

/// `key=word` (letters only), where key starts at the start or after ; or white space.
fn word(s: &str, key: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(key) {
        let at = from + i;
        from = at + 1;
        if !starts_at_boundary(&lower, at) {
            continue;
        }
        let rest = lower[at + key.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix('=') {
            let w: String = rest.trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            if !w.is_empty() {
                return w;
            }
        }
    }
    String::new()
}

/// `key=value` anywhere (value up to white space, ; or a quote).
fn prop(s: &str, key: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(key) {
        let at = from + i;
        from = at + 1;
        let rest = lower[at + key.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix('=') {
            let v: String = rest.trim_start().trim_start_matches('"').chars().take_while(|c| !c.is_whitespace() && *c != ';' && *c != '"').collect();
            if !v.is_empty() {
                return v;
            }
        }
    }
    String::new()
}

/// The DKIM results that passed in one Authentication-Results value.
pub fn passed_dkim(s: &str) -> Vec<String> {
    let plain = without_comments(s);
    plain
        .split(';')
        .skip(1)
        .filter(|r| {
            let r = r.trim_start().to_ascii_lowercase();
            r.strip_prefix("dkim").map(|x| x.trim_start()).and_then(|x| x.strip_prefix('=')).map(|x| x.trim_start()).is_some_and(|x| {
                x.starts_with("pass") && !x[4..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
        })
        .map(|r| {
            let d = prop(r, "header.d");
            let d = if d.is_empty() { prop(r, "header.i").rsplit('@').next().unwrap_or("").to_string() } else { d };
            d.trim_end_matches('.').to_string()
        })
        .collect()
}

/// The authserv-id of one Authentication-Results value.
pub fn authserv_id(v: &str) -> String {
    without_comments(v).split(';').next().unwrap_or("").split_whitespace().next().unwrap_or("").to_ascii_lowercase()
}

/// The receiving server's Authentication-Results: the first with a trusted authserv-id when BREVDUVA_AUTHSERV_ID (or
/// NCMAIL_AUTHSERV_ID) is set, otherwise the topmost one. Received-SPF is a fallback for the SPF result only.
pub fn parse_auth(values: &[String], received_spf: Option<&str>) -> AuthResult {
    let trusted: Vec<String> = std::env::var("BREVDUVA_AUTHSERV_ID")
        .or_else(|_| std::env::var("NCMAIL_AUTHSERV_ID"))
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let s = if trusted.is_empty() {
        values.first().cloned().unwrap_or_default()
    } else {
        values.iter().find(|v| trusted.contains(&authserv_id(v))).cloned().unwrap_or_default()
    };
    let rs = received_spf.unwrap_or("");
    let spf = {
        let w = word(&s, "spf");
        if w.is_empty() { rs.trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase() } else { w }
    };
    AuthResult {
        spf,
        dkim: word(&s, "dkim"),
        dmarc: word(&s, "dmarc"),
        present: !s.is_empty() || !rs.is_empty(),
        dkim_pass: passed_dkim(&s),
        from_domain: prop(&s, "header.from"),
        dkim_domain: prop(&s, "header.d"),
        spf_domain: prop(&s, "smtp.mailfrom").rsplit('@').next().unwrap_or("").to_string(),
    }
}

/// Same domain, or one under the other (relaxed alignment, without a public suffix list).
fn aligned(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}")))
}

/// The receiving server positively confirmed the From domain.
pub fn sender_authenticated(a: &AuthResult, from_domain: &str) -> bool {
    if !a.present {
        return false;
    }
    let from = from_domain.to_ascii_lowercase();
    a.dmarc == "pass" || a.dkim_pass.iter().any(|d| aligned(&from, d)) || (a.spf == "pass" && aligned(&from, &a.spf_domain))
}

pub fn auth_warnings(a: &AuthResult, from_domain: &str) -> Vec<Warning> {
    if !a.present {
        return Vec::new();
    }
    let failed = |r: &str| r == "fail" || r == "permerror";
    let mut out = Vec::new();
    if a.dmarc == "fail" {
        let d = if from_domain.is_empty() { "this address" } else { from_domain };
        out.push(Warning { kind: "auth", level: "bad", message: format!("This message failed the sender checks (DMARC): the server that sent it is not allowed to send mail as {d}. It may be forged.") });
    } else if failed(&a.spf) && a.dkim != "pass" {
        let dkim = if a.dkim.is_empty() { String::new() } else { format!(", DKIM {}", a.dkim) };
        out.push(Warning { kind: "auth", level: "bad", message: format!("This message did not pass the sender checks (SPF {}{dkim}). It may be forged.", a.spf) });
    } else if a.spf == "softfail" && a.dkim != "pass" {
        out.push(Warning { kind: "auth", level: "warn", message: "The sending server is not clearly allowed to send for this address (SPF softfail), and there is no valid signature (DKIM).".into() });
    }
    out
}

pub const BRANDS: [&str; 16] = [
    "paypal.com", "microsoft.com", "office.com", "outlook.com", "google.com", "gmail.com", "apple.com", "icloud.com", "amazon.com",
    "facebook.com", "linkedin.com", "dropbox.com", "docusign.com", "netflix.com", "github.com", "nextcloud.com",
];
const BRAND_TLDS: [&str; 23] = [
    "microsoft", "google", "apple", "amazon", "azure", "office", "windows", "bing", "skype", "xbox", "aws", "youtube", "android",
    "chrome", "gmail", "linkedin", "facebook", "meta", "ibm", "oracle", "sap", "ing", "bmw",
];
const TRUSTED_INFRA: [&str; 18] = [
    "microsoft.com", "microsoftonline.com", "office365.com", "onmicrosoft.com", "outlook.com", "office.com", "amazonses.com",
    "google.com", "googlemail.com", "gmail.com", "sendgrid.net", "mailchimp.com", "mcsv.net", "mandrillapp.com", "salesforce.com",
    "atlassian.net", "github.com", "nextcloud.com",
];

/// Edit distance, or 3 for lengths more than 2 apart.
pub fn lev(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut d: Vec<Vec<usize>> = (0..=a.len()).map(|i| { let mut r = vec![0; b.len() + 1]; r[0] = i; r }).collect();
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
    }
    d[a.len()][b.len()]
}

/// What the eye sees: 0 for o, 1/l/i alike, rn for m and so on.
pub fn skeleton(s: &str) -> String {
    s.to_lowercase()
        .replace("rn", "m")
        .replace("vv", "w")
        .replace("cl", "d")
        .replace('0', "o")
        .chars()
        .map(|c| match c {
            '1' | 'i' | 'l' | '|' => 'l',
            '5' | '$' => 's',
            '3' => 'e',
            c => c,
        })
        .collect()
}

fn sld(d: &str) -> &str {
    let parts: Vec<&str> = d.split('.').collect();
    if parts.len() >= 2 { parts[parts.len() - 2] } else { d }
}
fn registrable(d: &str) -> String {
    let parts: Vec<&str> = d.split('.').collect();
    parts[parts.len().saturating_sub(2)..].join(".")
}

pub fn domain_warnings(domain: &str, known: &[String]) -> Vec<Warning> {
    let domain = domain.to_lowercase();
    let tld = domain.rsplit('.').next().unwrap_or("");
    if BRAND_TLDS.contains(&tld) || TRUSTED_INFRA.iter().any(|t| domain == *t || domain.ends_with(&format!(".{t}"))) {
        return Vec::new();
    }
    let reg = registrable(&domain);
    let mut out = Vec::new();
    if !domain.is_ascii() || domain.split('.').any(|l| l.starts_with("xn--")) {
        out.push(Warning { kind: "lookalike", level: "warn", message: format!("The sender's domain ({domain}) uses unusual characters that can imitate a familiar name.") });
    }
    if known.iter().any(|k| *k == reg || domain == *k || domain.ends_with(&format!(".{k}"))) {
        return out;
    }
    for k in known {
        let (a, b) = (sld(&reg), sld(k));
        if a == b || b.chars().count() < 5 || a.chars().count() < 5 {
            continue;
        }
        let (sa, sb) = (skeleton(a), skeleton(b));
        let (la, lb) = (a.chars().count(), b.chars().count());
        let similar = (lev(a, b) == 1 && la >= 6 && lb >= 6) || sa == sb || sa.split('-').any(|p| p == sb) || (la > lb + 3 && sa.contains(&sb));
        if similar {
            out.push(Warning { kind: "lookalike", level: "bad", message: format!("The sender's domain ({reg}) looks like {k}, but it is not the same. This is a common way to trick people.") });
            break;
        }
    }
    out
}

/// "name@domain" written in the display name, when it isn't the sender's domain.
pub fn name_spoof(from_name: &str, domain: &str) -> Option<Warning> {
    let name = from_name.trim();
    let found = name.split(|c: char| c.is_whitespace() || "<>\"'".contains(c)).find_map(|t| {
        let (_, d) = t.split_once('@')?;
        let (_, tld) = d.rsplit_once('.')?;
        (tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())).then(|| d.to_ascii_lowercase())
    })?;
    (found != domain).then(|| Warning {
        kind: "name-spoof",
        level: "bad",
        message: format!("The name shown (\u{201c}{name}\u{201d}) contains an address at {found}, but the message really comes from {domain}."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_results_and_warns() {
        let ar = "mx.example.test; spf=pass smtp.mailfrom=bounce@news.shop.test; dkim=pass (good) header.d=shop.test; dmarc=pass header.from=shop.test";
        let a = parse_auth(&[ar.into()], None);
        assert_eq!((a.spf.as_str(), a.dkim.as_str(), a.dmarc.as_str()), ("pass", "pass", "pass"));
        assert_eq!(a.dkim_pass, ["shop.test"]);
        assert_eq!(a.spf_domain, "news.shop.test");
        assert!(sender_authenticated(&a, "shop.test"));
        let bad = parse_auth(&["mx; spf=fail smtp.mailfrom=x@evil.test; dkim=none".into()], None);
        let w = auth_warnings(&bad, "bank.test");
        assert_eq!(w[0].message, "This message did not pass the sender checks (SPF fail, DKIM none). It may be forged.");
        assert!(!parse_auth(&[], None).present);
        assert_eq!(parse_auth(&[], Some("Softfail (x)")).spf, "softfail");
    }

    #[test]
    fn look_alikes() {
        let known = vec!["paypal.com".to_string(), "example.test".to_string()];
        assert_eq!(domain_warnings("paypa1.com", &known)[0].level, "bad");
        assert_eq!(domain_warnings("paypal-security.net", &known)[0].kind, "lookalike");
        assert!(domain_warnings("mail.example.test", &known).is_empty());
        assert!(domain_warnings("microsoft.com", &known).is_empty());
        assert!(name_spoof("support@paypal.com", "evil.test").is_some());
        assert!(name_spoof("Anna Svensson", "evil.test").is_none());
    }
}
