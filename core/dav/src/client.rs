//! A CalDAV (RFC 4791) and CardDAV (RFC 6352) client for any server: Nextcloud, Radicale, Baïkal, Fastmail, iCloud and
//! the like. Calendars and address books are found the standard way (RFC 6764): the address the user gave, or its
//! /.well-known/caldav and /.well-known/carddav, names the user's principal, and the principal names the homes.
//!
//! Answers are read only up to a size, and credentials never follow a redirect to another host. Addresses the server
//! names in its answers (the principal, the homes, collections, objects) are used only on the same origin as the request
//! they came from: the password is never sent to another server because an answer pointed there.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use base64::Engine;
use url::Url;

#[derive(Debug, Clone, Default)]
pub struct Creds {
    pub username: String,
    pub password: String,
}

/// A refusal with the status NCMail answers it with, in plain words.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct DavError {
    pub status: u16,
    pub message: String,
    /// The server couldn't be reached (not: it said no).
    pub unreachable: bool,
}

pub fn fail(status: u16, message: impl Into<String>) -> DavError {
    DavError { status, message: message.into(), unreachable: false }
}

const TOO_LARGE: &str = "The server sent more data than this answer can hold.";

impl DavError {
    /// The answer was larger than this request reads.
    pub fn too_large(&self) -> bool {
        self.message == TOO_LARGE
    }
}

const MAX_XML: usize = 4 * 1024 * 1024;
pub const MAX_DATA: usize = 32 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
pub const DATA_TIMEOUT: Duration = Duration::from_secs(90);

/// A host on this machine or the local network, where plain http is accepted (a server at home, a test instance): an
/// address that is not used on the internet, a name without a dot (only the local network knows those), or one of the
/// endings kept for local networks.
pub fn local_host(h: &str) -> bool {
    let h = h.to_ascii_lowercase();
    if let Ok(ip) = h.parse::<Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        // 100.64.0.0/10 is what VPNs between your own computers use (Tailscale)
        return ip.is_loopback() || ip.is_private() || ip.is_link_local() || (a == 100 && (64..128).contains(&b));
    }
    if let Some(ip) = h.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        return ip
            .parse::<Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local());
    }
    !h.is_empty() && !h.contains(['.', ':'])
        || [".local", ".lan", ".home.arpa", ".internal", ".localhost"].iter().any(|end| h.ends_with(end))
}

/// Whether signing in at this address would send the password unencrypted over the internet: plain http to a host that
/// isn't on this machine or the local network.
pub fn unencrypted(url: &Url) -> bool {
    url.scheme() != "https" && !local_host(url.host_str().unwrap_or_default())
}

/// What a saved server with such an address is answered: nothing is sent to it.
pub const SAVED_UNENCRYPTED: &str = "This server was saved with an http:// address. Over plain http your password would travel unencrypted, so Brevduva does not sign in to it. Disconnect it under Settings and connect it again with its https:// address.";

