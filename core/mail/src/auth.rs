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
    /// The domain DMARC was checked for (the dmarc result's header.from).
    pub from_domain: String,
    pub dkim_domain: String,
    pub spf_domain: String,
    /// The message names more than one sender (several From addresses or headers): which one the checks were about
    /// can't be told, so it never counts as authenticated. Only an input to that verdict: not sent to the page.
    #[serde(default, skip_serializing)]
    pub several_from: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Warning {
    pub kind: &'static str,
    pub level: &'static str,
    pub message: String,
}

/// A piece of an Authentication-Results value (RFC 8601 §2.2), comments taken out.
#[derive(Debug, Clone, PartialEq)]
enum Token {
    /// A run of text, or a quoted string, or several written together ("a b"@c.test): one value.
    Value(String),
    Equals,
    Semicolon,
}

/// The value's tokens. Comments (nested, with \-escapes) go; quoted strings are kept whole, so nothing inside a
/// comment or a quoted string is ever read as a result or a property.
fn tokens(v: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut cur = String::new();
    let mut have = false; // `cur` holds a value (perhaps an empty quoted string)
    let flush = |out: &mut Vec<Token>, cur: &mut String, have: &mut bool| {
        if *have {
            out.push(Token::Value(std::mem::take(cur)));
            *have = false;
        }
    };
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' => {
                flush(&mut out, &mut cur, &mut have);
                let mut depth = 1;
                while depth > 0 {
                    match chars.next() {
                        Some('\\') => {
                            chars.next();
                        }
                        Some('(') => depth += 1,
                        Some(')') => depth -= 1,
                        Some(_) => {}
                        None => break,
                    }
                }
            }
            '"' => {
                have = true;
                loop {
                    match chars.next() {
                        Some('\\') => cur.extend(chars.next()),
                        Some('"') | None => break,
                        Some(x) => cur.push(x),
                    }
                }
            }
            ';' => {
                flush(&mut out, &mut cur, &mut have);
                out.push(Token::Semicolon);
            }
            '=' => {
                flush(&mut out, &mut cur, &mut have);
                out.push(Token::Equals);
            }
            c if c.is_whitespace() => flush(&mut out, &mut cur, &mut have),
            c => {
                have = true;
                cur.push(c);
            }
        }
    }
    flush(&mut out, &mut cur, &mut have);
    out
}

/// One result in an Authentication-Results value: `method=result`, then its properties (`ptype.property=value`).
#[derive(Debug, Clone, PartialEq, Default)]
struct ResInfo {
    method: String,
    result: String,
    props: Vec<(String, String)>,
}

impl ResInfo {
    fn prop(&self, key: &str) -> &str {
        self.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).unwrap_or("")
    }
}

/// An Authentication-Results value taken apart (RFC 8601 §2.2): the authserv-id, then each result. A part that
/// doesn't start with `method=result` is passed over whole.
fn read_results(v: &str) -> (String, Vec<ResInfo>) {
    let mut parts = tokens(v).into_iter().fold(vec![Vec::new()], |mut acc: Vec<Vec<Token>>, t| {
        if t == Token::Semicolon {
            acc.push(Vec::new());
        } else if let Some(last) = acc.last_mut() {
            last.push(t);
        }
        acc
    });
    let head = parts.remove(0);
    let id = match head.first() {
        Some(Token::Value(s)) => s.to_ascii_lowercase(),
        _ => String::new(),
    };
    let mut out = Vec::new();
    for p in parts {
        let mut it = p.into_iter();
        let (Some(Token::Value(method)), Some(Token::Equals), Some(Token::Value(result))) =
            (it.next(), it.next(), it.next())
        else {
            continue;
        };
        // "dkim/1": the method's version is no part of its name
        let method = method.split('/').next().unwrap_or("").trim().to_ascii_lowercase();
        let mut r = ResInfo { method, result: result.to_ascii_lowercase(), props: Vec::new() };
        let rest: Vec<Token> = it.collect();
        let mut i = 0;
        while i + 1 < rest.len() {
            match (&rest[i], &rest[i + 1], rest.get(i + 2)) {
                (Token::Value(k), Token::Equals, Some(Token::Value(v))) => {
                    r.props.push((k.to_ascii_lowercase(), v.clone()));
                    i += 3;
                }
                _ => i += 1,
            }
        }
        out.push(r);
    }
    (id, out)
}

/// The domain of a property value: after its last @ (smtp.mailfrom, header.i), lower case, without a final dot.
fn domain_part(v: &str) -> String {
    v.rsplit('@').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase()
}

