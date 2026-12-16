//! Anime with Japanese subtitles under the picture.
//!
//! Series are folders under `anime/` in the data folder (keys `l:<folder>`, episodes named by
//! file) and, with `HONDANA_MANATAN`, the anime kept there (`m:<id>`, episodes by number).
//! Nothing is converted: a file the browser cannot play is listed with the reason.
//!
//! API, for the page and for agents:
//! - `GET /api/anime` → `{series: [{key, title}], error}`
//! - `GET /api/anime/episodes?s=` → `{title, episodes: [{id, name, position, watched}]}`
//! - `GET /api/anime/episode?s=&e=` → `{title, name, video, problem, subtitles: [name],
//!   position, prev, next}`; `video` is the address to play, or null with the `problem`
//! - `GET /api/anime/lines?s=&e=[&t=]` → `{lines: [{start, end, text}]}` of subtitle `t`
//! - `GET /api/anime/words?s=&e=&t=&n=` → `{words: [{text, term, reading, gloss, status}]}`
//!   of line `n`
//! - `POST /api/anime/collect {s, e, t, n, token}` → as `/api/read/collect`
//! - `POST /api/anime/progress {s, e, position, watched}`
//!
//! Word status is set with `POST /api/read/word`.

mod local;
mod remote;
mod subtitles;

