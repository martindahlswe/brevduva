//! Step 2's routes: accounts, identities, preferences, the server lookup and the Nextcloud address. Each one is a thin
//! wrapper: read the request, call the core, answer in the JSON the page reads.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use brevduva_core::accounts::{AccountInput, AccountUpdate, IdentityInput, TestInput};
use brevduva_core::settings::PrefsPatch;
use brevduva_core::shared_senders::Answer;
use brevduva_core::{Error, Issue, Refusal};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::{App, error};

type Shared = State<Arc<App>>;

/// A JSON body; one that doesn't fit is a 400 "Invalid input". A body has to say it is JSON (415 otherwise): a page
/// elsewhere can send text/plain or a form to the app without asking first, but not JSON.
pub(crate) struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Response> {
        let json = says_json(req.headers().get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()));
        let bytes = Bytes::from_request(req, state).await.map_err(IntoResponse::into_response)?;
        if !bytes.is_empty() && !json {
            return Err(error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "The request's body must be JSON", None));
        }
        let bytes = if bytes.is_empty() { Bytes::from_static(b"{}") } else { bytes };
        serde_json::from_slice(&bytes)
            .map(Body)
            .map_err(|e| fail(Error::Invalid(vec![Issue { path: Vec::new(), message: e.to_string() }])))
    }
}

/// Whether a Content-Type is application/json (a charset or other parameter may follow).
fn says_json(content_type: Option<&str>) -> bool {
    content_type.and_then(|t| t.split(';').next()).is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
}

/// The core's refusal as the page reads it.
fn fail(e: Error) -> Response {
    match e {
        Error::Invalid(issues) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid input", "issues": issues }))).into_response()
        }
        Error::Refused(why, message) => {
            let status = match why {
                Refusal::BadInput => StatusCode::BAD_REQUEST,
                Refusal::NotFound => StatusCode::NOT_FOUND,
                Refusal::Conflict => StatusCode::CONFLICT,
                Refusal::TooMany => StatusCode::TOO_MANY_REQUESTS,
                Refusal::Unavailable | Refusal::Lost => StatusCode::BAD_GATEWAY,
                Refusal::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                Refusal::Forbidden => StatusCode::FORBIDDEN,
                Refusal::Gone => StatusCode::GONE,
                Refusal::Offline => StatusCode::SERVICE_UNAVAILABLE,
            };
            error(status, &message, None)
        }
        // unexpected failures don't reveal internals to the page; they go to the log
        e => {
            brevduva_core::note!("{e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong on the server", None)
        }
    }
}

fn answer<T: serde::Serialize>(r: Result<T, Error>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => fail(e),
    }
}

fn created<T: serde::Serialize>(r: Result<T, Error>) -> Response {
    match r {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => fail(e),
    }
}

fn gone(r: Result<(), Error>) -> Response {
    match r {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => fail(e),
    }
}

/// The newest crash report not yet handled (null when there is none). Kept on this computer; nothing is sent anywhere.
pub(crate) async fn crash_report() -> Response {
    Json(brevduva_core::crash::pending()).into_response()
}

#[derive(Deserialize)]
pub(crate) struct PageError {
    #[serde(default)]
    message: String,
    #[serde(default)]
    stack: String,
}

/// The page's error boundary caught an error that blanked a window: written down as a crash report.
pub(crate) async fn record_crash(Body(e): Body<PageError>) -> Response {
    let written = brevduva_core::crash::record_page_error(&e.message, &e.stack);
    Json(json!({ "written": written })).into_response()
}

#[derive(Deserialize)]
pub(crate) struct Handled {
    name: String,
}

/// The report was read and put away, or reported: not offered again.
pub(crate) async fn crash_handled(Body(h): Body<Handled>) -> Response {
    brevduva_core::crash::handled(&h.name);
    StatusCode::NO_CONTENT.into_response()
}

pub(crate) async fn accounts(State(app): Shared) -> Response {
    answer(app.core.accounts().await)
}

pub(crate) async fn add_account(State(app): Shared, Body(a): Body<AccountInput>) -> Response {
    created(app.core.add_account(a).await)
}

pub(crate) async fn update_account(
    State(app): Shared,
    Path(id): Path<String>,
    Body(a): Body<AccountUpdate>,
) -> Response {
    answer(app.core.update_account(&id, a).await)
}

pub(crate) async fn remove_account(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.remove_account(&id).await)
}

pub(crate) async fn test_servers(State(app): Shared, Body(t): Body<TestInput>) -> Response {
    answer(app.core.test_servers(t).await)
}

pub(crate) async fn identities(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.identities(&id).await)
}

pub(crate) async fn add_identity(State(app): Shared, Path(id): Path<String>, Body(b): Body<IdentityInput>) -> Response {
    created(app.core.add_identity(&id, IdentityInput { is_default: None, ..b }).await)
}

pub(crate) async fn update_identity(
    State(app): Shared,
    Path((id, identity)): Path<(String, String)>,
    Body(b): Body<IdentityInput>,
) -> Response {
    answer(app.core.update_identity(&id, &identity, b).await)
}

pub(crate) async fn remove_identity(State(app): Shared, Path((id, identity)): Path<(String, String)>) -> Response {
    gone(app.core.remove_identity(&id, &identity).await)
}

pub(crate) async fn shared_senders(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.shared_sender_suggestions(&id).await)
}

pub(crate) async fn decline_shared_sender(
    State(app): Shared,
    Path(id): Path<String>,
    Body(a): Body<Answer>,
) -> Response {
    gone(app.core.decline_shared_sender(&id, a).await)
}

pub(crate) async fn prefs(State(app): Shared) -> Response {
    answer(app.core.prefs().await)
}

pub(crate) async fn set_prefs(State(app): Shared, Body(p): Body<PrefsPatch>) -> Response {
    answer(app.core.set_prefs(p).await)
}

pub(crate) async fn mail_presets(State(app): Shared) -> Response {
    Json(app.core.mail_presets()).into_response()
}

#[derive(Deserialize)]
pub(crate) struct Email {
    #[serde(default)]
    email: String,
}

