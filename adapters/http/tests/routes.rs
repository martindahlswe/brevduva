//! The routes: the app's token, the health check, the event stream and their limits, accounts and identities.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use brevduva_core::{Core, Event};
use brevduva_http::{MAX_STREAMS, TOKEN_HEADER, router};
use http_body_util::BodyExt;
use tower::ServiceExt;

const TOKEN: &str = "desktop-test-token-0123456789abcdefghijklmnopqrstuvwxyz";

async fn core() -> (Core, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (Core::open(dir.path(), [7; 32]).await.unwrap(), dir)
}

fn get(path: &str, token: Option<&str>) -> Request<Body> {
    let mut r = Request::get(path);
    if let Some(t) = token {
        r = r.header(TOKEN_HEADER, t);
    }
    r.body(Body::empty()).unwrap()
}

async fn json(r: axum::response::Response) -> serde_json::Value {
    serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn refuses_requests_without_the_token_or_with_another() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let wrong = format!("{}!", &TOKEN[..TOKEN.len() - 1]);
    for token in [None, Some("wrong"), Some(wrong.as_str())] {
        for path in ["/api/health", "/api/auth/me", "/api/events", "/api/alerts", "/api/accounts"] {
            let r = app.clone().oneshot(get(path, token)).await.unwrap();
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{path} with {token:?}");
            assert_eq!(
                json(r).await,
                serde_json::json!({ "error": "This request did not come from the app", "code": "desktop" })
            );
        }
    }
}

