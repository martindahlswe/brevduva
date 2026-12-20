//! Finds the mail servers of an email address, in the order mail apps use (Thunderbird's, NCMail's `discover`):
//!  1. the domain's own autoconfig file (autoconfig.<domain>, then <domain>/.well-known/autoconfig);
//!  2. Thunderbird's public list of mail providers (autoconfig.thunderbird.net), for the domain and then for the
//!     provider its mail goes to (its MX record: a domain hosted by a big provider). Only domains are sent there;
//!  3. DNS SRV records (RFC 6186 for IMAP and submission, RFC 5804 for ManageSieve). A record with the target "."
//!     says the service is not offered: it is never connected to, and no hosts are guessed for a domain that says so;
//!  4. Microsoft's autodiscover file (the plain XML one; no sign-in), which is sent the address. Where, in the order its
//!     specification gives (MS-OXDISCO 3.1.5): https://<domain>, then https://autodiscover.<domain>, then where
//!     http://autodiscover.<domain> redirects to (only to https, and nothing is sent over http), then the host the
//!     `_autodiscover._tcp` SRV record names. Those last two are named by answers anyone on the way could forge, so a
//!     host outside the domain gives servers that are only shown, to be checked;
//!  5. a guess: imap., mail. and smtp. hosts of the domain that answer as mail servers on their usual ports.
//!
//! The password is never sent anywhere here; the account form tests the servers with it afterwards.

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
    Ispdb,
    Srv,
    Autodiscover,
    /// Hosts that answered as mail servers: likely, not published (check them).
    Guess,
    /// The domain's DNS records name servers outside the domain. Anyone who can change the DNS answers on the way
    /// could name their own, so like a guess these are only shown, to be checked (RFC 6186 section 6).
    #[serde(rename = "srv-elsewhere")]
    SrvElsewhere,
    /// Autodiscover was answered by a host outside the domain, found by a plain-http redirect or an SRV record: only
    /// shown, to be checked, as with [`Source::SrvElsewhere`].
    #[serde(rename = "autodiscover-elsewhere")]
    AutodiscoverElsewhere,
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

/// Looks the domain up. `email`: the whole address, for autodiscover (which is the only step that is sent it).
/// `ispdb`: also ask Thunderbird's list.
pub async fn discover(domain: &str, email: Option<&str>, ispdb: bool) -> Result<Option<Discovery>, BadDomain> {
    let domain = domain.trim().to_lowercase();
    let domain = domain.trim_start_matches('@').trim_end_matches('.').to_string();
    if !valid_domain(&domain) {
        return Err(BadDomain);
    }
    crate::tls::use_ring();
    let client =
        reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(FETCH_TIMEOUT).build().ok();
    // 1) the domain's own file
    if let Some(client) = &client {
        for (url, from) in [
            (
                format!("https://autoconfig.{domain}/mail/config-v1.1.xml?emailaddress=user%40{domain}"),
                format!("autoconfig.{domain}"),
            ),
            (format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"), domain.clone()),
        ] {
            if let Some(found) =
                fetch_xml(client, &url, None, "<clientconfig").await.and_then(|x| parse_autoconfig(&x, &domain))
            {
                return Ok(Some(found.with(Source::Autoconfig, from)));
            }
        }
    }
    // 2) Thunderbird's list: the domain, then the provider that takes its mail
    if ispdb && let Some(client) = &client {
        if let Some(found) = ispdb_lookup(client, &domain, &domain).await {
            return Ok(Some(found.with(Source::Ispdb, "Thunderbird's list of mail providers".into())));
        }
        if let Some(provider) = mx_provider(&domain).await
            && provider != domain
            && let Some(found) = ispdb_lookup(client, &provider, &domain).await
        {
            return Ok(Some(found.with(
                Source::Ispdb,
                format!("Thunderbird's list of mail providers ({provider}, which takes mail for {domain})"),
            )));
        }
    }
    // 3) DNS. A domain whose records say it offers no mail service ("." targets) is not guessed at below.
    let mut may_guess = true;
    match from_srv(&domain).await {
        FromSrv::Found(found) => {
            let source = srv_source(&found, &domain);
            return Ok(Some(found.with(source, format!("DNS records of {domain}"))));
        }
        FromSrv::NoMail => may_guess = false,
        FromSrv::Nothing => {}
    }
    // 4) autodiscover
    if let (Some(client), Some(email)) = (&client, email)
        && let Some(found) = autodiscover(client, &domain, email).await
    {
        return Ok(Some(found));
    }
    // 5) a guess
    if may_guess && let Some(found) = guess(&domain).await {
        return Ok(Some(found.with(Source::Guess, format!("mail servers that answered at {domain}"))));
    }
    Ok(None)
}

/// The autodiscover addresses tried first, in the specification's order: on the domain itself, then on
/// autodiscover.<domain>.
pub fn autodiscover_urls(domain: &str) -> [String; 2] {
    [
        format!("https://{domain}/autodiscover/autodiscover.xml"),
        format!("https://autodiscover.{domain}/autodiscover/autodiscover.xml"),
    ]
}

/// Where a plain-http autodiscover answer redirects to, when that is somewhere usable: an https address on a public
/// host. Anything else (http again, an IP address, a user name in it) is not followed.
pub fn autodiscover_redirect(location: &str) -> Option<url::Url> {
    let u = url::Url::parse(location).ok()?;
    let host = u.host_str()?.to_lowercase();
    (u.scheme() == "https" && u.username().is_empty() && u.password().is_none() && public_host(&host)).then_some(u)
}

/// Where a plain GET of `url` redirects to, if [`autodiscover_redirect`] takes it.
async fn http_redirect(client: &reqwest::Client, url: &str) -> Option<url::Url> {
    let r = client.get(url).send().await.ok()?;
    if !r.status().is_redirection() {
        return None;
    }
    r.headers().get("location").and_then(|v| v.to_str().ok()).and_then(autodiscover_redirect)
}

/// The autodiscover address an `_autodiscover._tcp` SRV record names.
pub fn autodiscover_srv_url(host: &str, port: u16) -> String {
    if port == 443 {
        format!("https://{host}/autodiscover/autodiscover.xml")
    } else {
        format!("https://{host}:{port}/autodiscover/autodiscover.xml")
    }
}

/// Where an autodiscover answer came from counts as the domain's own when it is the domain or within it; a host
/// elsewhere, named by an answer that isn't protected, only gives servers to be checked.
fn autodiscover_source(host: &str, domain: &str, protected: bool) -> Source {
    if protected || within_domain(host, domain) { Source::Autodiscover } else { Source::AutodiscoverElsewhere }
}

/// Microsoft autodiscover in the order of MS-OXDISCO 3.1.5 (without the Active Directory step, which needs a
/// Windows domain): the two https addresses, then the plain-http redirect, then the SRV record.
async fn autodiscover(client: &reqwest::Client, domain: &str, email: &str) -> Option<Discovery> {
    let body = autodiscover_request(email);
    let ask = async |url: &str| {
        fetch_xml(client, url, Some(&body), "<autodiscover").await.and_then(|x| parse_autodiscover(&x, email))
    };
    for url in autodiscover_urls(domain) {
        if let Some(found) = ask(&url).await {
            let host = url::Url::parse(&url).ok()?.host_str()?.to_string();
            return Some(found.with(autodiscover_source(&host, domain, true), host));
        }
    }
    // the redirect: a GET over http, so nothing of the person's goes out unencrypted
    let redirect = http_redirect(client, &format!("http://autodiscover.{domain}/autodiscover/autodiscover.xml")).await;
    let srv = async {
        let resolver = hickory_resolver::Resolver::builder_tokio().ok()?.build().ok()?;
        let found = tokio::time::timeout(FETCH_TIMEOUT, resolver.srv_lookup(format!("_autodiscover._tcp.{domain}.")))
            .await
            .ok()?
            .ok()?;
        match pick_srv(&srv_answers(&found)) {
            SrvAnswer::At(host, port) => Some(autodiscover_srv_url(&host, port)),
            _ => None,
        }
    };
    let mut tries = Vec::new();
    if let Some(u) = redirect {
        tries.push(u.to_string());
    }
    if let Some(u) = srv.await {
        tries.push(u);
    }
    for url in tries {
        let Some(host) = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_lowercase)) else { continue };
        if let Some(found) = ask(&url).await {
            return Some(found.with(autodiscover_source(&host, domain, false), host));
        }
    }
    None
}

