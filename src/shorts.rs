//! Shorts: a full-screen feed of Japanese YouTube Shorts, to swipe through.
//!
//! The list comes from a helper at `HONDANA_SHORTS` (see `helper` and `deploy/shorts.sh`),
//! which runs yt-dlp in a container that cannot reach the home network. hondana keeps the
//! channels and search terms the feed is made from, asks the helper for each, keeps the videos
//! that are Japanese and short (`helper::keep`), and mixes them into one list. The page plays a
//! video in YouTube's embedded player, `youtube-nocookie.com`, which the page's
//! Content-Security-Policy allows on `/shorts` alone (see `web::guard`). hondana never fetches a
//! video. The background work (`scoring`) lists every source and fetches the captions of every
//! video, all the time, and keeps what it found in `shorts.db`, so a restart is instant. Titles
//! and ids are from outside: an id is checked before it goes in an address.
//!
//! API, for the page and for agents:
//! - `GET /api/shorts[?order=best|listed]` → `{configured, order, videos: [{id, title, channel,
//!   duration, known}], sources, position, scoring, error}`; `position` is the id of the video
//!   last on show. `known` is `{percent, basis, words}`: how much of what is said the user knows,
//!   from the Japanese captions (`basis` "captions"), from the title and channel alone ("title"),
//!   or not at all ("none", `percent` null). `best` (the default) hides videos understood under 80 per cent and puts the rest nearest to
//!   understanding four words in five first; `listed` keeps the order of the sources. `scoring`
//!   is how many videos still have to be checked, and `progress` is `{total, checked, matching,
//!   active, resting}`. It answers from what is kept (see `scoring`), never waiting for the
//!   helper, except up to three seconds for a source that nobody has listed yet
//! - `GET /api/shorts/scores` → `{scoring, progress, scores: {id: known}}`, to follow the background work
//! - `GET /api/shorts/sources` → `{configured, sources: [{id, kind, value}]}`
//! - `POST /api/shorts/sources {kind: "channel" | "search", value}` → `{source}`
//! - `POST /api/shorts/sources/remove {id}`
//! - `POST /api/shorts/position {id}`

#[cfg(test)]
pub(crate) mod fake;
mod helper;
mod score;
mod scoring;
mod sources;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Extension, Query, State};
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::cards_api;
use crate::web::{Failure, Shared};
use helper::{Service, valid_id};
use sources::Kind;

type Reply = Result<Response, Failure>;
type Helper = Arc<Service>;

/// The address of the Shorts helper, if one is set.
/// What the routes and the background work share.
pub(crate) type Handle = Helper;

/// The Shorts service for this helper address, to hand to `router_with` and `begin`.
pub(crate) fn service(helper: Option<&str>) -> Handle {
    Arc::new(Service::new(helper))
}

/// Starts scoring in the background, as hondana starts, so no page has to be open for it.
pub(crate) fn begin(helper: &Handle, app: &Shared) {
    helper.ensure(app);
}

