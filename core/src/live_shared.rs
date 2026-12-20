//! Against the test stack (Dovecot 127.0.0.1:11143, Mailpit 11025, testing/): sending as a shared mailbox. u44 and
//! u46 are shared mailboxes that share their Inbox and Sent with u45; u45 may add to u44's Sent but only read u46's.
//! Run with `cargo test -p brevduva-core --lib live_shared -- --ignored --nocapture --test-threads=1`. What a run adds
//! (mail, rights) is taken away at the end.

use serde_json::json;

use crate::accounts::{AccountInput, IdentityInput, ServerInput};
use crate::mail::acl::AclSession;
use crate::mail::imap::Session;
use crate::mail::{Security, Server};
use crate::{Core, Event};

const READER: &str = "u45@example.test";
const SUPPORT: &str = "u44@example.test";
const SALES: &str = "u46@example.test";

fn server(user: &str) -> Server {
    Server {
        host: "127.0.0.1".into(),
        port: 11143,
        security: Security::None,
        username: user.into(),
        password: "test".into(),
    }
}

/// The Sent folder's messages with this subject, as its owner sees them.
async fn count(user: &str, folder: &str, subject: &str) -> usize {
    let mut s = Session::open(&server(user)).await.unwrap();
    s.examine(folder).await.unwrap();
    let n = s
        .uid_search(crate::mail::imap::SearchKey::Subject(subject.to_string().try_into().unwrap()))
        .await
        .unwrap()
        .len();
    s.logout().await;
    n
}

/// Shares the owner's Inbox and Sent with the reader, and puts a few messages to the owner in the Inbox.
async fn set_up(owner: &str, sent_rights: &str, tag: &str) {
    let mut s = Session::open(&server(owner)).await.unwrap();
    for i in 0..4 {
        let raw = format!(
            "From: customer{i}@example.org\r\nTo: {owner}\r\nSubject: {tag} question {i}\r\nMessage-ID: <{tag}-{i}@example.org>\r\n\r\nHello\r\n"
        );
        s.append("INBOX", &[], raw.as_bytes()).await.unwrap();
    }
    s.logout().await;
    let mut a = AclSession::open(&server(owner)).await.unwrap();
    a.set_acl("INBOX", READER, "lrs").await.unwrap();
    a.set_acl("Sent", READER, sent_rights).await.unwrap();
    a.logout().await;
}

async fn clean_up(owner: &str, tag: &str) {
    let mut a = AclSession::open(&server(owner)).await.unwrap();
    let _ = a.delete_acl("INBOX", READER).await;
    let _ = a.delete_acl("Sent", READER).await;
    a.logout().await;
    let mut s = Session::open(&server(owner)).await.unwrap();
    for f in ["INBOX", "Sent"] {
        s.select(f).await.unwrap();
        let uids =
            s.uid_search(crate::mail::imap::SearchKey::Subject(tag.to_string().try_into().unwrap())).await.unwrap();
        s.delete_many(&uids).await.unwrap();
        s.unselect().await;
    }
    s.logout().await;
}