/// The DKIM results that passed in one Authentication-Results value.
pub fn passed_dkim(s: &str) -> Vec<String> {
    read_results(s)
        .1
        .iter()
        .filter(|r| r.method == "dkim" && r.result == "pass")
        .map(|r| {
            let d = r.prop("header.d");
            if d.is_empty() { domain_part(r.prop("header.i")) } else { d.trim_end_matches('.').to_ascii_lowercase() }
        })
        .collect()
}

/// The authserv-id of one Authentication-Results value.
pub fn authserv_id(v: &str) -> String {
    read_results(v).0
}

/// The authserv-ids set to be trusted in the environment (BREVDUVA_AUTHSERV_ID, separated by commas).
pub fn configured_authserv_ids() -> Vec<String> {
    authserv_ids_from(|name| std::env::var(name).ok())
}

/// The authserv-ids from an environment read through `var`; only BREVDUVA_AUTHSERV_ID counts.
fn authserv_ids_from(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    var("BREVDUVA_AUTHSERV_ID")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Most mail server names one account may be given.
pub const MAX_AUTHSERV_IDS: usize = 5;

/// A mail server name as it may be set: a token like a host name (letters, digits, dots, hyphens, underscores), at
/// most 253 characters. A name with a space or a line break in it could never be one a server writes.
pub fn valid_authserv_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with(['.', '-'])
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

/// The mail server names as the person typed them (several separated by commas): lower case, without a final dot,
/// each once. Blank is none. A name that isn't one, or too many, is refused with what to do.
pub fn parse_authserv_ids(s: &str) -> Result<Vec<String>, &'static str> {
    if s.len() > 2000 {
        return Err("That is too long for mail server names.");
    }
    let mut out: Vec<String> = Vec::new();
    for part in s.split(',') {
        let id = part.trim().trim_end_matches('.').to_ascii_lowercase();
        if id.is_empty() {
            continue;
        }
        if !valid_authserv_id(&id) {
            return Err(
                "Enter a mail server name such as mx.example.com: letters, digits, dots and hyphens, no spaces.",
            );
        }
        if !out.contains(&id) {
            out.push(id);
        }
    }
    if out.len() > MAX_AUTHSERV_IDS {
        return Err("Enter at most 5 mail server names.");
    }
    Ok(out)
}

/// Whose Authentication-Results are believed for an account. Names set in the environment decide when there are
/// any (with the mail server's host name, as before such a setting existed); else the names set for the account, and
/// only those: the person said which name their server writes, and any other (the host name too) is one a sender
/// could write into a message with nothing removing it; else the mail server's host name, the name such servers
/// usually write. The host name is a guess, so it is believed with care (it then has a mark in front, [`TOP_ONLY`] or
/// [`FAILURES_ONLY`]): when recent mail shows that the server writes it (`writes_host`, [`writes_results`]), its
/// topmost result counts; until then only a failed check does, as nobody forges that about their own mail.
pub fn trusted_authserv_ids(environment: &[String], saved: &[String], host: &str, writes_host: bool) -> Vec<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let mark = if writes_host { TOP_ONLY } else { FAILURES_ONLY };
    let host = if host.is_empty() { host } else { format!("{mark}{host}") };
    let mut ids: Vec<String> = if !environment.is_empty() {
        let mut ids = environment.to_vec();
        ids.push(host);
        ids
    } else if !saved.is_empty() {
        saved.to_vec()
    } else {
        vec![host]
    };
    ids.retain(|i| !i.is_empty());
    ids
}

/// In front of a believed name (no name can start with it): believed only in a message's topmost
/// Authentication-Results. A server adds its own above whatever the message came with.
pub const TOP_ONLY: char = '^';
/// In front of a name that isn't shown to be the server's yet: only what failed counts.
pub const FAILURES_ONLY: char = '!';

/// How many recent messages, and from how many sending domains, show that a server writes its results.
const SHOWN_BY_MESSAGES: usize = 10;
const SHOWN_BY_SENDERS: usize = 5;

/// Whether recent Inbox mail (each message's topmost authserv-id, "" for none, and its sender's domain) shows that the
/// receiving server writes its results under `host`: nearly every message has it topmost, whoever sent it. Results a
/// sender wrote are on that sender's messages only.
pub fn writes_results(recent: &[(String, String)], host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let by: Vec<&str> = recent.iter().filter(|(id, _)| *id == host).map(|(_, domain)| domain.as_str()).collect();
    let senders: std::collections::HashSet<&str> = by.iter().copied().filter(|d| !d.is_empty()).collect();
    !host.is_empty()
        && by.len() >= SHOWN_BY_MESSAGES
        && senders.len() >= SHOWN_BY_SENDERS
        && by.len() * 10 >= recent.len() * 9
}

