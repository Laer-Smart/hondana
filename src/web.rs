//! The web app: a deck list and a review screen.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use chrono::Utc;
use rs_fsrs::Rating;
use serde::Deserialize;
use serde_json::json;

use crate::render;
use crate::store::{Store, answered};

pub(crate) struct App {
    pub(crate) store: Mutex<Store>,
    #[allow(dead_code)] // for the dictionary and library modules
    pub(crate) data: PathBuf,
    pub(crate) media: PathBuf,
    password: Option<String>,
}

pub(crate) type Shared = Arc<App>;

pub(crate) struct Failure(anyhow::Error);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        eprintln!("error: {:#}", self.0);
        (StatusCode::INTERNAL_SERVER_ERROR, "something went wrong").into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn allowed(app: &App, request: &Request) -> bool {
    let header = |name| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    let Some(password) = &app.password else {
        // Without a password, answer only to local names, so no outside website can reach in
        // by pointing its own name at this machine.
        let host = header(header::HOST);
        let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
        return ["127.0.0.1", "localhost", "[::1]"].contains(&name);
    };
    header(header::AUTHORIZATION)
        .strip_prefix("Basic ")
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|pair| pair.split_once(':').map(|(_, p)| p.to_owned()))
        .is_some_and(|given| same(given.as_bytes(), password.as_bytes()))
}