pub(crate) async fn lookup_servers(State(app): Shared, Query(q): Query<Email>) -> Response {
    answer(app.core.lookup_servers(&q.email).await)
}

pub(crate) async fn desktop_unread(State(app): Shared) -> Response {
    answer(app.core.desktop_unread().await)
}

pub(crate) async fn nextcloud(State(app): Shared) -> Response {
    answer(app.core.nextcloud().await)
}

#[derive(Deserialize)]
pub(crate) struct Url {
    url: String,
}

pub(crate) async fn set_nextcloud(State(app): Shared, Body(u): Body<Url>) -> Response {
    answer(app.core.set_nextcloud(&u.url).await)
}

pub(crate) async fn forget_nextcloud(State(app): Shared) -> Response {
    gone(app.core.forget_nextcloud().await)
}

// --- step 3: the mirror ---

/// Starts in the background; the page hears of what changed on the event stream.
pub(crate) async fn sync_account(State(app): Shared, Path(id): Path<String>) -> Response {
    let core = app.core.clone();
    tokio::spawn(async move {
        if let Err(e) = core.sync_account(&id).await {
            brevduva_core::note!("account sync failed: {e}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "started": true }))).into_response()
}

pub(crate) async fn sync_window(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.sync_window(&id).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Window {
    months: Option<i64>,
    #[serde(default)]
    load_now: bool,
}

pub(crate) async fn set_sync_window(State(app): Shared, Path(id): Path<String>, Body(w): Body<Window>) -> Response {
    if let Err(e) = app.core.set_sync_window(&id, w.months).await {
        return fail(e);
    }
    // bring in everything still on the server, one folder after another in the background
    let started = if w.load_now { app.core.load_all_older(&id).await.unwrap_or(0) } else { 0 };
    Json(json!({ "ok": true, "started": started })).into_response()
}

pub(crate) async fn watching(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.watching(&id).await)
}

#[derive(Deserialize)]
pub(crate) struct Watch {
    extra: u8,
}

pub(crate) async fn set_watching(State(app): Shared, Path(id): Path<String>, Body(w): Body<Watch>) -> Response {
    answer(app.core.set_watching(&id, w.extra).await)
}

pub(crate) async fn folders(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.folders(&id).await)
}

pub(crate) async fn folder(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.folder(&id).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IfStale {
    if_stale: Option<String>,
}

/// Opening a folder (`?ifStale=1`): nothing to do when it was synced moments ago. Refresh syncs it always.
pub(crate) async fn sync_folder(State(app): Shared, Path(id): Path<String>, Query(q): Query<IfStale>) -> Response {
    if q.if_stale.as_deref() == Some("1") && app.core.folder_is_fresh(&id, 20).await.unwrap_or(false) {
        return Json(json!({ "started": false })).into_response();
    }
    // an Inbox that its IDLE connection keeps up to date needs nothing either
    if q.if_stale.as_deref() == Some("1")
        && let Ok(f) = app.core.folder(&id).await
        && f.special_use.as_deref() == Some("\\Inbox")
        && f.sync_error.is_none()
        && f.last_synced_at.is_some()
        && app.core.is_idle_healthy(&f.account_id)
    {
        return Json(json!({ "started": false })).into_response();
    }
    let core = app.core.clone();
    tokio::spawn(async move {
        if let Err(e) = core.sync_folder(&id).await {
            brevduva_core::note!("folder sync failed: {e}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "started": true }))).into_response()
}

pub(crate) async fn messages(
    State(app): Shared,
    Path(id): Path<String>,
    Query(q): Query<brevduva_core::messages::ListQuery>,
) -> Response {
    answer(app.core.messages(&id, q).await)
}

/// Search; when the page gives up waiting (a newer search replaced this one), its older-mail pull is dropped too.
pub(crate) async fn search(
    State(app): Shared,
    Path(id): Path<String>,
    Query(q): Query<brevduva_core::search::SearchQuery>,
) -> Response {
    let mut guard = brevduva_core::search::Abandon::new(&app.core);
    let out = app.core.search(&id, q, Some(&mut guard)).await;
    guard.finished = true;
    answer(out)
}

pub(crate) async fn index_status(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.index_status(&id).await)
}

pub(crate) async fn set_index(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): Body<serde_json::Value>,
) -> Response {
    answer(app.core.set_index(&id, input).await)
}

/// What the account keeps for reading offline.
pub(crate) async fn offline(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.offline(&id).await)
}

pub(crate) async fn set_offline(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): Body<brevduva_core::reading::Offline>,
) -> Response {
    answer(app.core.set_offline(&id, input).await)
}

/// The account's mail server name (whose sender checks are believed), and a suggestion when none is set.
pub(crate) async fn authserv(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.authserv(&id).await)
}

pub(crate) async fn set_authserv(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): Body<serde_json::Value>,
) -> Response {
    answer(app.core.set_authserv(&id, input).await)
}

/// Whether the window should say that the data key stays in a file (once), and that it has.
pub(crate) async fn data_key_notice(State(app): Shared) -> Response {
    answer(app.core.data_key_notice().await)
}

pub(crate) async fn data_key_notice_seen(State(app): Shared) -> Response {
    answer(app.core.data_key_notice_seen().await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InFolder {
    folder_id: Option<String>,
    /// `1`: each message carries the start of its text, as in a folder's list.
    preview: Option<String>,
}

/// One conversation, oldest first.
pub(crate) async fn thread(State(app): Shared, Path(id): Path<String>, Query(q): Query<InFolder>) -> Response {
    answer(app.core.thread(&id, q.folder_id.as_deref(), q.preview.as_deref() == Some("1")).await)
}

#[derive(Deserialize)]
pub(crate) struct Older {
    count: Option<serde_json::Value>,
}

/// Brings in older mail that the first sync left on the server: `count` messages (100 to 50000, 5000 by default) or
/// `"all"`.
pub(crate) async fn sync_older(State(app): Shared, Path(id): Path<String>, Body(o): Body<Older>) -> Response {
    let count = match &o.count {
        Some(serde_json::Value::String(s)) if s == "all" => None,
        Some(v) => Some(
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                .filter(|n| *n != 0.0 && n.is_finite())
                .unwrap_or(5000.0)
                .clamp(100.0, 50000.0) as usize,
        ),
        None => Some(5000),
    };
    match app.core.load_older(&id, count).await {
        Ok(added) => Json(json!({ "added": added })).into_response(),
        Err(e) => fail(e),
    }
}

pub(crate) async fn sync_status(State(app): Shared) -> Response {
    Json(app.core.sync_status()).into_response()
}

pub(crate) async fn idle(State(app): Shared) -> Response {
    Json(app.core.idle_status()).into_response()
}

// ---- reading a message (phase 2 step 4) ----

pub(crate) async fn message(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.message(&id).await)
}

#[derive(Deserialize)]
pub(crate) struct SourceQuery {
    download: Option<String>,
}

/// A Content-Disposition for a name someone else chose: an ASCII fallback that can't break the header, and the exact
/// name as RFC 5987 filename*.
fn content_disposition(kind: &str, filename: &str) -> String {
    let name: String = filename.replace(['\r', '\n'], " ");
    let name = name.trim();
    let name = if name.is_empty() { "attachment" } else { name };
    let ascii: String =
        name.chars().map(|c| if (' '..='~').contains(&c) && c != '"' && c != '\\' { c } else { '_' }).collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' => encoded.push(b as char),
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

fn file(status: StatusCode, headers: Vec<(&'static str, String)>, body: Vec<u8>) -> Response {
    let mut r = (status, body).into_response();
    for (k, v) in headers {
        if let Ok(v) = axum::http::HeaderValue::from_str(&v) {
            r.headers_mut().insert(k, v);
        }
    }
    r
}

pub(crate) async fn message_source(
    State(app): Shared,
    Path(id): Path<String>,
    Query(q): Query<SourceQuery>,
) -> Response {
    if q.download.as_deref().is_some_and(|d| !d.is_empty()) {
        return match app.core.message_eml(&id).await {
            Ok((name, raw)) => file(
                StatusCode::OK,
                vec![
                    ("content-type", "message/rfc822".into()),
                    ("content-disposition", format!("attachment; filename=\"{name}.eml\"")),
                    ("x-content-type-options", "nosniff".into()),
                ],
                raw,
            ),
            Err(e) => fail(e),
        };
    }
    answer(app.core.message_source(&id).await)
}

#[derive(Deserialize)]
pub(crate) struct AttachmentQuery {
    inline: Option<String>,
}

/// Kinds that can't run script in the page: only these are shown inline, everything else downloads.
fn previewable(content_type: &str) -> bool {
    let t = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    matches!(
        t.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/jpg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/avif"
            | "application/pdf"
            | "text/plain"
            | "text/csv"
            | "text/markdown"
            | "audio/mpeg"
            | "audio/mp4"
            | "audio/ogg"
            | "audio/wav"
            | "audio/webm"
            | "video/mp4"
            | "video/webm"
            | "video/ogg"
    )
}

pub(crate) async fn message_attachment(
    State(app): Shared,
    Path((id, idx)): Path<(String, String)>,
    Query(q): Query<AttachmentQuery>,
) -> Response {
    let Ok(idx) = idx.parse::<usize>() else { return error(StatusCode::NOT_FOUND, "No such attachment", None) };
    let a = match app.core.message_attachments(&id, Some(idx)).await {
        Ok(mut files) if !files.is_empty() => files.remove(0),
        Ok(_) => return error(StatusCode::NOT_FOUND, "No such attachment", None),
        Err(e) => return fail(e),
    };
    if q.inline.as_deref() == Some("1") && previewable(&a.content_type) {
        let kind = if a.content_type.to_ascii_lowercase().starts_with("text/") {
            "text/plain; charset=utf-8".to_string()
        } else {
            a.content_type.clone()
        };
        return file(
            StatusCode::OK,
            vec![
                ("content-type", kind),
                ("content-disposition", content_disposition("inline", &a.filename)),
                ("x-content-type-options", "nosniff".into()),
                (
                    "content-security-policy",
                    "default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self'".into(),
                ),
            ],
            a.content,
        );
    }
    // downloaded as plain bytes: the sender's type never reaches the page from here
    file(
        StatusCode::OK,
        vec![
            ("content-type", "application/octet-stream".into()),
            ("content-disposition", content_disposition("attachment", &a.filename)),
            ("x-content-type-options", "nosniff".into()),
        ],
        a.content,
    )
}

pub(crate) async fn set_flags(
    State(app): Shared,
    Path(id): Path<String>,
    Body(f): Body<brevduva_core::reading::FlagsInput>,
) -> Response {
    answer(app.core.set_flags(&id, f).await)
}

#[derive(Deserialize)]
pub(crate) struct MoveInput {
    #[serde(rename = "folderId")]
    folder_id: Option<serde_json::Value>,
}

pub(crate) async fn move_message(State(app): Shared, Path(id): Path<String>, Body(m): Body<MoveInput>) -> Response {
    answer(app.core.move_to_folder(&id, m.folder_id).await)
}

pub(crate) async fn delete_message(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.delete_message(&id).await)
}

pub(crate) async fn unsubscribe(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.unsubscribe(&id).await)
}

pub(crate) async fn image_senders(State(app): Shared) -> Response {
    answer(app.core.image_senders().await)
}

#[derive(Deserialize)]
pub(crate) struct SenderInput {
    sender: Option<serde_json::Value>,
}

pub(crate) async fn add_image_sender(State(app): Shared, Body(s): Body<SenderInput>) -> Response {
    created(app.core.add_image_sender(s.sender).await)
}

pub(crate) async fn remove_image_sender(State(app): Shared, Path(sender): Path<String>) -> Response {
    gone(app.core.remove_image_sender(&sender).await)
}

// ---- writing mail (step 6) ----

type JsonBody = Body<serde_json::Value>;

pub(crate) async fn send(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.send(&id, input).await)
}

pub(crate) async fn save_draft(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.save_draft(&id, input).await)
}

pub(crate) async fn remove_draft(State(app): Shared, Path((id, uid)): Path<(String, String)>) -> Response {
    gone(app.core.remove_draft(&id, &uid).await)
}

pub(crate) async fn load_draft(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.load_draft(&id).await)
}

