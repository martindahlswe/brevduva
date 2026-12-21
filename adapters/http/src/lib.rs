//! The core behind the page's routes (`/api/...`): paths, JSON and the event stream, for one person. The app serves
//! them in-process; `brevduva-service` serves them on loopback, where every request has to carry the app's token.
//!
//! So far: the health check, who is asking (`/api/auth/me`) and the live updates (`/api/events`) (step 1); accounts,
//! identities, preferences, the add-account form's server lookup and the Nextcloud address (step 2, [`routes`]).

mod compress;
mod routes;
pub mod web;

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use brevduva_core::Core;
use futures_util::stream;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

/// The header the app's own requests carry its token in.
pub const TOKEN_HEADER: &str = "x-brevduva-desktop";
/// Open live-update streams at once (each window has one); more get a 429.
pub const MAX_STREAMS: usize = 10;

pub(crate) struct App {
    pub(crate) core: Core,
    token: Option<String>,
    streams: AtomicUsize,
}

/// The routes, over `core`. With a `token` (at least 32 characters) every request must carry it in
/// [`TOKEN_HEADER`]; without one (tests of the routes themselves) none needs to.
pub fn router(core: Core, token: Option<String>) -> Router {
    router_with_page(core, token, None)
}

/// The routes, and with `web` (the web build's folder) the page too, from the same origin, as the app serves it.
pub fn router_with_page(core: Core, token: Option<String>, web: Option<std::path::PathBuf>) -> Router {
    if let Some(t) = &token {
        assert!(t.len() >= 32, "the app's token must be at least 32 characters");
    }
    let app = Arc::new(App { core, token, streams: AtomicUsize::new(0) });
    Router::new()
        .route("/api/health", get(health))
        .route("/api/auth/me", get(me))
        .route("/api/events", get(events))
        .route("/api/alerts", get(alerts))
        .route("/api/accounts", get(routes::accounts).post(routes::add_account))
        .route("/api/accounts/test", post(routes::test_servers))
        .route("/api/accounts/{id}", patch(routes::update_account).delete(routes::remove_account))
        .route("/api/accounts/{id}/identities", get(routes::identities).post(routes::add_identity))
        .route(
            "/api/accounts/{id}/identities/{identity}",
            patch(routes::update_identity).delete(routes::remove_identity),
        )
        // shared mailboxes you can read, offered as sender addresses (core/src/shared_senders.rs)
        .route("/api/accounts/{id}/shared-senders", get(routes::shared_senders))
        .route("/api/accounts/{id}/shared-senders/decline", post(routes::decline_shared_sender))
        .route("/api/prefs", get(routes::prefs).patch(routes::set_prefs))
        // crash reports kept on this computer (core/src/crash.rs): the one to offer, the page's own, and handled
        .route("/api/crash-report", get(routes::crash_report).post(routes::record_crash))
        .route("/api/crash-report/handled", post(routes::crash_handled))
        .route("/api/accounts/{id}/sync", post(routes::sync_account))
        .route("/api/accounts/{id}/sync-window", get(routes::sync_window).put(routes::set_sync_window))
        .route("/api/accounts/{id}/watch", get(routes::watching).put(routes::set_watching))
        .route("/api/accounts/{id}/folders", get(routes::folders).post(routes::create_folder))
        .route("/api/folders/{id}", get(routes::folder).patch(routes::rename_folder).delete(routes::delete_folder))
        .route("/api/folders/{id}/acl", get(routes::folder_acl).put(routes::share_folder))
        .route("/api/folders/{id}/acl/{user}", delete(routes::unshare_folder))
        .route("/api/accounts/{id}/sieve", get(routes::sieve).put(routes::set_sieve))
        .route("/api/accounts/{id}/sieve/disable", post(routes::disable_sieve))
        .route("/api/accounts/{id}/sieve/connection", put(routes::set_sieve_connection))
        .route("/api/accounts/{id}/sieve/route", put(routes::set_sieve_route))
        .route("/api/accounts/{id}/sieve/nextcloud", post(routes::enable_nc_sieve))
        .route("/api/accounts/{id}/sieve/script", get(routes::sieve_script))
        // files of up to 30 MB (base64 in JSON)
        .route(
            "/api/accounts/{id}/keys/import",
            post(routes::import_keys).layer(axum::extract::DefaultBodyLimit::max(30 * 1024 * 1024)),
        )
        .route("/api/accounts/{id}/keys", get(routes::keys))
        .route("/api/keys/{id}", delete(routes::remove_key))
        .route("/api/accounts/{id}/keys/create", post(routes::create_key))
        .route("/api/keys/{id}/backup", get(routes::key_backup))
        .route("/api/accounts/{id}/encryption", get(routes::encryption).patch(routes::set_encryption))
        .route("/api/accounts/{id}/encryption/publish", get(routes::wks_status).post(routes::wks_publish))
        .route("/api/accounts/{id}/security", get(routes::security))
        .route("/api/messages/{id}/security/save-key", post(routes::save_signer_key))
        .route("/api/folders/{id}/sync", post(routes::sync_folder))
        .route("/api/folders/{id}/sync-older", post(routes::sync_older))
        .route("/api/sync/status", get(routes::sync_status))
        .route("/api/idle", get(routes::idle))
        .route("/api/folders/{id}/messages", get(routes::messages))
        .route("/api/threads/{id}", get(routes::thread))
        .route("/api/accounts/{id}/search", get(routes::search))
        .route("/api/accounts/{id}/search/meaning", get(routes::search_meaning))
        .route("/api/accounts/{id}/index", get(routes::index_status).patch(routes::set_index))
        .route("/api/accounts/{id}/offline", get(routes::offline).put(routes::set_offline))
        .route("/api/accounts/{id}/authserv", get(routes::authserv).put(routes::set_authserv))
        .route("/api/data-key/notice", get(routes::data_key_notice).post(routes::data_key_notice_seen))
        .route("/api/dav/accounts", get(routes::dav_accounts).post(routes::add_dav_account))
        .route("/api/dav/accounts/{id}", patch(routes::update_dav_account).delete(routes::remove_dav_account))
        .route("/api/dav/accounts/{id}/refresh", post(routes::refresh_dav_account))
        .route("/api/dav/collections/{id}", patch(routes::update_collection))
        .route("/api/contacts", get(routes::contacts))
        .route("/api/addressbook/books", get(routes::address_books))
        .route("/api/addressbook/cards", get(routes::address_cards).post(routes::add_card))
        .route("/api/addressbook/card", get(routes::address_card).put(routes::update_card).delete(routes::remove_card))
        .route("/api/addressbook/card/groups", patch(routes::card_groups))
        .route("/api/addressbook/groups", get(routes::find_groups).post(routes::add_group))
        .route("/api/addressbook/group", patch(routes::update_group))
        .route("/api/addressbook/teams", get(routes::teams))
        .route("/api/addressbook/photo", get(routes::card_photo))
        .route("/api/addressbook/photos", get(routes::contact_photos))
        .route("/api/addressbook/duplicates", get(routes::duplicate_cards))
        .route("/api/addressbook/merge", post(routes::merge_cards))
        .route("/api/addressbook/restore", post(routes::restore_cards))
        .route("/api/addressbook/export", get(routes::export_cards))
        // a .vcf file with many photos can be large
        .route(
            "/api/addressbook/import",
            post(routes::import_cards).layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route("/api/calendar/calendars", get(routes::calendars))
        .route("/api/calendar/events", get(routes::calendar_events).post(routes::add_event))
        .route("/api/calendar/event", patch(routes::update_event).delete(routes::remove_event))
        .route("/api/calendar/event/answer", post(routes::answer_event))
        .route("/api/calendar/event/telling", get(routes::event_telling))
        .route("/api/calendar/event/export", get(routes::export_event))
        .route("/api/calendar/calendars/{id}", patch(routes::update_calendar))
        .route("/api/calendar/calendars/{id}/export", get(routes::export_calendar))
        .route("/api/calendar/freebusy", post(routes::free_busy))
        // .ics files of up to 30 MB
        .route(
            "/api/calendar/import",
            post(routes::import_events).layer(axum::extract::DefaultBodyLimit::max(30 * 1024 * 1024)),
        )
        .route("/api/calendar/settings", get(routes::calendar_settings).patch(routes::set_calendar_settings))
        .route("/api/calendar/subscriptions", get(routes::subscriptions).post(routes::add_subscription))
        .route(
            "/api/calendar/subscriptions/{id}",
            patch(routes::rename_subscription).delete(routes::remove_subscription),
        )
        .route("/api/calendar/subscriptions/{id}/refresh", post(routes::refresh_subscription))
        .route("/api/calendar/calendars/{id}/sharing", get(routes::calendar_sharing).post(routes::share_calendar))
        .route("/api/calendar/calendars/{id}/publish", post(routes::publish_calendar))
        .route("/api/calendar/calendars/{id}/sharees", get(routes::calendar_sharees))
        .route("/api/calendar/booking", get(routes::booking_pages))
        .route("/api/tasks/lists", get(routes::task_lists))
        .route("/api/tasks/lists/{id}", patch(routes::set_task_list))
        .route("/api/tasks", get(routes::tasks).post(routes::add_task))
        .route("/api/tasks/{id}", patch(routes::update_task).delete(routes::remove_task))
        .route("/api/smart", get(routes::smart).patch(routes::set_smart))
        .route("/api/smart/meaning", get(routes::meaning).patch(routes::set_meaning))
        .route("/api/smart/file", put(routes::smart_file))
        .route("/api/smart/models/{id}", delete(routes::delete_model))
        .route("/api/smart/models/{id}/download", post(routes::download_model))
        .route("/api/smart/download/pause", post(routes::pause_download))
        .route("/api/smart/download/cancel", post(routes::cancel_download))
        .route("/api/smart/jobs", post(routes::start_smart_job))
        .route("/api/smart/jobs/{id}", get(routes::smart_job).delete(routes::cancel_smart_job))
        .route(
            "/api/accounts/{id}/calendar",
            get(routes::invite_calendar).put(routes::set_invite_calendar).delete(routes::stop_invite_import),
        )
        .route("/api/accounts/{id}/calendar/collection", put(routes::set_invite_collection))
        .route("/api/accounts/{id}/calendar/discover", post(routes::discover_invite_calendars))
        .route("/api/accounts/{id}/calendar/sync", post(routes::sync_invite_answers))
        .route("/api/messages/{id}/invite", get(routes::message_invite))
        .route("/api/messages/{id}/invite/add", post(routes::add_invite))
        .route("/api/messages/{id}/invite/answer", post(routes::answer_invite))
        .route("/api/messages/bulk", post(routes::bulk))
        .route("/api/undo/{token}", post(routes::undo))
        .route("/api/threads/mute", post(routes::mute))
        .route("/api/follow-ups", get(routes::follow_ups).post(routes::add_follow_up))
        .route("/api/follow-ups/{id}", delete(routes::cancel_follow_up))
        .route("/api/pending", get(routes::pending))
        .route("/api/unified/messages", get(routes::unified))
        // VIPs, and their smart folder
        .route("/api/vips", get(routes::vips).post(routes::add_vips))
        .route("/api/vips/messages", get(routes::vip_messages))
        .route("/api/vips/{address}", delete(routes::remove_vip))
        .route("/api/unified/counts", get(routes::smart_counts))
        // the split inbox: its tabs' counts, the senders in the Screener, and what you decide about them
        .route("/api/screener", get(routes::screener).post(routes::decide).patch(routes::set_split_inbox))
        .route("/api/screener/{address}", delete(routes::undecide))
        .route("/api/accounts/{id}/labels", get(routes::labels).post(routes::add_label))
        .route("/api/accounts/{id}/labels/{slug}", patch(routes::update_label).delete(routes::remove_label))
        .route("/api/accounts/{id}/saved-searches", get(routes::saved_searches).post(routes::add_saved_search))
        .route("/api/accounts/{id}/saved-searches/{sid}", delete(routes::remove_saved_search))
        .route("/api/messages/{id}", get(routes::message).patch(routes::set_flags).delete(routes::delete_message))
        .route("/api/messages/{id}/source", get(routes::message_source))
        .route("/api/messages/{id}/attachments/{idx}", get(routes::message_attachment))
        .route("/api/messages/{id}/attachments/{idx}/save-to-nextcloud", post(routes::save_to_nextcloud))
        .route("/api/messages/{id}/task", post(routes::message_task))
        .route("/api/messages/{id}/filter", get(routes::filter_hints))
        .route("/api/messages/{id}/event", post(routes::message_event))
        .route("/api/messages/{id}/talk", post(routes::message_talk))
        .route("/api/nextcloud", get(routes::nextcloud_status).delete(routes::nextcloud_disconnect))
        .route("/api/nextcloud/connect", post(routes::nextcloud_connect))
        .route("/api/nextcloud/connect/poll", post(routes::nextcloud_poll))
        .route("/api/nextcloud/connect-password", post(routes::nextcloud_connect_password))
        .route("/api/nextcloud/connections/{id}", patch(routes::nextcloud_change))
        .route("/api/nextcloud/accounts/{id}", put(routes::set_account_nextcloud))
        .route("/api/nextcloud/files", get(routes::nextcloud_files))
        .route("/api/nextcloud/meeting-files", get(routes::nextcloud_meeting_files))
        .route("/api/nextcloud/files/attach", post(routes::nextcloud_attach))
        .route("/api/nextcloud/integrations", get(routes::nextcloud_integrations))
        .route("/api/nextcloud/calendars", get(routes::nextcloud_calendars))
        .route("/api/nextcloud/talk/rooms", get(routes::talk_rooms))
        .route("/api/nextcloud/talk/direct", post(routes::talk_direct))
        .route("/api/nextcloud/people", get(routes::nextcloud_people))
        .route("/api/nextcloud/talk/meeting", post(routes::talk_meeting))
        .route(
            "/api/nextcloud/talk/meeting/{token}",
            get(routes::talk_meeting_get).patch(routes::talk_meeting_change).delete(routes::talk_meeting_delete),
        )
        .route("/api/nextcloud/contacts/known", get(routes::nextcloud_contact_known))
        .route("/api/nextcloud/contacts", post(routes::nextcloud_add_contact))
        .route("/api/messages/{id}/move", post(routes::move_message))
        .route("/api/messages/{id}/unsubscribe", post(routes::unsubscribe))
        .route("/api/messages/{id}/receipt", post(routes::receipt))
        .route("/api/messages/{id}/draft", get(routes::load_draft))
        .route("/api/accounts/{id}/send", post(routes::send))
        .route("/api/accounts/{id}/drafts", post(routes::save_draft))
        .route("/api/accounts/{id}/drafts/{uid}", delete(routes::remove_draft))
        .route("/api/outbox", get(routes::outbox))
        .route("/api/outbox/{id}", delete(routes::remove_outbox))
        .route("/api/outbox/{id}/cancel", post(routes::cancel_outbox))
        .route("/api/outbox/{id}/send-now", post(routes::send_outbox_now))
        .route("/api/templates", get(routes::templates).post(routes::add_template))
        .route("/api/templates/{id}", patch(routes::update_template).delete(routes::remove_template))
        .route("/api/uploads", post(routes::upload).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/uploads/{id}", get(routes::get_upload).delete(routes::remove_upload))
        .route("/api/image-senders", get(routes::image_senders).post(routes::add_image_sender))
        .route("/api/image-senders/{sender}", delete(routes::remove_image_sender))
        .route("/api/mail-presets", get(routes::mail_presets))
        .route("/api/mail-presets/lookup", get(routes::lookup_servers))
        .route("/api/desktop/unread", get(routes::desktop_unread))
        .route(
            "/api/desktop/nextcloud",
            get(routes::nextcloud).put(routes::set_nextcloud).delete(routes::forget_nextcloud),
        )
        // the desktop app's notifications: new mail, its buttons, event reminders, and their settings
        .route("/api/desktop/notifications", post(routes::desktop_notifications))
        .route("/api/desktop/notifications/act", post(routes::notification_action))
        .route("/api/desktop/notifications/reply", post(routes::quick_reply))
        .route("/api/desktop/notify", get(routes::notify_settings).patch(routes::set_notify_settings))
        .route("/api/desktop/reminders", post(routes::desktop_reminders))
        .route("/api/desktop/reminders/snooze", post(routes::snooze_reminder))
        // the desktop app's system-wide New Message shortcut
        .route("/api/desktop/quick-compose", get(routes::quick_compose).patch(routes::set_quick_compose))
        // mail in the system's search (macOS Spotlight), switched on here; the app does the indexing (spotlight.rs)
        .route("/api/desktop/spotlight", get(routes::spotlight).patch(routes::set_spotlight))
        .fallback(move |req: Request| async move {
            match web {
                Some(root) => web::page(root, req).await,
                None => not_found().await,
            }
        })
        // JSON bodies (a message with pictures in its text included); uploads read their own, larger, limit
        .layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024))
        .layer(middleware::from_fn(compress::compress))
        .layer(middleware::from_fn_with_state(app.clone(), from_the_app))
        .layer(middleware::from_fn(web::headers))
        .with_state(app)
}

