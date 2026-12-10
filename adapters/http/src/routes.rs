//! Step 2's routes: accounts, identities, preferences, the server lookup and the Nextcloud address. Each one is a thin
//! wrapper: read the request, call the core, answer as NCMail's service does.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use brevduva_core::accounts::{AccountInput, AccountUpdate, IdentityInput, TestInput};
use brevduva_core::settings::PrefsPatch;
use brevduva_core::{Error, Issue, Refusal};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::{App, error};

type Shared = State<Arc<App>>;

/// A JSON body; one that doesn't fit is a 400 "Invalid input", as zod's refusal in NCMail.
pub(crate) struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Response> {
        let bytes = Bytes::from_request(req, state).await.map_err(IntoResponse::into_response)?;
        let bytes = if bytes.is_empty() { Bytes::from_static(b"{}") } else { bytes };
        serde_json::from_slice(&bytes)
            .map(Body)
            .map_err(|e| fail(Error::Invalid(vec![Issue { path: Vec::new(), message: e.to_string() }])))
    }
}

/// The core's refusal as NCMail answers it.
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
            };
            error(status, &message, None)
        }
        // unexpected failures don't reveal internals to the page; they go to the log
        e => {
            eprintln!("brevduva-service: {e}");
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

pub(crate) async fn accounts(State(app): Shared) -> Response {
    answer(app.core.accounts().await)
}

pub(crate) async fn add_account(State(app): Shared, Body(a): Body<AccountInput>) -> Response {
    created(app.core.add_account(a).await)
}

pub(crate) async fn update_account(State(app): Shared, Path(id): Path<String>, Body(a): Body<AccountUpdate>) -> Response {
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
            eprintln!("brevduva-service: account sync failed: {e}");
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
            eprintln!("brevduva-service: folder sync failed: {e}");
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

#[derive(Deserialize)]
pub(crate) struct Older {
    count: Option<serde_json::Value>,
}

/// Brings in older mail that the first sync left on the server: `count` messages (100 to 50000, 5000 by default) or
/// `"all"`.
pub(crate) async fn sync_older(State(app): Shared, Path(id): Path<String>, Body(o): Body<Older>) -> Response {
    let count = match &o.count {
        Some(serde_json::Value::String(s)) if s == "all" => None,
        Some(v) => Some(v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).filter(|n| *n != 0.0 && n.is_finite()).unwrap_or(5000.0).clamp(100.0, 50000.0) as usize),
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