pub(crate) async fn receipt(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.answer_receipt(&id, input).await)
}

pub(crate) async fn outbox(State(app): Shared) -> Response {
    answer(app.core.outbox().await)
}

pub(crate) async fn cancel_outbox(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.cancel_outbox(&id).await)
}

pub(crate) async fn send_outbox_now(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.send_outbox_now(&id).await)
}

pub(crate) async fn remove_outbox(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.remove_outbox(&id).await)
}

pub(crate) async fn templates(State(app): Shared) -> Response {
    answer(app.core.templates().await)
}

pub(crate) async fn add_template(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_template(input).await)
}

pub(crate) async fn update_template(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.update_template(&id, input).await)
}

pub(crate) async fn remove_template(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.remove_template(&id).await)
}

pub(crate) async fn pending(State(app): Shared) -> Response {
    answer(app.core.pending().await)
}

pub(crate) async fn undo(State(app): Shared, Path(token): Path<String>) -> Response {
    answer(app.core.undo(&token).await)
}

pub(crate) async fn bulk(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.bulk(input).await)
}

pub(crate) async fn mute(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.mute(input).await)
}

pub(crate) async fn follow_ups(State(app): Shared) -> Response {
    answer(app.core.follow_ups().await)
}

pub(crate) async fn add_follow_up(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_follow_up(input).await)
}

