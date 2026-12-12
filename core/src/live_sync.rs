//! Against the test stack's Dovecot (127.0.0.1:11143, ncmail/testing): QRESYNC against the older way on a folder of a
//! few thousand messages, and how soon new mail in a folder other than the Inbox arrives with NOTIFY and with extra
//! IDLE connections. Run with `cargo test -p brevduva-core --lib live_sync -- --ignored --nocapture --test-threads=1`.
//! Each run makes its own folder for u47 and deletes it at the end.

use std::time::{Duration, Instant};

use crate::Core;
use crate::accounts::{AccountInput, ServerInput};
use crate::mail::imap::Session;
use crate::mail::{Security, Server};

const USER: &str = "u47@example.test";

fn server() -> Server {
    Server { host: "127.0.0.1".into(), port: 11143, security: Security::None, username: USER.into(), password: "test".into() }
}

async fn core_with_account(dir: &std::path::Path) -> (Core, String) {
    let core = Core::open(dir, [7; 32]).await.unwrap();
    let s = |port| ServerInput { host: "127.0.0.1".into(), port, security: "none".into(), username: USER.into(), password: "test".into() };
    let a = core
        .add_account(AccountInput { name: "Live".into(), sender_name: Some("Live".into()), email: USER.into(), imap: s(11143), smtp: s(11025), sync_months: None })
        .await
        .unwrap();
    core.sync_account(&a.id).await.unwrap();
    (core, a.id)
}

async fn folder_id(core: &Core, account: &str, path: &str) -> String {
    core.sync_account(account).await.unwrap();
    core.folders(account).await.unwrap().into_iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} listed")).id
}

async fn mirrored(core: &Core, fid: &str) -> i64 {
    let fid: i64 = fid.parse().unwrap();
    core.read(move |c| c.query_row("select count(*) from messages where folder_id = ?1", [fid], |r| r.get(0))).await.unwrap()
}

fn mail(i: usize) -> Vec<u8> {
    format!("From: a{i}@example.test\r\nTo: {USER}\r\nSubject: Message {i}\r\nMessage-ID: <live-{i}-{}@example.test>\r\n\r\nBody {i}\r\n", std::process::id()).into_bytes()
}

async fn timed(core: &Core, fid: &str) -> Duration {
    let t = Instant::now();
    core.sync_folder(fid).await.unwrap();
    t.elapsed()
}

