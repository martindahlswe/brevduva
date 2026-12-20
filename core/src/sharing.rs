//! Sharing your calendars, where the calendar server offers it (Nextcloud does): with people and groups on the same
//! server, as a public link, and the booking pages of Nextcloud's Calendar app. What a calendar allows is read from
//! the server when calendars are listed (`dav_collections.sharing`); nothing is offered where it says nothing.

use serde_json::{Value, json};

use crate::contacts::{Col, dav_refused, refuse};
use crate::dav::sharing;
use crate::nextcloud::link::{Ask, fetch};
use crate::store::rusqlite::params;
use crate::{Core, Error, Refusal};

/// The pages a published Nextcloud calendar has besides its feed: (page, embed), from its public-calendars address.
pub fn public_pages(feed: &str) -> Option<(String, String)> {
    let (base, token) = feed.trim_end_matches('/').split_once("/remote.php/dav/public-calendars/")?;
    if token.is_empty() || token.contains('/') {
        return None;
    }
    Some((format!("{base}/index.php/apps/calendar/p/{token}"), format!("{base}/index.php/apps/calendar/embed/{token}")))
}

/// The booking pages in an answer of the Calendar app's appointment_configs (None: not the Calendar app's answer).
pub fn booking_pages(base: &str, body: &[u8]) -> Option<Vec<Value>> {
    let j: Value = serde_json::from_slice(body).ok()?;
    if j["status"] != "success" {
        return None;
    }
    let base = base.trim_end_matches('/');
    Some(
        j["data"]
            .as_array()?
            .iter()
            .filter_map(|c| {
                let token =
                    c["token"].as_str().filter(|t| !t.is_empty() && t.chars().all(|ch| ch.is_ascii_alphanumeric()))?;
                Some(json!({
                    "name": c["name"].as_str().unwrap_or_default(),
                    "description": c["description"].as_str().unwrap_or_default(),
                    "minutes": c["length"].as_i64().map(|s| s / 60),
                    "public": c["visibility"] == "PUBLIC",
                    "url": format!("{base}/index.php/apps/calendar/appointment/{token}"),
                }))
            })
            .collect(),
    )
}

impl Core {
    /// One of your own calendars that its server lets you share or publish.
    async fn calendar_to_share(&self, id: &str) -> Result<(Col, crate::dav::client::Creds), Error> {
        let col = self.collection(id, Some("calendar")).await?;
        if col.account.subscription || col.read_only {
            return Err(refuse(Refusal::Forbidden, "Only your own calendars can be shared."));
        }
        let creds = self.dav_creds(&col.account).await?;
        Ok((col, creds))
    }

    /// `GET /api/calendar/calendars/{id}/sharing`: who a calendar is shared with, and its public link.
    pub async fn calendar_sharing(&self, id: &str) -> Result<Value, Error> {
        let (col, c) = self.calendar_to_share(id).await?;
        let s = sharing::sharing(&c, &col.url).await.map_err(dav_refused)?;
        // what the server says now is kept, so the menu offers what it allows
        let (cid, bits) = (col.id.clone(), i64::from(s.can_share) | (i64::from(s.can_publish) << 1));
        self.read(move |db| db.execute("update dav_collections set sharing = ?2 where id = ?1", params![cid, bits]))
            .await?;
        let pages = s.public_url.as_deref().and_then(public_pages);
        Ok(json!({
            "canShare": s.can_share, "canPublish": s.can_publish, "sharees": s.sharees,
            "publicUrl": s.public_url, "subscribeUrl": s.public_url.as_ref().map(|u| format!("{u}?export")),
            "pageUrl": pages.as_ref().map(|p| &p.0), "embedUrl": pages.as_ref().map(|p| &p.1),
        }))
    }

    /// `POST /api/calendar/calendars/{id}/sharing` `{href, write}`: shares it with someone (or changes what they may do);
    /// `{href, remove: true}` stops sharing it with them.
    pub async fn share_calendar(&self, id: &str, body: Value) -> Result<Value, Error> {
        let href = body["href"].as_str().unwrap_or_default().to_string();
        if !sharing::valid_sharee(&href) {
            return Err(refuse(Refusal::BadInput, "Choose someone to share with."));
        }
        let (col, c) = self.calendar_to_share(id).await?;
        sharing::share(&c, &col.url, &href, body["write"] == true, body["remove"] == true)
            .await
            .map_err(dav_refused)?;
        self.calendar_sharing(id).await
    }

    /// `POST /api/calendar/calendars/{id}/publish` `{on}`: a public read-only link to the calendar, or none.
    pub async fn publish_calendar(&self, id: &str, body: Value) -> Result<Value, Error> {
        let (col, c) = self.calendar_to_share(id).await?;
        sharing::publish(&c, &col.url, body["on"] == true).await.map_err(dav_refused)?;
        self.calendar_sharing(id).await
    }

    /// `GET /api/calendar/calendars/{id}/sharees?q=`: people and groups on the calendar's server to share it with.
    pub async fn calendar_sharees(&self, id: &str, q: &str) -> Result<Value, Error> {
        let q = q.trim();
        if q.chars().count() < 2 {
            return Ok(json!([]));
        }
        if q.chars().count() > 100 {
            return Err(refuse(Refusal::BadInput, "Search for at most 100 characters."));
        }
        let (col, c) = self.calendar_to_share(id).await?;
        Ok(json!(sharing::find_principals(&c, &col.url, q).await.map_err(dav_refused)?))
    }

    /// `GET /api/calendar/booking`: your booking pages (appointments) in Nextcloud's Calendar app, per Nextcloud that
    /// has the app; one without it is left out.
    pub async fn booking_pages(&self) -> Result<Value, Error> {
        let mut out = Vec::new();
        for conn in self.nc_conns().await? {
            let base = conn.link.base.trim_end_matches('/').to_string();
            let ask = Ask::new("GET").header("OCS-APIRequest", "true").header("accept", "application/json");
            let Ok(a) = fetch(&conn.link, &format!("{base}/index.php/apps/calendar/v1/appointment_configs"), ask).await
            else {
                continue;
            };
            if a.status != 200 {
                continue;
            }
            let Some(pages) = booking_pages(&base, &a.body) else { continue };
            out.push(json!({
                "nextcloudId": conn.id, "label": if conn.label.is_empty() { base.clone() } else { conn.label.clone() },
                "pages": pages, "manageUrl": format!("{base}/index.php/apps/calendar/"),
            }));
        }
        Ok(Value::Array(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_calendar_has_a_page_and_an_embed() {
        let (page, embed) = public_pages("https://cloud.example.com/remote.php/dav/public-calendars/AbCdEf").unwrap();
        assert_eq!(page, "https://cloud.example.com/index.php/apps/calendar/p/AbCdEf");
        assert_eq!(embed, "https://cloud.example.com/index.php/apps/calendar/embed/AbCdEf");
        assert_eq!(public_pages("https://other.example/feed.ics"), None);
    }

    #[test]
    fn booking_pages_from_the_calendar_app() {
        let body = br#"{"status":"success","data":[{"id":1,"token":"x7Kp2","name":"Office hours","description":"","length":1800,"visibility":"PUBLIC"},{"id":2,"token":"../evil","name":"Bad"}]}"#;
        let p = booking_pages("https://c.example/", body).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0]["url"], "https://c.example/index.php/apps/calendar/appointment/x7Kp2");
        assert_eq!(p[0]["minutes"], 30);
        assert!(booking_pages("https://c.example", b"<html>login</html>").is_none());
        assert!(booking_pages("https://c.example", br#"{"status":"fail","data":"x"}"#).is_none());
    }
}
