//! Finds the mail servers of an email domain, in the order mail apps use (NCMail's `discover`):
//!  1. the domain's own autoconfig file (autoconfig.<domain>, then <domain>/.well-known/autoconfig);
//!  2. DNS SRV records (RFC 6186 for IMAP and submission, RFC 5804 for ManageSieve);
//!  3. Thunderbird's public list of mail providers (autoconfig.thunderbird.net). Only the domain is sent there.

use std::time::Duration;

use serde::Serialize;

use crate::Security;

const MAX_BYTES: usize = 200_000;
const FETCH_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Autoconfig,
    Srv,
    Ispdb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Username {
    /// The whole address.
    Email,
    /// The part before the @.
    Local,
}

/// What was found, and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Discovery {
    pub source: Source,
    pub from: String,
    pub imap: Found,
    pub smtp: Found,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sieve: Option<Found>,
    pub username: Username,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A domain such as example.com (lower case, no trailing dot).
pub fn valid_domain(d: &str) -> bool {
    if d.len() < 3 || d.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = d.split('.').collect();
    let Some(tld) = labels.last() else { return false };
    labels.len() >= 2
        && (2..=63).contains(&tld.len())
        && tld.chars().all(|c| c.is_ascii_lowercase())
        && labels[..labels.len() - 1].iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

/// A host name a domain's published settings may point at: letters, digits, dots and hyphens, with a dot, and not an IP
/// address (an address or a single-label name like "localhost" can only point inwards).
pub fn public_host(h: &str) -> bool {
    (3..=253).contains(&h.len())
        && h.contains('.')
        && !h.contains("..")
        && !h.starts_with('.')
        && !h.ends_with('.')
        && h.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
        && !h.chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[derive(Debug, thiserror::Error)]
#[error("Enter a domain such as example.com.")]
pub struct BadDomain;

/// Looks the domain up. `ispdb`: also ask Thunderbird's list.
pub async fn discover(domain: &str, ispdb: bool) -> Result<Option<Discovery>, BadDomain> {
    let domain = domain.trim().to_lowercase();
    let domain = domain.trim_start_matches('@').trim_end_matches('.').to_string();
    if !valid_domain(&domain) {
        return Err(BadDomain);
    }
    crate::tls::use_ring();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(FETCH_TIMEOUT)
        .build()
        .ok();
    if let Some(client) = &client {
        for (url, from) in [
            (
                format!("https://autoconfig.{domain}/mail/config-v1.1.xml?emailaddress=user%40{domain}"),
                format!("autoconfig.{domain}"),
            ),
            (format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"), domain.clone()),
        ] {
            if let Some(found) = fetch_xml(client, &url).await.and_then(|x| parse_autoconfig(&x, &domain)) {
                return Ok(Some(found.with(Source::Autoconfig, from)));
            }
        }
    }
    if let Some(found) = from_srv(&domain).await {
        return Ok(Some(found.with(Source::Srv, format!("DNS records of {domain}"))));
    }
    if ispdb && let Some(client) = &client {
        let url = format!("https://autoconfig.thunderbird.net/v1.1/{domain}");
        if let Some(found) = fetch_xml(client, &url).await.and_then(|x| parse_autoconfig(&x, &domain)) {
            return Ok(Some(found.with(Source::Ispdb, "Thunderbird's list of mail providers".into())));
        }
    }
    Ok(None)
}

/// Found servers, before saying where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Servers {
    pub imap: Found,
    pub smtp: Found,
    pub sieve: Option<Found>,
    pub username: Username,
    pub name: Option<String>,
}

impl Servers {
    fn with(self, source: Source, from: String) -> Discovery {
        Discovery { source, from, imap: self.imap, smtp: self.smtp, sieve: self.sieve, username: self.username, name: self.name }
    }
}

async fn fetch_xml(client: &reqwest::Client, url: &str) -> Option<String> {
    let mut r = client.get(url).header("accept", "application/xml, text/xml").send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = r.chunk().await.ok()? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            return None;
        }
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    text.to_ascii_lowercase().contains("<clientconfig").then_some(text)
}

/// The text of the first `<name>` element in `xml` (trimmed; empty when there's none).
fn tag<'a>(xml: &'a str, name: &str) -> &'a str {
    let lower = xml.to_ascii_lowercase();
    let open = format!("<{}>", name.to_ascii_lowercase());
    let close = format!("</{}>", name.to_ascii_lowercase());
    let Some(start) = lower.find(&open).map(|i| i + open.len()) else { return "" };
    let Some(len) = lower[start..].find(&close) else { return "" };
    let inner = &xml[start..start + len];
    if inner.contains('<') { "" } else { inner.trim() }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The usable servers of `kind` inside `<element type="kind">` blocks, best security first.