async fn ispdb_lookup(client: &reqwest::Client, provider: &str, domain: &str) -> Option<Servers> {
    let url = format!("https://autoconfig.thunderbird.net/v1.1/{provider}");
    fetch_xml(client, &url, None, "<clientconfig").await.and_then(|x| parse_autoconfig(&x, domain))
}

/// The provider a domain's mail goes to: the base domain of its most preferred MX host (google.com for
/// aspmx.l.google.com).
async fn mx_provider(domain: &str) -> Option<String> {
    let resolver = hickory_resolver::Resolver::builder_tokio().ok()?.build().ok()?;
    let found = tokio::time::timeout(FETCH_TIMEOUT, resolver.mx_lookup(format!("{domain}."))).await.ok()?.ok()?;
    let host = preferred_mx(&found)?;
    public_host(&host).then(|| base_domain(&host))
}

/// The SRV records of an answer as (priority, weight, port, target), leaving out any other kind (a CNAME on the way).
fn srv_answers(found: &hickory_resolver::lookup::Lookup) -> Vec<(u16, u16, u16, String)> {
    use hickory_resolver::proto::rr::RData;
    found
        .answers()
        .iter()
        .filter_map(|r| match &r.data {
            RData::SRV(s) => Some((s.priority, s.weight, s.port, s.target.to_utf8())),
            _ => None,
        })
        .collect()
}

/// The most preferred (lowest preference number) MX host of an answer, without its final dot, in lower case.
fn preferred_mx(found: &hickory_resolver::lookup::Lookup) -> Option<String> {
    use hickory_resolver::proto::rr::RData;
    let mx = found
        .answers()
        .iter()
        .filter_map(|r| match &r.data {
            RData::MX(m) => Some(m),
            _ => None,
        })
        .min_by_key(|m| m.preference)?;
    Some(mx.exchange.to_utf8().trim_end_matches('.').to_lowercase())
}

/// The registrable part of a host name, near enough without the public suffix list: the last two labels, or three
/// under a two-level country suffix (example.co.uk, example.com.au).
pub fn base_domain(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    if n <= 2 {
        return host.to_string();
    }
    let take = if labels[n - 1].len() == 2
        && ["co", "com", "net", "org", "ac", "gov", "edu", "ne", "or"].contains(&labels[n - 2])
    {
        3
    } else {
        2
    };
    labels[n - take.min(n)..].join(".")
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
        Discovery {
            source,
            from,
            imap: self.imap,
            smtp: self.smtp,
            sieve: self.sieve,
            username: self.username,
            name: self.name,
        }
    }
}

/// A document from `url` (POSTed `body` when given) that has `marker` in it (lower case), at most [`MAX_BYTES`].
async fn fetch_xml(client: &reqwest::Client, url: &str, body: Option<&str>, marker: &str) -> Option<String> {
    let req = match body {
        Some(b) => client.post(url).header("content-type", "text/xml; charset=utf-8").body(b.to_string()),
        None => client.get(url),
    };
    let mut r = req.header("accept", "application/xml, text/xml").send().await.ok()?;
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
    text.to_ascii_lowercase().contains(marker).then_some(text)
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
        // a longer element name that starts the same (<incomingServers>) is another element
        if !head.is_empty() && !head.starts_with(|c: char| c.is_ascii_whitespace() || c == '/') {
            continue;
        }
        if attribute(head, "type").as_deref() != Some(kind) {
            continue;
        }
        let body = &xml[head_end + 1..end];
        let host = unescape(tag(body, "hostname")).replace("%EMAILDOMAIN%", domain).to_lowercase();
        let port: u32 = tag(body, "port").parse().unwrap_or(0);
        let security = match tag(body, "socketType").to_ascii_uppercase().as_str() {
            "SSL" | "TLS" => Security::Tls,
            "STARTTLS" => Security::Starttls,
            // unencrypted: never offered, the password would cross the network readable (as with autodiscover); a
            // configuration with nothing else finds nothing, and the form asks for the servers by hand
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
        username: autoconfig_username(&unescape(&user)),
        name: (!name.is_empty()).then_some(name),
    })
}