pub(crate) async fn cancel_follow_up(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.cancel_follow_up(&id).await)
}

pub(crate) async fn labels(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.labels(&id).await)
}

pub(crate) async fn add_label(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    created(app.core.add_label(&id, input).await)
}

pub(crate) async fn update_label(
    State(app): Shared,
    Path((id, slug)): Path<(String, String)>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.update_label(&id, &slug, input).await)
}

pub(crate) async fn remove_label(State(app): Shared, Path((id, slug)): Path<(String, String)>) -> Response {
    gone(app.core.remove_label(&id, &slug).await)
}

pub(crate) async fn saved_searches(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.saved_searches(&id).await)
}

pub(crate) async fn add_saved_search(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    created(app.core.add_saved_search(&id, input).await)
}

pub(crate) async fn remove_saved_search(State(app): Shared, Path((id, sid)): Path<(String, String)>) -> Response {
    gone(app.core.remove_saved_search(&id, &sid).await)
}

#[derive(Deserialize)]
pub(crate) struct UnifiedQuery {
    limit: Option<String>,
    cursor: Option<String>,
    filter: Option<String>,
    sort: Option<String>,
    category: Option<String>,
    /// A smart folder ("starred", "unread") instead of the inboxes.
    scope: Option<String>,
}

pub(crate) async fn unified(State(app): Shared, Query(q): Query<UnifiedQuery>) -> Response {
    match q.scope.as_deref().filter(|s| *s != "inbox") {
        Some(scope) => answer(
            app.core
                .smart_folder(scope, q.limit.as_deref(), q.cursor.as_deref(), q.filter.as_deref(), q.sort.as_deref())
                .await,
        ),
        None => answer(
            app.core
                .unified(
                    q.limit.as_deref(),
                    q.cursor.as_deref(),
                    q.filter.as_deref(),
                    q.sort.as_deref(),
                    q.category.as_deref(),
                )
                .await,
        ),
    }
}

pub(crate) async fn smart_counts(State(app): Shared) -> Response {
    answer(app.core.smart_counts().await)
}

pub(crate) async fn vips(State(app): Shared) -> Response {
    answer(app.core.vips().await)
}

pub(crate) async fn add_vips(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.add_vips(input).await)
}

pub(crate) async fn remove_vip(State(app): Shared, Path(address): Path<String>) -> Response {
    answer(app.core.remove_vip(&address).await)
}

pub(crate) async fn vip_messages(State(app): Shared, Query(q): Query<UnifiedQuery>) -> Response {
    answer(app.core.vip_messages(q.limit.as_deref(), q.cursor.as_deref(), q.filter.as_deref(), q.sort.as_deref()).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScreenerQuery {
    account_id: Option<String>,
}

pub(crate) async fn screener(State(app): Shared, Query(q): Query<ScreenerQuery>) -> Response {
    answer(app.core.screener(q.account_id.as_deref()).await)
}

pub(crate) async fn set_split_inbox(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.set_split_inbox(input).await)
}

pub(crate) async fn decide(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.decide(input).await)
}

pub(crate) async fn undecide(State(app): Shared, Path(address): Path<String>) -> Response {
    answer(app.core.undecide(&address).await)
}

pub(crate) async fn dav_accounts(State(app): Shared) -> Response {
    answer(app.core.dav_accounts().await)
}

pub(crate) async fn add_dav_account(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_dav_account(input).await)
}

pub(crate) async fn update_dav_account(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.update_dav_account(&id, input).await)
}

pub(crate) async fn refresh_dav_account(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.refresh_dav_account(&id).await)
}

pub(crate) async fn remove_dav_account(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.remove_dav_account(&id).await)
}

pub(crate) async fn update_collection(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.update_collection(&id, input).await)
}

#[derive(Deserialize)]
pub(crate) struct ContactsQuery {
    q: Option<String>,
    limit: Option<String>,
    #[serde(rename = "accountId")]
    account_id: Option<String>,
}

pub(crate) async fn contacts(State(app): Shared, Query(q): Query<ContactsQuery>) -> Response {
    answer(app.core.contacts(q.q.as_deref(), q.limit.as_deref(), q.account_id.as_deref()).await)
}

#[derive(Deserialize)]
pub(crate) struct IdQuery {
    id: Option<String>,
    refresh: Option<String>,
    q: Option<String>,
}

pub(crate) async fn address_books(State(app): Shared) -> Response {
    answer(app.core.address_books().await)
}

pub(crate) async fn address_cards(State(app): Shared, Query(q): Query<IdQuery>) -> Response {
    answer(app.core.address_cards(q.refresh.is_some_and(|r| !r.is_empty())).await)
}

pub(crate) async fn add_card(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_card(input).await)
}

pub(crate) async fn address_card(State(app): Shared, Query(q): Query<IdQuery>) -> Response {
    answer(app.core.address_card(q.id.as_deref().unwrap_or_default()).await)
}