/// The authserv-id of a message's topmost Authentication-Results, "" without any.
pub fn topmost_authserv_id(values: &[String]) -> String {
    values.first().map(|v| authserv_id(v).trim_end_matches('.').to_string()).unwrap_or_default()
}

/// A recent Inbox message as the suggestion of a mail server name looks at it.
#[derive(Debug, Clone)]
pub struct Received {
    /// Its Authentication-Results values, topmost first.
    pub auth_results: Vec<String>,
    /// The domain of its sender's address.
    pub from_domain: String,
}

/// How many recent messages, and from how many sending domains, must carry a name before it is offered.
const SUGGEST_MIN_MESSAGES: usize = 5;
const SUGGEST_MIN_SENDERS: usize = 3;

/// The name the account's receiving server most likely writes, from recent Inbox mail: the authserv-id of each
/// message's topmost Authentication-Results (a receiving server adds its own above whatever the message came with),
/// when the same one is on most of the messages looked at, on at least 5 of them, from at least 3 sending domains.
/// Anyone can write such a header into a message, so a name seen only now and then, or only from one or two senders,
/// is not offered; and what is offered is only ever a suggestion for the person to confirm, never believed by itself.
pub fn suggest_authserv_id(recent: &[Received]) -> Option<String> {
    let mut seen: Vec<(String, usize, Vec<String>)> = Vec::new();
    for m in recent {
        let Some(top) = m.auth_results.first() else { continue };
        let id = authserv_id(top).trim_end_matches('.').to_string();
        if !valid_authserv_id(&id) {
            continue;
        }
        let i = match seen.iter().position(|(s, _, _)| *s == id) {
            Some(i) => i,
            None => {
                seen.push((id, 0, Vec::new()));
                seen.len() - 1
            }
        };
        let entry = &mut seen[i];
        entry.1 += 1;
        let domain = m.from_domain.trim_end_matches('.').to_ascii_lowercase();
        if !domain.is_empty() && !entry.2.contains(&domain) {
            entry.2.push(domain);
        }
    }
    let (id, n, senders) = seen.into_iter().max_by_key(|(_, n, _)| *n)?;
    (n >= SUGGEST_MIN_MESSAGES && n * 2 > recent.len() && senders.len() >= SUGGEST_MIN_SENDERS).then_some(id)
}

/// The receiving server's Authentication-Results: the first whose authserv-id is one of `trusted` (the user's own
/// receiving server). Anyone can write the header into a message, so one from any other authserv-id counts for
/// nothing (RFC 8601 §5, §7.1), and with nothing trusted there are no results. A name with [`TOP_ONLY`] in front counts
/// in the topmost header only, and one with [`FAILURES_ONLY`] never confirms anything. Received-SPF is a fallback for the SPF
/// result only (it never makes a sender authenticated: that needs the SPF domain from a trusted header).
pub fn parse_auth(values: &[String], received_spf: Option<&str>, trusted: &[String]) -> AuthResult {
    let trusted: Vec<String> =
        trusted.iter().map(|t| t.trim().trim_end_matches('.').to_ascii_lowercase()).filter(|t| !t.is_empty()).collect();
    let results: Vec<(String, Vec<ResInfo>)> = values
        .iter()
        .map(|v| read_results(v))
        .map(|(id, results)| (id.trim_end_matches('.').to_string(), results))
        .collect();
    let marked = |mark: char, id: &str| trusted.iter().any(|t| t.strip_prefix(mark) == Some(id));
    let chosen = results
        .iter()
        .enumerate()
        .find(|(i, (id, _))| trusted.contains(id) || (*i == 0 && marked(TOP_ONLY, id)))
        .map(|(_, r)| r.clone());
    let rs = received_spf.unwrap_or("");
    if chosen.is_none() {
        let failed = results.iter().filter(|(id, _)| marked(FAILURES_ONLY, id)).find_map(|(_, r)| failures(r));
        if let Some(failed) = failed {
            return failed;
        }
    }
    let Some((_, results)) = chosen else {
        let spf =
            rs.trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        return AuthResult { spf, present: !rs.is_empty(), ..Default::default() };
    };
    let first = |m: &str| results.iter().find(|r| r.method == m);
    let spf = match first("spf") {
        Some(r) => r.result.clone(),
        None => {
            rs.trim_start().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase()
        }
    };
    AuthResult {
        spf,
        dkim: first("dkim").map(|r| r.result.clone()).unwrap_or_default(),
        dmarc: first("dmarc").map(|r| r.result.clone()).unwrap_or_default(),
        present: true,
        dkim_pass: results
            .iter()
            .filter(|r| r.method == "dkim" && r.result == "pass")
            .map(|r| {
                let d = r.prop("header.d");
                if d.is_empty() {
                    domain_part(r.prop("header.i"))
                } else {
                    d.trim_end_matches('.').to_ascii_lowercase()
                }
            })
            .collect(),
        from_domain: first("dmarc").map(|r| domain_part(r.prop("header.from"))).unwrap_or_default(),
        dkim_domain: first("dkim")
            .map(|r| r.prop("header.d").trim_end_matches('.').to_ascii_lowercase())
            .unwrap_or_default(),
        spf_domain: first("spf").map(|r| domain_part(r.prop("smtp.mailfrom"))).unwrap_or_default(),
        several_from: false,
    }
}

