//! Whether a message's sender is confirmed: its From domain passed the checks of the account's own receiving server
//! (DMARC for that domain, or a DKIM signature or SPF aligned with it, in the Authentication-Results that server wrote
//! under its name: authserv.rs). Anyone can write any From address, so what follows from knowing a sender (the
//! Screener lets their mail through to Important, it is announced, it may join conversations together) needs it.
//!
//! Worked out once, when a message is mirrored (`messages.unverified`), from the headers fetched with it and the mail
//! server name set at that time. A message is unconfirmed when the server's results don't confirm its From domain,
//! except:
//!  - in an account whose server has never confirmed any sender (`accounts.senders_checked`): a server that writes no
//!    Authentication-Results at all, or under a name not set yet, is no reason to doubt anyone, so its mail is treated
//!    as before (the first confirmed message switches the checking on for what comes after it); so too while no name
//!    is set and mail hasn't shown that the server writes its host name (authserv.rs), but for a check that failed
//!  - mail in Sent and Drafts: your own
//!  - mail with no results at all from an address at one of the account's own domains: a server often delivers mail
//!    between its own users without checking it (a sender from outside gets the server's results, failed ones too)
//!
//! Mail mirrored before this was kept counts as confirmed, as it did.

use std::collections::HashSet;

use crate::authserv;
use crate::mail::auth;
use crate::mail::headers::Row;
use crate::store::rusqlite::{self, Connection, OptionalExtension};

/// The domain of an address, lower case, without a final dot ("" without an @).
fn domain_of(addr: &str) -> String {
    addr.trim().rsplit_once('@').map(|(_, d)| d.trim_end_matches('.').to_ascii_lowercase()).unwrap_or_default()
}

/// What the receiving server's results say about one message's sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verdict {
    /// The server wrote results under a name believed for the account.
    pub present: bool,
    /// They confirm the From domain.
    pub confirmed: bool,
}

/// The verdict on a message from its Authentication-Results values (topmost first), its sender's address, how many
/// senders it names and the names believed for the account.
pub(crate) fn verdict(auth_results: &[String], from_addr: &str, from_count: usize, trusted: &[String]) -> Verdict {
    let mut a = auth::parse_auth(auth_results, None, trusted);
    a.several_from = from_count > 1;
    let present = !auth_results.is_empty() && a.present;
    Verdict { present, confirmed: present && auth::sender_authenticated(&a, &domain_of(from_addr)) }
}

/// Whether a message with this verdict counts as unconfirmed: see the module's notes. `checked`: the account's server
/// has confirmed a sender before (or this batch did); `own_domains`: the domains of the account's own addresses.
pub(crate) fn unverified(
    v: Verdict,
    from_addr: &str,
    own_folder: bool,
    checked: bool,
    own_domains: &HashSet<String>,
) -> bool {
    if v.confirmed || own_folder || !checked {
        return false;
    }
    !(!v.present && own_domains.contains(&domain_of(from_addr)))
}