/// The value of attribute `name` in the inside of a start tag (`type="imap"` or `type='imap'`, spaces around the `=`
/// allowed), lower case as `head` is.
fn attribute(head: &str, name: &str) -> Option<String> {
    let mut rest = head;
    loop {
        rest = rest.trim_start();
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let end = after[1..].find(quote)? + 1;
        if key == name {
            return Some(after[1..end].trim().to_string());
        }
        rest = &after[end + 1..];
    }
}

/// The login an autoconfig file names. Only the whole placeholder counts: `%EMAILLOCALPART%` alone is the part before
/// the @, anything longer (`%EMAILLOCALPART%@other.example`) is not. A server that fills the placeholders in itself
/// was asked about "user@<domain>", so it answers with that address or with "user".
fn autoconfig_username(user: &str) -> Username {
    let user = user.trim();
    if user == "%EMAILLOCALPART%" || user == "user" { Username::Local } else { Username::Email }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Outlook's plain autodiscover request (no sign-in): the address only.
fn autodiscover_request(email: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Autodiscover xmlns="http://schemas.microsoft.com/exchange/autodiscover/outlook/requestschema/2006">
  <Request>
    <EMailAddress>{}</EMailAddress>
    <AcceptableResponseSchema>http://schemas.microsoft.com/exchange/autodiscover/outlook/responseschema/2006a</AcceptableResponseSchema>
  </Request>
</Autodiscover>"#,
        escape(email)
    )
}

/// The `<Protocol>` blocks of an autodiscover answer of type `kind` (IMAP, SMTP): the best usable one (encrypted), and
/// its login.
fn autodiscover_server(xml: &str, kind: &str) -> Option<(Found, String)> {
    let lower = xml.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<protocol>").map(|i| i + at) {
        let Some(end) = lower[i..].find("</protocol>").map(|e| e + i) else { break };
        at = end + "</protocol>".len();
        let body = &xml[i + "<protocol>".len()..end];
        if !tag(body, "Type").eq_ignore_ascii_case(kind) {
            continue;
        }
        let host = unescape(tag(body, "Server")).to_lowercase();
        let port: u32 = tag(body, "Port").parse().unwrap_or(0);
        let implicit = matches!(port, 993 | 465);
        let security = match tag(body, "Encryption").to_ascii_lowercase().as_str() {
            "ssl" => Security::Tls,
            "tls" => Security::Starttls,
            "none" => Security::None,
            // "auto" or not said: SSL on/off, and the port
            _ => match (tag(body, "SSL").to_ascii_lowercase().as_str(), implicit) {
                ("off", _) => Security::None,
                (_, true) => Security::Tls,
                (_, false) => Security::Starttls,
            },
        };
        // unencrypted (SSL off, Encryption None): never offered, the password would cross the network readable
        if security == Security::None || !public_host(&host) || !(1..65536).contains(&port) {
            continue;
        }
        out.push((Found { host, port: port as u16, security }, unescape(tag(body, "LoginName"))));
    }
    out.sort_by_key(|(f, _)| match f.security {
        Security::Tls => 0,
        Security::Starttls => 1,
        Security::None => 2,
    });
    out.into_iter().next()
}

/// A Microsoft autodiscover answer (the 2006a Outlook schema). A redirect to another address or URL isn't followed.
pub fn parse_autodiscover(xml: &str, email: &str) -> Option<Servers> {
    let (imap, login) = autodiscover_server(xml, "IMAP")?;
    let (smtp, _) = autodiscover_server(xml, "SMTP")?;
    let local = email.split('@').next().unwrap_or("");
    let name = unescape(tag(xml, "DisplayName"));
    Some(Servers {
        imap,
        smtp,
        sieve: None,
        username: if !login.is_empty() && login.eq_ignore_ascii_case(local) {
            Username::Local
        } else {
            Username::Email
        },
        name: (!name.is_empty()).then_some(name),
    })
}

/// The hosts tried when nothing is published, best first.
pub fn guesses(domain: &str) -> (Vec<Found>, Vec<Found>) {
    let f = |host: String, port, security| Found { host, port, security };
    let imap = vec![
        f(format!("imap.{domain}"), 993, Security::Tls),
        f(format!("mail.{domain}"), 993, Security::Tls),
        f(format!("imap.{domain}"), 143, Security::Starttls),
        f(format!("mail.{domain}"), 143, Security::Starttls),
    ];
    let smtp = vec![
        f(format!("smtp.{domain}"), 465, Security::Tls),
        f(format!("mail.{domain}"), 465, Security::Tls),
        f(format!("smtp.{domain}"), 587, Security::Starttls),
        f(format!("mail.{domain}"), 587, Security::Starttls),
    ];
    (imap, smtp)
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Whether a mail server answers at `f` with a greeting that starts with `hello` ("* OK" for IMAP, "220" for SMTP).
/// Only connects (with TLS on implicit-TLS ports, checking the certificate) and reads the greeting: nothing is sent.
pub async fn answers(f: &Found, hello: &str) -> bool {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let run = async {
        let tcp = tokio::net::TcpStream::connect((f.host.as_str(), f.port)).await.ok()?;
        let mut line = String::new();
        match f.security {
            Security::Tls => {
                let tls = crate::imap::upgrade(tcp, &f.host).await.ok()?;
                BufReader::new(tls).read_line(&mut line).await.ok()?;
            }
            Security::Starttls | Security::None => {
                BufReader::new(tcp).read_line(&mut line).await.ok()?;
            }
        }
        Some(line.to_ascii_uppercase().starts_with(hello))
    };
    tokio::time::timeout(PROBE_TIMEOUT, run).await.ok().flatten().unwrap_or(false)
}

async fn guess(domain: &str) -> Option<Servers> {
    let (imap, smtp) = guesses(domain);
    use futures_util::future::join_all;
    let (imap_ok, smtp_ok) = tokio::join!(
        join_all(imap.iter().map(|f| answers(f, "* OK"))),
        join_all(smtp.iter().map(|f| answers(f, "220")))
    );
    let pick = |all: Vec<Found>, ok: Vec<bool>| all.into_iter().zip(ok).find(|(_, ok)| *ok).map(|(f, _)| f);
    Some(Servers {
        imap: pick(imap, imap_ok)?,
        smtp: pick(smtp, smtp_ok)?,
        sieve: None,
        username: Username::Email,
        name: None,
    })
}

/// Whether a server named in the DNS records of `domain` is the domain itself or under it (imap.example.com for
/// example.com), or the registrable domain it is part of (example.com for mail.example.com).
fn within_domain(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}")) || host == base_domain(domain)
}

