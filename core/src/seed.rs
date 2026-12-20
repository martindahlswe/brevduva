//! A big mailbox for the checks, without a mail server (bench builds only: the `bench` feature): the first account's
//! Inbox filled the way a sync fills it (`store_rows`, so threads and contacts too), and a heavy HTML newsletter at the
//! top whose body is cached, so the reader opens it offline. The same mailbox as 0.12's `legacy/seed.mjs` (gone in 1.3): names,
//! subjects and dates vary over three years; 4% unread, 3% starred, 10% with attachments. For checks/heavy-screens.js
//! (BREVDUVA_BENCH_SEED in the shell) and the 500,000-header speed check.

use crate::mail::headers::{Addr, Row};
use crate::reading::Cached;
use crate::store::now_ms;
use crate::store::rusqlite::{OptionalExtension, params};
use crate::{Core, Error};

const NAMES: [&str; 18] = [
    "Anna Svensson",
    "Erik Lindqvist",
    "Maria Johansson",
    "Lars Nilsson",
    "Sofia Berg",
    "Oskar Holm",
    "Elin Ek",
    "Johan Sandberg",
    "Karin Lund",
    "Nils Wikström",
    "GitHub",
    "Nextcloud",
    "The Weekly Digest",
    "Calendar",
    "Jira",
    "Linnea Ahlberg",
    "Pelle Svanslös",
    "Ingrid Dahl",
];
const SUBJECTS: [&str; 16] = [
    "Lunch on Friday?",
    "Re: Quarterly report",
    "Invoice #%s",
    "Your pull request #%s was merged",
    "Meeting notes from Tuesday",
    "Re: Re: Holiday plans",
    "Build failed on main (%s)",
    "Welcome to the team!",
    "Weekly digest: 12 new posts",
    "Updated: Design review",
    "Fwd: Contract draft v%s",
    "Question about the API",
    "Your order has shipped",
    "Re: Slides for the conference",
    "Reminder: dentist at 14:00",
    "Photos from the weekend",
];
/// The newsletter's subject: checks/heavy-screens.js looks for "400 stories".
pub const NEWSLETTER: &str = "The Weekly Digest: 400 stories this week";

fn me() -> Vec<Addr> {
    vec![Addr { name: "Bench".into(), address: "bench@example.org".into() }]
}

/// Message `g` of `count` (1 is the oldest).
fn row(g: u32, count: u32, now: i64) -> Row {
    let name = NAMES[(g as usize * 7) % NAMES.len()];
    let subject = SUBJECTS[(g as usize * 13) % SUBJECTS.len()].replace("%s", &g.to_string());
    let unseen = (count as f64 * 0.04).round() as u32;
    let mut flags = Vec::new();
    if !(g > count - unseen || g % 97 == 0) {
        flags.push("\\Seen".to_string());
    }
    if g % 33 == 0 {
        flags.push("\\Flagged".to_string());
    }
    let span = 3 * 365 * 86_400_000_i64;
    Row {
        uid: g,
        message_id: Some(format!("<seed-{g}@example.org>")),
        in_reply_to: None,
        refs: Vec::new(),
        search_text: format!("{subject} {name}").to_lowercase(),
        subject,
        from_name: name.into(),
        from_addr: format!("{}@example.org", name.to_lowercase().replace(' ', ".")),
        to: me(),
        cc: Vec::new(),
        date: now - (count - g) as i64 * (span / count.max(1) as i64),
        received: None,
        flags,
        size: 2000 + ((g as u64 * 7919) % 90_000) as u32,
        has_attachments: g % 10 == 0,
        invite: false,
        encrypted: false,
        category: crate::mail::category::Category::People,
        auth_results: Vec::new(),
        from_count: 1,
    }
}

/// The newsletter: a long table layout with inline styles, as marketing mail is.
fn newsletter(now: i64) -> Vec<u8> {
    let lorem = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. ".repeat(3);
    let rows: String = (0..400)
        .map(|i| {
            format!(
                r#"<tr><td style="padding:16px 24px;border-bottom:1px solid #e5e7eb;font-family:Helvetica,Arial,sans-serif"><table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr><td width="120" valign="top"><div style="width:112px;height:80px;border-radius:8px;background:linear-gradient(135deg,hsl({a} 70% 60%),hsl({b} 70% 45%))"></div></td><td valign="top" style="padding-left:16px"><h2 style="margin:0 0 6px;font-size:18px;color:#111827">Story {n}: what changed this week in item {n}</h2><p style="margin:0 0 8px;font-size:14px;line-height:1.5;color:#4b5563">{lorem}</p><a href="https://example.org/story/{n}" style="display:inline-block;padding:8px 14px;border-radius:6px;background:#2563eb;color:#fff;text-decoration:none;font-size:13px">Read more</a></td></tr></table></td></tr>"#,
                a = (i * 37) % 360,
                b = (i * 37 + 60) % 360,
                n = i + 1
            )
        })
        .collect();
    let html = format!(
        r#"<!doctype html><html><body style="margin:0;background:#f3f4f6"><center><table role="presentation" width="640" cellpadding="0" cellspacing="0" style="background:#fff"><tr><td style="padding:32px 24px;background:#111827;color:#fff;font:700 28px Helvetica,Arial,sans-serif">The Weekly Digest</td></tr>{rows}<tr><td style="padding:24px;font:12px Helvetica,Arial,sans-serif;color:#9ca3af">You get this because you signed up. <a href="https://example.org/unsubscribe">Unsubscribe</a></td></tr></table></center></body></html>"#
    );
    let date = chrono::DateTime::from_timestamp_millis(now).unwrap_or_default().to_rfc2822();
    [
        "From: The Weekly Digest <digest@example.org>".to_string(),
        "To: Bench <bench@example.org>".into(),
        format!("Subject: {NEWSLETTER}"),
        format!("Date: {date}"),
        "Message-ID: <seed-newsletter@example.org>".into(),
        "MIME-Version: 1.0".into(),
        "Content-Type: text/html; charset=utf-8".into(),
        "Content-Transfer-Encoding: 8bit".into(),
        String::new(),
        html,
    ]
    .join("\r\n")
    .into_bytes()
}