/// Refuses requests without the app's token (when there is one: `brevduva-service`).
async fn from_the_app(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    if let Some(want) = &app.token {
        let got = req.headers().get(TOKEN_HEADER).map(HeaderValue::as_bytes).unwrap_or_default();
        if !same(got, want.as_bytes()) {
            return error(StatusCode::FORBIDDEN, "This request did not come from the app", Some("desktop"));
        }
    }
    next.run(req).await
}

/// Compares in time that doesn't depend on where they differ (only on the length, which isn't secret).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// An error as the page reads one: `{ "error": ..., "code"?: ... }`.
pub(crate) fn error(status: StatusCode, message: &str, code: Option<&str>) -> Response {
    let body = match code {
        Some(c) => json!({ "error": message, "code": c }),
        None => json!({ "error": message }),
    };
    (status, Json(body)).into_response()
}

async fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "Not Found", None)
}

async fn health(State(app): State<Arc<App>>) -> Response {
    match app.core.health().await {
        Ok(h) => Json(json!({ "ok": true, "version": h.version })).into_response(),
        Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, &e.to_string(), None),
    }
}

/// One person on their own computer: no sign-in.
async fn me(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    Json(json!({ "authRequired": false, "user": null, "desktop": app.token.is_some() }))
}

/// Counts an open stream for as long as it lives.
struct Open(Arc<App>);
impl Drop for Open {
    fn drop(&mut self) {
        self.0.streams.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The live updates, as server-sent events: `retry: 3000` first, then each event as `data: <json>`, and a comment every
/// 25 seconds so nothing in between closes a quiet connection. A window that falls too far behind is disconnected,
/// reconnects and reloads.
async fn events(State(app): State<Arc<App>>) -> Response {
    if app.streams.fetch_add(1, Ordering::SeqCst) >= MAX_STREAMS {
        app.streams.fetch_sub(1, Ordering::SeqCst);
        let mut r = error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many open Mail windows. Close some to get live updates in this one.",
            None,
        );
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return r;
    }
    let open = Open(app.clone());
    let rx = app.core.events();
    let first = stream::once(async { Ok::<_, Infallible>(SseEvent::default().retry(Duration::from_secs(3))) });
    let rest = stream::unfold((rx, open), |(mut rx, open)| async move {
        match rx.recv().await {
            Ok(e) => {
                let data = serde_json::to_string(&e).expect("events serialise");
                Some((Ok::<_, Infallible>(SseEvent::default().data(data)), (rx, open)))
            }
            Err(RecvError::Lagged(_) | RecvError::Closed) => None,
        }
    });
    let mut r = Sse::new(stream::StreamExt::chain(first, rest))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(25)).text("keep-alive"))
        .into_response();
    // no caching or transforming, and no buffering in a proxy
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-transform"));
    r.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    r
}

/// What the mail servers asked to show the user in this run (the same JSON as their events), for a window that
/// starts listening after they came.
async fn alerts(State(app): State<Arc<App>>) -> Response {
    axum::Json(app.core.server_alerts()).into_response()
}

/// Serves `router` on `listener` until `stop` finishes.
pub async fn serve(
    listener: tokio::net::TcpListener,
    router: Router,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router).with_graceful_shutdown(stop).await
}