/// The address as typed, as a URL: https:// added when left out, no user name or password in it, and plain http only on
/// the local network.
pub fn dav_url(input: &str) -> Result<String, DavError> {
    let mut s = input.trim().to_string();
    let has_scheme = s.find("://").is_some_and(|i| {
        let sch = &s[..i];
        !sch.is_empty()
            && sch.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && sch.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if !has_scheme {
        s = format!("https://{s}");
    }
    let mut u = Url::parse(&s).map_err(|_| {
        fail(400, "That is not a web address. Enter the server's address, for example https://dav.example.com")
    })?;
    if u.scheme() != "https" && u.scheme() != "http" {
        return Err(fail(400, "The address must start with https:// or http://"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(fail(400, "Leave the user name and password out of the address."));
    }
    if unencrypted(&u) {
        return Err(fail(
            400,
            "Use https:// for a server on the internet: over plain http your password would travel unencrypted.",
        ));
    }
    u.set_fragment(None);
    Ok(u.to_string())
}

/// Where to look for calendars and contacts when the user entered an email address or a bare domain (RFC 6764): the
/// domain's `_caldavs._tcp` / `_carddavs._tcp` records (with the path from their TXT record) when it has them, else
/// the domain itself, whose /.well-known addresses are tried. Only the encrypted (https) services are looked up. A
/// full address (with https:// or a path) is used as it is.
pub async fn locate(input: &str) -> Result<String, DavError> {
    let Some(domain) = bare_domain(input) else { return dav_url(input) };
    let (cal_name, card_name) = (format!("_caldavs._tcp.{domain}."), format!("_carddavs._tcp.{domain}."));
    let (cal, card) = tokio::join!(dns_service(&cal_name), dns_service(&card_name));
    match cal.or(card) {
        Some((host, port, path)) => srv_address(&domain, &host, port, &path),
        None => dav_url(&domain),
    }
}

/// The address a domain's SRV (and TXT) records name. The password goes there next, and DNS answers are not signed,
/// so a server outside the user's domain is only used when they enter it themselves.
pub fn srv_address(domain: &str, host: &str, port: u16, path: &str) -> Result<String, DavError> {
    let at = if port == 443 { host.to_string() } else { format!("{host}:{port}") };
    let url = format!("https://{at}{path}");
    if host != domain && !host.ends_with(&format!(".{domain}")) {
        return Err(fail(
            400,
            format!(
                "The DNS records of {domain} send calendar and contacts requests to {at}. To use that server, enter {url} as the server address."
            ),
        ));
    }
    dav_url(&url)
}

/// The domain of an email address (`kim@example.com`), or a domain entered alone (`example.com`); None for anything
/// that is already an address of a server (a scheme, a path or a port).
pub fn bare_domain(input: &str) -> Option<String> {
    let s = input.trim();
    if s.contains("://") || s.contains('/') || s.contains(':') {
        return None;
    }
    let d = s.rsplit_once('@').map_or(s, |(_, d)| d).trim_end_matches('.').to_lowercase();
    let label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    (d.contains('.')
        && d.len() <= 253
        && d.split('.').all(label)
        && !d.split('.').all(|l| l.chars().all(|c| c.is_ascii_digit())))
    .then_some(d)
}

/// The SRV record to use for one service among (priority, weight, port, target), chosen as RFC 2782 says: lowest
/// priority first, weighted random among records of the same priority. None when there is none, or when it says "."
/// (the service is not offered there) or names no usable host.
pub fn pick_srv(records: &[(u16, u16, u16, String)]) -> Option<(String, u16)> {
    pick_srv_with(records, random_upto)
}

fn pick_srv_with(records: &[(u16, u16, u16, String)], random: impl FnMut(u32) -> u32) -> Option<(String, u16)> {
    let recs = srv_order(records, random);
    recs.into_iter().find_map(|(_, _, port, target)| {
        let host = target.trim_end_matches('.').to_lowercase();
        let ok = *port > 0
            && host.contains('.')
            && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            && !host.chars().all(|c| c.is_ascii_digit() || c == '.');
        ok.then_some((host, *port))
    })
}

/// SRV records in RFC 2782's order: lowest priority first, then, within a priority, a weighted random draw over and
/// over (a record's chance is its weight over the weights left; weight 0 only on a draw of 0, or evenly when all weigh
/// 0). `random(n)`: a number from 0 to n, both included. As brevduva-mail's `discover::srv_order`.
pub fn srv_order<T>(records: &[(u16, u16, u16, T)], mut random: impl FnMut(u32) -> u32) -> Vec<&(u16, u16, u16, T)> {
    let mut by_priority: Vec<&(u16, u16, u16, T)> = records.iter().collect();
    by_priority.sort_by_key(|r| r.0);
    let mut out = Vec::with_capacity(records.len());
    for group in by_priority.chunk_by(|a, b| a.0 == b.0) {
        let mut left: Vec<_> =
            group.iter().filter(|r| r.1 == 0).chain(group.iter().filter(|r| r.1 != 0)).copied().collect();
        while !left.is_empty() {
            let sum: u32 = left.iter().map(|r| u32::from(r.1)).sum();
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

fn random_upto(n: u32) -> u32 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        return 0;
    }
    (u64::from_le_bytes(b) % (u64::from(n) + 1)) as u32
}

/// The context path from a service's TXT records (`path=/dav/`, RFC 6764 section 4), "/" when there is none.
pub fn txt_path(records: &[String]) -> String {
    records
        .iter()
        .find_map(|t| t.trim().strip_prefix("path="))
        .map(str::trim)
        .filter(|p| p.starts_with('/') && !p.chars().any(|c| c.is_whitespace() || c.is_control()))
        .unwrap_or("/")
        .to_string()
}

const DNS_TIMEOUT: Duration = Duration::from_secs(6);

/// A service's host, port and path from DNS.
async fn dns_service(name: &str) -> Option<(String, u16, String)> {
    let resolver = hickory_resolver::Resolver::builder_tokio().ok()?.build().ok()?;
    let srv = tokio::time::timeout(DNS_TIMEOUT, resolver.srv_lookup(name)).await.ok()?.ok()?;
    let (host, port) = pick_srv(&srv_answers(&srv))?;
    let txt = match tokio::time::timeout(DNS_TIMEOUT, resolver.txt_lookup(name)).await {
        Ok(Ok(t)) => txt_strings(&t),
        _ => Vec::new(),
    };
    Some((host, port, txt_path(&txt)))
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

/// Each TXT record of an answer as one string, its character-strings joined.
fn txt_strings(found: &hickory_resolver::lookup::Lookup) -> Vec<String> {
    use hickory_resolver::proto::rr::RData;
    found
        .answers()
        .iter()
        .filter_map(|r| match &r.data {
            RData::TXT(t) => Some(t.txt_data.iter().map(|b| String::from_utf8_lossy(b).into_owned()).collect()),
            _ => None,
        })
        .collect()
}

pub struct Response {
    pub status: u16,
    pub url: String,
    pub etag: Option<String>,
    /// The DAV header: what the server can do (OPTIONS).
    pub dav: String,
    pub body: String,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

pub struct Request<'a> {
    pub method: &'a str,
    pub headers: Vec<(&'a str, String)>,
    pub body: Option<String>,
    pub max_bytes: usize,
    pub follow: bool,
    pub timeout: Duration,
}

impl<'a> Request<'a> {
    pub fn new(method: &'a str) -> Self {
        Request { method, headers: Vec::new(), body: None, max_bytes: MAX_XML, follow: false, timeout: TIMEOUT }
    }
    fn xml(method: &'a str, depth: &str, body: String) -> Self {
        let mut r = Request::new(method);
        r.headers = vec![("depth", depth.to_string()), ("content-type", "application/xml; charset=utf-8".into())];
        r.body = Some(body);
        r
    }
}

fn host_of(u: &Url) -> String {
    match u.port() {
        Some(p) => format!("{}:{p}", u.host_str().unwrap_or_default()),
        None => u.host_str().unwrap_or_default().to_string(),
    }
}

/// One HTTP client for every request, so a connection (and its TLS handshake) is used again by the next request to
/// the same server instead of a new one each time.
fn client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            crate::use_ring();
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .pool_idle_timeout(Duration::from_secs(90))
                .pool_max_idle_per_host(2)
                .build()
                .unwrap_or_default()
        })
        .clone()
}

/// One request; redirects are followed (for /.well-known) only on the same origin (scheme, host and port). Nothing is
/// sent over plain http to a server on the internet, wherever the address came from.
pub async fn request(c: &Creds, url: &str, init: Request<'_>) -> Result<Response, DavError> {
    let mut u = Url::parse(url).map_err(|_| fail(400, "That is not a web address."))?;
    if unencrypted(&u) {
        return Err(fail(502, SAVED_UNENCRYPTED));
    }
    let http = client();
    for hop in 0.. {
        let mut rb = http
            .request(reqwest::Method::from_bytes(init.method.as_bytes()).unwrap_or(reqwest::Method::GET), u.clone())
            .timeout(init.timeout)
            .header("user-agent", "Brevduva");
        if !c.username.is_empty() || !c.password.is_empty() {
            let token = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", c.username, c.password));
            rb = rb.header("authorization", format!("Basic {token}"));
        }
        for (k, v) in &init.headers {
            rb = rb.header(*k, v);
        }
        if let Some(b) = &init.body {
            rb = rb.body(b.clone());
        }
        let host = host_of(&u);
        let r = rb.send().await.map_err(|e| DavError {
            status: 502,
            message: if e.is_timeout() {
                format!("{host} did not answer in time.")
            } else {
                format!("Could not reach {host} ({}).", reason(&e))
            },
            unreachable: true,
        })?;
        let status = r.status().as_u16();
        if init.follow && [301, 302, 303, 307, 308].contains(&status) && hop < 5 {
            let Some(loc) = r.headers().get("location").and_then(|v| v.to_str().ok()) else { break };
            let next = u.join(loc).map_err(|_| fail(502, format!("{host} kept redirecting.")))?;
            if u.scheme() == "https" && next.scheme() != "https" {
                return Err(fail(
                    400,
                    format!("{host} redirects to an unencrypted address, so the sign-in was stopped."),
                ));
            }
            // the password goes along, so only on the same origin: another host, port or scheme is another server, and
            // the user is asked first (the answer names it, and the app offers to use it)
            if next.origin() != u.origin() {
                return Err(redirected_elsewhere(&u, &next));
            }
            u = next;
            continue;
        }
        if status == 401 {
            return Err(fail(
                400,
                "The server did not accept the user name and password. Some servers need an app password (Nextcloud, iCloud, Fastmail).",
            ));
        }
        let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
        let dav = r.headers().get_all("dav").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(", ");
        let body = read_body(r, init.max_bytes, &host).await?;
        return Ok(Response { status, url: u.to_string(), etag, dav, body });
    }
    Err(fail(502, format!("{} kept redirecting.", host_of(&u))))
}

/// The refusal for a redirect to another server: where to, and the address to enter to use it (without any query or
/// fragment, and never with a login in it).
fn redirected_elsewhere(from: &Url, to: &Url) -> DavError {
    let mut url = to.clone();
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let at = if to.host_str() == from.host_str() { format!("{}://{}", to.scheme(), host_of(to)) } else { host_of(to) };
    fail(
        400,
        format!(
            "{} sends calendar and contacts requests to {at}. To use that server, enter {url} as the server address.",
            host_of(from)
        ),
    )
}

async fn read_body(mut r: reqwest::Response, max: usize, host: &str) -> Result<String, DavError> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        match r.chunk().await {
            Ok(Some(c)) => {
                if buf.len() + c.len() > max {
                    return Err(fail(502, TOO_LARGE));
                }
                buf.extend_from_slice(&c);
            }
            Ok(None) => break,
            Err(e) if e.is_timeout() => return Err(fail(502, format!("{host} took too long to send its answer."))),
            Err(e) => return Err(fail(502, format!("Could not read the server's answer ({}).", reason(&e)))),
        }
    }
    Ok(text_of(&buf))
}

/// An answer's bytes as text. A calendar or card line folded in the middle of a letter (some servers count 75 bytes
/// without minding UTF-8) has the fold taken out first, which unfolding would have done anyway: decoded first, the two
/// halves of the letter would each become a U+FFFD.
pub fn text_of(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => String::from_utf8_lossy(&join_split_letters(bytes)).into_owned(),
    }
}

/// The bytes with every fold (CRLF or LF, then a space or tab; in XML the CR may be written "&#13;" or "&#xD;") that
/// splits a UTF-8 letter taken out. Other folds are left for the line reader.
fn join_split_letters(b: &[u8]) -> Vec<u8> {
    const FOLDS: [&[u8]; 10] = [
        b"\r\n ",
        b"\r\n\t",
        b"\n ",
        b"\n\t",
        b"&#13;\n ",
        b"&#13;\n\t",
        b"&#xD;\n ",
        b"&#xD;\n\t",
        b"&#xd;\n ",
        b"&#xd;\n\t",
    ];
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // inside a letter: the bytes written since its first byte are fewer than that byte says it has
        let open = {
            let tail = &out[out.len().saturating_sub(3)..];
            tail.iter().rposition(|&x| x >= 0xC0).is_some_and(|p| {
                let lead = tail[p];
                let len = if lead >= 0xF0 {
                    4
                } else if lead >= 0xE0 {
                    3
                } else {
                    2
                };
                tail.len() - p < len && tail[p + 1..].iter().all(|&x| (0x80..0xC0).contains(&x))
            })
        };
        if open
            && let Some(f) = FOLDS.iter().find(|f| b[i..].starts_with(f))
            && b.get(i + f.len()).is_some_and(|&x| (0x80..0xC0).contains(&x))
        {
            i += f.len();
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn reason(e: &reqwest::Error) -> String {
    let mut s: &dyn std::error::Error = e;
    while let Some(src) = s.source() {
        s = src;
    }
    let t = s.to_string();
    if t.contains("Connection refused") { "ECONNREFUSED".into() } else { t }
}

fn propfind(props: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:card="urn:ietf:params:xml:ns:carddav" xmlns:cs="http://calendarserver.org/ns/" xmlns:ic="http://apple.com/ns/ical/"><d:prop>{props}</d:prop></d:propfind>"#
    )
}

/// One response of a multistatus answer, with the properties that came back with 200.
#[derive(Debug, Clone, Default)]
pub struct Prop {
    pub name: String,
    pub text: String,
    /// child elements: (local name, attribute name="...", text)
    pub children: Vec<Child>,
}

#[derive(Debug, Clone, Default)]
pub struct Child {
    pub name: String,
    pub attr_name: String,
    pub text: String,
    pub children: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MsResponse {
    pub href: String,
    pub props: Vec<Prop>,
}

impl MsResponse {
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }
    fn text(&self, name: &str) -> String {
        self.prop(name).map(|p| p.text.clone()).unwrap_or_default()
    }
    /// The first href inside a property.
    fn href_in(&self, name: &str) -> String {
        self.prop(name)
            .and_then(|p| p.children.iter().find(|c| c.name == "href"))
            .map(|c| c.text.clone())
            .unwrap_or_default()
    }
}

fn own_text(n: roxmltree::Node) -> String {
    n.descendants().filter(|d| d.is_text()).map(|d| d.text().unwrap_or_default()).collect::<String>().trim().to_string()
}

pub fn multistatus(body: &str) -> Vec<MsResponse> {
    let Ok(doc) = roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() },
    ) else {
        return Vec::new();
    };
    let el = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name;
    let mut out = Vec::new();
    let Some(root) = doc.root().children().find(|n| el(n, "multistatus")) else { return out };
    for resp in root.children().filter(|n| el(n, "response")) {
        let href = resp.children().find(|n| el(n, "href")).map(own_text).unwrap_or_default();
        let mut props = Vec::new();
        for ps in resp.children().filter(|n| el(n, "propstat")) {
            let ok = ps.children().find(|n| el(n, "status")).map(own_text).unwrap_or_default().contains(" 200");
            if !ok {
                continue;
            }
            for prop in ps.children().filter(|n| el(n, "prop")) {
                for p in prop.children().filter(|n| n.is_element()) {
                    let children = p
                        .children()
                        .filter(|n| n.is_element())
                        .map(|c| Child {
                            name: c.tag_name().name().to_string(),
                            attr_name: c.attribute("name").unwrap_or_default().to_string(),
                            text: own_text(c),
                            children: c
                                .children()
                                .filter(|g| g.is_element())
                                .map(|g| g.tag_name().name().to_string())
                                .collect(),
                        })
                        .collect();
                    props.push(Prop { name: p.tag_name().name().to_string(), text: own_text(p), children });
                }
            }
        }
        out.push(MsResponse { href, props });
    }
    out
}