/// What failed in results that may not be the receiving server's: enough for a warning, never to confirm a sender.
fn failures(results: &[ResInfo]) -> Option<AuthResult> {
    let of = |m: &str| results.iter().find(|r| r.method == m).map(|r| r.result.clone()).unwrap_or_default();
    let not_passed = |r: String| if r == "pass" { String::new() } else { r };
    let a = AuthResult { spf: of("spf"), dkim: of("dkim"), dmarc: of("dmarc"), present: true, ..Default::default() };
    (!auth_warnings(&a, "").is_empty()).then(|| AuthResult {
        spf: not_passed(a.spf),
        dkim: not_passed(a.dkim),
        dmarc: not_passed(a.dmarc),
        present: true,
        ..Default::default()
    })
}

/// Same domain, or one under the other within the same organisation's domain (relaxed alignment). x.github.io is not
/// aligned with github.io, nor shop.co.uk with co.uk: the names under a public suffix belong to different people.
fn aligned(a: &str, b: &str) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}")))
        && organisational(a) == organisational(b)
}

/// Suffixes under which anyone can have a name of their own (shared hosting), on top of the country ones
/// (co.uk, com.au, ...) that `discover::base_domain` knows. Not a full public suffix list: the common ones.
const SHARED_SUFFIXES: [&str; 16] = [
    "github.io",
    "gitlab.io",
    "herokuapp.com",
    "netlify.app",
    "vercel.app",
    "pages.dev",
    "workers.dev",
    "web.app",
    "firebaseapp.com",
    "appspot.com",
    "blogspot.com",
    "azurewebsites.net",
    "cloudfront.net",
    "onrender.com",
    "fly.dev",
    "glitch.me",
];

/// The organisation's domain: the name just under the public suffix (example.com, shop.co.uk, x.github.io); a
/// suffix itself stays as it is.
fn organisational(domain: &str) -> String {
    let d = domain.trim_end_matches('.').to_ascii_lowercase();
    if let Some(s) = SHARED_SUFFIXES.iter().find(|s| d == **s || d.ends_with(&format!(".{s}"))) {
        let rest = d[..d.len() - s.len()].trim_end_matches('.');
        return match rest.rsplit('.').next().filter(|l| !l.is_empty()) {
            Some(name) => format!("{name}.{s}"),
            None => s.to_string(),
        };
    }
    crate::discover::base_domain(&d)
}

/// The receiving server positively confirmed the From domain: DMARC passed for that very domain, or a DKIM signature
/// or SPF passed for a domain aligned with it. Never for a message with more than one sender.
pub fn sender_authenticated(a: &AuthResult, from_domain: &str) -> bool {
    if !a.present || a.several_from {
        return false;
    }
    let from = from_domain.trim_end_matches('.').to_ascii_lowercase();
    (a.dmarc == "pass" && !from.is_empty() && a.from_domain == from)
        || a.dkim_pass.iter().any(|d| aligned(&from, d))
        || (a.spf == "pass" && aligned(&from, &a.spf_domain))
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
        out.push(Warning {
            kind: "auth",
            level: "bad",
            message: format!("This message did not pass the sender checks (SPF {}{dkim}). It may be forged.", a.spf),
        });
    } else if a.spf == "softfail" && a.dkim != "pass" {
        out.push(Warning { kind: "auth", level: "warn", message: "The sending server is not clearly allowed to send for this address (SPF softfail), and there is no valid signature (DKIM).".into() });
    }
    out
}