#[tokio::test]
async fn answers_with_it_and_says_it_is_the_desktop_app() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let r = app.clone().oneshot(get("/api/health", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let h = json(r).await;
    assert_eq!(h["ok"], true);
    // only what the app reads: the oldest-app version was a leftover nothing asked for
    assert_eq!(h, serde_json::json!({ "ok": true, "version": brevduva_core::VERSION }));
    assert_eq!(h["version"], brevduva_core::VERSION);
    let me = json(app.clone().oneshot(get("/api/auth/me", Some(TOKEN))).await.unwrap()).await;
    assert_eq!(me, serde_json::json!({ "authRequired": false, "user": null, "desktop": true }));
    // a route that isn't there yet is a 404, behind the token like the rest
    let r = app.oneshot(get("/api/messages", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_a_token_nothing_needs_one() {
    let (core, _dir) = core().await;
    let app = router(core, None);
    assert_eq!(app.clone().oneshot(get("/api/health", None)).await.unwrap().status(), StatusCode::OK);
    assert_eq!(json(app.oneshot(get("/api/auth/me", None)).await.unwrap()).await["desktop"], false);
}

/// The next text frame of a streamed body.
async fn frame(body: &mut Body) -> String {
    loop {
        let f = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame()).await.expect("a frame in time");
        if let Ok(data) = f.expect("the stream goes on").unwrap().into_data() {
            return String::from_utf8(data.to_vec()).unwrap();
        }
    }
}

#[tokio::test]
async fn streams_events_to_each_window() {
    let (core, _dir) = core().await;
    let app = router(core.clone(), Some(TOKEN.into()));
    let r = app.oneshot(get("/api/events", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    assert_eq!(r.headers()["cache-control"], "no-cache, no-transform");
    let mut body = r.into_body();
    assert_eq!(frame(&mut body).await, "retry: 3000\n\n");
    core.publish(Event::Sync { account_id: "4".into(), folder_id: Some("12".into()) });
    assert_eq!(frame(&mut body).await, "data: {\"type\":\"sync\",\"accountId\":\"4\",\"folderId\":\"12\"}\n\n");
    core.publish(Event::Outbox { account_id: "4".into() });
    assert_eq!(frame(&mut body).await, "data: {\"type\":\"outbox\",\"accountId\":\"4\"}\n\n");
}

/// The mail servers' alerts of this run, for a window that starts listening later: none yet.
#[tokio::test]
async fn alerts_for_a_window_that_opens_later() {
    let (core, _dir) = core().await;
    let r = router(core, Some(TOKEN.into())).oneshot(get("/api/alerts", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await, serde_json::json!([]));
}

#[tokio::test]
async fn too_many_windows_get_a_429_until_one_closes() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let mut open = Vec::new();
    for _ in 0..MAX_STREAMS {
        let r = app.clone().oneshot(get("/api/events", Some(TOKEN))).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        open.push(r);
    }
    let r = app.clone().oneshot(get("/api/events", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.headers()["retry-after"], "60");
    assert!(json(r).await["error"].as_str().unwrap().starts_with("Too many open Mail windows"));
    drop(open.pop()); // a window closes
    assert_eq!(app.oneshot(get("/api/events", Some(TOKEN))).await.unwrap().status(), StatusCode::OK);
}

fn send(method: &str, path: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Step 2: an account with its identities, from adding to removing (the servers aren't contacted: only the test route
/// does that, and adapters/http/conformance/compare.mjs runs it against the test stack).
#[tokio::test]
async fn accounts_and_identities_answer() {
    use serde_json::json;
    let (core, _dir) = core().await;
    let app = router(core, None);
    let server = |port| json!({ "host": "127.0.0.1", "port": port, "security": "none", "username": "me@example.test", "password": "pw" });
    let account = json!({ "name": "Work", "email": "me@example.test", "imap": server(143), "smtp": server(25) });

    let r = app.clone().oneshot(send("POST", "/api/accounts", json!({ "name": "Work" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(r).await["error"], "Invalid input");
    let r = app.clone().oneshot(send("POST", "/api/accounts", account)).await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    let a = json(r).await;
    let id = a["id"].as_str().unwrap().to_string();
    assert_eq!(a["identities"][0]["isDefault"], true);
    assert_eq!(
        a["imap"],
        json!({ "host": "127.0.0.1", "port": 143, "security": "none", "username": "me@example.test" })
    );
    assert!(a.get("password").is_none() && a["imap"].get("password").is_none());

    let ids = format!("/api/accounts/{id}/identities");
    let alias = json!({ "name": "Alias", "email": "alias@example.test" });
    assert_eq!(app.clone().oneshot(send("POST", &ids, alias.clone())).await.unwrap().status(), StatusCode::CREATED);
    let r = app.clone().oneshot(send("POST", &ids, alias)).await.unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(json(r).await, json!({ "error": "That address is already configured for this account" }));
    assert_eq!(json(app.clone().oneshot(get(&ids, None)).await.unwrap()).await.as_array().unwrap().len(), 2);

    let p =
        json(app.clone().oneshot(send("PATCH", "/api/prefs", json!({ "readReceipts": "never" }))).await.unwrap()).await;
    assert_eq!(p, json!({ "notifyNewMail": true, "readReceipts": "never" }));

    let r =
        app.clone().oneshot(Request::delete(format!("/api/accounts/{id}")).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(json(app.oneshot(get("/api/accounts", None)).await.unwrap()).await, json!([]));
}

/// A sender address's place for sent mail must be one of the account's folders; without one the answer has
/// no sentFolder field. No thanks to a shared mailbox is answered without asking the mail server.
#[tokio::test]
async fn sent_folders_and_shared_senders_have_routes() {
    use serde_json::json;
    let (core, _dir) = core().await;
    let app = router(core, None);
    let server = |port| json!({ "host": "127.0.0.1", "port": port, "security": "none", "username": "me@example.test", "password": "pw" });
    let a = json(
        app.clone()
            .oneshot(send(
                "POST",
                "/api/accounts",
                json!({ "name": "Work", "email": "me@example.test", "imap": server(143), "smtp": server(25) }),
            ))
            .await
            .unwrap(),
    )
    .await;
    let id = a["id"].as_str().unwrap().to_string();
    assert!(a["identities"][0].get("sentFolder").is_none());
    let ids = format!("/api/accounts/{id}/identities");
    let r = app
        .clone()
        .oneshot(send(
            "POST",
            &ids,
            json!({ "name": "Support", "email": "support@example.test", "sentFolder": "Shared/support/Sent" }),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(r).await, json!({ "error": "That folder isn't on the mail server" }));
    // "" is your own Sent
    let r = app.clone().oneshot(send("POST", &ids, json!({ "name": "Support", "email": "support@example.test", "sentFolder": "", "sharedRoot": "Shared/support" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::CREATED);
    assert!(json(r).await.get("sentFolder").is_none());
    let r = app
        .clone()
        .oneshot(send("POST", &format!("/api/accounts/{id}/shared-senders/decline"), json!({ "root": "Public/sales" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// The account's mail server name has a route of its own: read it, set it, and a name that isn't one is refused.
#[tokio::test]
async fn the_mail_server_name_has_a_route_of_its_own() {
    use serde_json::json;
    let (core, _dir) = core().await;
    let app = router(core, None);
    let server = |port| json!({ "host": "imap.example.test", "port": port, "security": "none", "username": "me@example.test", "password": "pw" });
    let a = json(
        app.clone()
            .oneshot(send(
                "POST",
                "/api/accounts",
                json!({ "name": "Work", "email": "me@example.test", "imap": server(143), "smtp": server(25) }),
            ))
            .await
            .unwrap(),
    )
    .await;
    let path = format!("/api/accounts/{}/authserv", a["id"].as_str().unwrap());
    let r = json(app.clone().oneshot(get(&path, None)).await.unwrap()).await;
    assert_eq!((&r["ids"], &r["host"], &r["suggestion"]), (&json!([]), &json!("imap.example.test"), &json!(null)));
    let r = app.clone().oneshot(send("PUT", &path, json!({ "ids": "mx.example.test" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await["ids"], json!(["mx.example.test"]));
    let r = app.clone().oneshot(send("PUT", &path, json!({ "ids": "mx example" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(app.oneshot(get("/api/accounts/nope/authserv", None)).await.unwrap().status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn follow_ups_and_muting_have_routes_of_their_own() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let send = |method: &str, path: &str, body: serde_json::Value| {
        Request::builder()
            .method(method)
            .uri(path)
            .header(TOKEN_HEADER, TOKEN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let r = app.clone().oneshot(get("/api/follow-ups", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await, serde_json::json!([]));
    // a message that isn't there, a time that isn't one, a reminder that isn't there
    let soon = brevduva_core::store::iso(brevduva_core::store::now_ms() + 86_400_000);
    let r = app
        .clone()
        .oneshot(send("POST", "/api/follow-ups", serde_json::json!({ "messageId": "1", "due": soon })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = app
        .clone()
        .oneshot(send(
            "POST",
            "/api/follow-ups",
            serde_json::json!({ "messageId": "1", "due": "2099-01-01T08:00:00.000Z" }),
        ))
        .await
        .unwrap();
    assert_eq!(json(r).await, serde_json::json!({ "error": "A reminder can be at most a year ahead" }));
    let r = app
        .clone()
        .oneshot(send("POST", "/api/follow-ups", serde_json::json!({ "messageId": "1", "due": "tomorrow" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app.clone().oneshot(send("DELETE", "/api/follow-ups/1", serde_json::json!({}))).await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // muting nothing changes nothing
    let r = app
        .clone()
        .oneshot(send("POST", "/api/threads/mute", serde_json::json!({ "messageIds": ["5"], "muted": true })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await, serde_json::json!({ "muted": true, "threads": 0, "archived": 0, "undo": null }));
    let r = app.oneshot(send("POST", "/api/threads/mute", serde_json::json!({ "threadIds": ["5"] }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn vips_and_their_smart_folder() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let send = |method: &str, path: &str, body: serde_json::Value| {
        Request::builder()
            .method(method)
            .uri(path)
            .header(TOKEN_HEADER, TOKEN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let r = app.clone().oneshot(get("/api/vips", Some(TOKEN))).await.unwrap();
    assert_eq!(json(r).await, serde_json::json!({ "vips": [], "total": 0, "unseen": 0 }));
    let r = app
        .clone()
        .oneshot(send("POST", "/api/vips", serde_json::json!({ "addresses": ["Ann@Y.test"], "name": "Ann" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await["vips"], serde_json::json!([{ "address": "ann@y.test", "name": "Ann" }]));
    let r = app.clone().oneshot(send("POST", "/api/vips", serde_json::json!({ "addresses": ["ann"] }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app.clone().oneshot(get("/api/vips/messages?filter=unread", Some(TOKEN))).await.unwrap();
    assert_eq!(json(r).await, serde_json::json!({ "items": [], "next": null }));
    let r = app.clone().oneshot(send("DELETE", "/api/vips/ann@y.test", serde_json::json!({}))).await.unwrap();
    assert_eq!(json(r).await["vips"], serde_json::json!([]));
    let r = app
        .clone()
        .oneshot(send("POST", "/api/desktop/notifications/reply", serde_json::json!({ "id": "1", "text": "" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app
        .oneshot(send("PATCH", "/api/desktop/notify", serde_json::json!({ "quiet": { "on": true } })))
        .await
        .unwrap();
    assert_eq!(json(r).await["quiet"]["on"], true);
}

#[tokio::test]
async fn the_screener_and_the_split_inbox() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let send = |method: &str, path: &str, body: serde_json::Value| {
        Request::builder()
            .method(method)
            .uri(path)
            .header(TOKEN_HEADER, TOKEN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let r = app.clone().oneshot(get("/api/screener", Some(TOKEN))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        json(r).await,
        serde_json::json!({ "splitInbox": false, "counts": { "important": 0, "newsletters": 0, "notifications": 0, "screener": 0 }, "senders": [] })
    );
    let r =
        app.clone().oneshot(send("PATCH", "/api/screener", serde_json::json!({ "splitInbox": true }))).await.unwrap();
    assert_eq!(json(r).await["splitInbox"], true);
    let r = app
        .clone()
        .oneshot(send("POST", "/api/screener", serde_json::json!({ "address": "Bo@Y.test", "decision": "yes" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await, serde_json::json!({ "address": "bo@y.test", "decision": "yes", "moved": 0, "undo": [] }));
    let r = app
        .clone()
        .oneshot(send("POST", "/api/screener", serde_json::json!({ "address": "bo", "decision": "yes" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app.clone().oneshot(send("DELETE", "/api/screener/bo@y.test", serde_json::json!({}))).await.unwrap();
    assert_eq!(json(r).await, serde_json::json!({ "address": "bo@y.test", "removed": true }));
    // a list keeps one tab
    let r = app.oneshot(get("/api/unified/messages?category=screener", Some(TOKEN))).await.unwrap();
    assert_eq!(json(r).await, serde_json::json!({ "items": [], "next": null }));
}

/// The smart features: off at first (a job is refused), turned on, a model chosen; jobs not known are 404.
#[tokio::test]
async fn smart_features_have_routes_of_their_own() {
    let (core, _dir) = core().await;
    let app = router(core, Some(TOKEN.into()));
    let send = |method: &str, path: &str, body: serde_json::Value| {
        Request::builder()
            .method(method)
            .uri(path)
            .header(TOKEN_HEADER, TOKEN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let s = json(app.clone().oneshot(get("/api/smart", Some(TOKEN))).await.unwrap()).await;
    assert_eq!(s["enabled"], false);
    assert!(s["models"].as_array().unwrap().iter().all(|m| m["licence"] == "Apache-2.0" && m["downloaded"] == false));
    let r = app
        .clone()
        .oneshot(send("POST", "/api/smart/jobs", serde_json::json!({ "kind": "query", "question": "mail from anna" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app
        .clone()
        .oneshot(send("PATCH", "/api/smart", serde_json::json!({ "enabled": true, "model": "qwen2.5-1.5b" })))
        .await
        .unwrap();
    assert_eq!(json(r).await["enabled"], true);
    let r = app.clone().oneshot(send("PATCH", "/api/smart", serde_json::json!({ "model": "other" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // the search model is never the one that answers
    let r = app
        .clone()
        .oneshot(send("PATCH", "/api/smart", serde_json::json!({ "model": "qwen3-embedding-0.6b" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // search by meaning: on, with its model not downloaded: nothing to search with
    let r =
        app.clone().oneshot(send("PATCH", "/api/smart/meaning", serde_json::json!({ "enabled": true }))).await.unwrap();
    let m = json(r).await;
    assert_eq!((m["enabled"].as_bool(), m["downloaded"].as_bool()), (Some(true), Some(false)));
    let r = app.clone().oneshot(get("/api/accounts/a/search/meaning?q=heating", Some(TOKEN))).await.unwrap();
    assert_eq!(json(r).await["available"], false);
    assert_eq!(app.clone().oneshot(get("/api/smart/meaning", None)).await.unwrap().status(), StatusCode::FORBIDDEN);
    // a meeting's files in Nextcloud: none without a Nextcloud
    let r = app.clone().oneshot(get("/api/nextcloud/meeting-files?title=Q1%20planning", Some(TOKEN))).await.unwrap();
    assert_eq!(json(r).await, serde_json::json!({ "connected": false, "files": [] }));
    assert_eq!(
        app.clone().oneshot(get("/api/nextcloud/meeting-files?title=x", None)).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    // on, with no model downloaded
    let r = app
        .clone()
        .oneshot(send("POST", "/api/smart/jobs", serde_json::json!({ "kind": "summary", "messageIds": ["1"] })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        app.clone().oneshot(get("/api/smart/jobs/nope", Some(TOKEN))).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.clone().oneshot(send("DELETE", "/api/smart/jobs/nope", serde_json::json!({}))).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.clone()
            .oneshot(send("POST", "/api/smart/models/nope/download", serde_json::json!({})))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    let r = app
        .clone()
        .oneshot(send("PUT", "/api/smart/file", serde_json::json!({ "path": "/no/such/model.gguf" })))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app.oneshot(send("POST", "/api/smart/download/cancel", serde_json::json!({}))).await.unwrap();
    assert_eq!(json(r).await["download"], serde_json::Value::Null);
}

/// A body has to say it is JSON: text/plain or a form (what a page elsewhere can send without asking first) is a 415 and
/// changes nothing. An empty body needs no type, and a charset may follow the type.
#[tokio::test]
async fn json_bodies_must_say_they_are_json() {
    use serde_json::json;
    let (core, _dir) = core().await;
    let app = router(core, None);
    let typed = |t: Option<&str>, body: &str| {
        let mut r = Request::builder().method("PATCH").uri("/api/prefs");
        if let Some(t) = t {
            r = r.header("content-type", t);
        }
        r.body(Body::from(body.to_string())).unwrap()
    };
    for t in [
        None,
        Some("text/plain"),
        Some("application/x-www-form-urlencoded"),
        Some("multipart/form-data; boundary=x"),
        Some("application/jsonx"),
    ] {
        let r = app.clone().oneshot(typed(t, r#"{"readReceipts":"never"}"#)).await.unwrap();
        assert_eq!(r.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE, "{t:?}");
        assert_eq!(json(r).await["error"], "The request's body must be JSON");
    }
    let prefs = json(app.clone().oneshot(get("/api/prefs", None)).await.unwrap()).await;
    assert_eq!(prefs["readReceipts"], "ask", "{prefs}");
    let r = app
        .clone()
        .oneshot(typed(Some("Application/JSON; charset=utf-8"), r#"{"readReceipts":"never"}"#))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(app.clone().oneshot(get("/api/prefs", None)).await.unwrap()).await["readReceipts"], "never");
    // no body: nothing to say
    let r = app.clone().oneshot(typed(None, "")).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = app.oneshot(send("PATCH", "/api/prefs", json!({ "readReceipts": "ask" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}