/// An hour from now, as the composer's send later writes it.
fn an_hour_ahead() -> String {
    (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[tokio::test]
#[ignore = "needs the test stack's Dovecot and Mailpit"]
async fn sending_as_a_shared_mailbox() {
    let tag = format!("brevduva-shared-{}", std::process::id());
    set_up(SUPPORT, "lrswi", &tag).await;
    set_up(SALES, "lrs", &tag).await;

    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path(), [7; 32]).await.unwrap();
    let srv = |port| ServerInput {
        host: "127.0.0.1".into(),
        port,
        security: "none".into(),
        username: READER.into(),
        password: "test".into(),
    };
    let a = core
        .add_account(AccountInput {
            name: "Reader".into(),
            sender_name: Some("Reader".into()),
            email: READER.into(),
            imap: srv(11143),
            smtp: srv(11025),
            sync_months: None,
        })
        .await
        .unwrap();
    core.sync_account(&a.id).await.unwrap();

    // both shared mailboxes are offered, each with its own Sent
    let found = core.shared_sender_suggestions(&a.id).await.unwrap();
    println!("offered: {found:?}");
    let support = found.iter().find(|s| s.address == SUPPORT).expect("u44 offered");
    assert_eq!(support.sent_folder.as_deref(), Some("Shared/u44/Sent"));
    // u46's Sent may only be read: its mail is saved in your own Sent from the start
    let sales = found.iter().find(|s| s.address == SALES).expect("u46 offered");
    assert_eq!(sales.sent_folder, None);

    // added: it keeps its sent mail in the shared Sent, and isn't offered again
    let add = |s: &crate::shared_senders::Suggestion| IdentityInput {
        name: Some(s.name.clone()),
        email: Some(s.address.clone()),
        sent_folder: s.sent_folder.clone(),
        shared_root: Some(s.root.clone()),
        ..Default::default()
    };
    let id_support = core.add_identity(&a.id, add(support)).await.unwrap();
    assert_eq!(id_support.sent_folder.as_deref(), Some("Shared/u44/Sent"));
    let id_sales = core.add_identity(&a.id, add(sales)).await.unwrap();
    assert_eq!(id_sales.sent_folder, None);
    // set anyway (as one set before the right was taken back would be)
    let set = IdentityInput { sent_folder: Some("Shared/u46/Sent".into()), ..Default::default() };
    core.update_identity(&a.id, &id_sales.id, set).await.unwrap();
    let left = core.shared_sender_suggestions(&a.id).await.unwrap();
    assert!(left.is_empty(), "{left:?}");

    let mut events = core.events();
    let send = |identity: &str, subject: String| json!({ "identityId": identity, "to": ["someone@example.org"], "subject": subject, "text": "Answer" });

    // 1. may add to the shared Sent: the copy is there, not in your own
    let subject = format!("{tag} from support");
    core.send(&a.id, send(&id_support.id, subject.clone())).await.unwrap();
    assert_eq!(count(SUPPORT, "Sent", &subject).await, 1);
    assert_eq!(count(READER, "Sent", &subject).await, 0);

    // 2. may only read the shared Sent: the copy goes to your own Sent, and you're told
    let subject = format!("{tag} from sales");
    core.send(&a.id, send(&id_sales.id, subject.clone())).await.unwrap();
    assert_eq!(count(SALES, "Sent", &subject).await, 0);
    assert_eq!(count(READER, "Sent", &subject).await, 1);
    let told = loop {
        match events.recv().await.unwrap() {
            Event::SentCopy { folder, reason, saved, .. } => break (folder, reason, saved),
            _ => continue,
        }
    };
    assert_eq!(told, ("Shared/u46/Sent".to_string(), "rights".to_string(), true));

    // 2b. sent later, through the outbox: the copy goes to the shared Sent all the same
    let subject = format!("{tag} later from support");
    let later = an_hour_ahead();
    let mut body = send(&id_support.id, subject.clone());
    body["sendAt"] = json!(later);
    let q = core.send(&a.id, body).await.unwrap();
    core.send_outbox_now(q["outboxId"].as_str().unwrap()).await.unwrap();
    let mut n = 0;
    for _ in 0..40 {
        n = count(SUPPORT, "Sent", &subject).await;
        if n > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    assert_eq!(n, 1);
    assert_eq!(count(READER, "Sent", &subject).await, 0);

    // 3. the right was taken back after the folder list was last read: asked again when sending
    let mut acl = AclSession::open(&server(SUPPORT)).await.unwrap();
    acl.set_acl("Sent", READER, "lrs").await.unwrap();
    acl.logout().await;
    let subject = format!("{tag} support again");
    core.send(&a.id, send(&id_support.id, subject.clone())).await.unwrap();
    assert_eq!(count(SUPPORT, "Sent", &subject).await, 0);
    assert_eq!(count(READER, "Sent", &subject).await, 1);

    // 4. the folder went away on the server (the mirror still has it): saving fails, the copy goes to your own Sent
    let gone = format!("Gone{}", std::process::id());
    let mut s = Session::open(&server(READER)).await.unwrap();
    s.create_folder(&gone).await.unwrap();
    s.logout().await;
    core.sync_account(&a.id).await.unwrap();
    let mine = core.identities(&a.id).await.unwrap().into_iter().find(|i| i.email == READER).unwrap();
    core.update_identity(&a.id, &mine.id, IdentityInput { sent_folder: Some(gone.clone()), ..Default::default() })
        .await
        .unwrap();
    let mut s = Session::open(&server(READER)).await.unwrap();
    s.delete_coded(&gone).await.unwrap();
    s.logout().await;
    let subject = format!("{tag} own address");
    core.send(&a.id, json!({ "to": ["someone@example.org"], "subject": subject, "text": "Hi" })).await.unwrap();
    assert_eq!(count(READER, "Sent", &subject).await, 1);
    let told = loop {
        match events.recv().await.unwrap() {
            Event::SentCopy { folder, reason, .. } if folder == gone => break reason,
            _ => continue,
        }
    };
    assert_eq!(told, "failed");

    // tidy: the reader's sent copies, and the shared mailboxes' mail and rights
    let mut s = Session::open(&server(READER)).await.unwrap();
    s.select("Sent").await.unwrap();
    let uids = s.uid_search(crate::mail::imap::SearchKey::Subject(tag.clone().try_into().unwrap())).await.unwrap();
    s.delete_many(&uids).await.unwrap();
    s.logout().await;
    clean_up(SUPPORT, &tag).await;
    clean_up(SALES, &tag).await;
}