pub const BRANDS: [&str; 16] = [
    "paypal.com",
    "microsoft.com",
    "office.com",
    "outlook.com",
    "google.com",
    "gmail.com",
    "apple.com",
    "icloud.com",
    "amazon.com",
    "facebook.com",
    "linkedin.com",
    "dropbox.com",
    "docusign.com",
    "netflix.com",
    "github.com",
    "nextcloud.com",
];
const BRAND_TLDS: [&str; 23] = [
    "microsoft",
    "google",
    "apple",
    "amazon",
    "azure",
    "office",
    "windows",
    "bing",
    "skype",
    "xbox",
    "aws",
    "youtube",
    "android",
    "chrome",
    "gmail",
    "linkedin",
    "facebook",
    "meta",
    "ibm",
    "oracle",
    "sap",
    "ing",
    "bmw",
];
const TRUSTED_INFRA: [&str; 18] = [
    "microsoft.com",
    "microsoftonline.com",
    "office365.com",
    "onmicrosoft.com",
    "outlook.com",
    "office.com",
    "amazonses.com",
    "google.com",
    "googlemail.com",
    "gmail.com",
    "sendgrid.net",
    "mailchimp.com",
    "mcsv.net",
    "mandrillapp.com",
    "salesforce.com",
    "atlassian.net",
    "github.com",
    "nextcloud.com",
];