async fn guard(State(app): State<Shared>, request: Request, next: Next) -> Response {
    if !allowed(&app, &request) {
        let challenge = [(header::WWW_AUTHENTICATE, "Basic realm=\"hondana\"")];
        return (StatusCode::UNAUTHORIZED, challenge, "sign in").into_response();
    }
    let player = request.uri().path() == "/shorts";
    let game = crate::games::runs_emulator(request.uri().path());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    // The pages are inside the program, so they change with every update: a browser that kept
    // an old copy would show the old app. Pictures and video keep their own rules.
    let code = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|kind| {
            ["text/html", "text/javascript", "text/css"]
                .iter()
                .any(|code| kind.starts_with(code))
        });
    if code && !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(if player {
            // The Shorts page alone may show YouTube's player, and nothing else from elsewhere.
            "default-src 'self'; frame-src https://www.youtube-nocookie.com; frame-ancestors 'none'"
        } else if game {
            // The emulator is WebAssembly, which a browser only compiles when told it may.
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'"
        } else {
            "default-src 'self'; frame-ancestors 'none'"
        }),
    );
    if game {
        // It runs in threads that share memory, which needs a page cut off from other sites.
        for (name, value) in [
            ("cross-origin-opener-policy", "same-origin"),
            ("cross-origin-embedder-policy", "require-corp"),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn decks(State(app): State<Shared>) -> Result<Response, Failure> {
    let store = app.store.lock().expect("store lock");
    Ok(Json(store.decks(Utc::now())?).into_response())
}

/// "10m", "3d" and so on, for the answer buttons.
fn wait(secs: i64) -> String {
    if secs < 3_600 {
        format!("{}m", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{}h", secs / 3_600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

async fn next_card(State(app): State<Shared>, Path(deck): Path<i64>) -> Result<Response, Failure> {
    let now = Utc::now();
    let store = app.store.lock().expect("store lock");
    let Some(card) = store.next(deck, now)? else {
        return Ok(Json(json!({ "card": null })).into_response());
    };
    let (front, back) = render::sides(&card.fields, &card.tags);
    let waits = [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy]
        .map(|r| wait(answered(&card.schedule, r, now).due - now.timestamp()));
    Ok(
        Json(json!({ "card": { "id": card.id, "front": front, "back": back, "waits": waits } }))
            .into_response(),
    )
}

#[derive(Deserialize)]
struct Answer {
    rating: u8,
}

async fn review(
    State(app): State<Shared>,
    Path(id): Path<i64>,
    Json(answer): Json<Answer>,
) -> Result<Response, Failure> {
    let rating = match answer.rating {
        1 => Rating::Again,
        2 => Rating::Hard,
        3 => Rating::Good,
        4 => Rating::Easy,
        _ => return Ok(StatusCode::BAD_REQUEST.into_response()),
    };
    app.store
        .lock()
        .expect("store lock")
        .review(id, rating, Utc::now())?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn media_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "avif" => "image/avif",
        "webp" => "image/webp",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webm" => "audio/webm",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

/// Serves one media file, honouring byte ranges: Safari will not play audio without them.
pub(crate) async fn media(
    State(app): State<Shared>,
    Path(name): Path<String>,
    request: Request,
) -> Response {
    if !render::is_media_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(data) = tokio::task::block_in_place(|| std::fs::read(app.media.join(&name))) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let kind = [
        (header::CONTENT_TYPE, media_type(&name)),
        (header::ACCEPT_RANGES, "bytes"),
    ];
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| byte_range(v, data.len()));
    match range {
        Some((start, end)) => (
            StatusCode::PARTIAL_CONTENT,
            kind,
            [(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{}", data.len()),
            )],
            data[start..=end].to_vec(),
        )
            .into_response(),
        None => (kind, data).into_response(),
    }
}

/// The first and last byte asked for by a `Range` header, if it is one that can be served.
fn byte_range(value: &str, size: usize) -> Option<(usize, usize)> {
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let (start, end) = match (from.parse::<usize>(), to.parse::<usize>()) {
        (Ok(from), Ok(to)) => (from, to.min(last)),
        (Ok(from), Err(_)) if to.is_empty() => (from, last),
        (Err(_), Ok(suffix)) if from.is_empty() => (size.saturating_sub(suffix), last),
        _ => return None,
    };
    (start <= end).then_some((start, end))
}

fn text(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

/// Every page and API route, without the sign-in guard.
pub(crate) fn routes(
    suwayomi: Option<&str>,
    miwayomi: Option<&str>,
    shorts: Option<crate::shorts::Handle>,
) -> Router<Shared> {
    Router::new()
        .route(
            "/",
            get(|| async { text("text/html; charset=utf-8", include_str!("web/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async { text("text/javascript", include_str!("web/app.js")) }),
        )
        .route(
            "/style.css",
            get(|| async { text("text/css", include_str!("web/style.css")) }),
        )
        .route(
            "/icon.svg",
            get(|| async { text("image/svg+xml", include_str!("web/icon.svg")) }),
        )
        .route(
            "/touch-icon.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    include_bytes!("web/touch-icon.png").as_slice(),
                )
            }),
        )
        .route(
            "/manifest.webmanifest",
            get(|| async {
                text(
                    "application/manifest+json",
                    include_str!("web/manifest.webmanifest"),
                )
            }),
        )
        .route(
            "/icon-192.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    include_bytes!("web/icon-192.png").as_slice(),
                )
            }),
        )
        .route(
            "/icon-512.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    include_bytes!("web/icon-512.png").as_slice(),
                )
            }),
        )
        .route(
            "/icon-maskable-512.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    include_bytes!("web/icon-maskable-512.png").as_slice(),
                )
            }),
        )
        .route("/api/decks", get(decks))
        .route("/api/decks/{id}/next", get(next_card))
        .route("/api/cards/{id}/review", post(review))
        .route("/media/{name}", get(media))
        .merge(crate::cards_api::router())
        .merge(crate::dictionary::router())
        .merge(crate::gate::router())
        .merge(crate::library::router(suwayomi))
        .merge(crate::novels::router())
        .merge(crate::games::router())
        .merge(crate::progress::router())
        .merge(crate::read::router())
        .merge(crate::words::router())
        .merge(crate::ai::router())
        .merge(crate::anime::router(miwayomi))
        .merge(crate::shorts::router_with(
            shorts.unwrap_or_else(|| crate::shorts::service(None)),
        ))
}

pub(crate) fn open(dir: &std::path::Path, password: Option<String>) -> Result<Shared> {
    Ok(Arc::new(App {
        store: Mutex::new(Store::open(dir)?),
        data: dir.to_owned(),
        media: dir.join("media"),
        password,
    }))
}