/// An address from an answer, made absolute against the address that answered; None when there's none or it's on
/// another origin.
pub fn same_origin(href: &str, base: &str) -> Option<String> {
    if href.is_empty() {
        return None;
    }
    let b = Url::parse(base).ok()?;
    let u = b.join(href).ok()?;
    (u.origin() == b.origin()).then(|| u.to_string())
}

#[derive(Debug, Clone, Default)]
pub struct Discovered {
    pub principal: String,
    pub calendar_home: String,
    pub addressbook_home: String,
}

/// Finds the user's calendar home and address book home from the address they entered.
pub async fn discover(c: &Creds, address: &str) -> Result<Discovered, DavError> {
    let start = Url::parse(&dav_url(address)?).map_err(|_| fail(400, "That is not a web address."))?;
    let root = format!("{}://{}", start.scheme(), host_of(&start));
    let mut tries: Vec<String> = Vec::new();
    for t in [
        start.to_string(),
        format!("{root}/.well-known/caldav"),
        format!("{root}/.well-known/carddav"),
        format!("{root}/remote.php/dav/"),
    ] {
        if !tries.contains(&t) {
            tries.push(t);
        }
    }
    let (mut principal, mut last_status) = (String::new(), 0);
    for t in &tries {
        let mut req = Request::xml("PROPFIND", "0", propfind("<d:current-user-principal/>"));
        req.follow = true;
        let r = match request(c, t, req).await {
            Ok(r) => r,
            // wrong password or a refused redirect: say so; unreachable: try the next
            Err(e) if e.status == 400 => return Err(e),
            Err(_) => continue,
        };
        last_status = r.status;
        if r.status != 207 {
            continue;
        }
        if let Some(p) =
            multistatus(&r.body).iter().find_map(|x| same_origin(&x.href_in("current-user-principal"), &r.url))
        {
            principal = p;
            break;
        }
    }
    let host = host_of(&start);
    if principal.is_empty() {
        return Err(fail(
            400,
            if last_status != 0 {
                format!(
                    "No calendar or contacts service answered at {host} ({last_status}). Check the address: some servers need the full path, for example https://dav.example.com/dav/."
                )
            } else {
                format!("Could not reach {host}.")
            },
        ));
    }
    let r = request(
        c,
        &principal,
        Request::xml("PROPFIND", "0", propfind("<c:calendar-home-set/><card:addressbook-home-set/>")),
    )
    .await?;
    if r.status != 207 {
        return Err(fail(
            502,
            format!("The server answered {} when asked for your calendars and address books.", r.status),
        ));
    }
    let ms = multistatus(&r.body);
    let first = ms.first().cloned().unwrap_or_default();
    let cal = same_origin(&first.href_in("calendar-home-set"), &r.url);
    let card = same_origin(&first.href_in("addressbook-home-set"), &r.url);
    if cal.is_none() && card.is_none() {
        return Err(fail(
            400,
            "That server has no calendars or address books for this user (here: ones kept on another server are not used).",
        ));
    }
    Ok(Discovered { principal, calendar_home: cal.unwrap_or_default(), addressbook_home: card.unwrap_or_default() })
}

/// What a calendar server does about invitations (RFC 6638).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scheduling {
    /// It sends the invitations itself when an event with people invited is saved (calendar-auto-schedule).
    pub auto: bool,
    /// The user's addresses as the server knows them (calendar-user-address-set, mailto: taken off): an event it
    /// schedules must name one of them as its organizer.
    pub addresses: Vec<String>,
}

/// Whether the server sends invitations itself, from the DAV header of the calendar home (OPTIONS), and the user's
/// addresses from their principal.
pub async fn scheduling(c: &Creds, calendar_home: &str) -> Result<Scheduling, DavError> {
    let r = request(c, calendar_home, Request::new("OPTIONS")).await?;
    if !r.ok() {
        return Err(fail(502, format!("The calendar server answered {} when asked what it can do.", r.status)));
    }
    let auto = auto_schedules(&r.dav);
    let mut addresses = Vec::new();
    if auto {
        // the principal names them (on the same origin only, like everything an answer names)
        let p =
            request(c, calendar_home, Request::xml("PROPFIND", "0", propfind("<d:current-user-principal/>"))).await?;
        let principal =
            multistatus(&p.body).iter().find_map(|x| same_origin(&x.href_in("current-user-principal"), &p.url));
        if let Some(principal) = principal {
            let a = request(c, &principal, Request::xml("PROPFIND", "0", propfind("<c:calendar-user-address-set/>")))
                .await?;
            addresses = user_addresses(&a.body);
        }
    }
    Ok(Scheduling { auto, addresses })
}