/// Where SRV-found servers count as published: only when each of them is within the domain. DNS answers are not
/// signed here, so a server elsewhere could have been named by whoever answered; it is offered to be checked.
fn srv_source(s: &Servers, domain: &str) -> Source {
    let all = [Some(&s.imap), Some(&s.smtp), s.sieve.as_ref()];
    if all.into_iter().flatten().all(|f| within_domain(&f.host, domain)) { Source::Srv } else { Source::SrvElsewhere }
}

/// What a domain's DNS says about one service (RFC 2782).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SrvAnswer {
    /// No usable record.
    Nothing,
    /// The only record has the target ".": the service is decidedly not offered at this domain.
    NotOffered,
    At(String, u16),
}

/// SRV records (priority, weight, port, target) in the order RFC 2782 says to try them: lowest priority first, and
/// among records of the same priority a weighted random draw, again and again, until none is left. A record's chance
/// is its weight over the sum of the weights still left; records of weight 0 go first in the list the draw walks, so
/// they are picked only when the draw lands on 0 (rarely, beside weighted ones; evenly, when all weigh 0).
/// `random(n)`: a number from 0 to n, both included.
pub fn srv_order<T>(records: &[(u16, u16, u16, T)], mut random: impl FnMut(u32) -> u32) -> Vec<&(u16, u16, u16, T)> {
    let mut by_priority: Vec<&(u16, u16, u16, T)> = records.iter().collect();
    by_priority.sort_by_key(|r| r.0);
    let mut out = Vec::with_capacity(records.len());
    for group in by_priority.chunk_by(|a, b| a.0 == b.0) {
        // weight 0 first (the RFC's ordering), otherwise as given
        let mut left: Vec<_> =
            group.iter().filter(|r| r.1 == 0).chain(group.iter().filter(|r| r.1 != 0)).copied().collect();
        while !left.is_empty() {
            let sum: u32 = left.iter().map(|r| u32::from(r.1)).sum();
            // with all weights 0 every record is as likely as the next
            let at = if sum == 0 {
                (random(left.len() as u32 - 1) as usize).min(left.len() - 1)
            } else {
                // 0 only while a weight-0 record is left (it is first): the weighted ones share 1..=sum by weight
                let low = u32::from(left[0].1 != 0);
                let draw = (low + random(sum - low)).min(sum);
                let mut running = 0;
                left.iter()
                    .position(|r| {
                        running += u32::from(r.1);
                        running >= draw
                    })
                    .unwrap_or(0)
            };
            out.push(left.remove(at));
        }
    }
    out
}

/// A random number from 0 to `n`, both included (for [`srv_order`]).
pub fn random_upto(n: u32) -> u32 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        return 0;
    }
    (u64::from_le_bytes(b) % (u64::from(n) + 1)) as u32
}

/// The server to use among SRV records (priority, weight, port, target), chosen as RFC 2782 says: lowest priority
/// first, weighted random among records of the same priority. A record whose target is "." says there is no such
/// service, so it is never connected to.
pub fn pick_srv(records: &[(u16, u16, u16, String)]) -> SrvAnswer {
    pick_srv_with(records, random_upto)
}

fn pick_srv_with(records: &[(u16, u16, u16, String)], random: impl FnMut(u32) -> u32) -> SrvAnswer {
    let mut not_offered = false;
    for (_, _, port, target) in srv_order(records, random) {
        let host = target.trim_end_matches('.').to_lowercase();
        if host.is_empty() {
            not_offered = true;
            continue;
        }
        if *port > 0 && public_host(&host) {
            return SrvAnswer::At(host, *port);
        }
    }
    if not_offered { SrvAnswer::NotOffered } else { SrvAnswer::Nothing }
}

/// What the DNS records of a domain say: its servers, or that it has said it offers no mail (IMAP or submission).
#[derive(Debug, Clone, PartialEq, Eq)]
enum FromSrv {
    Found(Servers),
    NoMail,
    Nothing,
}

/// The servers from the answers for `_imaps`, `_imap`, `_submissions`, `_submission` and `_sieve`. Implicit TLS is
/// taken first (RFC 8314); a "." for it moves on to the STARTTLS record. When both records of IMAP, or both of
/// submission, say ".", the domain has said it has no such service.
fn servers_from_srv(imaps: SrvAnswer, imap: SrvAnswer, subs: SrvAnswer, sub: SrvAnswer, sieve: SrvAnswer) -> FromSrv {
    let at = |a: SrvAnswer, security| match a {
        SrvAnswer::At(host, port) => Some(Found { host, port, security }),
        _ => None,
    };
    let none = |a: &SrvAnswer, b: &SrvAnswer| *a == SrvAnswer::NotOffered && *b == SrvAnswer::NotOffered;
    if none(&imaps, &imap) || none(&subs, &sub) {
        return FromSrv::NoMail;
    }
    let (Some(imap), Some(smtp)) = (
        at(imaps, Security::Tls).or(at(imap, Security::Starttls)),
        at(subs, Security::Tls).or(at(sub, Security::Starttls)),
    ) else {
        return FromSrv::Nothing;
    };
    FromSrv::Found(Servers { imap, smtp, sieve: at(sieve, Security::Starttls), username: Username::Email, name: None })
}