impl Core {
    /// Fills the first account's Inbox with `count` messages and the newsletter, unless it has messages already.
    /// Returns what it did, for the log.
    pub async fn bench_seed(&self, count: u32) -> Result<String, Error> {
        let inbox: Option<(i64, i64)> = self
            .read(|c| {
                c.query_row(
                    "select f.id, (select count(*) from messages m where m.folder_id = f.id) from folders f
                     where upper(f.path) = 'INBOX' order by f.id limit 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            })
            .await?;
        let Some((fid, have)) = inbox else { return Ok("no Inbox to fill (no account)".into()) };
        if have > 0 {
            return Ok(format!("the Inbox has {have} messages already"));
        }
        let t0 = std::time::Instant::now();
        let now = now_ms();
        let mut g = 1;
        while g <= count {
            let end = (g + 4999).min(count);
            self.store_rows(fid, (g..=end).map(|g| row(g, count, now)).collect()).await?;
            g = end + 1;
        }
        let raw = newsletter(now);
        let mut top = row(count + 1, count + 1, now);
        top.message_id = Some("<seed-newsletter@example.org>".into());
        top.subject = NEWSLETTER.into();
        top.from_name = "The Weekly Digest".into();
        top.from_addr = "digest@example.org".into();
        top.flags = Vec::new();
        top.size = raw.len() as u32;
        top.has_attachments = false;
        top.search_text = format!("{NEWSLETTER} the weekly digest").to_lowercase();
        self.store_rows(fid, vec![top]).await?;
        let (uidnext, unseen_count) = (count as i64 + 2, (count as f64 * 0.04).round() as i64 + 1);
        let id: i64 = self
            .read(move |c| {
                c.execute(
                    "update folders set total = ?2, unseen = ?3, uidvalidity = coalesce(uidvalidity, 1), uidnext = ?4,
                       last_synced_at = ?5, status_checked_at = ?5 where id = ?1",
                    params![fid, count as i64 + 1, unseen_count, uidnext, now],
                )?;
                c.query_row(
                    "select id from messages where folder_id = ?1 and uid = ?2",
                    params![fid, count as i64 + 1],
                    |r| r.get(0),
                )
            })
            .await?;
        let body = crate::blocking(move || crate::mail::body::parse(&raw)).await?;
        self.store_body(id, Cached { body, safe: None }).await?;
        Ok(format!("filled the Inbox with {count} messages and the newsletter in {:.1} s", t0.elapsed().as_secs_f64()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fills_the_inbox_once_and_the_reader_opens_the_newsletter() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(core.bench_seed(10).await.unwrap(), "no Inbox to fill (no account)");
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name) values (1, 'a', 'INBOX', 'INBOX'), (2, 'a', 'Sent', 'Sent');",
            )
        })
        .await
        .unwrap();
        assert!(core.bench_seed(6_000).await.unwrap().starts_with("filled the Inbox with 6000 messages"));
        assert_eq!(core.bench_seed(6_000).await.unwrap(), "the Inbox has 6001 messages already");
        let page = core
            .messages("1", crate::messages::ListQuery { limit: Some("50".into()), ..Default::default() })
            .await
            .unwrap();
        assert_eq!(page.items.len(), 50);
        let top = serde_json::to_value(&page.items[0]).unwrap();
        assert_eq!(top["subject"], NEWSLETTER);
        let view = serde_json::to_string(&core.message(top["id"].as_str().unwrap()).await.unwrap()).unwrap();
        assert!(view.contains("Story 400: what changed"), "the reader has the newsletter's body without a server");
        let (total, unseen): (i64, i64) = core
            .read(|c| c.query_row("select total, unseen from folders where id = 1", [], |r| Ok((r.get(0)?, r.get(1)?))))
            .await
            .unwrap();
        assert_eq!((total, unseen), (6_001, 241));
    }

    #[test]
    fn rows_vary_as_the_old_seed() {
        let now = 1_800_000_000_000;
        let rows: Vec<Row> = (1..=1000).map(|g| row(g, 1000, now)).collect();
        assert_eq!(
            rows.iter().filter(|r| !r.flags.iter().any(|f| f == "\\Seen")).count(),
            40 + 10 - 1,
            "4% unread, and every 97th"
        );
        assert_eq!(rows.iter().filter(|r| r.has_attachments).count(), 100);
        assert_eq!(rows[999].date, now);
        assert!(rows[0].date < now - 3 * 365 * 86_400_000 + 86_400_000 * 2);
        assert_eq!(row(4, 10, now).subject, "Meeting notes from Tuesday");
        assert_eq!(row(2, 10, now).subject, "Fwd: Contract draft v2");
        let raw = String::from_utf8(newsletter(now)).unwrap();
        assert!(raw.contains(&format!("Subject: {NEWSLETTER}\r\n")) && raw.matches("Read more").count() == 400);
    }
}