pub(crate) async fn update_card(State(app): Shared, Query(q): Query<IdQuery>, Body(input): JsonBody) -> Response {
    answer(app.core.update_card(q.id.as_deref().unwrap_or_default(), input).await)
}

pub(crate) async fn remove_card(State(app): Shared, Query(q): Query<IdQuery>) -> Response {
    gone(app.core.remove_card(q.id.as_deref().unwrap_or_default()).await)
}

pub(crate) async fn card_groups(State(app): Shared, Query(q): Query<IdQuery>, Body(input): JsonBody) -> Response {
    answer(app.core.card_groups(q.id.as_deref().unwrap_or_default(), input).await)
}

pub(crate) async fn find_groups(State(app): Shared, Query(q): Query<IdQuery>) -> Response {
    answer(app.core.find_groups(q.q.as_deref()).await)
}

pub(crate) async fn add_group(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_group(input).await)
}

pub(crate) async fn update_group(State(app): Shared, Query(q): Query<IdQuery>, Body(input): JsonBody) -> Response {
    answer(app.core.update_group(q.id.as_deref().unwrap_or_default(), input).await)
}

pub(crate) async fn teams(State(app): Shared) -> Response {
    answer(app.core.teams().await)
}

pub(crate) async fn card_photo(State(app): Shared, Query(q): Query<IdQuery>) -> Response {
    match app.core.card_photo(q.id.as_deref().unwrap_or_default()).await {
        // asked for with the photo's fingerprint in the address (v=), so a changed photo has another address
        Ok((mime, bytes)) => file(
            StatusCode::OK,
            vec![
                ("content-type", mime),
                ("cache-control", "private, max-age=31536000, immutable".into()),
                ("x-content-type-options", "nosniff".into()),
            ],
            bytes,
        ),
        Err(e) => fail(e),
    }
}

pub(crate) async fn contact_photos(State(app): Shared) -> Response {
    answer(app.core.contact_photos().await)
}

pub(crate) async fn duplicate_cards(State(app): Shared) -> Response {
    answer(app.core.duplicate_cards().await)
}

pub(crate) async fn merge_cards(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.merge_cards(input).await)
}

pub(crate) async fn restore_cards(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.restore_cards(input).await)
}

#[derive(Deserialize)]
pub(crate) struct ExportQuery {
    book: Option<String>,
    ids: Option<String>,
}

/// A .vcf file, downloaded.
pub(crate) async fn export_cards(State(app): Shared, Query(q): Query<ExportQuery>) -> Response {
    match app.core.export_cards(q.book.as_deref(), q.ids.as_deref()).await {
        Ok((name, text)) => file(
            StatusCode::OK,
            vec![
                ("content-type", "text/vcard; charset=utf-8".into()),
                ("content-disposition", content_disposition("attachment", &name)),
                ("x-content-type-options", "nosniff".into()),
            ],
            text.into_bytes(),
        ),
        Err(e) => fail(e),
    }
}

pub(crate) async fn import_cards(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.import_cards(input).await)
}

#[derive(Deserialize)]
pub(crate) struct EventsQuery {
    from: Option<String>,
    to: Option<String>,
    refresh: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TasksQuery {
    list: Option<String>,
    refresh: Option<String>,
}

pub(crate) async fn task_lists(State(app): Shared, Query(q): Query<TasksQuery>) -> Response {
    answer(app.core.task_lists(q.refresh.as_deref() == Some("1")).await)
}

pub(crate) async fn set_task_list(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.set_task_list(&id, input).await)
}

pub(crate) async fn tasks(State(app): Shared, Query(q): Query<TasksQuery>) -> Response {
    answer(app.core.tasks(q.list.as_deref(), q.refresh.as_deref() == Some("1")).await)
}

pub(crate) async fn add_task(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_task(input).await)
}

pub(crate) async fn update_task(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.update_task(&id, input).await)
}

pub(crate) async fn remove_task(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.remove_task(&id).await)
}

pub(crate) async fn calendars(State(app): Shared) -> Response {
    answer(app.core.calendars().await)
}

pub(crate) async fn calendar_events(State(app): Shared, Query(q): Query<EventsQuery>) -> Response {
    answer(
        app.core
            .calendar_events(
                q.from.as_deref().unwrap_or_default(),
                q.to.as_deref().unwrap_or_default(),
                q.refresh.as_deref() == Some("1"),
            )
            .await,
    )
}

pub(crate) async fn add_event(State(app): Shared, Body(input): JsonBody) -> Response {
    created(app.core.add_event(input).await)
}

#[derive(Deserialize)]
pub(crate) struct EventQuery {
    id: Option<String>,
    scope: Option<String>,
}

pub(crate) async fn update_event(State(app): Shared, Query(q): Query<EventQuery>, Body(input): JsonBody) -> Response {
    answer(app.core.update_event(q.id.as_deref().unwrap_or_default(), input).await)
}

pub(crate) async fn event_telling(State(app): Shared, Query(q): Query<EventQuery>) -> Response {
    answer(app.core.event_telling(q.id.as_deref().unwrap_or_default()).await)
}

pub(crate) async fn answer_event(State(app): Shared, Query(q): Query<EventQuery>, Body(input): JsonBody) -> Response {
    answer(app.core.answer_event(q.id.as_deref().unwrap_or_default(), input).await)
}

/// No content, unless the people invited could not be told (then what went wrong, with 200).
pub(crate) async fn remove_event(State(app): Shared, Query(q): Query<EventQuery>) -> Response {
    match app.core.remove_event(q.id.as_deref().unwrap_or_default(), q.scope.as_deref()).await {
        Ok(v) if v.get("invitationError").is_some() => Json(v).into_response(),
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => fail(e),
    }
}

pub(crate) async fn free_busy(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.free_busy(input).await)
}

pub(crate) async fn update_calendar(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.set_calendar_color(&id, input).await)
}

pub(crate) async fn import_events(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.import_events(input).await)
}