async fn from_srv(domain: &str) -> FromSrv {
    let Ok(Ok(resolver)) = hickory_resolver::Resolver::builder_tokio().map(|b| b.build()) else {
        return FromSrv::Nothing;
    };
    let srv = |name: String| {
        let resolver = resolver.clone();
        async move {
            let Ok(Ok(found)) = tokio::time::timeout(FETCH_TIMEOUT, resolver.srv_lookup(name)).await else {
                return SrvAnswer::Nothing;
            };
            pick_srv(&srv_answers(&found))
        }
    };
    let (imaps, imap, subs, sub, sieve) = tokio::join!(
        srv(format!("_imaps._tcp.{domain}.")),
        srv(format!("_imap._tcp.{domain}.")),
        srv(format!("_submissions._tcp.{domain}.")),
        srv(format!("_submission._tcp.{domain}.")),
        srv(format!("_sieve._tcp.{domain}.")),
    );
    servers_from_srv(imaps, imap, subs, sub, sieve)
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

    /// As Microsoft's documentation shows a POP/IMAP answer (2006a schema), with an SMTP block on 587.
    const AUTODISCOVER: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Autodiscover xmlns="http://schemas.microsoft.com/exchange/autodiscover/responseschema/2006">
<Response xmlns="http://schemas.microsoft.com/exchange/autodiscover/outlook/responseschema/2006a">
<User><DisplayName>Kim Akers</DisplayName></User>
<Account><AccountType>email</AccountType><Action>settings</Action>
<Protocol><Type>POP3</Type><Server>pop.contoso.com</Server><Port>995</Port><SSL>on</SSL></Protocol>
<Protocol><Type>IMAP</Type><Server>imap.contoso.com</Server><Port>143</Port><LoginName>kim</LoginName><SSL>on</SSL><Encryption>TLS</Encryption></Protocol>
<Protocol><Type>IMAP</Type><Server>imap.contoso.com</Server><Port>993</Port><LoginName>kim</LoginName><SSL>on</SSL></Protocol>
<Protocol><Type>SMTP</Type><Server>10.0.0.1</Server><Port>25</Port><SSL>off</SSL></Protocol>
<Protocol><Type>SMTP</Type><Server>smtp.contoso.com</Server><Port>587</Port><SSL>on</SSL><Encryption>Auto</Encryption></Protocol>
</Account></Response></Autodiscover>"#;

    #[test]
    fn reads_autodiscover() {
        let s = parse_autodiscover(AUTODISCOVER, "kim@contoso.com").unwrap();
        assert_eq!(s.imap, Found { host: "imap.contoso.com".into(), port: 993, security: Security::Tls });
        assert_eq!(s.smtp, Found { host: "smtp.contoso.com".into(), port: 587, security: Security::Starttls });
        assert_eq!(s.username, Username::Local);
        assert_eq!(s.name.as_deref(), Some("Kim Akers"));
        // only unencrypted servers: none offered (the form asks for them by hand)
        let plain = AUTODISCOVER
            .replace(
                "<Port>993</Port><LoginName>kim</LoginName><SSL>on</SSL>",
                "<Port>143</Port><LoginName>kim</LoginName><SSL>off</SSL>",
            )
            .replace("<SSL>on</SSL><Encryption>TLS</Encryption>", "<SSL>on</SSL><Encryption>None</Encryption>");
        assert!(parse_autodiscover(&plain, "kim@contoso.com").is_none());
        let smtp_plain = AUTODISCOVER.replace("<SSL>on</SSL><Encryption>Auto</Encryption>", "<SSL>off</SSL>");
        assert!(parse_autodiscover(&smtp_plain, "kim@contoso.com").is_none());
        // a redirect has no servers
        assert!(parse_autodiscover("<Autodiscover><Response><Account><Action>redirectAddr</Action><RedirectAddr>a@b.com</RedirectAddr></Account></Response></Autodiscover>", "kim@contoso.com").is_none());
        // the request carries the address, and nothing else of the person's
        let req = autodiscover_request("kim&co@contoso.com");
        assert!(
            req.contains("<EMailAddress>kim&amp;co@contoso.com</EMailAddress>")
                && !req.to_lowercase().contains("password")
        );
    }

    #[test]
    fn autodiscover_where_and_in_which_order() {
        // the domain first, then autodiscover.<domain> (MS-OXDISCO 3.1.5)
        assert_eq!(
            autodiscover_urls("contoso.com"),
            [
                "https://contoso.com/autodiscover/autodiscover.xml",
                "https://autodiscover.contoso.com/autodiscover/autodiscover.xml"
            ]
        );
        // a redirect is taken only to https, on a public host, without a login in it
        assert_eq!(
            autodiscover_redirect("https://mail.contoso.com/autodiscover/autodiscover.xml").unwrap().host_str(),
            Some("mail.contoso.com")
        );
        for bad in [
            "http://mail.contoso.com/autodiscover/autodiscover.xml",
            "https://10.0.0.1/autodiscover/autodiscover.xml",
            "https://localhost/a",
            "https://u:p@mail.contoso.com/a",
            "/autodiscover/autodiscover.xml",
            "ftp://mail.contoso.com/",
        ] {
            assert!(autodiscover_redirect(bad).is_none(), "{bad}");
        }
        assert_eq!(
            autodiscover_srv_url("mail.contoso.com", 443),
            "https://mail.contoso.com/autodiscover/autodiscover.xml"
        );
        assert_eq!(
            autodiscover_srv_url("mail.contoso.com", 8443),
            "https://mail.contoso.com:8443/autodiscover/autodiscover.xml"
        );
        // an answer from the domain's own https addresses counts; one from where an unprotected answer pointed counts
        // only inside the domain
        assert_eq!(autodiscover_source("contoso.com", "contoso.com", true), Source::Autodiscover);
        assert_eq!(autodiscover_source("mail.contoso.com", "contoso.com", false), Source::Autodiscover);
        assert_eq!(
            autodiscover_source("autodiscover.hoster.example", "contoso.com", false),
            Source::AutodiscoverElsewhere
        );
        assert_eq!(
            autodiscover_source("contoso.com.hoster.example", "contoso.com", false),
            Source::AutodiscoverElsewhere
        );
        assert_eq!(serde_json::to_value(Source::AutodiscoverElsewhere).unwrap(), "autodiscover-elsewhere");
    }

    /// The plain-http step: a GET that carries nothing of the person's, and only a redirect to https is taken.
    #[tokio::test]
    async fn autodiscover_takes_a_redirect_to_https_only() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        crate::tls::use_ring();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut t, _)) = l.accept().await {
                let mut buf = vec![0; 8192];
                let n = t.read(&mut buf).await.unwrap_or(0);
                let asked = String::from_utf8_lossy(&buf[..n]).into_owned();
                let to = if asked.starts_with("GET /plain") {
                    "http://mail.contoso.com/autodiscover/autodiscover.xml"
                } else {
                    "https://mail.contoso.com/autodiscover/autodiscover.xml"
                };
                let _ = t
                    .write_all(
                        format!(
                            "HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = tx.send(asked);
            }
        });
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let to =
            http_redirect(&client, &format!("http://127.0.0.1:{port}/autodiscover/autodiscover.xml")).await.unwrap();
        assert_eq!(to.as_str(), "https://mail.contoso.com/autodiscover/autodiscover.xml");
        assert!(http_redirect(&client, &format!("http://127.0.0.1:{port}/plain")).await.is_none());
        for _ in 0..2 {
            let asked = rx.recv().await.unwrap();
            assert!(
                asked.starts_with("GET ") && !asked.contains('@') && !asked.to_lowercase().contains("content-length: "),
                "{asked}"
            );
        }
    }

    #[test]
    fn guesses_and_providers() {
        let (imap, smtp) = guesses("example.org");
        assert_eq!(imap[0], Found { host: "imap.example.org".into(), port: 993, security: Security::Tls });
        assert_eq!(
            smtp.last().unwrap(),
            &Found { host: "mail.example.org".into(), port: 587, security: Security::Starttls }
        );
        assert_eq!(base_domain("aspmx.l.google.com"), "google.com");
        assert_eq!(base_domain("mx1.mail.example.co.uk"), "example.co.uk");
        assert_eq!(base_domain("example.com"), "example.com");
    }

    #[tokio::test]
    async fn a_guess_only_counts_a_mail_greeting() {
        use tokio::io::AsyncWriteExt;
        async fn greeter(hello: &'static [u8]) -> u16 {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            tokio::spawn(async move {
                let (mut t, _) = l.accept().await.unwrap();
                let _ = t.write_all(hello).await;
            });
            port
        }
        let at = |port| Found { host: "127.0.0.1".into(), port, security: Security::Starttls };
        assert!(answers(&at(greeter(b"* OK [CAPABILITY IMAP4rev1 STARTTLS] ready\r\n").await), "* OK").await);
        assert!(!answers(&at(greeter(b"HTTP/1.1 400 Bad Request\r\n").await), "* OK").await);
        assert!(answers(&at(greeter(b"220 mail.example.org ESMTP\r\n").await), "220").await);
        // nothing listening
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        assert!(!answers(&at(closed), "220").await);
    }

    #[test]
    fn an_autoconfig_with_only_unencrypted_servers_finds_nothing() {
        let plain_imap = XML
            .replace("<socketType>STARTTLS</socketType><username>", "<socketType>plain</socketType><username>")
            .replace("<socketType>SSL</socketType><username>", "<socketType>plain</socketType><username>");
        assert!(parse_autoconfig(&plain_imap, "example.com").is_none());
        let plain_smtp = XML.replace(
            "<port>587</port><socketType>STARTTLS</socketType>",
            "<port>587</port><socketType>plain</socketType>",
        );
        assert!(parse_autoconfig(&plain_smtp, "example.com").is_none());
        // an encrypted server next to a plain one is the one offered
        let mixed = XML.replace(
            "<port>143</port><socketType>STARTTLS</socketType>",
            "<port>143</port><socketType>plain</socketType>",
        );
        assert_eq!(parse_autoconfig(&mixed, "example.com").unwrap().imap.security, Security::Tls);
    }

    #[test]
    fn autoconfig_quirks() {
        // single quotes and spaces around "=" are as valid XML as double quotes; socketType in any case
        let single = XML
            .replace("type=\"imap\"", "type = 'imap'")
            .replace("type=\"smtp\"", "type='smtp' ")
            .replace("<socketType>SSL</socketType>", "<socketType>ssl</socketType>");
        let s = parse_autoconfig(&single, "example.com").unwrap();
        assert_eq!(s.imap, Found { host: "imap.example.com".into(), port: 993, security: Security::Tls });
        assert_eq!(s.smtp.host, "smtp.example.com");
        // an element whose name only starts the same is not a server
        let longer = XML
            .replace(
                "<incomingServer type=\"imap\"><hostname>imap.example.com",
                "<incomingServerX type=\"imap\"><hostname>imap.example.com",
            )
            .replacen(
                "</incomingServer>\n<incomingServer type=\"pop3\">",
                "</incomingServerX>\n<incomingServer type=\"pop3\">",
                1,
            );
        assert_eq!(parse_autoconfig(&longer, "example.com").unwrap().imap.port, 143);
        // the login: only the whole placeholder is the part before the @
        let login = |u: &str| {
            parse_autoconfig(
                &XML.replace("<username>%EMAILLOCALPART%</username>", &format!("<username>{u}</username>")),
                "example.com",
            )
            .unwrap()
            .username
        };
        assert_eq!(login("%EMAILLOCALPART%"), Username::Local);
        assert_eq!(login(" %EMAILLOCALPART% "), Username::Local);
        assert_eq!(login("%EMAILADDRESS%"), Username::Email);
        assert_eq!(login("%EMAILLOCALPART%@other.example"), Username::Email);
        // a server that filled the placeholders in for the address it was asked about (user@<domain>)
        assert_eq!(login("user"), Username::Local);
        assert_eq!(login("user@example.com"), Username::Email);
        assert_eq!(attribute(" a='1' type = \"imap\" /", "type").as_deref(), Some("imap"));
        assert_eq!(attribute(" kind=\"imap\"", "type"), None);
        assert_eq!(attribute(" type=imap", "type"), None);
    }

    #[test]
    fn srv_records() {
        let r = |p, w, port, t: &str| (p, w, port, t.to_string());
        assert_eq!(pick_srv(&[]), SrvAnswer::Nothing);
        // "." (with or without the root dot written out) says no such service
        assert_eq!(pick_srv(&[r(0, 0, 0, ".")]), SrvAnswer::NotOffered);
        assert_eq!(pick_srv(&[r(0, 0, 993, "")]), SrvAnswer::NotOffered);
        // lowest priority first; among those, the draw (here: the top of the range, then the bottom)
        let recs = [r(20, 0, 993, "b.example.com."), r(10, 1, 993, "c.example.com."), r(10, 5, 9993, "A.example.com.")];
        assert_eq!(pick_srv_with(&recs, |n| n), SrvAnswer::At("a.example.com".into(), 9993));
        assert_eq!(pick_srv_with(&recs, |_| 0), SrvAnswer::At("c.example.com".into(), 993));
        // a real draw never picks the lower priority while a higher one is usable
        for _ in 0..50 {
            assert_ne!(pick_srv(&recs), SrvAnswer::At("b.example.com".into(), 993));
        }
        // only public host names, and a port
        assert_eq!(pick_srv(&[r(0, 0, 993, "localhost."), r(1, 0, 0, "imap.example.com.")]), SrvAnswer::Nothing);
        assert_eq!(pick_srv(&[r(0, 0, 993, "10.0.0.1.")]), SrvAnswer::Nothing);

        let at = |h: &str, port| SrvAnswer::At(h.into(), port);
        use SrvAnswer::{NotOffered, Nothing};
        // implicit TLS first
        let FromSrv::Found(s) = servers_from_srv(
            at("imap.example.com", 993),
            at("imap.example.com", 143),
            at("smtp.example.com", 465),
            at("smtp.example.com", 587),
            at("example.com", 4190),
        ) else {
            panic!()
        };
        assert_eq!(
            (s.imap.port, s.imap.security, s.smtp.port, s.smtp.security),
            (993, Security::Tls, 465, Security::Tls)
        );
        assert_eq!(s.sieve, Some(Found { host: "example.com".into(), port: 4190, security: Security::Starttls }));
        // "." for implicit TLS: the STARTTLS record is used
        let FromSrv::Found(s) = servers_from_srv(
            NotOffered,
            at("imap.example.com", 143),
            NotOffered,
            at("smtp.example.com", 587),
            NotOffered,
        ) else {
            panic!()
        };
        assert_eq!((s.imap.port, s.imap.security, s.smtp.port, s.sieve), (143, Security::Starttls, 587, None));
        // both say "." for IMAP or for submission: no mail service here, so nothing is guessed either
        assert_eq!(
            servers_from_srv(NotOffered, NotOffered, at("smtp.example.com", 465), Nothing, Nothing),
            FromSrv::NoMail
        );
        assert_eq!(
            servers_from_srv(at("imap.example.com", 993), Nothing, NotOffered, NotOffered, Nothing),
            FromSrv::NoMail
        );
        // one "." and no other record: nothing said about the other way, so the later steps go on
        assert_eq!(servers_from_srv(NotOffered, Nothing, Nothing, Nothing, Nothing), FromSrv::Nothing);
        assert_eq!(servers_from_srv(Nothing, Nothing, Nothing, Nothing, Nothing), FromSrv::Nothing);
    }

    /// RFC 2782's selection: each record of a priority is picked in proportion to its weight, weight 0 only on a draw
    /// of 0, and every record comes out once.
    #[test]
    fn srv_weights_as_rfc_2782_says() {
        let r = |p, w, t: &'static str| (p, w, 1u16, t);
        let recs = [r(1, 30, "a"), r(1, 0, "zero"), r(1, 10, "b"), r(0, 5, "first"), r(2, 0, "last")];
        let names = |order: Vec<&(u16, u16, u16, &'static str)>| order.into_iter().map(|x| x.3).collect::<Vec<_>>();
        // the draw walks the running sums: zero (0), a (30), b (40)
        assert_eq!(names(srv_order(&recs, |_| 0)), ["first", "zero", "a", "b", "last"]);
        assert_eq!(names(srv_order(&recs, |n| n)), ["first", "b", "a", "zero", "last"]);
        let mid = |n: u32| if n == 40 { 1 } else { n };
        assert_eq!(names(srv_order(&recs, mid)), ["first", "a", "b", "zero", "last"]);
        // all weight 0: as likely as each other, not always the first listed
        let zeros = [r(0, 0, "x"), r(0, 0, "y"), r(0, 0, "z")];
        assert_eq!(names(srv_order(&zeros, |n| n)), ["z", "y", "x"]);
        // with real random numbers, a weight-3 record comes first about three times as often as a weight-1 record
        let pair = [r(0, 1, "light"), r(0, 3, "heavy")];
        let heavy = (0..4000).filter(|_| srv_order(&pair, random_upto)[0].3 == "heavy").count();
        assert!((2700..3300).contains(&heavy), "{heavy}");
        assert!((0..1000).all(|_| random_upto(5) <= 5));
        assert_eq!(random_upto(0), 0);
    }

    #[test]
    fn dns_records_naming_servers_elsewhere_are_only_a_guess() {
        let at = |imap: &str, smtp: &str, sieve: Option<&str>| Servers {
            imap: Found { host: imap.into(), port: 993, security: Security::Tls },
            smtp: Found { host: smtp.into(), port: 465, security: Security::Tls },
            sieve: sieve.map(|h| Found { host: h.into(), port: 4190, security: Security::Starttls }),
            username: Username::Email,
            name: None,
        };
        assert_eq!(
            srv_source(&at("imap.example.com", "smtp.example.com", Some("example.com")), "example.com"),
            Source::Srv
        );
        assert_eq!(srv_source(&at("example.com", "mail.example.com", None), "mail.example.com"), Source::Srv);
        assert_eq!(
            srv_source(&at("imap.attacker.example", "smtp.example.com", None), "example.com"),
            Source::SrvElsewhere
        );
        assert_eq!(
            srv_source(&at("imap.example.com", "smtp.example.com.attacker.example", None), "example.com"),
            Source::SrvElsewhere
        );
        assert_eq!(
            srv_source(&at("imap.example.com", "smtp.example.com", Some("sieve.elsewhere.example")), "example.com"),
            Source::SrvElsewhere
        );
        assert_eq!(srv_source(&at("notexample.com", "smtp.example.com", None), "example.com"), Source::SrvElsewhere);
        assert_eq!(serde_json::to_value(Source::SrvElsewhere).unwrap(), "srv-elsewhere");
    }

    #[test]
    fn domains_and_hosts() {
        assert!(valid_domain("example.com") && valid_domain("mail.example.co.uk"));
        assert!(!valid_domain("localhost") && !valid_domain("-x.com") && !valid_domain("a..com"));
        assert!(public_host("imap.example.com") && !public_host("127.0.0.1") && !public_host("localhost"));
    }

    /// A DNS answer as hickory hands it over: the SRV records come out as (priority, weight, port, target) and anything
    /// else in the answer (a CNAME on the way) is left out; the MX host with the lowest preference number wins.
    #[test]
    fn records_from_a_dns_answer() {
        use hickory_resolver::lookup::Lookup;
        use hickory_resolver::proto::op::Query;
        use hickory_resolver::proto::rr::rdata::{CNAME, MX, SRV};
        use hickory_resolver::proto::rr::{Name, RData, Record, RecordType};
        let name = |n: &str| Name::from_ascii(n).unwrap();
        let rec = |d: RData| Record::from_rdata(name("_imaps._tcp.example.com."), 300, d);
        let srv = Lookup::new_with_max_ttl(
            Query::query(name("_imaps._tcp.example.com."), RecordType::SRV),
            [
                rec(RData::CNAME(CNAME(name("elsewhere.example.com.")))),
                rec(RData::SRV(SRV::new(10, 5, 993, name("IMAP.example.com.")))),
                rec(RData::SRV(SRV::new(20, 0, 143, name("old.example.com.")))),
            ],
        );
        let recs = srv_answers(&srv);
        assert_eq!(
            recs,
            vec![(10, 5, 993, "IMAP.example.com.".to_string()), (20, 0, 143, "old.example.com.".to_string())]
        );
        assert_eq!(pick_srv(&recs), SrvAnswer::At("imap.example.com".into(), 993));

        let mx = Lookup::new_with_max_ttl(
            Query::query(name("example.com."), RecordType::MX),
            [
                rec(RData::MX(MX::new(20, name("backup.mail.example.net.")))),
                rec(RData::MX(MX::new(5, name("ASPMX.L.Google.com.")))),
                rec(RData::MX(MX::new(5, name("alt1.aspmx.l.google.com.")))),
            ],
        );
        assert_eq!(preferred_mx(&mx).as_deref(), Some("aspmx.l.google.com"));
        assert_eq!(
            preferred_mx(&Lookup::new_with_max_ttl(Query::query(name("example.com."), RecordType::MX), [])),
            None
        );
    }
}