/// Where the server takes scheduling requests such as free/busy questions (RFC 6638 schedule-outbox-URL of the
/// principal); None when it has none.
pub async fn schedule_outbox(c: &Creds, calendar_home: &str) -> Result<Option<String>, DavError> {
    let p = request(c, calendar_home, Request::xml("PROPFIND", "0", propfind("<d:current-user-principal/>"))).await?;
    let Some(principal) =
        multistatus(&p.body).iter().find_map(|x| same_origin(&x.href_in("current-user-principal"), &p.url))
    else {
        return Ok(None);
    };
    let a = request(c, &principal, Request::xml("PROPFIND", "0", propfind("<c:schedule-outbox-URL/>"))).await?;
    Ok(multistatus(&a.body).iter().find_map(|x| same_origin(&x.href_in("schedule-outbox-URL"), &a.url)))
}

/// What a scheduling request was answered for one recipient (RFC 6638 schedule-response).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answered {
    /// The address asked about, mailto: taken off.
    pub recipient: String,
    /// The request status ("2.0;Success", "3.7;Invalid calendar user").
    pub status: String,
    /// The iCalendar data answered (a VFREEBUSY), "" without.
    pub data: String,
}

/// Asks the server when people are busy (RFC 6638 3.2.4.1: a VFREEBUSY REQUEST posted to your schedule outbox).
pub async fn free_busy(c: &Creds, outbox: &str, request_ics: &str) -> Result<Vec<Answered>, DavError> {
    let mut r = Request::new("POST");
    r.headers = vec![("content-type", "text/calendar; charset=utf-8".into())];
    r.body = Some(request_ics.to_string());
    let a = request(c, outbox, r).await?;
    if !a.ok() {
        return Err(fail(502, format!("The calendar server answered {} when asked for free/busy times.", a.status)));
    }
    Ok(schedule_response(&a.body))
}

/// The recipients of a schedule-response answer.
pub fn schedule_response(body: &str) -> Vec<Answered> {
    let Ok(doc) = roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() },
    ) else {
        return Vec::new();
    };
    let el = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name;
    let mut out = Vec::new();
    let Some(root) = doc.root().children().find(|n| el(n, "schedule-response")) else { return out };
    for resp in root.children().filter(|n| el(n, "response")) {
        let recipient = resp
            .children()
            .find(|n| el(n, "recipient"))
            .map(|r| r.descendants().find(|n| el(n, "href")).map(own_text).unwrap_or_else(|| own_text(r)))
            .unwrap_or_default();
        // get(): byte 7 may fall inside a letter, and slicing there would panic
        let recipient = match recipient.get(..7) {
            Some(p) if recipient.len() > 7 && p.eq_ignore_ascii_case("mailto:") => decode_component(&recipient[7..]),
            _ => recipient,
        };
        let status = resp.children().find(|n| el(n, "request-status")).map(own_text).unwrap_or_default();
        let data = resp.children().find(|n| el(n, "calendar-data")).map(own_text).unwrap_or_default();
        out.push(Answered { recipient, status, data });
    }
    out
}

/// Gives a calendar its colour on the server (Apple's calendar-color, which Nextcloud and most servers keep). Whether
/// the server took it.
pub async fn set_calendar_color(c: &Creds, calendar: &str, color: &str) -> Result<bool, DavError> {
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:propertyupdate xmlns:d="DAV:" xmlns:ic="http://apple.com/ns/ical/"><d:set><d:prop><ic:calendar-color>{}</ic:calendar-color></d:prop></d:set></d:propertyupdate>"#,
        color.to_uppercase()
    );
    let mut r = Request::xml("PROPPATCH", "0", body);
    r.headers.retain(|(k, _)| *k != "depth");
    let a = request(c, calendar, r).await?;
    Ok(match a.status {
        207 => multistatus(&a.body).iter().any(|x| x.prop("calendar-color").is_some()),
        s => (200..300).contains(&s),
    })
}

fn auto_schedules(dav: &str) -> bool {
    dav.split(',').any(|t| t.trim().eq_ignore_ascii_case("calendar-auto-schedule"))
}

/// The mailto: addresses of a calendar-user-address-set answer.
fn user_addresses(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for r in multistatus(body) {
        for ch in r.prop("calendar-user-address-set").map(|p| p.children.as_slice()).unwrap_or_default() {
            if ch.name == "href"
                && ch.text.len() > 7
                && ch.text.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("mailto:"))
            {
                let a = decode_component(&ch.text[7..]);
                if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&a)) {
                    out.push(a);
                }
            }
        }
    }
    out
}

/// #rrggbb of a calendar-color (Apple's #rrggbbaa included), or nothing.
fn color_of(ct: &str) -> String {
    // get(): byte 7 may fall inside a letter (a color is another user's text), and slicing there would panic
    match ct.get(..7) {
        Some(c) if c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()) => c.to_lowercase(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone)]
pub struct Collection {
    pub url: String,
    pub name: String,
    pub color: String,
    pub read_only: bool,
    /// Someone else owns it (the server names an owner other than you): a book or calendar shared with you, or one the
    /// server makes up (as Nextcloud's of everyone's profiles). Others can write into it, so what it holds is not taken
    /// as yours. False when the server doesn't say.
    pub shared: bool,
    /// What a calendar may hold ("VEVENT", "VTODO"…, upper case); empty when the server doesn't say.
    pub components: Vec<String>,
    /// You may share it with people and groups on the server, or publish it as a public link (its
    /// allowed-sharing-modes, as Nextcloud says them; false when the server doesn't).
    pub can_share: bool,
    pub can_publish: bool,
}

