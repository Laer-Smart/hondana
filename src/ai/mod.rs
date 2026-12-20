//! AI agents, both ways: hondana runs one to explain a page picture, and `hondana mcp`
//! lets one use hondana.
//!
//! Other parts of the app explain a picture by posting it to `api/ai/pages?cards=0` and
//! opening `paperback#<id>`, or from Rust with [`submit`].

mod agent;
pub(crate) mod furigana;
pub mod mcp;
mod pages;
pub(crate) mod speech;

use std::path::Path;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

pub use agent::Settings;
pub(crate) use agent::{Bubble as Explained, Explanation, Grammar};
pub use pages::Options;
pub(crate) use pages::{hash, write};

use crate::web::{Failure, Shared};

/// Keep a picture and explain it in the background. Returns the page's id.
pub fn submit(data: &Path, picture: &[u8], options: Options) -> Result<String> {
    let id = pages::add(data, picture)?;
    pages::start(data, Settings::from_env(), &id, options)?;
    Ok(id)
}

/// Run the agent on one picture. Waits while any other run is going on.
pub(crate) fn explain(
    data: &Path,
    settings: &Settings,
    image: &Path,
    context: &str,
) -> Result<Explanation> {
    std::fs::create_dir_all(data.join("ai"))?;
    let one_at_a_time = std::fs::File::options()
        .create(true)
        .append(true)
        .open(data.join("ai/agent.lock"))?;
    one_at_a_time.lock()?;
    agent::run(settings, image, context, &AtomicBool::new(false))
}

fn asset(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

/// Another website can make a browser send a form or plain text here with the saved password,
/// but not a picture or JSON without asking first, and nothing here says yes.
fn sent_as(headers: &HeaderMap, kind: &str) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with(kind))
}

#[derive(Deserialize)]
struct Upload {
    cards: Option<u8>,
}

async fn upload(
    State(app): State<Shared>,
    Query(query): Query<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Failure> {
    if !sent_as(&headers, "image/") || pages::image_type(&body).is_none() {
        let refused = (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send a JPEG, PNG or WebP",
        );
        return Ok(refused.into_response());
    }
    let options = Options {
        make_cards: query.cards != Some(0),
        context: String::new(),
    };
    let id = tokio::task::block_in_place(|| submit(&app.data, &body, options))?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response())
}

async fn retry(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    if !sent_as(&headers, "application/json") {
        return Ok(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    }
    let Some(page) = pages::load(&app.data, &id) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let options = Options {
        make_cards: page.make_cards,
        context: String::new(),
    };
    pages::start(&app.data, Settings::from_env(), &id, options)?;
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn list(State(app): State<Shared>) -> Json<Value> {
    let pages = tokio::task::block_in_place(|| pages::list(&app.data));
    let rows: Vec<Value> = pages
        .iter()
        .enumerate()
        .rev()
        .map(|(n, p)| {
            json!({ "id": p.id, "number": n + 1, "stage": p.stage, "added": p.added.len(),
                    "cards": p.make_cards })
        })
        .collect();
    Json(json!(rows))
}

/// A page as the browser shows it: plain text throughout, with the readings already placed.
fn view(page: &pages::Page) -> Value {
    let explanation = page.explanation.clone().unwrap_or_default();
    let bubbles: Vec<Value> = explanation
        .bubbles
        .iter()
        .enumerate()
        .map(|(n, b)| {
            let chunks = furigana::chunks(&b.text, &b.reading);
            let complete = chunks
                .iter()
                .all(|(base, r)| r.is_some() || !base.chars().any(furigana::is_kanji));
            let words: Vec<Value> = b
                .words
                .iter()
                .map(|w| {
                    json!({ "chunks": furigana::chunks(&w.word, &w.reading), "reading": w.reading,
                            "meaning": w.meaning })
                })
                .collect();
            json!({
                "text": b.text, "chunks": chunks, "reading": (!complete).then_some(&b.reading),
                "speaker": b.speaker, "kind": b.kind, "meaning": b.meaning, "grammar": b.grammar,
                "words": words,
                "audio": page.audio.get(n).cloned().flatten().map(|a| format!("media/{a}")),
            })
        })
        .collect();
    json!({
        "id": page.id, "stage": page.stage, "error": page.error, "cards": page.make_cards,
        "added": page.added, "skipped": page.skipped, "failed": page.failed,
        "done": page.done, "total": page.total,
        "summary": explanation.summary, "bubbles": bubbles,
    })
}

async fn page(State(app): State<Shared>, UrlPath(id): UrlPath<String>) -> Response {
    match tokio::task::block_in_place(|| pages::load(&app.data, &id)) {
        Some(page) => Json(view(&page)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn picture(State(app): State<Shared>, UrlPath(id): UrlPath<String>) -> Response {
    let found = pages::image(&app.data, &id).and_then(|(path, kind)| {
        let data = tokio::task::block_in_place(|| std::fs::read(path)).ok()?;
        Some(([(header::CONTENT_TYPE, kind)], data).into_response())
    });
    found.unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route(
            "/paperback",
            get(|| async {
                asset(
                    "text/html; charset=utf-8",
                    include_str!("../web/paperback.html"),
                )
            }),
        )
        .route(
            "/paperback.js",
            get(|| async { asset("text/javascript", include_str!("../web/paperback.js")) }),
        )
        .route(
            "/paperback.css",
            get(|| async { asset("text/css", include_str!("../web/paperback.css")) }),
        )
        .route(
            "/api/ai/pages",
            get(list)
                .post(upload)
                .layer(DefaultBodyLimit::max(pages::MAX_IMAGE)),
        )
        .route("/api/ai/pages/{id}", get(page))
        .route("/api/ai/pages/{id}/image", get(picture))
        .route("/api/ai/pages/{id}/retry", post(retry))
}

#[cfg(test)]
pub(crate) mod tests;
