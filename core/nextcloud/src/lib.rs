//! Nextcloud: connecting with Login Flow v2 (an app password), attaching from and saving to Files, Teams, and Talk
//! links.
//!
//! The address the user enters, checked to be a Nextcloud (here); the connection and its requests (`link`), Files over
//! WebDAV (`files`), Nextcloud's OCS API and Talk (`ocs`), and the iCalendar and vCard text written to it (`text`).
//!
//! Part of brevduva-core: no HTTP, Tauri or UI types here (`scripts/check-core.sh`).

pub mod files;
pub mod link;
pub mod ocs;
pub mod text;

use std::time::Duration;

/// The address isn't usable, in words for the user.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct BadAddress(pub String);

fn bad(s: impl Into<String>) -> BadAddress {
    BadAddress(s.into())
}

/// A host on this machine or the local network, where plain http is accepted (a Nextcloud at home, a test instance).
fn local_host(h: &str) -> bool {
    let h = h.to_ascii_lowercase();
    let octets: Vec<u8> = h.split('.').filter_map(|p| p.parse().ok()).collect();
    let ip4 = octets.len() == 4 && h.split('.').count() == 4;
    h == "localhost"
        || h == "[::1]"
        || (ip4
            && (octets[0] == 127
                || octets[0] == 10
                || (octets[0] == 192 && octets[1] == 168)
                || (octets[0] == 172 && (16..=31).contains(&octets[1]))))
        || h.ends_with(".local")
        || h.ends_with(".lan")
        || h.ends_with(".home.arpa")
}

/// The address the user typed, as the base address of their Nextcloud: https:// added when left out, and anything after
/// the Nextcloud itself (a page they copied, such as /index.php/apps/files) taken off. Plain http only on the local
/// network. (NCMail's `nextcloudAddress`.)
pub fn address(input: &str) -> Result<String, BadAddress> {
    let mut s = input.trim().to_string();
    let has_scheme = s.find("://").is_some_and(|i| {
        let scheme = &s[..i];
        !scheme.is_empty()
            && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if !has_scheme {
        s = format!("https://{s}");
    }
    let u = url::Url::parse(&s).map_err(|_| {
        bad("That is not a web address. Enter your Nextcloud's address, for example https://cloud.example.com")
    })?;
    if u.scheme() != "https" && u.scheme() != "http" {
        return Err(bad("Enter an https:// address."));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(bad(
            "Leave your user name and password out of the address: you sign in to Nextcloud in the next step.",
        ));
    }
    let host = u.host_str().unwrap_or_default();
    if u.scheme() == "http" && !local_host(host) {
        return Err(bad(
            "Use https:// for a Nextcloud on the internet: over plain http your password would travel unencrypted.",
        ));
    }
    let mut path = u.path().to_string();
    let lower = path.to_ascii_lowercase();
    for part in ["/index.php", "/apps", "/login", "/settings", "/remote.php", "/ocs", "/status.php"] {
        if let Some(i) = lower.find(part)
            && (lower.len() == i + part.len() || lower[i + part.len()..].starts_with('/'))
        {
            path.truncate(i);
            break;
        }
    }
    let path = path.trim_end_matches('/');
    let authority = match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    Ok(format!("{}://{authority}{path}", u.scheme()))
}

/// Checks that the address answers like a Nextcloud (its status.php); returns its product name.
pub async fn probe(base: &str) -> Result<String, BadAddress> {
    brevduva_dav::use_ring();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| bad(format!("Could not reach {base} ({e}).")))?;
    let r = client
        .get(format!("{base}/status.php"))
        .send()
        .await
        .map_err(|e| bad(format!("Could not reach {base} ({}).", reason(&e))))?;
    if r.status().is_redirection() {
        let to = r.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("");
        let to = to.find("/status.php").map_or(to, |i| &to[..i]);
        let shown = if to.is_empty() { String::new() } else { format!(" ({to})") };
        return Err(bad(format!("{base} sends visitors on to another address{shown}. Enter that one instead.")));
    }
    let ok = r.status().is_success();
    let j: Option<serde_json::Value> = r.json().await.ok();
    let Some(j) = j.filter(|j| ok && j.get("installed").is_some_and(|v| v.is_boolean())) else {
        return Err(bad(format!("{base} does not answer like a Nextcloud. Check the address.")));
    };
    if j["installed"] == false {
        return Err(bad("That Nextcloud is not set up yet."));
    }
    if j.get("maintenance").is_some_and(|v| v == true) {
        return Err(bad("That Nextcloud is in maintenance mode. Try again later."));
    }
    Ok(j.get("productname").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("Nextcloud").to_string())
}

fn reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "it did not answer in time".into();
    }
    let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    let mut last = e.to_string();
    while let Some(s) = src {
        last = s.to_string();
        src = s.source();
    }
    last
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn addresses_as_the_user_types_them() {
        assert_eq!(address("cloud.example.com").unwrap(), "https://cloud.example.com");
        assert_eq!(address("https://cloud.example.com/index.php/apps/files/").unwrap(), "https://cloud.example.com");
        assert_eq!(address("https://example.com/nextcloud/apps/mail").unwrap(), "https://example.com/nextcloud");
        assert_eq!(address("http://192.168.1.5:8080").unwrap(), "http://192.168.1.5:8080");
        assert!(address("http://cloud.example.com").is_err());
        assert!(address("https://me:pw@cloud.example.com").is_err());
        assert!(address("ftp://cloud.example.com").is_err());
    }
}