/// Percent-decoding of a path segment (lossy).
pub fn decode_component(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The calendars (that can hold events) or address books in a home.
pub async fn list_collections(c: &Creds, home: &str, kind: &str) -> Result<Vec<Collection>, DavError> {
    if home.is_empty() {
        return Ok(Vec::new());
    }
    let r = request(
        c,
        home,
        Request::xml(
            "PROPFIND",
            "1",
            propfind("<d:resourcetype/><d:displayname/><ic:calendar-color/><c:supported-calendar-component-set/><d:current-user-privilege-set/><d:owner/><d:current-user-principal/><cs:allowed-sharing-modes/>"),
        ),
    )
    .await?;
    if r.status != 207 {
        return Err(fail(
            502,
            format!(
                "The server answered {} when listing your {}.",
                r.status,
                if kind == "calendar" { "calendars" } else { "address books" }
            ),
        ));
    }
    Ok(collections_in(&r.body, &r.url, kind))
}

/// A principal's address, to compare two of them: absolute, decoded, without a trailing slash. None when there's none
/// or it's on another origin.
fn principal_of(href: &str, base: &str) -> Option<String> {
    same_origin(href, base).map(|u| decode_component(&u).trim_end_matches('/').to_string())
}

/// The collections of `kind` in a home's PROPFIND answer (`base`: the address that answered).
fn collections_in(body: &str, base: &str, kind: &str) -> Vec<Collection> {
    let mut out = Vec::new();
    for x in multistatus(body) {
        let types: Vec<String> =
            x.prop("resourcetype").map(|p| p.children.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
        if !types.iter().any(|t| t == kind) {
            continue;
        }
        let components: Vec<String> = x
            .prop("supported-calendar-component-set")
            .map(|p| {
                p.children
                    .iter()
                    .filter(|c| c.name == "comp")
                    .map(|c| c.attr_name.to_uppercase())
                    .filter(|n| !n.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        // journals and the like (calendars of events, task lists, or both, are kept)
        if kind == "calendar" && !components.is_empty() && !components.iter().any(|c| c == "VEVENT" || c == "VTODO") {
            continue;
        }
        let read_only = match x.prop("current-user-privilege-set") {
            Some(p) => {
                let granted: Vec<String> =
                    p.children.iter().filter(|c| c.name == "privilege").flat_map(|c| c.children.clone()).collect();
                !granted.iter().any(|g| ["write", "write-content", "all", "bind"].contains(&g.as_str()))
            }
            None => false,
        };
        // the owner (RFC 3744 §5.1) against who you are: only when the server says both, so a server that doesn't
        // keeps every collection as yours
        let shared =
            match (principal_of(&x.href_in("owner"), base), principal_of(&x.href_in("current-user-principal"), base)) {
                (Some(owner), Some(me)) => owner != me,
                _ => false,
            };
        let Some(url) = same_origin(&x.href, base) else { continue };
        let ct = x.text("calendar-color");
        let color = color_of(&ct);
        let last = url.trim_end_matches('/').rsplit('/').next().map(decode_component).unwrap_or_default();
        let name =
            [x.text("displayname"), last, if kind == "calendar" { "Calendar".into() } else { "Contacts".into() }]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or_default();
        let modes: Vec<String> = x
            .prop("allowed-sharing-modes")
            .map(|p| p.children.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        let (can_share, can_publish) = if kind == "calendar" && !shared && !read_only {
            crate::sharing::sharing_modes(&modes)
        } else {
            (false, false)
        };
        out.push(Collection { url, name, color, read_only, shared, components, can_share, can_publish });
    }
    out
}

#[derive(Debug, Clone)]
pub struct DavObject {
    pub url: String,
    pub etag: String,
    pub data: String,
}

fn objects(r: &Response, data_prop: &str) -> Vec<DavObject> {
    multistatus(&r.body)
        .into_iter()
        .filter_map(|x| {
            let data = x.prop(data_prop)?.text.clone();
            let url = same_origin(&x.href, &r.url)?;
            Some(DavObject { url, etag: x.text("getetag"), data })
        })
        .collect()
}

/// Every contact card in an address book.
pub async fn addressbook_query(c: &Creds, book: &str) -> Result<Vec<DavObject>, DavError> {
    let body = r#"<?xml version="1.0" encoding="utf-8"?><card:addressbook-query xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav"><d:prop><d:getetag/><card:address-data/></d:prop><card:filter/></card:addressbook-query>"#;
    let mut req = Request::xml("REPORT", "1", body.into());
    req.max_bytes = MAX_DATA;
    req.timeout = DATA_TIMEOUT;
    let r = request(c, book, req).await?;
    if r.status != 207 {
        return Err(fail(502, format!("The contacts server answered {}.", r.status)));
    }
    Ok(objects(&r, "address-data"))
}

pub async fn get_object(c: &Creds, url: &str) -> Result<Option<DavObject>, DavError> {
    let mut req = Request::new("GET");
    req.max_bytes = MAX_DATA;
    let r = request(c, url, req).await?;
    if r.status == 404 {
        return Ok(None);
    }
    if !r.ok() {
        return Err(fail(502, format!("The calendar server answered {}.", r.status)));
    }
    Ok(Some(DavObject { url: url.into(), etag: r.etag.unwrap_or_default(), data: r.body }))
}

/// Create (only if absent) or replace (only if still the version read, when its ETag is known) one object.
pub async fn put_object(
    c: &Creds,
    url: &str,
    data: &str,
    create: bool,
    etag: Option<&str>,
    content_type: &str,
) -> Result<String, DavError> {
    let mut req = Request::new("PUT");
    req.headers.push(("content-type", content_type.into()));
    if create {
        req.headers.push(("if-none-match", "*".into()));
    } else if let Some(e) = etag.filter(|e| !e.is_empty()) {
        req.headers.push(("if-match", e.into()));
    }
    req.body = Some(data.into());
    let r = request(c, url, req).await?;
    if r.status == 412 {
        return Err(fail(
            409,
            if create {
                "Something with that name already exists on the server."
            } else {
                "It was changed somewhere else in the meantime. Reload and try again."
            },
        ));
    }
    if r.status == 403 {
        return Err(fail(403, "The server does not allow changes here (a read-only calendar?)."));
    }
    if !r.ok() {
        return Err(fail(502, format!("The server refused the change ({}).", r.status)));
    }
    Ok(r.etag.unwrap_or_default())
}

pub async fn delete_object(c: &Creds, url: &str, etag: Option<&str>) -> Result<(), DavError> {
    let mut req = Request::new("DELETE");
    if let Some(e) = etag.filter(|e| !e.is_empty()) {
        req.headers.push(("if-match", e.into()));
    }
    let r = request(c, url, req).await?;
    if r.status == 412 {
        return Err(fail(409, "It was changed somewhere else in the meantime. Reload and try again."));
    }
    if r.status == 403 {
        return Err(fail(403, "The server does not allow changes here (a read-only calendar?)."));
    }
    if !r.ok() && r.status != 404 {
        return Err(fail(502, format!("The server refused to delete it ({}).", r.status)));
    }
    Ok(())
}

/// What the collection says of its own state: its sync-token (RFC 6578) or else its CTag (getctag, which Apple,
/// Nextcloud, Radicale and most others keep). Either changes whenever anything in the collection does, so the same
/// value as at the last sync means there is nothing to fetch. None when the server keeps neither (or won't say):
/// then the collection is listed as before.
pub async fn collection_state(c: &Creds, collection: &str) -> Result<Option<String>, DavError> {
    let r = request(c, collection, Request::xml("PROPFIND", "0", propfind("<d:sync-token/><cs:getctag/>"))).await?;
    if r.status != 207 {
        return Ok(None);
    }
    Ok(state_of(&r.body))
}

fn state_of(body: &str) -> Option<String> {
    let all = multistatus(body);
    let first = all.first()?;
    [("sync-token", "s:"), ("getctag", "c:")]
        .iter()
        .find_map(|(name, mark)| Some(first.text(name)).filter(|t| !t.is_empty()).map(|t| format!("{mark}{t}")))
}

/// Every object in a collection with its ETag: what changed since the last sync is what has another ETag.
pub async fn list_etags(c: &Creds, collection: &str, what: &str) -> Result<Vec<(String, String)>, DavError> {
    let mut req = Request::xml("PROPFIND", "1", propfind("<d:getetag/><d:resourcetype/>"));
    req.max_bytes = MAX_DATA;
    req.timeout = DATA_TIMEOUT;
    let r = request(c, collection, req).await?;
    if r.status != 207 {
        return Err(fail(502, format!("The {what} server answered {}.", r.status)));
    }
    let path = |u: &str| Url::parse(u).map(|u| u.path().trim_end_matches('/').to_string()).unwrap_or_default();
    let me = path(collection);
    Ok(multistatus(&r.body)
        .into_iter()
        .filter_map(|x| {
            let url = same_origin(&x.href, &r.url)?;
            let is_collection =
                x.prop("resourcetype").is_some_and(|p| p.children.iter().any(|c| c.name == "collection"));
            (!is_collection && path(&url) != me).then(|| (url, x.text("getetag")))
        })
        .collect())
}

fn href_list(urls: &[String]) -> String {
    urls.iter()
        .map(|u| {
            let p = Url::parse(u).map(|u| u.path().to_string()).unwrap_or_default();
            format!("<d:href>{}</d:href>", p.replace('&', "&amp;").replace('<', "&lt;"))
        })
        .collect()
}

/// The calendar objects at these addresses, in one request (RFC 4791 calendar-multiget).
pub async fn multiget(c: &Creds, calendar: &str, urls: &[String]) -> Result<Vec<DavObject>, DavError> {
    if urls.is_empty() {
        return Ok(Vec::new());
    }
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-multiget xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop>{}</c:calendar-multiget>"#,
        href_list(urls)
    );
    let mut req = Request::xml("REPORT", "1", body);
    req.max_bytes = MAX_DATA;
    let r = request(c, calendar, req).await?;
    if r.status != 207 {
        return Err(fail(502, format!("The calendar server answered {}.", r.status)));
    }
    Ok(objects(&r, "calendar-data"))
}

/// The contact cards at these addresses, in one request (RFC 6352 addressbook-multiget). None when the server doesn't
/// do multiget, so the caller can read the book in one go instead.
pub async fn addressbook_multiget(c: &Creds, book: &str, urls: &[String]) -> Result<Option<Vec<DavObject>>, DavError> {
    if urls.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><card:addressbook-multiget xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav"><d:prop><d:getetag/><card:address-data/></d:prop>{}</card:addressbook-multiget>"#,
        href_list(urls)
    );
    let mut req = Request::xml("REPORT", "1", body);
    req.max_bytes = MAX_DATA;
    req.timeout = DATA_TIMEOUT;
    let r = request(c, book, req).await?;
    if [400, 403, 405, 415, 501].contains(&r.status) {
        return Ok(None);
    }
    if r.status != 207 {
        return Err(fail(502, format!("The contacts server answered {}.", r.status)));
    }
    Ok(Some(objects(&r, "address-data")))
}

#[cfg(test)]
mod tests {
    /// A line folded inside "å" (C3 A5) reads as "å", in a calendar as sent and inside a multistatus answer.
    #[test]
    fn a_fold_inside_a_letter_is_joined_before_decoding() {
        let split = b"SUMMARY:\xc3\xa5\xc3\r\n \xa5\xc3\xa5\r\nLOCATION:\xc3\n\t\xa5\r\n";
        let text = super::text_of(split);
        assert_eq!(text, "SUMMARY:\u{e5}\u{e5}\u{e5}\r\nLOCATION:\u{e5}\r\n");
        let root =
            crate::ical::parse(&format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n{text}END:VEVENT\r\nEND:VCALENDAR\r\n"))
                .unwrap();
        assert_eq!(root.comps[0].text("summary"), "\u{e5}\u{e5}\u{e5}");
        // the CR written as an XML character reference, a 4-byte letter split after its first byte
        assert_eq!(
            super::text_of(b"<c:calendar-data>X:\xf0\x9f&#13;\n \x98\x80 a&#13;\n b</c:calendar-data>"),
            "<c:calendar-data>X:\u{1f600} a&#13;\n b</c:calendar-data>"
        );
        // other folds, and bytes that are not UTF-8 at all, are left as they were
        assert_eq!(super::text_of(b"A:b\r\n c"), "A:b\r\n c");
        assert_eq!(super::text_of(b"A:\xe5\r\n x"), "A:\u{fffd}\r\n x");
    }

    #[test]
    fn plain_http_is_only_for_the_local_network() {
        for ok in [
            "https://dav.example.com/",
            "dav.example.com",
            "http://localhost:5232/",
            "http://127.0.0.1/dav",
            "http://192.168.1.5:8080/",
            "http://nas.local/",
            "http://[::1]:5232/",
            "http://nas:5232/",
            "http://nas.home.arpa/",
            "http://100.101.102.103/",
            "http://169.254.7.7/",
            "http://[fd12:3456::7]/",
            "http://[fe80::1]/",
        ] {
            assert!(super::dav_url(ok).is_ok(), "{ok}");
        }
        for no in [
            "http://dav.example.com/",
            "HTTP://dav.example.com:8080/dav",
            "http://93.184.215.14/",
            "http://192.168.1.5.example.com/",
            "http://10.example.com/",
            "http://nas.example/",
            "http://100.128.0.1/",
            "http://172.32.0.1/",
            "http://1572395042/", // 93.184.215.34 as one number
            "http://[2606:2800:220:1::1]/",
            "http://lan.example.com/",
        ] {
            let e = super::dav_url(no).unwrap_err();
            assert!(e.status == 400 && e.message.starts_with("Use https://"), "{no}: {e}");
        }
    }

    /// Whatever address a request is for (one saved earlier, one a server named), nothing goes out over plain http.
    #[tokio::test]
    async fn no_request_goes_to_the_internet_over_plain_http() {
        let c = super::Creds { username: "me".into(), password: "pw".into() };
        // .invalid is never found: a request tried would say the server couldn't be reached
        let e = super::request(&c, "http://dav.example.invalid/x", super::Request::new("GET")).await.err().unwrap();
        assert_eq!((e.message.as_str(), e.unreachable), (super::SAVED_UNENCRYPTED, false));
        assert!(
            super::discover(&c, "http://dav.example.invalid/").await.unwrap_err().message.starts_with("Use https://")
        );
    }

    /// Addresses a server names in its answers are used only on its own origin, and a redirect elsewhere is not followed.
    #[tokio::test]
    async fn the_password_stays_at_the_server_it_was_entered_for() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn server(
            answer: impl Fn(&str) -> String + Send + 'static,
        ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
            let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = n.clone();
            tokio::spawn(async move {
                while let Ok((mut tcp, _)) = l.accept().await {
                    count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let mut buf = vec![0; 65536];
                    let got = tcp.read(&mut buf).await.unwrap_or(0);
                    let _ = tcp.write_all(answer(&String::from_utf8_lossy(&buf[..got])).as_bytes()).await;
                }
            });
            (base, n)
        }
        let (other, asked) =
            server(|_| "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()).await;
        let c = super::Creds { username: "me".into(), password: "pw".into() };
        // the principal and the homes of another server
        for (principal, home) in [
            (format!("{other}/me/"), "/h/".to_string()),
            ("/me/".into(), format!("{other}/h/")),
            ("/me/".into(), "http://dav.example.invalid/h/".into()),
        ] {
            let (base, _) = server(move |_| {
                let body = format!("<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:response><d:href>/</d:href><d:propstat><d:prop><d:current-user-principal><d:href>{principal}</d:href></d:current-user-principal><c:calendar-home-set><d:href>{home}</d:href></c:calendar-home-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>");
                format!("HTTP/1.1 207 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
            })
            .await;
            assert_eq!(super::discover(&c, &base).await.unwrap_err().status, 400);
        }
        // a redirect to another server, or to plain http on the internet
        for to in [format!("{other}/dav/"), "http://dav.example.invalid/dav/".into()] {
            let (base, _) = server(move |_| {
                format!("HTTP/1.1 301 X\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            })
            .await;
            assert_eq!(super::discover(&c, &base).await.unwrap_err().status, 400);
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn a_collection_state_is_its_sync_token_else_its_ctag() {
        let both = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:response><d:href>/cal/</d:href><d:propstat><d:prop><d:sync-token>http://x/sync/7</d:sync-token><cs:getctag>"abc"</cs:getctag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(super::state_of(both).as_deref(), Some("s:http://x/sync/7"));
        let ctag = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:response><d:href>/cal/</d:href><d:propstat><d:prop><cs:getctag>"abc"</cs:getctag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:sync-token/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(super::state_of(ctag).as_deref(), Some("c:\"abc\""));
        let none = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/cal/</d:href><d:propstat><d:prop><d:sync-token/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(super::state_of(none), None);
    }

    use super::*;

    #[test]
    fn dns_discovery_pieces() {
        // an email address or a domain is looked up; a server address is used as it is
        assert_eq!(bare_domain("Kim@Example.COM").as_deref(), Some("example.com"));
        assert_eq!(bare_domain(" example.com. ").as_deref(), Some("example.com"));
        assert_eq!(bare_domain("dav.example.com"), Some("dav.example.com".into()));
        for s in [
            "https://dav.example.com",
            "dav.example.com/dav/",
            "dav.example.com:8443",
            "localhost",
            "kim@",
            "10.0.0.1",
            "a..b",
            "-x.example.com",
            "ex ample.com",
        ] {
            assert_eq!(bare_domain(s), None, "{s}");
        }
        let r = |p, w, port, t: &str| (p, w, port, t.to_string());
        assert_eq!(pick_srv(&[]), None);
        // "." is "not offered here": never a server
        assert_eq!(pick_srv(&[r(0, 0, 0, ".")]), None);
        assert_eq!(pick_srv(&[r(0, 0, 443, "")]), None);
        // lowest priority first, then the weighted draw (here: the top of the range, then the bottom)
        let recs = [r(10, 0, 443, "b.example.com."), r(5, 1, 443, "c.example.com."), r(5, 9, 8443, "A.Example.com.")];
        assert_eq!(pick_srv_with(&recs, |n| n), Some(("a.example.com".into(), 8443)));
        assert_eq!(pick_srv_with(&recs, |_| 0), Some(("c.example.com".into(), 443)));
        assert!((0..50).all(|_| pick_srv(&recs).is_some_and(|(h, _)| h != "b.example.com")));
        let names = |o: Vec<&(u16, u16, u16, &'static str)>| o.into_iter().map(|x| x.3).collect::<Vec<_>>();
        let w = [(1, 30, 1, "a"), (1, 0, 1, "zero"), (1, 10, 1, "b")];
        assert_eq!(names(srv_order(&w, |_| 0)), ["zero", "a", "b"]);
        assert_eq!(names(srv_order(&w, |n| n)), ["b", "a", "zero"]);
        let heavy = (0..4000)
            .filter(|_| srv_order(&[(0, 1, 1, "light"), (0, 3, 1, "heavy")], random_upto)[0].3 == "heavy")
            .count();
        assert!((2700..3300).contains(&heavy), "{heavy}");
        assert_eq!(pick_srv(&[r(0, 0, 443, "192.0.2.1.")]), None);
        assert_eq!(txt_path(&["path=/dav/".into()]), "/dav/");
        assert_eq!(txt_path(&["v=other".into(), " path=/caldav/u ".into()]), "/caldav/u");
        assert_eq!(txt_path(&[]), "/");
        assert_eq!(txt_path(&["path=dav".into()]), "/");
        assert_eq!(txt_path(&["path=/a b".into()]), "/");
        // only https, and only inside the user's domain unless they enter the server themselves
        assert_eq!(
            srv_address("example.com", "dav.example.com", 443, "/dav/").unwrap(),
            "https://dav.example.com/dav/"
        );
        assert_eq!(srv_address("example.com", "example.com", 8443, "/").unwrap(), "https://example.com:8443/");
        let e = srv_address("example.com", "dav.example.com.other.example", 443, "/").unwrap_err();
        assert_eq!(
            e.message,
            "The DNS records of example.com send calendar and contacts requests to dav.example.com.other.example. To use that server, enter https://dav.example.com.other.example/ as the server address."
        );
        assert!(srv_address("example.com", "notexample.com", 443, "/").is_err());
    }

    #[test]
    fn server_text_with_a_letter_across_byte_7_is_no_panic() {
        // "#00000é" has é across byte 7
        assert_eq!(color_of("#00000\u{e9}"), "");
        assert_eq!(color_of("#A0B0C0FF"), "#a0b0c0");
        let ms = |prop: &str| {
            format!(
                r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/p/</d:href><d:propstat><d:prop>{prop}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#
            )
        };
        assert!(
            user_addresses(&ms(
                "<c:calendar-user-address-set><d:href>mailtoéx@y</d:href></c:calendar-user-address-set>"
            ))
            .is_empty()
        );
        let answer = r#"<C:schedule-response xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><C:response><C:recipient><D:href>mailtoéx@y</D:href></C:recipient><C:request-status>2.0</C:request-status></C:response></C:schedule-response>"#;
        assert_eq!(schedule_response(answer)[0].recipient, "mailto\u{e9}x@y");
    }

    /// A server that answers each request with `answer(request)` and sends what it was asked over the channel.
    async fn answering(
        answer: impl Fn(&str) -> String + Send + 'static,
    ) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut t, _)) = l.accept().await {
                let mut buf = vec![0; 8192];
                let n = t.read(&mut buf).await.unwrap_or(0);
                let asked = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = t.write_all(answer(&asked).as_bytes()).await;
                let _ = tx.send(asked);
            }
        });
        (port, rx)
    }

    #[tokio::test]
    async fn a_redirect_to_another_port_does_not_take_the_password_along() {
        const DONE: &str = "HTTP/1.1 207 Multi-Status\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        let moved = |to: &str| {
            format!("HTTP/1.1 301 Moved\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        };
        let (other, mut other_seen) = answering(|_| DONE.into()).await;
        let elsewhere = moved(&format!("http://127.0.0.1:{other}/dav/"));
        let (port, _) = answering(move |_| elsewhere.clone()).await;
        let c = Creds { username: "me".into(), password: "secret".into() };
        let mut req = Request::new("PROPFIND");
        req.follow = true;
        let e = request(&c, &format!("http://127.0.0.1:{port}/.well-known/caldav"), req).await.err().expect("refused");
        assert_eq!(e.status, 400);
        assert_eq!(
            e.message,
            format!(
                "127.0.0.1:{port} sends calendar and contacts requests to http://127.0.0.1:{other}. To use that server, enter http://127.0.0.1:{other}/dav/ as the server address."
            )
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(other_seen.try_recv().is_err(), "the other port was asked");
        // on the same origin the redirect is followed, password and all
        let (port, mut seen) =
            answering(move |asked| if asked.contains("/.well-known/") { moved("/dav/") } else { DONE.into() }).await;
        let mut req = Request::new("PROPFIND");
        req.follow = true;
        let r = request(&c, &format!("http://127.0.0.1:{port}/.well-known/caldav"), req).await.unwrap();
        assert_eq!((r.status, r.url), (207, format!("http://127.0.0.1:{port}/dav/")));
        seen.recv().await.unwrap();
        assert!(seen.recv().await.unwrap().to_ascii_lowercase().contains("authorization: basic"));
    }

    #[test]
    fn a_redirect_elsewhere_names_the_address_to_enter() {
        let u = |s: &str| Url::parse(s).unwrap();
        let e = redirected_elsewhere(
            &u("https://example.com/.well-known/caldav"),
            &u("https://u:p@dav.provider.example/dav/principals/?x=1#f"),
        );
        assert_eq!(
            e.message,
            "example.com sends calendar and contacts requests to dav.provider.example. To use that server, enter https://dav.provider.example/dav/principals/ as the server address."
        );
        let e =
            redirected_elsewhere(&u("https://example.com/.well-known/carddav"), &u("https://example.com:8443/dav/"));
        assert_eq!(
            e.message,
            "example.com sends calendar and contacts requests to https://example.com:8443. To use that server, enter https://example.com:8443/dav/ as the server address."
        );
    }

    /// Discovery stops at a /.well-known/ redirect to another server: the password goes no further, and the answer
    /// names the address, for the user to choose.
    #[tokio::test]
    async fn discovery_asks_before_another_server() {
        const DONE: &str = "HTTP/1.1 207 Multi-Status\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        let (other, mut other_seen) = answering(|_| DONE.into()).await;
        let moved = format!(
            "HTTP/1.1 301 Moved\r\nlocation: http://localhost:{other}/dav/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        );
        let (port, _) = answering(move |asked| {
            if asked.contains("/.well-known/") {
                moved.clone()
            } else {
                "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            }
        })
        .await;
        let c = Creds { username: "me".into(), password: "secret".into() };
        let e = discover(&c, &format!("http://127.0.0.1:{port}")).await.expect_err("asks");
        assert_eq!(e.status, 400);
        assert!(
            e.message.ends_with(&format!("enter http://localhost:{other}/dav/ as the server address.")),
            "{}",
            e.message
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(other_seen.try_recv().is_err(), "the other server was asked");
    }

    #[test]
    fn answers() {
        let body = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/cal/u/work/</d:href>
          <d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Jobb</d:displayname>
          <c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
          <c:calendar-data>BEGIN:VCALENDAR&#13;
END:VCALENDAR</c:calendar-data></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
          <d:propstat><d:prop><d:getetag/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>"#;
        let ms = multistatus(body);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].text("displayname"), "Jobb");
        assert_eq!(
            ms[0].prop("resourcetype").unwrap().children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["collection", "calendar"]
        );
        assert_eq!(ms[0].prop("supported-calendar-component-set").unwrap().children[0].attr_name, "VEVENT");
        assert_eq!(ms[0].text("calendar-data"), "BEGIN:VCALENDAR\r\nEND:VCALENDAR");
        assert!(ms[0].prop("getetag").is_none());
        assert_eq!(same_origin("/x/", "https://a.test/dav/").as_deref(), Some("https://a.test/x/"));
        assert_eq!(same_origin("https://b.test/x/", "https://a.test/dav/"), None);
        assert_eq!(dav_url("dav.example.com/x").unwrap(), "https://dav.example.com/x");
        assert_eq!(dav_url("ftp://x").unwrap_err().status, 400);
        assert_eq!(decode_component("Min%20kalender"), "Min kalender");
    }

    #[test]
    fn a_book_someone_else_owns_is_marked_shared() {
        // as Nextcloud (Sabre) lists an address book home: your own book, one Bo shared with you (writable), the
        // server's book of everyone's profiles, and a book of a server that names no owner
        let book = |href: &str, owner: Option<&str>, me: Option<&str>| {
            format!(
                r#"<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>
                <d:current-user-privilege-set><d:privilege><d:read/></d:privilege><d:privilege><d:write/></d:privilege></d:current-user-privilege-set>{}{}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"#,
                owner.map(|o| format!("<d:owner><d:href>{o}</d:href></d:owner>")).unwrap_or_default(),
                me.map(|m| format!("<d:current-user-principal><d:href>{m}</d:href></d:current-user-principal>"))
                    .unwrap_or_default(),
            )
        };
        let me = Some("/remote.php/dav/principals/users/ann/");
        let body = format!(
            r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav">{}{}{}{}</d:multistatus>"#,
            book("/remote.php/dav/addressbooks/users/ann/contacts/", Some("/remote.php/dav/principals/users/ann"), me),
            book(
                "/remote.php/dav/addressbooks/users/ann/team_shared_by_bo/",
                Some("/remote.php/dav/principals/users/bo/"),
                me
            ),
            book(
                "/remote.php/dav/addressbooks/users/ann/z-server-generated--system/",
                Some("https://cloud.test/remote.php/dav/principals/system/system/"),
                me
            ),
            book("/remote.php/dav/addressbooks/users/ann/other/", None, me),
        );
        let found = collections_in(&body, "https://cloud.test/remote.php/dav/addressbooks/users/ann/", "addressbook");
        let shared: Vec<(&str, bool)> = found.iter().map(|c| (c.name.as_str(), c.shared)).collect();
        assert_eq!(
            shared,
            [("contacts", false), ("team_shared_by_bo", true), ("z-server-generated--system", true), ("other", false)]
        );
        assert!(found.iter().all(|c| !c.read_only));
    }

    #[test]
    fn scheduling_answers() {
        // Nextcloud (Sabre) and a server without RFC 6638
        assert!(auto_schedules(
            "1, 3, extended-mkcol, access-control, calendarserver-principal-property-search, calendar-access, calendar-proxy, calendar-auto-schedule, calendar-availability"
        ));
        assert!(!auto_schedules("1, 2, 3, calendar-access, addressbook, extended-mkcol"));
        let body = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/remote.php/dav/principals/users/ann/</d:href>
          <d:propstat><d:prop><c:calendar-user-address-set><d:href>mailto:ann@example.org</d:href><d:href>/remote.php/dav/principals/users/ann/</d:href>
          <d:href>MAILTO:Ann@Example.org</d:href></c:calendar-user-address-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(user_addresses(body), ["ann@example.org"]);
    }

    #[test]
    fn free_busy_answers() {
        // as Nextcloud (Sabre) answers a VFREEBUSY REQUEST: one known person, one it doesn't know
        let body = "<?xml version=\"1.0\"?>\n<cal:schedule-response xmlns:d=\"DAV:\" xmlns:cal=\"urn:ietf:params:xml:ns:caldav\"><cal:response><cal:recipient><d:href>mailto:bo%40example.org</d:href></cal:recipient>\
            <cal:request-status>2.0;Success</cal:request-status><cal:calendar-data>BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\nFREEBUSY:20261214T090000Z/20261214T100000Z\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n</cal:calendar-data></cal:response>\
            <cal:response><cal:recipient><d:href>mailto:nobody@example.org</d:href></cal:recipient><cal:request-status>3.7;Could not find principal</cal:request-status></cal:response></cal:schedule-response>";
        let a = schedule_response(body);
        assert_eq!(a.len(), 2);
        assert_eq!((a[0].recipient.as_str(), a[0].status.as_str()), ("bo@example.org", "2.0;Success"));
        assert!(a[0].data.contains("FREEBUSY:20261214T090000Z/20261214T100000Z"));
        assert_eq!((a[1].recipient.as_str(), a[1].data.as_str()), ("nobody@example.org", ""));
    }

    /// A DNS answer as hickory hands it over: SRV records as (priority, weight, port, target), each TXT record as one
    /// string with its parts joined, and anything else in the answer (a CNAME on the way) left out.
    #[test]
    fn records_from_a_dns_answer() {
        use hickory_resolver::lookup::Lookup;
        use hickory_resolver::proto::op::Query;
        use hickory_resolver::proto::rr::rdata::{CNAME, SRV, TXT};
        use hickory_resolver::proto::rr::{Name, RData, Record, RecordType};
        let name = |n: &str| Name::from_ascii(n).unwrap();
        let owner = name("_caldavs._tcp.example.com.");
        let rec = |d: RData| Record::from_rdata(owner.clone(), 300, d);
        let cname = || rec(RData::CNAME(CNAME(name("elsewhere.example.com."))));
        let srv = Lookup::new_with_max_ttl(
            Query::query(owner.clone(), RecordType::SRV),
            [cname(), rec(RData::SRV(SRV::new(0, 1, 443, name("cloud.example.com."))))],
        );
        let recs = super::srv_answers(&srv);
        assert_eq!(recs, vec![(0, 1, 443, "cloud.example.com.".to_string())]);
        assert_eq!(super::pick_srv(&recs), Some(("cloud.example.com".to_string(), 443)));

        let txt = Lookup::new_with_max_ttl(
            Query::query(owner.clone(), RecordType::TXT),
            [cname(), rec(RData::TXT(TXT::try_new([&b"path=/remote.php"[..], b"/dav/"].into_iter()).unwrap()))],
        );
        let strings = super::txt_strings(&txt);
        assert_eq!(strings, vec!["path=/remote.php/dav/".to_string()]);
        assert_eq!(super::txt_path(&strings), "/remote.php/dav/");
    }
}

/// Against the test stack's Radicale (127.0.0.1:15232, testing/): its own /.well-known/ redirect (same server) is
/// followed; a /.well-known/ address elsewhere that sends requests to it is not, until its address is entered. Run with
/// `cargo test -p brevduva-dav --lib live -- --ignored --nocapture`.
#[cfg(test)]
mod live {
    use super::*;

    #[tokio::test]
    #[ignore = "needs the test stack (testing/)"]
    async fn well_known_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let c = Creds { username: "dav1".into(), password: "test".into() };
        let found = discover(&c, "http://127.0.0.1:15232").await.unwrap();
        assert!(found.calendar_home.starts_with("http://127.0.0.1:15232/"), "{found:?}");
        // a server whose /.well-known/ sends requests on to Radicale under another name (localhost)
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut t, _)) = l.accept().await {
                let mut buf = vec![0; 8192];
                let n = t.read(&mut buf).await.unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let answer = "HTTP/1.1 301 Moved\r\nlocation: http://localhost:15232/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = t.write_all(answer.as_bytes()).await;
            }
        });
        let e = discover(&c, &format!("http://127.0.0.1:{port}/.well-known/caldav")).await.expect_err("asks first");
        println!("{}", e.message);
        let to = e.message.split("enter ").nth(1).and_then(|r| r.split(' ').next()).unwrap().to_string();
        assert_eq!(to, "http://localhost:15232/");
        // the user said yes: the address offered works
        let found = discover(&c, &to).await.unwrap();
        assert!(found.calendar_home.starts_with("http://localhost:15232/"), "{found:?}");
        while let Ok(asked) = rx.try_recv() {
            assert!(asked.starts_with("PROPFIND /.well-known/caldav "), "{asked}");
        }
    }
}