/// Edit distance, or 3 for lengths more than 2 apart.
pub fn lev(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut d: Vec<Vec<usize>> = (0..=a.len())
        .map(|i| {
            let mut r = vec![0; b.len() + 1];
            r[0] = i;
            r
        })
        .collect();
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

/// The name an organisation's domain is known by: paypal in paypal.com and in paypal.co.uk.
fn name_of(org: &str) -> &str {
    org.split('.').next().unwrap_or(org)
}

pub fn domain_warnings(domain: &str, known: &[String]) -> Vec<Warning> {
    let domain = domain.to_lowercase();
    let tld = domain.rsplit('.').next().unwrap_or("");
    if BRAND_TLDS.contains(&tld) || TRUSTED_INFRA.iter().any(|t| domain == *t || domain.ends_with(&format!(".{t}"))) {
        return Vec::new();
    }
    let reg = organisational(&domain);
    let mut out = Vec::new();
    if !domain.is_ascii() || domain.split('.').any(|l| l.starts_with("xn--")) {
        out.push(Warning {
            kind: "lookalike",
            level: "warn",
            message: format!(
                "The sender's domain ({domain}) uses unusual characters that can imitate a familiar name."
            ),
        });
    }
    if known.iter().any(|k| *k == reg || domain == *k || domain.ends_with(&format!(".{k}"))) {
        return out;
    }
    for k in known {
        let k_org = organisational(k);
        let (a, b) = (name_of(&reg), name_of(&k_org));
        if a == b || b.chars().count() < 5 || a.chars().count() < 5 {
            continue;
        }
        let (sa, sb) = (skeleton(a), skeleton(b));
        let (la, lb) = (a.chars().count(), b.chars().count());
        let similar = (lev(a, b) == 1 && la >= 6 && lb >= 6)
            || sa == sb
            || sa.split('-').any(|p| p == sb)
            || (la > lb + 3 && sa.contains(&sb));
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
    fn only_the_brevduva_name_sets_authserv_ids() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|p| p.0 == name).map(|p| p.1.to_string())
        };
        assert_eq!(authserv_ids_from(env(&[(concat!("NCMAIL", "_AUTHSERV_ID"), "mx.old.test")])), Vec::<String>::new());
        assert_eq!(
            authserv_ids_from(env(&[("BREVDUVA_AUTHSERV_ID", " MX.New.test, b.test")])),
            ["mx.new.test", "b.test"]
        );
        assert_eq!(
            authserv_ids_from(env(&[
                (concat!("NCMAIL", "_AUTHSERV_ID"), "mx.old.test"),
                ("BREVDUVA_AUTHSERV_ID", "mx.new.test")
            ])),
            ["mx.new.test"]
        );
        assert!(!include_str!("auth.rs").contains(concat!("NCMAIL", "_")), "no old NCMail environment name is read");
    }

    const MX: &str = "mx.example.test";

    fn trusted() -> Vec<String> {
        vec![MX.to_string()]
    }

    #[test]
    fn reads_results_and_warns() {
        let ar = "mx.example.test; spf=pass smtp.mailfrom=bounce@news.shop.test; dkim=pass (good) header.d=shop.test; dmarc=pass header.from=shop.test";
        let a = parse_auth(&[ar.into()], None, &trusted());
        assert_eq!((a.spf.as_str(), a.dkim.as_str(), a.dmarc.as_str()), ("pass", "pass", "pass"));
        assert_eq!(a.dkim_pass, ["shop.test"]);
        assert_eq!(a.spf_domain, "news.shop.test");
        assert!(sender_authenticated(&a, "shop.test"));
        let bad =
            parse_auth(&["mx.example.test; spf=fail smtp.mailfrom=x@evil.test; dkim=none".into()], None, &trusted());
        let w = auth_warnings(&bad, "bank.test");
        assert_eq!(
            w[0].message,
            "This message did not pass the sender checks (SPF fail, DKIM none). It may be forged."
        );
        assert!(!parse_auth(&[], None, &trusted()).present);
        assert_eq!(parse_auth(&[], Some("Softfail (x)"), &trusted()).spf, "softfail");
    }

    /// Only the user's own receiving server is believed: a header from any other authserv-id (anyone can write one
    /// into a message) counts for nothing, and with no server to trust there are no results at all.
    #[test]
    fn only_the_receiving_servers_results_count() {
        let forged = "evil.test; dmarc=pass header.from=bank.test; dkim=pass header.d=bank.test".to_string();
        let a = parse_auth(std::slice::from_ref(&forged), None, &[]);
        assert!(!a.present && !sender_authenticated(&a, "bank.test"));
        let a = parse_auth(std::slice::from_ref(&forged), None, &trusted());
        assert!(!sender_authenticated(&a, "bank.test"));
        // the server's own result, below or above the forged one, is the one read
        let real = "mx.example.test; dmarc=fail header.from=bank.test".to_string();
        for values in [vec![forged.clone(), real.clone()], vec![real.clone(), forged.clone()]] {
            let a = parse_auth(&values, None, &trusted());
            assert_eq!(a.dmarc, "fail");
            assert!(!sender_authenticated(&a, "bank.test"));
        }
    }

    /// The host name is only a guess at the name the server writes: it counts where the server puts its own results
    /// (topmost), and not at all as a confirmation until mail has shown that the server writes it.
    #[test]
    fn the_host_name_is_believed_only_where_the_server_writes() {
        let pass = "mail.example.test; dmarc=pass header.from=bank.test; dkim=pass header.d=bank.test".to_string();
        let fail = "mail.example.test; dmarc=fail header.from=bank.test; dkim=pass header.d=other.test".to_string();
        let other = "elsewhere.test; spf=pass".to_string();
        let shown = trusted_authserv_ids(&[], &[], "mail.example.test", true);
        let guess = trusted_authserv_ids(&[], &[], "mail.example.test", false);
        let confirmed = |values: &[&String], trusted: &[String]| {
            let values: Vec<String> = values.iter().map(|v| v.to_string()).collect();
            let a = parse_auth(&values, None, trusted);
            (sender_authenticated(&a, "bank.test"), !auth_warnings(&a, "bank.test").is_empty())
        };
        assert_eq!(confirmed(&[&pass], &shown), (true, false));
        assert_eq!(confirmed(&[&pass, &other], &shown), (true, false));
        assert_eq!(confirmed(&[&other, &pass], &shown), (false, false), "below another server's: anyone's");
        assert_eq!(confirmed(&[&fail, &pass], &shown), (false, true));
        assert_eq!(confirmed(&[&pass], &guess), (false, false), "not known");
        assert_eq!(confirmed(&[&fail, &pass], &guess), (false, true), "a failed check still warns");
        assert_eq!(confirmed(&[&pass, &fail], &guess), (false, true));
        assert!(!parse_auth(&[pass], None, &guess).present);
    }

    #[test]
    fn recent_mail_shows_whether_the_server_writes_its_name() {
        let mail = |id: &str, n: usize, domains: usize| -> Vec<(String, String)> {
            (0..n).map(|i| (id.to_string(), format!("d{}.test", i % domains))).collect()
        };
        let host = "mail.example.test";
        assert!(writes_results(&mail(host, 10, 5), "Mail.Example.test."));
        assert!(!writes_results(&mail(host, 9, 5), host), "too little mail");
        assert!(!writes_results(&mail(host, 40, 4), host), "from too few senders");
        assert!(!writes_results(&mail("mx.example.test", 40, 9), host));
        assert!(!writes_results(&[mail(host, 40, 9), mail("", 10, 9)].concat(), host), "not on all of it");
        assert!(writes_results(&[mail(host, 46, 9), mail("", 4, 4)].concat(), host));
        assert!(!writes_results(&mail("", 40, 9), ""));
    }

    /// Results and properties are read as RFC 8601 lays them out: nothing inside a comment or a quoted string (which
    /// can hold a sender's address) counts, and a property belongs to its own result.
    #[test]
    fn comments_and_quoted_values_are_not_results() {
        let ar = "mx.example.test; spf=pass (domain of \"a dmarc=pass\"@evil.test designates 192.0.2.1) smtp.mailfrom=\"smtp.mailfrom=bank.test\"@evil.test; \
                  dkim=none (dkim=pass header.d=bank.test); dmarc=fail (p=reject) header.from=bank.test";
        let a = parse_auth(&[ar.into()], None, &trusted());
        assert_eq!((a.spf.as_str(), a.dkim.as_str(), a.dmarc.as_str()), ("pass", "none", "fail"));
        assert_eq!(a.spf_domain, "evil.test");
        assert!(a.dkim_pass.is_empty());
        assert!(!sender_authenticated(&a, "bank.test"));
        // a property written in another result's comment isn't that result's
        let a = parse_auth(
            &["mx.example.test; spf=pass (smtp.mailfrom=bank.test) smtp.mailfrom=x@evil.test".into()],
            None,
            &trusted(),
        );
        assert_eq!(a.spf_domain, "evil.test");
        assert_eq!(authserv_id("mx.example.test (the server) 1; none"), MX);
        assert_eq!(passed_dkim("mx.example.test; dkim/1=pass header.i=@Shop.test."), ["shop.test"]);
    }

    /// DMARC vouches only for the domain it was checked for, and a message naming several senders never counts as
    /// authenticated.
    #[test]
    fn dmarc_pass_is_for_its_own_domain() {
        let a = parse_auth(&["mx.example.test; dmarc=pass header.from=evil.test".into()], None, &trusted());
        assert!(sender_authenticated(&a, "evil.test"));
        assert!(!sender_authenticated(&a, "bank.test"));
        let mut a = parse_auth(&["mx.example.test; dmarc=pass header.from=bank.test".into()], None, &trusted());
        assert!(sender_authenticated(&a, "bank.test"));
        a.several_from = true;
        assert!(!sender_authenticated(&a, "bank.test"));
    }

    /// The name set for the account is believed, and then only it (not the mail server's host name, which a sender
    /// could write too); names set in the environment decide over it; with neither, the host name is believed.
    #[test]
    fn the_saved_name_is_believed_and_the_environment_wins() {
        let saved = vec!["mx.google.com".to_string()];
        assert_eq!(trusted_authserv_ids(&[], &saved, "imap.gmail.com", true), ["mx.google.com"]);
        assert_eq!(trusted_authserv_ids(&[], &[], "IMAP.Gmail.com.", true), ["^imap.gmail.com"]);
        assert_eq!(trusted_authserv_ids(&[], &[], "IMAP.Gmail.com.", false), ["!imap.gmail.com"]);
        let env = vec!["mx.corp.test".to_string()];
        assert_eq!(trusted_authserv_ids(&env, &saved, "imap.gmail.com", true), ["mx.corp.test", "^imap.gmail.com"]);
        let ar = "mx.google.com; dmarc=pass header.from=bank.test".to_string();
        let believed = |trusted: &[String]| {
            sender_authenticated(&parse_auth(std::slice::from_ref(&ar), None, trusted), "bank.test")
        };
        assert!(believed(&trusted_authserv_ids(&[], &saved, "imap.gmail.com", true)));
        assert!(!believed(&trusted_authserv_ids(&env, &saved, "imap.gmail.com", true)), "the environment decides");
        let by_host = "imap.gmail.com; dmarc=pass header.from=bank.test".to_string();
        assert!(!sender_authenticated(
            &parse_auth(&[by_host], None, &trusted_authserv_ids(&[], &saved, "imap.gmail.com", true)),
            "bank.test"
        ));
    }

    /// A mail server name is a token like a host name: no spaces, no line breaks, not too long, not too many.
    #[test]
    fn mail_server_names_are_checked() {
        assert_eq!(
            parse_authserv_ids(" MX.Google.com. , mx.google.com,, spf.example_1.test ").unwrap(),
            ["mx.google.com", "spf.example_1.test"]
        );
        assert_eq!(parse_authserv_ids("  ").unwrap(), Vec::<String>::new());
        for bad in ["mx google.com", "mx.google.com\r\nX-Evil: 1", "mx;evil", "-mx.test", ".mx.test", "a\tb", "ä.test"]
        {
            assert!(parse_authserv_ids(bad).is_err(), "{bad:?}");
        }
        assert!(parse_authserv_ids(&"a".repeat(254)).is_err());
        assert!(parse_authserv_ids(&"a".repeat(253)).is_ok());
        assert!(parse_authserv_ids("a,b,c,d,e").is_ok());
        assert!(parse_authserv_ids("a,b,c,d,e,f").is_err());
    }

    fn received(top: &str, from: &str) -> Received {
        Received {
            auth_results: vec![top.to_string(), "evil.test; dmarc=pass".to_string()],
            from_domain: from.to_string(),
        }
    }

    /// The name offered is the topmost authserv-id that most recent messages carry, from several senders; a header a
    /// sender wrote further down, a name on only a few messages, or one from just one or two senders is not offered.
    #[test]
    fn the_suggestion_is_the_receiving_servers_name_on_most_mail() {
        let mut recent: Vec<Received> = ["a.test", "b.test", "c.test", "a.test", "d.test"]
            .iter()
            .map(|d| received("mx.google.com; spf=pass", d))
            .collect();
        recent.push(Received { auth_results: vec!["forged.test; dmarc=pass".into()], from_domain: "spam.test".into() });
        recent.push(Received { auth_results: Vec::new(), from_domain: "plain.test".into() });
        assert_eq!(suggest_authserv_id(&recent).as_deref(), Some("mx.google.com"));
        // too few
        assert_eq!(suggest_authserv_id(&recent[..4]), None);
        // not most of them
        let mut mixed = recent.clone();
        mixed.extend((0..5).map(|i| received("other.test; none", &format!("o{i}.test"))));
        assert_eq!(suggest_authserv_id(&mixed), None);
        // one sender writing the same forged name many times
        let flood: Vec<Received> = (0..10)
            .map(|i| received("forged.test; dmarc=pass", if i % 2 == 0 { "spam.test" } else { "SPAM.test" }))
            .collect();
        assert_eq!(suggest_authserv_id(&flood), None);
        // a name that can't be one
        let odd: Vec<Received> = (0..6).map(|i| received("\"mx google.com\"; none", &format!("s{i}.test"))).collect();
        assert_eq!(suggest_authserv_id(&odd), None);
    }

    /// A pass for a parent or child domain counts only within one organisation's domain: not across a public suffix
    /// (x.github.io and github.io, shop.co.uk and co.uk belong to different people).
    #[test]
    fn alignment_stops_at_public_suffixes() {
        let pass = |d: &str| parse_auth(&[format!("mx.example.test; dkim=pass header.d={d}")], None, &trusted());
        assert!(sender_authenticated(&pass("bank.test"), "mail.bank.test"));
        assert!(sender_authenticated(&pass("mail.bank.test"), "bank.test"));
        assert!(sender_authenticated(&pass("shop.co.uk"), "news.shop.co.uk"));
        assert!(sender_authenticated(&pass("x.github.io"), "mail.x.github.io"));
        assert!(!sender_authenticated(&pass("github.io"), "x.github.io"));
        assert!(!sender_authenticated(&pass("x.github.io"), "github.io"));
        assert!(!sender_authenticated(&pass("co.uk"), "shop.co.uk"));
        assert!(!sender_authenticated(&pass("com.au"), "bank.com.au"));
        let spf = parse_auth(&["mx.example.test; spf=pass smtp.mailfrom=x@co.uk".into()], None, &trusted());
        assert!(!sender_authenticated(&spf, "shop.co.uk"));
        assert_eq!(organisational("a.b.shop.co.uk"), "shop.co.uk");
        assert_eq!(organisational("Mail.X.GitHub.io."), "x.github.io");
        assert_eq!(organisational("github.io"), "github.io");
        assert_eq!(organisational("mail.example.com"), "example.com");
    }

    #[test]
    fn look_alikes_under_country_suffixes() {
        let known = vec!["paypal.co.uk".to_string(), "barclays.co.uk".to_string()];
        assert_eq!(domain_warnings("paypa1.co.uk", &known)[0].kind, "lookalike");
        assert_eq!(domain_warnings("barc1ays.co.uk", &known)[0].level, "bad");
        assert!(domain_warnings("mail.barclays.co.uk", &known).is_empty());
        // and a .co.uk lookalike of a .com name
        assert_eq!(domain_warnings("paypa1.co.uk", &["paypal.com".to_string()])[0].kind, "lookalike");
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