pub(crate) fn address() -> Option<String> {
    std::env::var("HONDANA_SHORTS")
        .ok()
        .filter(|url| !url.is_empty())
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// File, database and network work, kept off the request threads.
async fn blocking(work: impl FnOnce() -> anyhow::Result<Response> + Send + 'static) -> Reply {
    Ok(tokio::task::spawn_blocking(work).await??)
}

#[derive(Deserialize)]
struct Asked {
    order: Option<String>,
}

/// How far scoring has come: videos in the feed's sources, how many have their captions
/// looked at, how many of them the user knows 80% of, how many are being fetched now, and
/// whether fetching is resting after the helper failed.
fn progress(helper: &Helper, total: usize, left: usize, matching: usize) -> serde_json::Value {
    json!({ "total": total, "checked": total - left, "matching": matching,
            "active": helper.working.lock().expect("lock").len(),
            "resting": helper.sched.resting() })
}

/// The feed with what is known of each video, its progress, and how many videos have still to
/// be checked. Reads what is kept: it never waits for the helper.
fn scored(
    app: &Shared,
    helper: &Helper,
    order: score::Order,
) -> anyhow::Result<(Vec<score::Scored>, Option<String>, serde_json::Value, usize)> {
    let found = sources::list(&app.data)?;
    let (videos, error) = if helper.is_set() {
        helper.feed(&found)
    } else {
        (Vec::new(), None)
    };
    let (gone, banned) = sources::hidden(&app.data)?;
    let videos: Vec<_> = videos
        .into_iter()
        .filter(|v| !gone.contains(&v.id) && !banned.contains(&v.channel))
        .filter(|v| helper::clean_text(&v.title, &v.channel))
        .collect();
    let known = score::Known::load(app)?;
    let total = videos.len();
    let (scored, missing) = score::scored(&app.data, &known, videos)?;
    let matching = score::arrange(scored.clone(), score::Order::Best).len();
    let progress = progress(helper, total, missing.len(), matching);
    Ok((
        score::arrange(scored, order),
        error,
        progress,
        missing.len(),
    ))
}

async fn feed(
    State(app): State<Shared>,
    Extension(helper): Extension<Helper>,
    Query(asked): Query<Asked>,
) -> Reply {
    let Some(order) = score::Order::parse(asked.order.as_deref()) else {
        return Ok(refuse(StatusCode::BAD_REQUEST, "order is best or listed"));
    };
    blocking(move || {
        helper.ensure(&app);
        let found = sources::list(&app.data)?;
        // Only a source nobody has listed yet makes a request wait, and not for long.
        helper.wait_for_lists(&found, Duration::from_secs(3));
        let position = sources::position(&app.data)?;
        let (videos, error, progress, left) = scored(&app, &helper, order)?;
        Ok(Json(json!({
            "configured": helper.is_set(), "order": if order == score::Order::Best { "best" } else { "listed" },
            "videos": videos, "sources": found, "position": position,
            "scoring": left, "progress": progress, "error": error }))
        .into_response())
    })
    .await
}

async fn scores(State(app): State<Shared>, Extension(helper): Extension<Helper>) -> Reply {
    blocking(move || {
        helper.ensure(&app);
        let (videos, _, progress, left) = scored(&app, &helper, score::Order::Listed)?;
        let found: serde_json::Map<String, serde_json::Value> = videos
            .into_iter()
            .map(|v| (v.video.id, json!(v.known)))
            .collect();
        Ok(Json(json!({ "scoring": left, "progress": progress, "scores": found })).into_response())
    })
    .await
}

async fn list(State(app): State<Shared>, Extension(helper): Extension<Helper>) -> Reply {
    blocking(move || {
        let found = sources::list(&app.data)?;
        Ok(Json(json!({ "configured": helper.is_set(), "sources": found })).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Add {
    kind: String,
    value: String,
}

async fn add(
    State(app): State<Shared>,
    Extension(helper): Extension<Helper>,
    Json(a): Json<Add>,
) -> Reply {
    let Some(kind) = Kind::parse(&a.kind) else {
        return Ok(refuse(StatusCode::BAD_REQUEST, "kind is channel or search"));
    };
    blocking(move || {
        Ok(match sources::add(&app.data, kind, &a.value)? {
            Ok(source) => {
                helper.ensure(&app);
                helper.kick();
                Json(json!({ "source": source })).into_response()
            }
            Err(message) => refuse(StatusCode::BAD_REQUEST, &message),
        })
    })
    .await
}

#[derive(Deserialize)]
struct Remove {
    id: i64,
}

async fn remove(
    State(app): State<Shared>,
    Extension(helper): Extension<Helper>,
    Json(r): Json<Remove>,
) -> Reply {
    blocking(move || {
        Ok(if sources::remove(&app.data, r.id)? {
            helper.kick();
            StatusCode::NO_CONTENT.into_response()
        } else {
            refuse(StatusCode::NOT_FOUND, "no such source")
        })
    })
    .await
}

#[derive(Deserialize)]
struct Hide {
    id: Option<String>,
    channel: Option<String>,
}

/// Hides a video, or all the videos of a channel, from the feed for good.
async fn hide(State(app): State<Shared>, Json(h): Json<Hide>) -> Reply {
    blocking(move || {
        match (h.id.as_deref(), h.channel.as_deref()) {
            (Some(id), None) if valid_id(id) => sources::hide(&app.data, "video", id)?,
            (None, Some(name)) if !name.trim().is_empty() && name.chars().count() <= 200 => {
                sources::hide(&app.data, "channel", name)?;
            }
            _ => {
                return Ok(refuse(
                    StatusCode::BAD_REQUEST,
                    "give a video id, or a channel name, not both",
                ));
            }
        }
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Position {
    id: String,
}

async fn position(State(app): State<Shared>, Json(p): Json<Position>) -> Reply {
    if !valid_id(&p.id) {
        return Ok(refuse(StatusCode::BAD_REQUEST, "not a video id"));
    }
    blocking(move || {
        sources::set_position(&app.data, &p.id)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

fn page(kind: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, kind)], body)
}

#[cfg(test)]
pub fn router(helper: Option<&str>) -> Router<Shared> {
    router_with(service(helper))
}

pub(crate) fn router_with(helper: Handle) -> Router<Shared> {
    Router::new()
        .route(
            "/shorts",
            get(|| async { page("text/html; charset=utf-8", include_str!("web/shorts.html")) }),
        )
        .route(
            "/shorts.js",
            get(|| async { page("text/javascript", include_str!("web/shorts.js")) }),
        )
        .route(
            "/shorts.css",
            get(|| async { page("text/css", include_str!("web/shorts.css")) }),
        )
        .route("/api/shorts", get(feed))
        .route("/api/shorts/scores", get(scores))
        .route("/api/shorts/sources", get(list).post(add))
        .route("/api/shorts/sources/remove", post(remove))
        .route("/api/shorts/hide", post(hide))
        .route("/api/shorts/position", post(position))
        .route_layer(middleware::from_fn(cards_api::same_site))
        .layer(Extension(helper))
}
