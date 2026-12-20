//! Sharing a calendar, as Nextcloud (and ownCloud's sabre/dav sharing plugin) offers it: with people and groups of the
//! same server (`{http://owncloud.org/ns}share`), and as a public read-only link (calendarserver's publish-calendar).
//! What a calendar allows is in its `{http://calendarserver.org/ns/}allowed-sharing-modes`; a server without these
//! answers none of it, and nothing here is offered there.

use crate::client::{Creds, DavError, Request, Response, fail, multistatus, request, same_origin};

const XML: &str = "application/xml; charset=utf-8";

/// Someone a calendar is shared with.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Sharee {
    /// `principal:principals/users/bob` (or `…/groups/…`, `…/circles/…`)
    pub href: String,
    pub name: String,
    /// may change events (else only read them)
    pub write: bool,
}

/// How a calendar is shared now.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sharing {
    pub can_share: bool,
    pub can_publish: bool,
    pub sharees: Vec<Sharee>,
    /// the published calendar's address (an .ics feed), while it is published
    pub public_url: Option<String>,
}

/// Someone to share with, found by name or address.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Principal {
    pub href: String,
    pub name: String,
    pub email: String,
    /// a group (else a person)
    pub group: bool,
}

/// What a calendar's allowed-sharing-modes say: (can be shared, can be published).
pub fn sharing_modes(children: &[String]) -> (bool, bool) {
    (children.iter().any(|c| c == "can-be-shared"), children.iter().any(|c| c == "can-be-published"))
}