/// An .ics file to save.
fn ics_file(r: Result<(String, Vec<u8>), Error>) -> Response {
    match r {
        Ok((name, data)) => file(
            StatusCode::OK,
            vec![
                ("content-type", "text/calendar; charset=utf-8".into()),
                ("content-disposition", content_disposition("attachment", &name)),
                ("x-content-type-options", "nosniff".into()),
            ],
            data,
        ),
        Err(e) => fail(e),
    }
}

pub(crate) async fn export_calendar(State(app): Shared, Path(id): Path<String>) -> Response {
    ics_file(app.core.export_calendar(&id).await)
}

pub(crate) async fn export_event(State(app): Shared, Query(q): Query<EventQuery>) -> Response {
    ics_file(app.core.export_event(q.id.as_deref().unwrap_or_default()).await)
}

pub(crate) async fn calendar_settings(State(app): Shared) -> Response {
    answer(app.core.calendar_settings().await)
}

pub(crate) async fn set_calendar_settings(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.set_calendar_settings(input).await)
}

pub(crate) async fn invite_calendar(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.invite_calendar(&id).await)
}

pub(crate) async fn set_invite_calendar(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.set_invite_calendar(&id, input).await)
}

pub(crate) async fn stop_invite_import(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.stop_invite_import(&id).await)
}

pub(crate) async fn set_invite_collection(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.set_invite_collection(&id, input).await)
}

pub(crate) async fn discover_invite_calendars(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.discover_invite_calendars(&id, input).await)
}

pub(crate) async fn sync_invite_answers(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.sync_invite_answers(&id).await)
}

pub(crate) async fn message_invite(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.message_invite(&id).await)
}

pub(crate) async fn add_invite(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.add_invite(&id).await)
}

pub(crate) async fn answer_invite(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.answer_invite(&id, input).await)
}

/// The first file of a multipart/form-data body: (name, type, content).
fn multipart_file(content_type: &str, body: &[u8]) -> Option<(String, String, Vec<u8>)> {
    let boundary = content_type
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("boundary=").or_else(|| p.strip_prefix("BOUNDARY=")))?
        .trim_matches('"');
    let delim = format!("--{boundary}");
    let find = |hay: &[u8], needle: &[u8], from: usize| {
        hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
    };
    let mut at = find(body, delim.as_bytes(), 0)? + delim.len();
    loop {
        if body.get(at..at + 2) == Some(b"--") {
            return None;
        }
        let head_start = find(body, b"\r\n", at)? + 2;
        let head_end = find(body, b"\r\n\r\n", head_start)?;
        let head = String::from_utf8_lossy(&body[head_start..head_end]).into_owned();
        let content_start = head_end + 4;
        let next = find(body, format!("\r\n{delim}").as_bytes(), content_start)?;
        let mut filename = None;
        let mut ctype = String::new();
        for line in head.split("\r\n") {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("content-disposition") {
                filename = v
                    .split(';')
                    .map(str::trim)
                    .find_map(|p| p.strip_prefix("filename="))
                    .map(|f| f.trim_matches('"').replace("\\\"", "\""));
            } else if k.trim().eq_ignore_ascii_case("content-type") {
                ctype = v.trim().to_string();
            }
        }
        if let Some(name) = filename {
            return Some((name, ctype, body[content_start..next].to_vec()));
        }
        at = next + 2 + delim.len();
    }
}

pub(crate) async fn upload(State(app): Shared, req: Request) -> Response {
    let ct = req.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let max = brevduva_core::uploads::MAX_FILE_BYTES;
    let too_big =
        || error(StatusCode::PAYLOAD_TOO_LARGE, &format!("Files can be at most {} MB", max / 1024 / 1024), None);
    let Ok(body) = axum::body::to_bytes(req.into_body(), max + 64 * 1024).await else { return too_big() };
    if !ct.to_ascii_lowercase().starts_with("multipart/") {
        return error(StatusCode::NOT_ACCEPTABLE, "the request is not multipart", None);
    }
    let Some((name, ctype, content)) = multipart_file(&ct, &body) else {
        return error(StatusCode::BAD_REQUEST, "No file", None);
    };
    if content.len() > max {
        return too_big();
    }
    created(app.core.stage_upload(&name, &ctype, content).await)
}

pub(crate) async fn get_upload(State(app): Shared, Path(id): Path<String>) -> Response {
    match app.core.upload(&id).await {
        Ok(Some((info, content))) => file(
            StatusCode::OK,
            vec![
                ("content-type", "application/octet-stream".into()),
                ("content-disposition", content_disposition("attachment", &info.filename)),
                ("x-content-type-options", "nosniff".into()),
            ],
            content,
        ),
        Ok(None) => error(StatusCode::NOT_FOUND, "Not found", None),
        Err(e) => fail(e),
    }
}

pub(crate) async fn remove_upload(State(app): Shared, Path(id): Path<String>) -> Response {
    app.core.drop_upload(&id);
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod multipart_tests {
    #[test]
    fn first_file() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nv\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"r\xc3\xa4.txt\"\r\nContent-Type: text/plain\r\n\r\nhej\r\nd\xc3\xa5\r\n--XX--\r\n";
        let (n, t, c) = super::multipart_file("multipart/form-data; boundary=XX", body).unwrap();
        assert_eq!((n.as_str(), t.as_str(), c.as_slice()), ("rä.txt", "text/plain", "hej\r\ndå".as_bytes()));
    }
}

// step 9: folders, sharing, filters and out-of-office

pub(crate) async fn create_folder(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    created(app.core.create_folder(&id, input).await)
}

pub(crate) async fn rename_folder(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.rename_folder_route(&id, input).await)
}

#[derive(serde::Deserialize)]
pub(crate) struct Permanent {
    permanent: Option<String>,
}

pub(crate) async fn delete_folder(State(app): Shared, Path(id): Path<String>, Query(q): Query<Permanent>) -> Response {
    answer(app.core.delete_folder(&id, q.permanent.as_deref() == Some("1")).await)
}

pub(crate) async fn folder_acl(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.folder_acl(&id).await)
}

pub(crate) async fn share_folder(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.share_folder(&id, input).await)
}

pub(crate) async fn unshare_folder(State(app): Shared, Path((id, user)): Path<(String, String)>) -> Response {
    gone(app.core.unshare_folder(&id, &user).await)
}