fn servers(xml: &str, element: &str, kind: &str, domain: &str) -> Option<(Found, String)> {
    let lower = xml.to_ascii_lowercase();
    let (open, close) = (format!("<{}", element.to_ascii_lowercase()), format!("</{}>", element.to_ascii_lowercase()));
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find(&open).map(|i| i + at) {
        let Some(head_end) = lower[i..].find('>').map(|e| e + i) else { break };
        let Some(end) = lower[head_end..].find(&close).map(|e| e + head_end) else { break };
        at = end + close.len();
        let head = &lower[i + open.len()..head_end];
        if !head.split_whitespace().any(|a| a == format!("type=\"{kind}\"")) {
            continue;
        }
        let body = &xml[head_end + 1..end];
        let host = unescape(tag(body, "hostname")).replace("%EMAILDOMAIN%", domain).to_lowercase();
        let port: u32 = tag(body, "port").parse().unwrap_or(0);
        let security = match tag(body, "socketType") {
            "SSL" | "TLS" => Security::Tls,
            "STARTTLS" => Security::Starttls,
            "plain" => Security::None,
            _ => continue,
        };
        if !public_host(&host) || !(1..65536).contains(&port) {
            continue;
        }
        out.push((Found { host, port: port as u16, security }, tag(body, "username").to_string()));
    }
    let rank = |s: Security| match s {
        Security::Tls => 0,
        Security::Starttls => 1,
        Security::None => 2,
    };
    out.sort_by_key(|(f, _)| rank(f.security));
    out.into_iter().next()
}

/// A Mozilla autoconfig document (config-v1.1.xml).
pub fn parse_autoconfig(xml: &str, domain: &str) -> Option<Servers> {
    let (imap, user) = servers(xml, "incomingServer", "imap", domain)?;
    let (smtp, _) = servers(xml, "outgoingServer", "smtp", domain)?;
    let name = unescape(tag(xml, "displayName"));
    Some(Servers {
        imap,
        smtp,
        sieve: None,
        username: if user.contains("%EMAILLOCALPART%") { Username::Local } else { Username::Email },
        name: (!name.is_empty()).then_some(name),
    })
}

async fn from_srv(domain: &str) -> Option<Servers> {
    let resolver = hickory_resolver::Resolver::builder_tokio().ok()?.build();
    let srv = |name: String| {
        let resolver = resolver.clone();
        async move {
            let mut recs: Vec<_> = resolver.srv_lookup(name).await.ok()?.into_iter().collect();
            recs.sort_by(|a, b| a.priority().cmp(&b.priority()).then(b.weight().cmp(&a.weight())));
            recs.into_iter().find_map(|r| {
                let host = r.target().to_utf8().trim_end_matches('.').to_lowercase();
                (r.port() > 0 && public_host(&host)).then_some((host, r.port()))
            })
        }
    };
    let (imaps, imap, subs, sub, sieve) = tokio::join!(
        srv(format!("_imaps._tcp.{domain}.")),
        srv(format!("_imap._tcp.{domain}.")),
        srv(format!("_submissions._tcp.{domain}.")),
        srv(format!("_submission._tcp.{domain}.")),
        srv(format!("_sieve._tcp.{domain}.")),
    );
    let found = |x: Option<(String, u16)>, security| x.map(|(host, port)| Found { host, port, security });
    let imap = found(imaps, Security::Tls).or(found(imap, Security::Starttls))?;
    let smtp = found(subs, Security::Tls).or(found(sub, Security::Starttls))?;
    Some(Servers { imap, smtp, sieve: found(sieve, Security::Starttls), username: Username::Email, name: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1"><emailProvider id="example.com"><displayName>Example &amp; Co</displayName>
<incomingServer type="imap"><hostname>imap.%EMAILDOMAIN%</hostname><port>143</port><socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></incomingServer>
<incomingServer type="imap"><hostname>imap.example.com</hostname><port>993</port><socketType>SSL</socketType><username>%EMAILLOCALPART%</username></incomingServer>
<incomingServer type="pop3"><hostname>pop.example.com</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
<outgoingServer type="smtp"><hostname>127.0.0.1</hostname><port>25</port><socketType>plain</socketType></outgoingServer>
<outgoingServer type="smtp"><hostname>smtp.example.com</hostname><port>587</port><socketType>STARTTLS</socketType></outgoingServer>
</emailProvider></clientConfig>"#;

    #[test]
    fn reads_autoconfig_best_security_first_and_only_public_hosts() {
        let s = parse_autoconfig(XML, "example.com").unwrap();
        assert_eq!(s.imap, Found { host: "imap.example.com".into(), port: 993, security: Security::Tls });
        assert_eq!(s.smtp, Found { host: "smtp.example.com".into(), port: 587, security: Security::Starttls });
        assert_eq!(s.username, Username::Local);
        assert_eq!(s.name.as_deref(), Some("Example & Co"));
    }

    #[test]
    fn domains_and_hosts() {
        assert!(valid_domain("example.com") && valid_domain("mail.example.co.uk"));
        assert!(!valid_domain("localhost") && !valid_domain("-x.com") && !valid_domain("a..com"));
        assert!(public_host("imap.example.com") && !public_host("127.0.0.1") && !public_host("localhost"));
    }
}