use std::collections::HashMap;
use std::io::{Read, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::cards_api;
use crate::read::line;
use crate::store::PageKey;
use crate::web::{Failure, Shared};
use remote::Manatan;

const DECK: (&str, &str) = ("Anime", "anime");
/// Finding a video makes Manatan ask its source, so the answer is kept while it is watched.
const KEPT: Duration = Duration::from_secs(600);

type Reply = Result<Response, Failure>;
type Videos = HashMap<(i64, i64), (Instant, Arc<Result<remote::Video, &'static str>>)>;

struct Sources {
    manatan: Option<Manatan>,
    videos: Mutex<Videos>,
}

type Ext = Extension<Arc<Sources>>;

impl Sources {
    fn video(
        &self,
        id: i64,
        index: i64,
    ) -> Option<anyhow::Result<Arc<Result<remote::Video, &'static str>>>> {
        let manatan = self.manatan.as_ref()?;
        let kept = self
            .videos
            .lock()
            .expect("videos lock")
            .get(&(id, index))
            .cloned();
        if let Some((at, video)) = kept
            && at.elapsed() < KEPT
        {
            return Some(Ok(video));
        }
        Some(manatan.video(id, index).map(|video| {
            let video = Arc::new(video);
            let mut videos = self.videos.lock().expect("videos lock");
            videos.retain(|_, (at, _)| at.elapsed() < KEPT);
            videos.insert((id, index), (Instant::now(), video.clone()));
            video
        }))
    }
}

enum Series {
    Local(String),
    Manatan(i64),
}

fn series(key: &str) -> Option<Series> {
    match key.split_once(':')? {
        ("l", name) if local::is_name(name) => Some(Series::Local(name.to_owned())),
        ("m", id) => id
            .parse()
            .ok()
            .filter(|&n: &i64| n >= 0)
            .map(Series::Manatan),
        _ => None,
    }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn missing() -> Response {
    refuse(StatusCode::NOT_FOUND, "not found")
}

fn unreachable(e: anyhow::Error) -> Response {
    eprintln!("Manatan: {e:#}");
    refuse(
        StatusCode::BAD_GATEWAY,
        "Manatan did not give a usable answer",
    )
}

/// File, network and dictionary work, kept off the request threads.
async fn blocking(work: impl FnOnce() -> anyhow::Result<Response> + Send + 'static) -> Reply {
    Ok(tokio::task::spawn_blocking(work).await??)
}

async fn list(State(app): State<Shared>, Extension(sources): Ext) -> Reply {
    blocking(move || {
        let mut found: Vec<_> = local::series(&app.data)
            .into_iter()
            .map(|name| json!({ "key": format!("l:{name}"), "title": name }))
            .collect();
        let mut error = None;
        match sources.manatan.as_ref().map(Manatan::series) {
            Some(Ok(kept)) => found.extend(
                kept.into_iter()
                    .map(|(id, title)| json!({ "key": format!("m:{id}"), "title": title })),
            ),
            Some(Err(e)) => {
                eprintln!("Manatan: {e:#}");
                error = Some("Manatan did not give a usable answer");
            }
            None => {}
        }
        Ok(Json(json!({ "series": found, "error": error })).into_response())
    })
    .await
}

struct Listing {
    title: String,
    /// Id, name and whether the source says it was watched.
    episodes: Vec<(String, String, bool)>,
}

fn listing(app: &Shared, sources: &Sources, key: &str) -> Result<Listing, Response> {
    match series(key).ok_or_else(missing)? {
        Series::Local(name) => {
            let episodes = local::episodes(&app.data, &name).ok_or_else(missing)?;
            let episodes = episodes
                .into_iter()
                .map(|file| {
                    let shown = file.rsplit_once('.').map_or(&*file, |f| f.0).to_owned();
                    (file, shown, false)
                })
                .collect();
            Ok(Listing {
                title: name,
                episodes,
            })
        }
        Series::Manatan(id) => {
            let manatan = sources.manatan.as_ref().ok_or_else(missing)?;
            let title = manatan.title(id).map_err(unreachable)?;
            let episodes = manatan.episodes(id).map_err(unreachable)?;
            Ok(Listing {
                title,
                episodes: episodes
                    .into_iter()
                    .map(|e| (e.index.to_string(), e.name, e.watched))
                    .collect(),
            })
        }
    }
}

#[derive(Deserialize)]
struct Which {
    s: String,
    #[serde(default)]
    e: String,
    /// Which subtitle.
    #[serde(default)]
    t: usize,
    /// Which line of it.
    #[serde(default)]
    n: usize,
}

async fn episodes(
    State(app): State<Shared>,
    Extension(sources): Ext,
    Query(which): Query<Which>,
) -> Reply {
    blocking(move || {
        let found = match listing(&app, &sources, &which.s) {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
        let places = local::places(&app.data, &which.s)?;
        let episodes: Vec<_> = found
            .episodes
            .into_iter()
            .map(|(id, name, watched)| {
                let place = places.get(&id).copied().unwrap_or_default();
                json!({ "id": id, "name": name, "position": place.position,
                        "watched": watched || place.watched })
            })
            .collect();
        Ok(Json(json!({ "title": found.title, "episodes": episodes })).into_response())
    })
    .await
}

/// The episode's subtitles: names, and how to read one of them.
enum Tracks {
    Local(Vec<PathBuf>),
    Manatan(Arc<Result<remote::Video, &'static str>>),
}

impl Tracks {
    fn names(&self) -> Vec<String> {
        match self {
            Self::Local(files) => files
                .iter()
                .filter_map(|f| Some(f.file_name()?.to_string_lossy().into_owned()))
                .collect(),
            Self::Manatan(video) => video
                .iter()
                .flat_map(|v| &v.tracks)
                .map(|t| t.name.clone())
                .collect(),
        }
    }
}

fn tracks(app: &Shared, sources: &Sources, key: &str, episode: &str) -> Result<Tracks, Response> {
    match series(key).ok_or_else(missing)? {
        Series::Local(name) => {
            local::video(&app.data, &name, episode).ok_or_else(missing)?;
            Ok(Tracks::Local(
                local::subtitles(&app.data, &name, episode)
                    .iter()
                    .filter_map(|file| local::subtitle(&app.data, &name, file))
                    .collect(),
            ))
        }
        Series::Manatan(id) => {
            let index = episode
                .parse()
                .ok()
                .filter(|&n: &i64| n >= 0)
                .ok_or_else(missing)?;
            let video = sources.video(id, index).ok_or_else(missing)?;
            Ok(Tracks::Manatan(video.map_err(unreachable)?))
        }
    }
}

fn lines(app: &Shared, sources: &Sources, which: &Which) -> Result<Vec<subtitles::Line>, Response> {
    let none = || refuse(StatusCode::NOT_FOUND, "no such subtitle");
    let bytes = match tracks(app, sources, &which.s, &which.e)? {
        Tracks::Local(files) => {
            let file = files.get(which.t).ok_or_else(none)?;
            let mut bytes = Vec::new();
            std::fs::File::open(file)
                .and_then(|f| f.take(subtitles::MAX_FILE).read_to_end(&mut bytes))
                .map_err(|_| none())?;
            bytes
        }
        Tracks::Manatan(video) => {
            let track = video
                .iter()
                .flat_map(|v| &v.tracks)
                .nth(which.t)
                .ok_or_else(none)?;
            let manatan = sources.manatan.as_ref().ok_or_else(none)?;
            manatan.subtitle(&track.path).map_err(unreachable)?
        }
    };
    subtitles::parse(&bytes).ok_or_else(|| {
        refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "This subtitle file is not UTF-8 or UTF-16 text. Save it again as UTF-8.",
        )
    })
}

async fn episode(
    State(app): State<Shared>,
    Extension(sources): Ext,
    Query(which): Query<Which>,
) -> Reply {
    blocking(move || {
        let found = match listing(&app, &sources, &which.s) {
            Ok(found) => found,
            Err(response) => return Ok(response),
        };
        let Some(at) = found.episodes.iter().position(|e| e.0 == which.e) else {
            return Ok(missing());
        };
        let tracks = match tracks(&app, &sources, &which.s, &which.e) {
            Ok(tracks) => tracks,
            Err(response) => return Ok(response),
        };
        let problem = match &tracks {
            Tracks::Local(_) => local::kind(&which.e).err(),
            Tracks::Manatan(video) => video.as_ref().as_ref().err().map(|e| (*e).to_owned()),
        };
        let address = format!(
            "api/anime/video?s={}&e={}",
            encode(&which.s),
            encode(&which.e)
        );
        let place = local::places(&app.data, &which.s)?.get(&which.e).copied();
        let id = |i: Option<usize>| i.and_then(|i| found.episodes.get(i)).map(|e| &e.0);
        Ok(Json(json!({
            "title": found.title,
            "name": found.episodes[at].1,
            "video": problem.is_none().then_some(address),
            "problem": problem,
            "subtitles": tracks.names(),
            "position": place.map_or(0.0, |p| p.position),
            "prev": id(at.checked_sub(1)),
            "next": id(Some(at + 1)),
        }))
        .into_response())
    })
    .await
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn subtitle_lines(
    State(app): State<Shared>,
    Extension(sources): Ext,
    Query(which): Query<Which>,
) -> Reply {
    blocking(move || {
        Ok(match lines(&app, &sources, &which) {
            Ok(lines) => Json(json!({ "lines": lines })).into_response(),
            Err(response) => response,
        })
    })
    .await
}

async fn words(
    State(app): State<Shared>,
    Extension(sources): Ext,
    Query(which): Query<Which>,
) -> Reply {
    blocking(move || {
        let lines = match lines(&app, &sources, &which) {
            Ok(lines) => lines,
            Err(response) => return Ok(response),
        };
        let Some(said) = lines.get(which.n) else {
            return Ok(missing());
        };
        Ok(Json(json!({ "words": line::words(&app, &said.text)? })).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Collect {
    s: String,
    e: String,
    #[serde(default)]
    t: usize,
    n: usize,
    token: usize,
}

async fn collect(
    State(app): State<Shared>,
    Extension(sources): Ext,
    Json(c): Json<Collect>,
) -> Reply {
    blocking(move || {
        let which = Which {
            s: c.s,
            e: c.e,
            t: c.t,
            n: c.n,
        };
        let lines = match lines(&app, &sources, &which) {
            Ok(lines) => lines,
            Err(response) => return Ok(response),
        };
        let Some(said) = lines.get(which.n) else {
            return Ok(missing());
        };
        let manga = format!("anime:{}", which.s);
        let at = PageKey {
            manga: &manga,
            chapter: &which.e,
            page: which.n,
        };
        let done = line::collect(&app, at, &said.text, c.token, DECK)?;
        Ok(done.unwrap_or_else(missing))
    })
    .await
}

#[derive(Deserialize)]
struct Progress {
    s: String,
    e: String,
    position: f64,
    #[serde(default)]
    watched: bool,
}

async fn progress(State(app): State<Shared>, Json(p): Json<Progress>) -> Reply {
    let valid = series(&p.s).is_some()
        && !p.e.is_empty()
        && p.e.len() <= 255
        && p.position.is_finite()
        && p.position >= 0.0;
    if !valid {
        return Ok(refuse(StatusCode::BAD_REQUEST, "bad position"));
    }
    blocking(move || {
        let place = local::Place {
            position: p.position,
            watched: p.watched,
        };
        local::save(&app.data, &p.s, &p.e, place)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// The first byte and, if given, the last one asked for by a `Range` header.
fn range(headers: &HeaderMap) -> Option<(Option<u64>, Option<u64>)> {
    let value = headers.get(header::RANGE)?.to_str().ok()?;
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let number = |t: &str| {
        if t.is_empty() {
            Some(None)
        } else {
            t.parse().ok().map(Some)
        }
    };
    Some((number(from)?, number(to)?))
}

fn video_response(
    status: StatusCode,
    kind: &'static str,
    length: u64,
    range: Option<String>,
    body: Body,
) -> Response {
    let mut response = (
        status,
        [
            (header::CONTENT_TYPE, kind),
            (header::ACCEPT_RANGES, "bytes"),
            (
                header::HeaderName::from_static("cross-origin-resource-policy"),
                "same-origin",
            ),
        ],
        [(header::CONTENT_LENGTH, length)],
        body,
    )
        .into_response();
    if let Some(range) = range.and_then(|r| r.parse().ok()) {
        response.headers_mut().insert(header::CONTENT_RANGE, range);
    }
    response
}

/// A local file, read as it is sent: an episode does not fit in memory.
async fn file(path: PathBuf, kind: &'static str, headers: &HeaderMap) -> Reply {
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let asked = match range(headers) {
        Some((Some(from), to)) => Some((from, to.map_or(size, |t| t.saturating_add(1)).min(size))),
        Some((None, Some(suffix))) => Some((size.saturating_sub(suffix), size)),
        _ => None,
    };
    let Some((start, end)) = asked else {
        let body = Body::from_stream(ReaderStream::new(file));
        return Ok(video_response(StatusCode::OK, kind, size, None, body));
    };
    if start >= end {
        let range = [(header::CONTENT_RANGE, format!("bytes */{size}"))];
        return Ok((StatusCode::RANGE_NOT_SATISFIABLE, range).into_response());
    }
    file.seek(SeekFrom::Start(start)).await?;
    let body = Body::from_stream(ReaderStream::new(file.take(end - start)));
    let range = format!("bytes {start}-{}/{size}", end - 1);
    Ok(video_response(
        StatusCode::PARTIAL_CONTENT,
        kind,
        end - start,
        Some(range),
        body,
    ))
}

async fn video(
    State(app): State<Shared>,
    Extension(sources): Ext,
    Query(which): Query<Which>,
    headers: HeaderMap,
) -> Reply {
    match series(&which.s) {
        Some(Series::Local(name)) => {
            let Some(path) = local::video(&app.data, &name, &which.e) else {
                return Ok(missing());
            };
            match local::kind(&which.e) {
                Ok(kind) => file(path, kind, &headers).await,
                Err(why) => Ok(refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, &why)),
            }
        }
        Some(Series::Manatan(id)) => {
            let Ok(index) = which.e.parse::<i64>() else {
                return Ok(missing());
            };
            let (start, end) = match range(&headers) {
                Some((Some(start), end)) => (start, end),
                _ => (0, None),
            };
            blocking(move || {
                let found = match sources.video(id, index) {
                    Some(found) if index >= 0 => found,
                    _ => return Ok(missing()),
                };
                let found = match found {
                    Ok(found) => found,
                    Err(e) => return Ok(unreachable(e)),
                };
                let (Ok(video), Some(manatan)) = (found.as_ref(), sources.manatan.as_ref()) else {
                    return Ok(missing());
                };
                Ok(match manatan.part(&video.path, start, end) {
                    Ok(part) => video_response(
                        StatusCode::PARTIAL_CONTENT,
                        part.kind,
                        part.bytes.len() as u64,
                        Some(part.range),
                        part.bytes.into(),
                    ),
                    Err(e) => unreachable(e),
                })
            })
            .await
        }
        None => Ok(missing()),
    }
}

fn page(kind: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, kind)], body)
}

fn routes(manatan: Option<Manatan>) -> Router<Shared> {
    Router::new()
        .route(
            "/watch",
            get(|| async { page("text/html; charset=utf-8", include_str!("web/watch.html")) }),
        )
        .route(
            "/watch.js",
            get(|| async { page("text/javascript", include_str!("web/watch.js")) }),
        )
        .route(
            "/watch.css",
            get(|| async { page("text/css", include_str!("web/watch.css")) }),
        )
        .route("/api/anime", get(list))
        .route("/api/anime/episodes", get(episodes))
        .route("/api/anime/episode", get(episode))
        .route("/api/anime/video", get(video))
        .route("/api/anime/lines", get(subtitle_lines))
        .route("/api/anime/words", get(words))
        .route("/api/anime/collect", post(collect))
        .route("/api/anime/progress", post(progress))
        .route_layer(middleware::from_fn(cards_api::same_site))
        .layer(Extension(Arc::new(Sources {
            manatan,
            videos: Mutex::default(),
        })))
}

pub fn router() -> Router<Shared> {
    let manatan = std::env::var("HONDANA_MANATAN")
        .ok()
        .and_then(|url| Manatan::new(&url));
    routes(manatan)
}