/// The app as the agent server in `ai::mcp` runs it: in this process, with no sign-in, as it
/// has the data folder anyway.
pub(crate) fn local(
    dir: &std::path::Path,
    suwayomi: Option<&str>,
    miwayomi: Option<&str>,
    shorts: Option<&str>,
) -> Result<Router> {
    let shorts = crate::shorts::service(shorts);
    Ok(routes(suwayomi, miwayomi, Some(shorts)).with_state(open(dir, None)?))
}

/// Every route behind the sign-in guard: what `serve` runs.
fn gated(
    app: Shared,
    suwayomi: Option<&str>,
    miwayomi: Option<&str>,
    shorts: Option<crate::shorts::Handle>,
) -> Router {
    routes(suwayomi, miwayomi, shorts)
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

pub async fn serve(dir: PathBuf, listen: SocketAddr, password: Option<String>) -> Result<()> {
    let app = open(&dir, password)?;
    let suwayomi = crate::library::address();
    let miwayomi = crate::anime::address();
    let shorts = crate::shorts::address();
    // Scoring Shorts starts now, whether or not a page is open.
    let shorts = crate::shorts::service(shorts.as_deref());
    crate::shorts::begin(&shorts, &app);
    let router = gated(app, suwayomi.as_deref(), miwayomi.as_deref(), Some(shorts));
    let listener = tokio::net::TcpListener::bind(listen).await?;
    println!("hondana on http://{listen}");
    axum::serve(listener, router).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page kept by a browser would be the old app after an update.
    #[tokio::test]
    async fn pages_are_checked_again_but_pictures_keep_their_rules() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("hondana-web-cache-{}", std::process::id()));
        let app = open(&dir, None).unwrap();
        let router = gated(app, None, None, None);
        let ask = |path: &'static str| {
            let request = Request::get(path)
                .header(header::HOST, "127.0.0.1")
                .body(axum::body::Body::empty())
                .unwrap();
            router.clone().oneshot(request)
        };
        for path in ["/library", "/library.js", "/library.css", "/read.js", "/"] {
            let response = ask(path).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let said = response.headers().get(header::CACHE_CONTROL);
            assert_eq!(said.map(|v| v.as_bytes()), Some(&b"no-cache"[..]), "{path}");
        }
        // Data is not a page: it keeps whatever it says.
        let response = ask("/api/decks").await.unwrap();
        assert!(response.headers().get(header::CACHE_CONTROL).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Only the Shorts page may show YouTube's player. Every other page, and the Shorts script
    /// and data, keep the strict rule.
    #[tokio::test]
    async fn only_the_shorts_page_may_frame_the_player() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("hondana-web-csp-{}", std::process::id()));
        let router = gated(open(&dir, None).unwrap(), None, None, None);
        let policy = |path: &'static str| {
            let request = Request::get(path)
                .header(header::HOST, "127.0.0.1")
                .body(axum::body::Body::empty())
                .unwrap();
            let router = router.clone();
            async move {
                let response = router.oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{path}");
                response.headers()[header::CONTENT_SECURITY_POLICY]
                    .to_str()
                    .unwrap()
                    .to_owned()
            }
        };
        assert_eq!(
            policy("/shorts").await,
            "default-src 'self'; frame-src https://www.youtube-nocookie.com; frame-ancestors 'none'"
        );
        // Only the game page and its emulator may compile WebAssembly.
        for path in ["/play", "/mgba/2.7.1/mgba.js"] {
            assert_eq!(
                policy(path).await,
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'"
            );
        }
        let strict = "default-src 'self'; frame-ancestors 'none'";
        for path in [
            "/",
            "/library",
            "/read",
            "/watch",
            "/words",
            "/dictionary",
            "/progress",
            "/paperback",
            "/shorts.js",
            "/shorts.css",
            "/library.js",
            "/api/shorts",
            "/api/shorts/sources",
            "/api/games",
        ] {
            assert_eq!(policy(path).await, strict, "{path}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn byte_ranges() {
        assert_eq!(byte_range("bytes=0-1", 10), Some((0, 1)));
        assert_eq!(byte_range("bytes=5-", 10), Some((5, 9)));
        assert_eq!(byte_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(byte_range("bytes=20-", 10), None);
        assert_eq!(byte_range("bytes=0-1", 0), None);
    }
}