/// Against the real internet: `cargo test -p brevduva-mail --lib discover::live -- --ignored --nocapture`.
#[cfg(test)]
mod live {
    use super::*;

    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn lookups() {
        let extra = std::env::var("BREVDUVA_DOMAINS").unwrap_or_default();
        let mut domains =
            vec!["gmail.com", "fastmail.com", "posteo.de", "riseup.net", "kth.se", "nosuchdomain-brevduva.example"];
        if !extra.is_empty() {
            domains = extra.split(',').collect();
        }
        for d in domains {
            let t = std::time::Instant::now();
            let found = discover(d, Some(&format!("someone@{d}")), true).await;
            match found {
                Ok(Some(f)) => println!(
                    "{d}: {:?} ({}) imap {}:{} {:?}, smtp {}:{} {:?} in {:?}",
                    f.source,
                    f.from,
                    f.imap.host,
                    f.imap.port,
                    f.imap.security,
                    f.smtp.host,
                    f.smtp.port,
                    f.smtp.security,
                    t.elapsed()
                ),
                other => println!("{d}: {other:?} in {:?}", t.elapsed()),
            }
        }
    }

    /// DNS only, past every web lookup: Fastmail publishes SRV records for mail, and Gmail's MX hosts are Google's.
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn srv_and_mx() {
        let FromSrv::Found(s) = from_srv("fastmail.com").await else { panic!("no SRV records for fastmail.com") };
        println!("fastmail.com SRV: imap {}:{} smtp {}:{}", s.imap.host, s.imap.port, s.smtp.host, s.smtp.port);
        assert!(s.imap.host.ends_with("fastmail.com"));
        assert_eq!(mx_provider("gmail.com").await.as_deref(), Some("google.com"));
    }
}