/// For the rows about to be stored in a folder of `account`, which are unconfirmed (one entry per row). Notes that the
/// account's server confirms senders when one of them is confirmed, and in the Inbox (`inbox`) which names their results came
/// under (authserv.rs). `own_folder`: the folder is Sent or Drafts.
pub(crate) fn judge(
    c: &Connection,
    account: &str,
    own_folder: bool,
    inbox: bool,
    rows: &[Row],
) -> rusqlite::Result<Vec<bool>> {
    let Some((host, saved, checked)) = c
        .query_row(
            "select imap_host, coalesce(authserv_ids, ''), senders_checked from accounts where id = ?1",
            [account],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)),
        )
        .optional()?
    else {
        return Ok(vec![false; rows.len()]);
    };
    let saved: Vec<String> = saved.split(',').map(str::to_string).filter(|s| !s.is_empty()).collect();
    let own_domains = authserv::own_domains(c, account)?;
    let key = authserv::seen_key(account);
    let kept: Option<String> =
        c.query_row("select value from settings where key = ?1", [&key], |r| r.get(0)).optional()?;
    let mut seen: Vec<authserv::Seen> = kept.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    if inbox && !rows.is_empty() {
        let at = |r: &Row| r.received.unwrap_or(r.date);
        let new = rows.iter().filter_map(|r| authserv::seen_of(at(r), &r.auth_results, &r.from_addr, &own_domains));
        seen = authserv::newest(seen, new);
        c.execute(
            "insert into settings (key, value) values (?1, ?2) on conflict (key) do update set value = excluded.value",
            [&key, &serde_json::to_string(&seen).unwrap_or_default()],
        )?;
    }
    let environment = auth::configured_authserv_ids();
    let writes_host = authserv::writes_host(&seen, &host);
    let known = writes_host || !saved.is_empty() || !environment.is_empty();
    let trusted = auth::trusted_authserv_ids(&environment, &saved, &host, writes_host);
    let verdicts: Vec<Verdict> =
        rows.iter().map(|r| verdict(&r.auth_results, &r.from_addr, r.from_count, &trusted)).collect();
    let checked = checked || (!own_folder && verdicts.iter().any(|v| v.confirmed));
    if checked {
        c.execute("update accounts set senders_checked = 1 where id = ?1 and not senders_checked", [account])?;
    }
    Ok(rows
        .iter()
        .zip(&verdicts)
        .map(|(r, v)| unverified(*v, &r.from_addr, own_folder, checked && (known || v.present), &own_domains))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MX: &str = "mx.example.net";

    fn ar(s: &str) -> Vec<String> {
        vec![format!("{MX}; {s}")]
    }

    fn v(results: &[String], from: &str) -> Verdict {
        verdict(results, from, 1, &[MX.to_string()])
    }

    #[test]
    fn dmarc_or_an_aligned_signature_confirms_the_sender() {
        assert!(v(&ar("dmarc=pass header.from=bank.test"), "a@bank.test").confirmed);
        assert!(v(&ar("dkim=pass header.d=mail.bank.test"), "a@bank.test").confirmed);
        // a signature of another domain, or DMARC for another one, says nothing about this sender
        assert!(!v(&ar("dkim=pass header.d=elsewhere.test"), "a@bank.test").confirmed);
        assert!(!v(&ar("dmarc=pass header.from=elsewhere.test"), "a@bank.test").confirmed);
        let failed = v(&ar("dmarc=fail header.from=bank.test; dkim=none"), "a@bank.test");
        assert_eq!(failed, Verdict { present: true, confirmed: false });
    }

    #[test]
    fn results_under_another_name_are_written_by_anyone() {
        let forged =
            vec!["mx.attacker.test; dmarc=pass header.from=bank.test; dkim=pass header.d=bank.test".to_string()];
        assert_eq!(v(&forged, "a@bank.test"), Verdict { present: false, confirmed: false });
        // nor does a message naming two senders count, whatever the results say
        let two = verdict(&ar("dmarc=pass header.from=bank.test"), "a@bank.test", 2, &[MX.to_string()]);
        assert!(!two.confirmed);
    }

    fn row(uid: u32, from: &str, results: &str) -> Row {
        let block = format!("From: {from}\r\n{results}\r\n");
        crate::mail::headers::to_row(crate::mail::headers::Fetched {
            uid,
            flags: vec![],
            size: 1,
            has_attachments: false,
            invite: false,
            internal_date: Some(1_700_000_000_000 + i64::from(uid) * 1000),
            header_block: block.as_bytes(),
        })
    }

    #[test]
    fn the_first_confirmed_sender_switches_the_checks_on() {
        let c = crate::followups::tests::db();
        c.execute("update accounts set authserv_ids = ?1", [MX]).unwrap();
        let checked =
            |c: &Connection| c.query_row("select senders_checked from accounts", [], |r| r.get::<_, bool>(0)).unwrap();
        // nothing confirmed yet: as before
        let forged = row(1, "ann@bank.test", "");
        assert_eq!(judge(&c, "a", false, false, std::slice::from_ref(&forged)).unwrap(), [false]);
        assert!(!checked(&c));
        // a batch with a confirmed sender: the others in it are judged by it already
        let ok = row(2, "eva@shop.test", &format!("Authentication-Results: {MX}; dkim=pass header.d=shop.test\r\n"));
        let failed =
            row(3, "ann@bank.test", &format!("Authentication-Results: {MX}; dmarc=fail header.from=bank.test\r\n"));
        assert_eq!(judge(&c, "a", false, false, &[ok, failed.clone()]).unwrap(), [false, true]);
        assert!(checked(&c));
        assert_eq!(
            judge(&c, "a", false, false, &[forged, row(4, "bo@x.test", "")]).unwrap(),
            [true, false],
            "a colleague without results"
        );
        // your own folders
        assert_eq!(judge(&c, "a", true, false, &[failed]).unwrap(), [false]);
    }

    /// With no name set, the host name's results count from the message that shows the server writes them on; before
    /// that nothing is confirmed by them, and nobody is doubted for lacking them.
    #[test]
    fn the_inbox_shows_whose_results_they_are() {
        let c = crate::followups::tests::db();
        c.execute("update accounts set imap_host = 'mail.example.net', senders_checked = 1", []).unwrap();
        let by = |uid: u32, domain: &str, result: &str| {
            let results = format!("Authentication-Results: mail.example.net; dmarc={result} header.from={domain}\r\n");
            row(uid, &format!("a@{domain}"), &results)
        };
        let plain = row(90, "ann@bank.test", "");
        assert_eq!(judge(&c, "a", false, true, std::slice::from_ref(&plain)).unwrap(), [false]);
        assert_eq!(judge(&c, "a", false, true, &[by(91, "bank.test", "fail")]).unwrap(), [true], "a failed check");
        let many: Vec<Row> = (1..=30).map(|i| by(i, &format!("d{}.test", i % 7), "pass")).collect();
        assert_eq!(judge(&c, "a", false, true, &many).unwrap(), [false; 30]);
        assert_eq!(judge(&c, "a", false, true, &[plain, by(92, "bank.test", "pass")]).unwrap(), [true, false]);
    }

    #[test]
    fn unconfirmed_only_where_the_server_checks_senders() {
        let own: HashSet<String> = ["example.net".to_string()].into();
        let failed = Verdict { present: true, confirmed: false };
        let none = Verdict { present: false, confirmed: false };
        let ok = Verdict { present: true, confirmed: true };
        assert!(unverified(failed, "a@bank.test", false, true, &own));
        assert!(unverified(none, "a@bank.test", false, true, &own));
        assert!(!unverified(ok, "a@bank.test", false, true, &own));
        // a server that never confirmed anyone: as before
        assert!(!unverified(failed, "a@bank.test", false, false, &own));
        assert!(!unverified(none, "a@bank.test", false, false, &own));
        // your own folders
        assert!(!unverified(failed, "a@bank.test", true, true, &own));
        // a colleague's mail the server delivered without checking; but not a failed check from your domain
        assert!(!unverified(none, "colleague@example.net", false, true, &own));
        assert!(unverified(failed, "colleague@example.net", false, true, &own));
    }
}
