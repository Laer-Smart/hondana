//! A made-up miwayomi for the tests: two sources, a series with three episodes, a repository
//! with one extension, and videos whose addresses the test chooses. It remembers what was
//! asked and changed. It can also hand out a made-up video itself, as a video host would.

use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Kept {
    pub(crate) repos: Vec<String>,
    pub(crate) installed: bool,
    pub(crate) installs: Vec<Value>,
    /// What `/videos` answers.
    pub(crate) videos: Value,
    pub(crate) videos_asked: usize,
    /// The addresses asked about.
    pub(crate) urls: Vec<String>,
    /// The headers of each request for a video.
    pub(crate) fetched: Vec<HeaderMap>,
}

pub(crate) type Shared = Arc<Mutex<Kept>>;

/// Past the four megabytes one request is given.
pub(crate) fn movie() -> Vec<u8> {
    (0..5 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect()
}

async fn sources() -> Json<Value> {
    Json(
        json!({ "manga": [{ "id": "1", "name": "Made-up Manga", "lang": "ja" }], "anime": [
        { "id": "8", "name": "Made-up English", "lang": "en" },
        { "id": "9007199254740993", "name": "<b>Made-up</b> Japanese", "lang": "ja" },
    ] }),
    )
}

#[derive(serde::Deserialize)]
struct Asked {
    #[serde(default)]
    url: String,
    #[serde(default)]
    query: String,
}

async fn anime(
    State(kept): State<Shared>,
    Path((source, what)): Path<(String, String)>,
    Query(asked): Query<Asked>,
) -> Response {
    let mut kept = kept.lock().unwrap();
    if source == "8" {
        let error = json!({ "error": "Made-up source failure\n\tat made.up.Source" });
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response();
    }
    if !asked.url.is_empty() {
        kept.urls.push(asked.url.clone());
    }
    let answer = match what.as_str() {
        "popular" => json!({ "hasNextPage": false, "animes": [
            { "url": "/anime/popular", "title": "Popular Made-up", "thumbnail_url": null },
        ] }),
        "search" => json!({ "hasNextPage": true, "animes": [
            { "url": "/anime/one?x=1&y=2", "title": format!("Made-up {}", asked.query),
              "thumbnail_url": "http://127.0.0.1:1/cover.png" },
        ] }),
        // Newest first, as sources list them.
        "episodes" => {
            let listed: Vec<Value> = [3, 2, 1]
                .iter()
                .map(|n| {
                    json!({ "url": format!("/ep/{n}"), "name": format!("Episode {n}"),
                            "episode_number": n })
                })
                .collect();
            json!({ "episodes": listed })
        }
        "videos" => {
            kept.videos_asked += 1;
            json!({ "videos": kept.videos.as_array().cloned().unwrap_or_default() })
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(answer).into_response()
}

async fn repos(State(kept): State<Shared>) -> Json<Value> {
    Json(json!({ "repos": kept.lock().unwrap().repos }))
}

async fn set_repos(State(kept): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    kept.lock().unwrap().repos = serde_json::from_value(body["repos"].clone()).unwrap();
    Json(json!({ "ok": true }))
}

fn extension(installed: bool) -> Value {
    json!({ "name": "Made-up Extension", "pkg": "made.up.anime", "lang": "ja", "nsfw": false,
            "apk": "made-up.apk", "version": "14.1", "installed": installed,
            "sources": [{ "name": "Made-up Japanese", "lang": "ja" }] })
}

async fn offered(State(kept): State<Shared>) -> Json<Value> {
    let installed = kept.lock().unwrap().installed;
    Json(json!({ "total": 1, "extensions": [extension(installed)] }))
}

async fn installed(State(kept): State<Shared>) -> Json<Value> {
    let installed = kept.lock().unwrap().installed;
    let extensions: Vec<Value> = installed.then(|| extension(true)).into_iter().collect();
    Json(json!({ "extensions": extensions }))
}

async fn install(State(kept): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    let mut kept = kept.lock().unwrap();
    kept.installed = true;
    kept.installs.push(body);
    Json(json!({ "ok": true }))
}

async fn uninstall(State(kept): State<Shared>, Json(body): Json<Value>) -> Response {
    let mut kept = kept.lock().unwrap();
    if !kept.installed || body["pkg"] != "made.up.anime" {
        let error = json!({ "ok": false, "error": "extension not installed" });
        return (StatusCode::NOT_FOUND, Json(error)).into_response();
    }
    kept.installed = false;
    Json(json!({ "ok": true })).into_response()
}

/// The video host: `/movie.mp4` in parts, and the ways a host can misbehave.
async fn video(
    State(kept): State<Shared>,
    Path(name): Path<String>,
    Query(asked): Query<Asked>,
    headers: HeaderMap,
) -> Response {
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    kept.lock().unwrap().fetched.push(headers);
    match name.as_str() {
        "moved.mp4" => return (StatusCode::FOUND, [(header::LOCATION, asked.url)]).into_response(),
        "gone.mp4" => return StatusCode::FORBIDDEN.into_response(),
        _ => {}
    }
    let movie = movie();
    let size = movie.len();
    let (from, to) = range
        .strip_prefix("bytes=")
        .unwrap()
        .split_once('-')
        .unwrap();
    let (start, end) = match from.parse::<usize>() {
        Ok(from) => (
            from,
            to.parse().map_or(size - 1, |t: usize| t.min(size - 1)),
        ),
        Err(_) => (size.saturating_sub(to.parse().unwrap()), size - 1),
    };
    if start >= size {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let kind = match name.as_str() {
        "page.mp4" => "text/html",
        "plain.mp4" => "application/octet-stream",
        _ => "video/mp4",
    };
    (
        StatusCode::PARTIAL_CONTENT,
        [
            (header::CONTENT_TYPE, kind.to_owned()),
            (header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}")),
            (header::SET_COOKIE, "made=up".to_owned()),
        ],
        movie[start..=end].to_vec(),
    )
        .into_response()
}

/// Starts it on a free port and returns its address.
pub(crate) fn start() -> (std::net::SocketAddr, Shared) {
    let kept = Shared::default();
    let app = Router::new()
        .route("/api/v1/sources", get(sources))
        .route("/api/v1/anime/{source}/{what}", get(anime))
        .route("/api/v1/extensions/repos", get(repos).post(set_repos))
        .route("/api/v1/extensions/repo", get(offered))
        .route("/api/v1/extensions/installed", get(installed))
        .route("/api/v1/extensions/install", post(install))
        .route("/api/v1/extensions/uninstall", post(uninstall))
        .route("/video/{name}", get(video))
        .with_state(kept.clone());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, app).await.unwrap();
        });
    });
    (address, kept)
}