pub(crate) async fn sieve(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.sieve(&id).await)
}

pub(crate) async fn set_sieve(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.set_sieve(&id, input).await)
}

pub(crate) async fn disable_sieve(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.disable_sieve(&id).await)
}

pub(crate) async fn set_sieve_connection(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.set_sieve_connection(&id, input).await)
}

pub(crate) async fn set_sieve_route(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.set_sieve_route(&id, input).await)
}

pub(crate) async fn enable_nc_sieve(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.enable_nc_sieve(&id).await)
}

pub(crate) async fn sieve_script(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.sieve_script(&id).await)
}

// ---- step 10: PGP keys and S/MIME certificates

pub(crate) async fn import_keys(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.import_keys(&id, input).await)
}

pub(crate) async fn keys(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.keys(&id).await)
}

pub(crate) async fn remove_key(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.remove_key(&id).await)
}

#[derive(serde::Deserialize)]
pub(crate) struct SecurityQuery {
    #[serde(rename = "identityId")]
    identity_id: Option<String>,
    to: Option<String>,
}

pub(crate) async fn security(State(app): Shared, Path(id): Path<String>, Query(q): Query<SecurityQuery>) -> Response {
    answer(app.core.security(&id, q.identity_id.as_deref(), q.to.as_deref()).await)
}

pub(crate) async fn save_signer_key(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.save_signer_key(&id).await)
}

// ---- easy encryption: a key of your own, keys found by themselves, publishing yours

pub(crate) async fn create_key(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.create_key(&id, input).await)
}

/// The backup of a key made here, as a file (the app saves it with its Save dialog).
pub(crate) async fn key_backup(State(app): Shared, Path(id): Path<String>) -> Response {
    match app.core.key_backup(&id).await {
        Ok((name, data)) => file(
            StatusCode::OK,
            vec![
                ("content-type", "application/pgp-keys".into()),
                ("content-disposition", content_disposition("attachment", &name)),
                ("cache-control", "no-store".into()),
                ("x-content-type-options", "nosniff".into()),
            ],
            data,
        ),
        Err(e) => fail(e),
    }
}

pub(crate) async fn encryption(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.encryption(&id).await)
}

pub(crate) async fn set_encryption(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.set_encryption(&id, input).await)
}

pub(crate) async fn wks_status(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.wks_status(&id).await)
}

pub(crate) async fn wks_publish(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.wks_publish(&id, input).await)
}

// --- step 11: Nextcloud ---

pub(crate) async fn nextcloud_status(State(app): Shared) -> Response {
    answer(app.core.nextcloud_status().await)
}

pub(crate) async fn nextcloud_connect(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.nextcloud_connect(input).await)
}

pub(crate) async fn nextcloud_poll(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.nextcloud_poll(input).await)
}

pub(crate) async fn nextcloud_connect_password(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.nextcloud_connect_password(input).await)
}

/// Which Nextcloud a request is for (a connection's id); the main one when none is named.
#[derive(Deserialize)]
pub(crate) struct NcQuery {
    nc: Option<String>,
}

impl NcQuery {
    fn nc(&self) -> Option<&str> {
        self.nc.as_deref().filter(|s| !s.is_empty())
    }
}

pub(crate) async fn nextcloud_disconnect(State(app): Shared, Query(q): Query<NcQuery>) -> Response {
    gone(app.core.nextcloud_disconnect(q.nc()).await)
}

pub(crate) async fn nextcloud_change(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.nextcloud_change(&id, input).await)
}

pub(crate) async fn set_account_nextcloud(
    State(app): Shared,
    Path(id): Path<String>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.set_account_nextcloud(&id, input).await)
}

#[derive(Deserialize)]
pub(crate) struct PathQuery {
    path: Option<String>,
    nc: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TitleQuery {
    title: Option<String>,
}

pub(crate) async fn nextcloud_meeting_files(State(app): Shared, Query(q): Query<TitleQuery>) -> Response {
    answer(app.core.nextcloud_meeting_files(q.title.as_deref()).await)
}

pub(crate) async fn nextcloud_files(State(app): Shared, Query(q): Query<PathQuery>) -> Response {
    answer(app.core.nextcloud_files(q.path.as_deref(), q.nc.as_deref().filter(|s| !s.is_empty())).await)
}

pub(crate) async fn nextcloud_attach(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.nextcloud_attach(input).await)
}

pub(crate) async fn save_to_nextcloud(
    State(app): Shared,
    Path((id, idx)): Path<(String, String)>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.save_to_nextcloud(&id, &idx, input).await)
}

pub(crate) async fn nextcloud_integrations(State(app): Shared, Query(q): Query<NcQuery>) -> Response {
    answer(app.core.nextcloud_integrations(q.nc()).await)
}

#[derive(Deserialize)]
pub(crate) struct KindQuery {
    kind: Option<String>,
    nc: Option<String>,
}

pub(crate) async fn nextcloud_calendars(State(app): Shared, Query(q): Query<KindQuery>) -> Response {
    answer(app.core.nextcloud_calendars(q.kind.as_deref(), q.nc.as_deref().filter(|s| !s.is_empty())).await)
}

/// `?email=`: the sender, whose own conversation comes first.
#[derive(Deserialize)]
pub(crate) struct RoomsQuery {
    nc: Option<String>,
    email: Option<String>,
}

pub(crate) async fn talk_rooms(State(app): Shared, Query(q): Query<RoomsQuery>) -> Response {
    answer(app.core.talk_rooms(q.nc.as_deref().filter(|s| !s.is_empty()), q.email.as_deref()).await)
}

/// `?emails=a,b&status=1&nc=`
#[derive(Deserialize)]
pub(crate) struct PeopleQuery {
    nc: Option<String>,
    emails: Option<String>,
    status: Option<String>,
}

pub(crate) async fn nextcloud_people(State(app): Shared, Query(q): Query<PeopleQuery>) -> Response {
    let status = matches!(q.status.as_deref(), Some("1" | "true"));
    answer(app.core.nextcloud_people(q.emails.as_deref(), status, q.nc.as_deref().filter(|s| !s.is_empty())).await)
}

pub(crate) async fn talk_direct(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.talk_direct(input).await)
}