#[tokio::test]
#[ignore = "needs the test stack's Dovecot"]
async fn qresync_against_the_older_way() {
    const N: usize = 3000;
    let path = format!("BrevduvaQR{}", std::process::id());
    let mut s = Session::open(&server()).await.unwrap();
    s.create_folder(&path).await.unwrap();
    let t = Instant::now();
    for i in 0..N {
        s.append(&path, &[], &mail(i)).await.unwrap();
    }
    println!("appended {N} messages in {:?}", t.elapsed());
    let dir = tempfile::tempdir().unwrap();
    let (core, account) = core_with_account(dir.path()).await;
    let fid = folder_id(&core, &account, &path).await;
    println!("first sync (import): {:?}", timed(&core, &fid).await);
    assert_eq!(mirrored(&core, &fid).await, N as i64);

    for (round, mode) in ["on", "off", "on", "off"].into_iter().enumerate() {
        // SAFETY: the test runs alone (--test-threads=1); nothing else reads the environment meanwhile
        unsafe { std::env::set_var("BREVDUVA_QRESYNC", mode) };
        // nothing changed
        let quiet = timed(&core, &fid).await;
        // 20 flagged, 15 deleted
        s.select(&path).await.unwrap();
        let all = s.uids_from(1).await.unwrap();
        let base = round * 40;
        s.store_flags_many(&all[base..base + 20], &["\\Flagged"], &[]).await.unwrap();
        s.delete_many(&all[base + 20..base + 35]).await.unwrap();
        s.unselect().await;
        let changed = timed(&core, &fid).await;
        let left = (N - 15 * (round + 1)) as i64;
        assert_eq!(mirrored(&core, &fid).await, left, "QRESYNC {mode}");
        let fid_n: i64 = fid.parse().unwrap();
        let flagged: i64 = core
            .read(move |c| c.query_row("select count(*) from messages where folder_id = ?1 and flagged", [fid_n], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(flagged, 20 * (round as i64 + 1), "QRESYNC {mode}");
        println!("QRESYNC {mode:>3}: no changes {quiet:?}; 20 flagged + 15 deleted of {} {changed:?}", left + 15);
    }
    unsafe { std::env::remove_var("BREVDUVA_QRESYNC") };
    // the server's side alone, on one connection: what each way asks after 20 flags and 15 deletions
    let known: Vec<u32> = {
        let sel = s.select(&path).await.unwrap();
        let uids = s.uids_from(1).await.unwrap();
        let ms = sel.highest_modseq.unwrap();
        s.store_flags_many(&uids[200..220], &["\\Seen"], &[]).await.unwrap();
        s.delete_many(&uids[220..235]).await.unwrap();
        s.unselect().await;
        let uv = sel.uid_validity;
        let (mut q, mut c, mut full) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..7 {
            let t = Instant::now();
            let (_, r) = s.select_qresync(&path, uv, ms, &uids).await.unwrap();
            let r = r.unwrap();
            q.push(t.elapsed());
            assert_eq!((r.vanished.len(), r.flags.len()), (15, 20));
            s.unselect().await;
            // CONDSTORE without QRESYNC: changed flags, then every UID to find the deleted ones
            let t = Instant::now();
            s.select(&path).await.unwrap();
            s.fetch_flags(Some(ms)).await.unwrap();
            s.uid_search(crate::mail::imap::SearchKey::All).await.unwrap();
            c.push(t.elapsed());
            s.unselect().await;
            // neither: every message's flags and every UID
            let t = Instant::now();
            s.select(&path).await.unwrap();
            s.fetch_flags(None).await.unwrap();
            s.uid_search(crate::mail::imap::SearchKey::All).await.unwrap();
            full.push(t.elapsed());
            s.unselect().await;
        }
        let median = |mut v: Vec<Duration>| {
            v.sort();
            v[v.len() / 2]
        };
        println!(
            "server side, median of 7 on {} messages: QRESYNC open {:?}; CONDSTORE (CHANGEDSINCE + UID SEARCH ALL) {:?}; full flag scan + UID SEARCH ALL {:?}",
            uids.len(),
            median(q),
            median(c),
            median(full)
        );
        uids
    };
    drop(known);
    // a new UIDVALIDITY (the folder deleted and made again): everything afresh
    let _ = s.delete_coded(&path).await;
    s.create_folder(&path).await.unwrap();
    for i in 0..5 {
        s.append(&path, &[], &mail(10_000 + i)).await.unwrap();
    }
    core.sync_folder(&fid).await.unwrap();
    assert_eq!(mirrored(&core, &fid).await, 5, "a new UIDVALIDITY drops the old copy");
    println!("new UIDVALIDITY: the mirror holds the 5 new messages only");
    let _ = s.delete_coded(&path).await;
    s.logout().await;
}

/// Waits until the folder's mirror holds `n` messages: how long it took.
async fn arrives(core: &Core, fid: &str, n: i64, within: Duration) -> Option<Duration> {
    let t = Instant::now();
    while t.elapsed() < within {
        if mirrored(core, fid).await >= n {
            return Some(t.elapsed());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

async fn wait_for(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < within {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
#[ignore = "needs the test stack's Dovecot"]
async fn new_mail_in_other_folders_arrives_at_once() {
    for notify in ["on", "off"] {
        // SAFETY: the test runs alone (--test-threads=1)
        unsafe { std::env::set_var("BREVDUVA_NOTIFY", notify) };
        let path = format!("BrevduvaLive{}{notify}", std::process::id());
        let mut s = Session::open(&server()).await.unwrap();
        s.create_folder(&path).await.unwrap();
        // recent mail makes it the busiest folder (for the extra connections)
        for i in 0..3 {
            s.append(&path, &[], &mail(20_000 + i)).await.unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let (core, account) = core_with_account(dir.path()).await;
        let fid = folder_id(&core, &account, &path).await;
        core.sync_folder(&fid).await.unwrap();
        core.start_background();
        let want = if notify == "on" { "notify" } else { "idle" };
        let up = wait_for(Duration::from_secs(40), || {
            core.idle_status().iter().any(|w| w.account_id == account && w.mode == want && w.state == "idle" && (notify == "on" || w.watching.contains(&path)))
        })
        .await;
        assert!(up, "{:?}", core.idle_status());
        println!("NOTIFY {notify}: {:?}", core.idle_status());
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut times = Vec::new();
        for i in 0..3 {
            s.append(&path, &[], &mail(21_000 + i)).await.unwrap();
            let took = arrives(&core, &fid, 4 + i as i64, Duration::from_secs(20)).await.expect("arrived");
            times.push(took);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        println!("NOTIFY {notify}: new mail in {path} mirrored after {times:?}");
        assert!(times.iter().all(|t| *t < Duration::from_secs(5)), "{times:?}");
        let w = core.watching(&account).await.unwrap();
        println!("NOTIFY {notify}: /watch says {w:?}");
        // stop the watchers before the folder goes
        core.remove_account(&account).await.unwrap();
        core.reconcile_idle().await;
        let _ = s.delete_coded(&path).await;
        s.logout().await;
    }
    unsafe { std::env::remove_var("BREVDUVA_NOTIFY") };
}

/// A big folder with gaps: Dovecot refuses a QRESYNC open whose known-UID list passes ~64 KB ("Too long argument").
/// The list is left out above a cap, and what the server then reports is cut to the UIDs given.
#[tokio::test]
#[ignore = "needs the test stack's Dovecot"]
async fn qresync_with_a_long_gappy_uid_list() {
    let path = format!("BrevduvaQRLong{}", std::process::id());
    let mut s = Session::open(&server()).await.unwrap();
    s.create_folder(&path).await.unwrap();
    for i in 0..6 {
        s.append(&path, &[], &mail(20_000 + i)).await.unwrap();
    }
    let sel = s.select(&path).await.unwrap();
    let uids = s.uids_from(1).await.unwrap();
    let ms = sel.highest_modseq.unwrap();
    s.delete_many(&uids[..2]).await.unwrap();
    s.unselect().await;
    // what a mirror of a folder with many gaps would hold: ~66 KB as a set
    let mut known: Vec<u32> = uids.clone();
    known.extend((1_000..25_000).step_by(2));
    let (_, r) = s.select_qresync(&path, sel.uid_validity, ms, &known).await.unwrap();
    let r = r.expect("resynced, not refused");
    assert_eq!(r.vanished, uids[..2].to_vec());
    s.unselect().await;
    let _ = s.delete_coded(&path).await;
    s.logout().await;
}