/// The sharees in a PROPFIND answer's `invite` property (its `user` elements), and the publish-url.
pub fn sharing_of(body: &str, base: &str) -> Sharing {
    let mut out = Sharing::default();
    // a published calendar's invite also lists its owner (Nextcloud keeps the public link as a share of the owner's):
    // not someone it's shared with
    let owner = owner_of(base);
    let Ok(doc) = roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() },
    ) else {
        return out;
    };
    let named = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name;
    let text = |n: roxmltree::Node| {
        n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<String>().trim().to_string()
    };
    // only what came back with 200
    for ps in doc.descendants().filter(|n| named(n, "propstat")) {
        if !ps.children().find(|n| named(n, "status")).map(text).unwrap_or_default().contains(" 200") {
            continue;
        }
        for p in ps.descendants().filter(|n| n.is_element()) {
            match p.tag_name().name() {
                "allowed-sharing-modes" => {
                    let kids: Vec<String> =
                        p.children().filter(|n| n.is_element()).map(|n| n.tag_name().name().to_string()).collect();
                    (out.can_share, out.can_publish) = sharing_modes(&kids);
                }
                "publish-url" => {
                    let href = p.children().find(|n| named(n, "href")).map(text).unwrap_or_else(|| text(p));
                    out.public_url = same_origin(&href, base);
                }
                "invite" => {
                    for u in p.children().filter(|n| named(n, "user")) {
                        let href = u.children().find(|n| named(n, "href")).map(text).unwrap_or_default();
                        if !href.starts_with("principal:") || owner.as_deref() == Some(href.as_str()) {
                            continue;
                        }
                        let name = u
                            .children()
                            .find(|n| named(n, "common-name"))
                            .map(text)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| short_name(&href));
                        let write = u
                            .children()
                            .find(|n| named(n, "access"))
                            .is_some_and(|a| a.children().any(|n| named(&n, "read-write")));
                        out.sharees.push(Sharee { href, name, write });
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The owner of the calendar at `url` (…/calendars/{user}/{calendar}/) as an invite names them:
/// "principal:principals/users/{user}".
fn owner_of(url: &str) -> Option<String> {
    let path = url::Url::parse(url).ok()?.path().to_string();
    let (_, rest) = path.rsplit_once("/calendars/")?;
    let user = rest.split('/').next().filter(|u| !u.is_empty())?;
    Some(format!("principal:principals/users/{}", crate::client::decode_component(user)))
}

/// "principal:principals/users/bob" -> "bob".
fn short_name(href: &str) -> String {
    href.trim_end_matches('/').rsplit('/').next().map(crate::client::decode_component).unwrap_or_default()
}

/// How a calendar is shared now (a PROPFIND of the calendar itself).
pub async fn sharing(c: &Creds, calendar: &str) -> Result<Sharing, DavError> {
    let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:o="http://owncloud.org/ns" xmlns:cs="http://calendarserver.org/ns/"><d:prop><o:invite/><cs:publish-url/><cs:allowed-sharing-modes/></d:prop></d:propfind>"#;
    let r = xml(c, calendar, "PROPFIND", Some("0"), body.into()).await?;
    if r.status != 207 {
        return Err(fail(
            502,
            format!("The calendar server answered {} when asked how the calendar is shared.", r.status),
        ));
    }
    Ok(sharing_of(&r.body, &r.url))
}

/// A `principal:principals/(users|groups|circles)/…` address, as the server takes it.
pub fn valid_sharee(href: &str) -> bool {
    let Some(path) = href.strip_prefix("principal:principals/") else { return false };
    let Some((kind, id)) = path.split_once('/') else { return false };
    ["users", "groups", "circles"].contains(&kind)
        && !id.is_empty()
        && !id.contains('/')
        && !id.contains(['<', '>', '&', '"'])
}

/// Shares a calendar with someone (`write`: may change it), or stops sharing it with them.
pub async fn share(c: &Creds, calendar: &str, href: &str, write: bool, remove: bool) -> Result<(), DavError> {
    if !valid_sharee(href) {
        return Err(fail(400, "Choose someone to share with."));
    }
    let what = if remove {
        format!("<o:remove><d:href>{href}</d:href></o:remove>")
    } else {
        format!("<o:set><d:href>{href}</d:href>{}</o:set>", if write { "<o:read-write/>" } else { "" })
    };
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><o:share xmlns:d="DAV:" xmlns:o="http://owncloud.org/ns">{what}</o:share>"#
    );
    let r = xml(c, calendar, "POST", None, body).await?;
    answered(&r, "share the calendar")
}

/// Publishes a calendar as a public link, or takes the link away.
pub async fn publish(c: &Creds, calendar: &str, on: bool) -> Result<(), DavError> {
    let el = if on { "publish-calendar" } else { "unpublish-calendar" };
    let body = format!(r#"<?xml version="1.0" encoding="utf-8"?><cs:{el} xmlns:cs="http://calendarserver.org/ns/"/>"#);
    let r = xml(c, calendar, "POST", None, body).await?;
    answered(&r, if on { "publish the calendar" } else { "stop publishing the calendar" })
}

/// The DAV root above a calendar (Nextcloud's /remote.php/dav/), where principals are searched.
pub fn dav_root(calendar: &str) -> Option<String> {
    calendar.find("/calendars/").map(|i| calendar[..=i].to_string())
}

/// People and groups whose name or address has `term` in it (a principal-property-search, as Nextcloud's Calendar app
/// does). Rooms and resources are left out.
pub async fn find_principals(c: &Creds, calendar: &str, term: &str) -> Result<Vec<Principal>, DavError> {
    let root = dav_root(calendar).ok_or_else(|| fail(400, "This calendar server can't look people up."))?;
    let term = term.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><d:principal-property-search xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:c="urn:ietf:params:xml:ns:caldav" test="anyof"><d:property-search><d:prop><d:displayname/></d:prop><d:match>{term}</d:match></d:property-search><d:property-search><d:prop><s:email-address/></d:prop><d:match>{term}</d:match></d:property-search><d:prop><d:displayname/><s:email-address/><c:calendar-user-type/></d:prop><d:apply-to-principal-collection-set/></d:principal-property-search>"#
    );
    let r = xml(c, &root, "REPORT", Some("0"), body).await?;
    if r.status != 207 {
        return Err(fail(502, format!("The calendar server answered {} when looking people up.", r.status)));
    }
    Ok(principals_in(&r.body, &r.url))
}

/// The people and groups of a principal search's answer (`base`: the DAV root that answered).
pub fn principals_in(body: &str, base: &str) -> Vec<Principal> {
    let root_path = url::Url::parse(base).map(|u| u.path().to_string()).unwrap_or_default();
    let mut out = Vec::new();
    for x in multistatus(body) {
        let kind = x.prop("calendar-user-type").map(|p| p.text.to_uppercase()).unwrap_or_default();
        let group = match kind.as_str() {
            "GROUP" => true,
            "INDIVIDUAL" | "" => false,
            _ => continue, // rooms, resources
        };
        // the principal's path under the DAV root, decoded, without the trailing slash
        let path = url::Url::parse(&x.href).map(|u| u.path().to_string()).unwrap_or_else(|_| x.href.clone());
        let Some(rel) = path.strip_prefix(&root_path) else { continue };
        let href = format!("principal:{}", crate::client::decode_component(rel.trim_end_matches('/')));
        if !valid_sharee(&href)
            || (group != href.starts_with("principal:principals/groups/")
                && !href.starts_with("principal:principals/circles/"))
        {
            continue;
        }
        let email = x.prop("email-address").map(|p| p.text.clone()).unwrap_or_default();
        let name = x
            .prop("displayname")
            .map(|p| p.text.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| short_name(&href));
        out.push(Principal { href, name, email, group });
    }
    out.truncate(20);
    out
}

async fn xml(c: &Creds, url: &str, method: &str, depth: Option<&str>, body: String) -> Result<Response, DavError> {
    let mut r = Request::new(method);
    r.headers.push(("content-type", XML.into()));
    if let Some(d) = depth {
        r.headers.push(("depth", d.into()));
    }
    r.body = Some(body);
    request(c, url, r).await
}

fn answered(r: &Response, doing: &str) -> Result<(), DavError> {
    match r.status {
        200..=299 => Ok(()),
        401 | 403 => Err(fail(403, "Only the calendar's owner can share or publish it.")),
        s => Err(fail(502, format!("The calendar server answered {s} when asked to {doing}."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns" xmlns:cs="http://calendarserver.org/ns/">
 <d:response><d:href>/remote.php/dav/calendars/me/work/</d:href>
  <d:propstat><d:prop>
   <oc:invite>
    <oc:user><d:href>principal:principals/users/bob</d:href><oc:common-name>Bob Berg</oc:common-name><oc:invite-accepted/><oc:access><oc:read-write/></oc:access></oc:user>
    <oc:user><d:href>principal:principals/groups/staff</d:href><oc:invite-accepted/><oc:access><oc:read/></oc:access></oc:user>
    <oc:user><d:href>principal:principals/users/me</d:href><oc:common-name>Me Myself</oc:common-name><oc:invite-accepted/><oc:access><oc:read-write/></oc:access></oc:user>
   </oc:invite>
   <cs:publish-url><d:href>https://cloud.example.com/remote.php/dav/public-calendars/AbCdEf</d:href></cs:publish-url>
   <cs:allowed-sharing-modes><cs:can-be-shared/><cs:can-be-published/></cs:allowed-sharing-modes>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
</d:multistatus>"#;

    #[test]
    fn reads_how_a_calendar_is_shared() {
        let s = sharing_of(ANSWER, "https://cloud.example.com/remote.php/dav/calendars/me/work/");
        assert!(s.can_share && s.can_publish);
        assert_eq!(s.public_url.as_deref(), Some("https://cloud.example.com/remote.php/dav/public-calendars/AbCdEf"));
        assert_eq!(
            s.sharees,
            vec![
                Sharee { href: "principal:principals/users/bob".into(), name: "Bob Berg".into(), write: true },
                Sharee { href: "principal:principals/groups/staff".into(), name: "staff".into(), write: false },
            ]
        );
        // the owner, listed by Nextcloud once the calendar is published, is not among the people it's shared with;
        // the same user on another calendar's list is
        let theirs = sharing_of(ANSWER, "https://cloud.example.com/remote.php/dav/calendars/bob/home/");
        assert!(theirs.sharees.iter().any(|s| s.href == "principal:principals/users/me"));
        assert_eq!(
            owner_of("https://c.example/remote.php/dav/calendars/anna%40example.com/work/").as_deref(),
            Some("principal:principals/users/anna@example.com")
        );
        // a server without sharing: nothing offered
        let none = sharing_of(
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/c/</d:href><d:propstat><d:prop/><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>"#,
            "https://x.example/c/",
        );
        assert_eq!(none, Sharing::default());
        // another server's address is not taken as the public link
        let other = ANSWER.replace("https://cloud.example.com/remote", "https://evil.example/remote");
        assert_eq!(sharing_of(&other, "https://cloud.example.com/remote.php/dav/calendars/me/work/").public_url, None);
    }

    #[test]
    fn only_principals_are_shared_with() {
        assert!(valid_sharee("principal:principals/users/bob"));
        assert!(valid_sharee("principal:principals/groups/staff"));
        assert!(!valid_sharee("principal:principals/users/"));
        assert!(!valid_sharee("mailto:bob@example.com"));
        assert!(!valid_sharee("principal:principals/users/bob</d:href><o:read-write/>"));
        assert!(!valid_sharee("principal:principals/system/x"));
        assert_eq!(
            dav_root("https://c.example/remote.php/dav/calendars/me/work/").as_deref(),
            Some("https://c.example/remote.php/dav/")
        );
        assert_eq!(dav_root("https://c.example/cal/me/"), None);
    }

    #[test]
    fn finds_people_and_groups_not_rooms() {
        let body = r#"<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:c="urn:ietf:params:xml:ns:caldav">
 <d:response><d:href>/remote.php/dav/principals/users/bob/</d:href><d:propstat><d:prop><d:displayname>Bob Berg</d:displayname><s:email-address>bob@example.com</s:email-address><c:calendar-user-type>INDIVIDUAL</c:calendar-user-type></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
 <d:response><d:href>/remote.php/dav/principals/groups/Sales%20team/</d:href><d:propstat><d:prop><d:displayname>Sales team</d:displayname><c:calendar-user-type>GROUP</c:calendar-user-type></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
 <d:response><d:href>/remote.php/dav/principals/calendar-rooms/room1/</d:href><d:propstat><d:prop><d:displayname>Room 1</d:displayname><c:calendar-user-type>ROOM</c:calendar-user-type></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let p = principals_in(body, "https://c.example/remote.php/dav/");
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[0].href.as_str(), p[0].email.as_str(), p[0].group),
            ("principal:principals/users/bob", "bob@example.com", false)
        );
        assert_eq!((p[1].href.as_str(), p[1].group), ("principal:principals/groups/Sales team", true));
    }
}