pub(crate) async fn talk_meeting(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.talk_meeting(input).await)
}

pub(crate) async fn talk_meeting_get(
    State(app): Shared,
    Path(token): Path<String>,
    Query(q): Query<NcQuery>,
) -> Response {
    answer(app.core.talk_meeting_get(&token, q.nc()).await)
}

pub(crate) async fn talk_meeting_change(
    State(app): Shared,
    Path(token): Path<String>,
    Query(q): Query<NcQuery>,
    Body(input): JsonBody,
) -> Response {
    answer(app.core.talk_meeting_change(&token, input, q.nc()).await)
}

pub(crate) async fn talk_meeting_delete(
    State(app): Shared,
    Path(token): Path<String>,
    Query(q): Query<NcQuery>,
) -> Response {
    answer(app.core.talk_meeting_delete(&token, q.nc()).await)
}

pub(crate) async fn filter_hints(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.filter_hints(&id).await)
}

pub(crate) async fn message_task(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.message_task(&id, input).await)
}

pub(crate) async fn message_event(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.message_event(&id, input).await)
}

pub(crate) async fn message_talk(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.message_talk(&id, input).await)
}

#[derive(Deserialize)]
pub(crate) struct EmailQuery {
    email: Option<String>,
}

pub(crate) async fn nextcloud_contact_known(State(app): Shared, Query(q): Query<EmailQuery>) -> Response {
    answer(app.core.nextcloud_contact_known(q.email.as_deref()).await)
}

pub(crate) async fn nextcloud_add_contact(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.nextcloud_add_contact(input).await)
}

// ---- the desktop app's notifications ----

/// New mail to announce, and announced mail since read (the desktop app's notifications).
pub(crate) async fn desktop_notifications(State(app): Shared) -> Response {
    answer(app.core.desktop_notifications().await)
}

pub(crate) async fn notification_action(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.notification_action(input).await)
}

pub(crate) async fn quick_reply(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.quick_reply(input).await)
}

pub(crate) async fn notify_settings(State(app): Shared) -> Response {
    answer(app.core.notify_settings().await)
}

pub(crate) async fn set_notify_settings(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.set_notify_settings(input).await)
}

pub(crate) async fn quick_compose(State(app): Shared) -> Response {
    answer(app.core.quick_compose().await)
}

pub(crate) async fn set_quick_compose(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.set_quick_compose(input).await)
}

pub(crate) async fn spotlight(State(app): Shared) -> Response {
    answer(app.core.spotlight().await)
}

pub(crate) async fn set_spotlight(
    State(app): Shared,
    Body(input): Body<brevduva_core::spotlight::SpotlightPatch>,
) -> Response {
    answer(app.core.set_spotlight(input).await)
}

pub(crate) async fn desktop_reminders(State(app): Shared) -> Response {
    answer(app.core.desktop_reminders().await)
}

pub(crate) async fn snooze_reminder(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.snooze_reminder(input).await)
}

// the smart features (brevduva-core smart.rs): the model on this computer, and the jobs it answers in the background

pub(crate) async fn smart(State(app): Shared) -> Response {
    answer(app.core.smart_status().await)
}

pub(crate) async fn set_smart(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.set_smart(input).await)
}

pub(crate) async fn meaning(State(app): Shared) -> Response {
    answer(app.core.meaning_status().await)
}

pub(crate) async fn set_meaning(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.set_meaning(input).await)
}

#[derive(serde::Deserialize)]
pub(crate) struct MeaningQuery {
    q: Option<String>,
}

pub(crate) async fn search_meaning(
    State(app): Shared,
    Path(id): Path<String>,
    Query(q): Query<MeaningQuery>,
) -> Response {
    answer(app.core.search_meaning(&id, q.q.as_deref().unwrap_or("")).await)
}

pub(crate) async fn smart_file(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.use_model_file(input).await)
}

pub(crate) async fn download_model(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.download_model(&id).await)
}

pub(crate) async fn pause_download(State(app): Shared) -> Response {
    answer(app.core.stop_download(false).await)
}

pub(crate) async fn cancel_download(State(app): Shared) -> Response {
    answer(app.core.stop_download(true).await)
}

pub(crate) async fn delete_model(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.delete_model(&id).await)
}

pub(crate) async fn start_smart_job(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.start_smart_job(input).await)
}

pub(crate) async fn smart_job(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.smart_job(&id))
}

pub(crate) async fn cancel_smart_job(State(app): Shared, Path(id): Path<String>) -> Response {
    gone(app.core.cancel_smart_job(&id))
}

/// Calendars read from a web address (subscriptions.rs).
pub(crate) async fn subscriptions(State(app): Shared) -> Response {
    answer(app.core.subscriptions().await)
}

pub(crate) async fn add_subscription(State(app): Shared, Body(input): JsonBody) -> Response {
    answer(app.core.add_subscription(input).await)
}

pub(crate) async fn rename_subscription(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.rename_subscription(&id, input).await)
}

pub(crate) async fn remove_subscription(State(app): Shared, Path(id): Path<String>) -> Response {
    match app.core.remove_subscription(&id).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => fail(e),
    }
}

pub(crate) async fn refresh_subscription(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.refresh_subscription(&id).await)
}

/// Sharing a calendar, where its server offers it (core sharing.rs).
pub(crate) async fn calendar_sharing(State(app): Shared, Path(id): Path<String>) -> Response {
    answer(app.core.calendar_sharing(&id).await)
}

pub(crate) async fn share_calendar(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.share_calendar(&id, input).await)
}

pub(crate) async fn publish_calendar(State(app): Shared, Path(id): Path<String>, Body(input): JsonBody) -> Response {
    answer(app.core.publish_calendar(&id, input).await)
}

#[derive(serde::Deserialize)]
pub(crate) struct Search {
    #[serde(default)]
    q: String,
}

pub(crate) async fn calendar_sharees(State(app): Shared, Path(id): Path<String>, Query(s): Query<Search>) -> Response {
    answer(app.core.calendar_sharees(&id, &s.q).await)
}

pub(crate) async fn booking_pages(State(app): Shared) -> Response {
    answer(app.core.booking_pages().await)
}
