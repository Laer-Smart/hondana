//! Anime from online sources, through miwayomi. A series is `o:<number>` and an episode a
//! number: hondana keeps the extension's own addresses in `anime.db`, so a browser or an agent
//! names what was listed and never hands over an address to be fetched.
//!
//! A video is relayed by hondana, which fetches only public addresses (see `fetch`).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::body::Body;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get, routing::post};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::fetch::{Fetcher, web_address};
use super::miwayomi::{Miwayomi, exact, line, source_id};
use super::{Reply, Which, blocking, local, missing, range, refuse, video_response};
use crate::library::{extensions, image_response, picture};
use crate::web::Shared;

/// The most of a video fetched for one request; the browser asks again for the rest.
pub(super) const CHUNK: u64 = 4 * 1024 * 1024;
const MAX_COVER: u64 = 5 * 1024 * 1024;
/// How long the addresses a source gave are reused.
const KEPT: Duration = Duration::from_secs(30 * 60);

pub(super) type Online = Arc<Service>;

/// What was found for an episode, by series and episode number, and when.
type Resolved = HashMap<(i64, i64), (Instant, Arc<Found>)>;

pub(super) struct Service {
    server: Option<Miwayomi>,
    fetcher: Fetcher,
    /// The videos of episodes asked for lately: a player asks for one many times over.
    resolved: Mutex<Resolved>,
}

impl Service {
    pub(super) fn new(address: Option<&str>, fetcher: Fetcher) -> Online {
        let server = address.and_then(|url| {
            let server = Miwayomi::new(url);
            if server.is_none() {
                eprintln!("HONDANA_MIWAYOMI is not an http or https address; online anime is off");
            }
            server
        });
        Arc::new(Self {
            server,
            fetcher,
            resolved: Mutex::default(),
        })
    }

    pub(super) fn is_set(&self) -> bool {
        self.server.is_some()
    }

    fn server(&self) -> Result<&Miwayomi, Response> {
        self.server.as_ref().ok_or_else(|| {
            refuse(
                StatusCode::NOT_FOUND,
                "No miwayomi server is set. Set HONDANA_MIWAYOMI to its address to watch online \
                 anime.",
            )
        })
    }
}

fn gateway(message: String) -> Response {
    refuse(StatusCode::BAD_GATEWAY, &message)
}

/// Answers early with the response in an `Err`.
macro_rules! ok {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(response) => return Ok(response),
        }
    };
}

fn database(data: &Path) -> Result<Connection> {
    let db = local::database(data)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS online_series (id INTEGER PRIMARY KEY, source TEXT NOT NULL,
             url TEXT NOT NULL, title TEXT NOT NULL, cover TEXT, UNIQUE (source, url));
         CREATE TABLE IF NOT EXISTS online_episodes (id INTEGER PRIMARY KEY, series INTEGER NOT NULL,
             url TEXT NOT NULL, name TEXT NOT NULL, place INTEGER, UNIQUE (series, url));",
    )?;
    Ok(db)
}

fn number(text: &str) -> Option<i64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// The number in a key such as `o:3`.
pub(super) fn id(key: &str) -> Option<i64> {
    number(key.strip_prefix("o:")?)
}

struct Series {
    id: i64,
    source: String,
    url: String,
    title: String,
    cover: Option<String>,
}

fn series(db: &Connection, key: &str) -> Result<Option<Series>> {
    let Some(id) = id(key) else { return Ok(None) };
    let found = db
        .query_row(
            "SELECT source, url, title, cover FROM online_series WHERE id = ?1",
            [id],
            |r| {
                Ok(Series {
                    id,
                    source: r.get(0)?,
                    url: r.get(1)?,
                    title: r.get(2)?,
                    cover: r.get(3)?,
                })
            },
        )
        .optional()?;
    Ok(found)
}

/// The series' listed episodes in order: number, address and name.
fn stored(db: &Connection, series: i64) -> Result<Vec<(i64, String, String)>> {
    let mut query = db.prepare(
        "SELECT id, url, name FROM online_episodes WHERE series = ?1 AND place IS NOT NULL
         ORDER BY place",
    )?;
    let found = query
        .query_map([series], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// Whether there is such an episode of such a series, to keep a place in.
pub(super) fn known(data: &Path, key: &str, episode: &str) -> Result<bool> {
    let (Some(series), Some(episode)) = (id(key), number(episode)) else {
        return Ok(false);
    };
    let found = database(data)?
        .query_row(
            "SELECT 1 FROM online_episodes WHERE series = ?1 AND id = ?2",
            [series, episode],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Online series that have a place kept in them.
pub(super) fn watching(data: &Path) -> Result<Vec<Value>> {
    let db = database(data)?;
    let mut query = db.prepare(
        "SELECT id, title, cover IS NOT NULL FROM online_series
         WHERE 'o:' || id IN (SELECT series FROM progress) ORDER BY title",
    )?;
    let found = query
        .query_map([], |r| {
            Ok(json!({ "key": format!("o:{}", r.get::<_, i64>(0)?),
                       "title": r.get::<_, String>(1)?, "cover": r.get::<_, bool>(2)? }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// Oldest first. Sources list newest first; their numbers are used when all have one.
fn in_order(mut listed: Vec<Value>) -> Vec<Value> {
    listed.reverse();
    let number = |e: &Value| e["episode_number"].as_f64().filter(|n| *n >= 0.0);
    if listed.iter().all(|e| number(e).is_some()) {
        listed.sort_by(|a, b| {
            number(a)
                .unwrap_or(0.0)
                .total_cmp(&number(b).unwrap_or(0.0))
        });
    }
    listed
}

/// A series' episodes, asked of the source again.
pub(super) async fn episodes(app: Shared, online: Online, key: String) -> Reply {
    blocking(move || {
        let mut db = database(&app.data)?;
        let server = ok!(online.server());
        let Some(series) = series(&db, &key)? else {
            return Ok(missing());
        };
        let listed = ok!(server
            .episodes(&series.source, &series.url)
            .map_err(gateway));
        let change = db.transaction()?;
        change.execute(
            "UPDATE online_episodes SET place = NULL WHERE series = ?1",
            [series.id],
        )?;
        for (place, episode) in in_order(listed).iter().take(5000).enumerate() {
            let Some(url) = exact(&episode["url"]) else {
                continue;
            };
            let name = Some(line(&episode["name"]))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("Episode {}", place + 1));
            change.execute(
                "INSERT INTO online_episodes (series, url, name, place) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (series, url) DO UPDATE SET name = ?3, place = ?4",
                params![series.id, url, name, place as i64],
            )?;
        }
        change.commit()?;
        let places = local::places(&app.data, &key)?;
        let episodes: Vec<Value> = stored(&db, series.id)?
            .into_iter()
            .map(|(id, _, name)| {
                let at = places.get(&id.to_string()).copied().unwrap_or_default();
                json!({ "id": id.to_string(), "name": name, "position": at.position,
                        "watched": at.watched })
            })
            .collect();
        Ok(Json(
            json!({ "title": series.title, "episodes": episodes, "online": true,
                        "cover": series.cover.is_some() }),
        )
        .into_response())
    })
    .await
}

struct Video {
    url: String,
    title: String,
    preferred: bool,
    height: i64,
    /// `referer`, `origin` and `user-agent` only.
    headers: Vec<(&'static str, String)>,
}

struct Found {
    videos: Vec<Video>,
    /// The videos the source gave, playable or not.
    given: usize,
}

/// Whether the address could be a plain file that a browser plays: no playlist, no torrent.
fn direct(url: &str) -> bool {
    let Ok(uri) = web_address(url) else {
        return false;
    };
    let path = uri.path().to_ascii_lowercase();
    !path.contains(".m3u8")
        && ![".m3u", ".mpd", ".mkv", ".ts", ".avi", ".torrent"]
            .iter()
            .any(|end| path.ends_with(end))
        && !uri
            .query()
            .is_some_and(|q| q.to_ascii_lowercase().contains(".m3u8"))
}

/// The `720` of `Server - 720p`.
fn height_in(title: &str) -> i64 {
    title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find_map(|word| number(word.strip_suffix(['p', 'P'])?))
        .unwrap_or(0)
}

fn videos(listed: &[Value]) -> Found {
    let videos = listed
        .iter()
        .filter_map(|v| {
            let url = exact(&v["videoUrl"]).filter(|url| direct(url))?;
            let title = line(&v["videoTitle"]);
            let headers = v["headers"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| {
                    let name = ["referer", "origin", "user-agent"]
                        .into_iter()
                        .find(|allowed| name.eq_ignore_ascii_case(allowed))?;
                    Some((name, exact(value)?))
                })
                .collect();
            Some(Video {
                height: v["resolution"]
                    .as_i64()
                    .unwrap_or_else(|| height_in(&title)),
                preferred: v["preferred"] == true,
                url,
                title,
                headers,
            })
        })
        .take(50)
        .collect();
    Found {
        videos,
        given: listed.len(),
    }
}

/// The one to play unless another is asked for: what the source prefers, else the sharpest.
fn best(videos: &[Video]) -> usize {
    (0..videos.len())
        .rev()
        .max_by_key(|&i| (videos[i].preferred, videos[i].height))
        .unwrap_or(0)
}

impl Service {
    /// The videos of an episode, and whether they were kept from an earlier question.
    fn resolve(
        &self,
        series: &Series,
        episode: (i64, &str),
        fresh: bool,
    ) -> Result<(Arc<Found>, bool), Response> {
        let server = self.server()?;
        let at = (series.id, episode.0);
        if let Some((when, found)) = self.resolved.lock().expect("videos").get(&at)
            && !fresh
            && when.elapsed() < KEPT
        {
            return Ok((found.clone(), true));
        }
        let listed = server.videos(&series.source, episode.1).map_err(gateway)?;
        let found = Arc::new(videos(&listed));
        let mut kept = self.resolved.lock().expect("videos");
        kept.retain(|_, (when, _)| when.elapsed() < KEPT);
        kept.insert(at, (Instant::now(), found.clone()));
        Ok((found, false))
    }
}

fn why_not(found: &Found) -> Option<&'static str> {
    if !found.videos.is_empty() {
        None
    } else if found.given == 0 {
        Some("The source gave no video for this episode.")
    } else {
        Some("This source's video format is not supported yet.")
    }
}

/// One episode, as the player wants it.
pub(super) async fn episode(app: Shared, online: Online, which: Which) -> Reply {
    blocking(move || {
        let db = database(&app.data)?;
        let Some(series) = series(&db, &which.s)? else {
            return Ok(missing());
        };
        let listed = stored(&db, series.id)?;
        let Some(at) = listed.iter().position(|e| e.0.to_string() == which.e) else {
            return Ok(missing());
        };
        let (episode, url, name) = &listed[at];
        // Asked afresh each time the episode is opened: the addresses expire.
        let (found, _) = ok!(online.resolve(&series, (*episode, url), true));
        let chosen = which.q.filter(|&q| q < found.videos.len());
        let chosen = chosen.unwrap_or_else(|| best(&found.videos));
        let problem = why_not(&found);
        let address = format!(
            "api/anime/video?s={}&e={episode}&q={chosen}",
            super::encode(&which.s)
        );
        let id = |i: Option<usize>| i.and_then(|i| listed.get(i)).map(|e| e.0.to_string());
        let place = local::places(&app.data, &which.s)?.get(&which.e).copied();
        let qualities: Vec<&str> = found.videos.iter().map(|v| v.title.as_str()).collect();
        Ok(Json(json!({
            "title": series.title,
            "name": name,
            "video": problem.is_none().then_some(address),
            "problem": problem,
            "online": true,
            "qualities": qualities,
            "quality": chosen,
            "subtitles": [],
            "position": place.map_or(0.0, |p| p.position),
            "prev": id(at.checked_sub(1)),
            "next": id(Some(at + 1)),
        }))
        .into_response())
    })
    .await
}

struct Part {
    kind: &'static str,
    range: String,
    bytes: Vec<u8>,
}

enum Refused {
    /// The address no longer works: ask the source again.
    Stale(u16),
    Range,
    Other(&'static str),
}

/// The content type a browser is told. Nothing that is not a video is passed on.
fn video_kind(said: &str, url: &str) -> Result<&'static str, Refused> {
    let said = said.split(';').next().unwrap_or("").trim();
    let webm = web_address(url).is_ok_and(|u| u.path().to_ascii_lowercase().ends_with(".webm"));
    match said.to_ascii_lowercase().as_str() {
        "video/mp4" | "application/mp4" | "video/x-m4v" | "video/quicktime" => Ok("video/mp4"),
        "video/webm" => Ok("video/webm"),
        "" | "application/octet-stream" | "binary/octet-stream" => {
            Ok(if webm { "video/webm" } else { "video/mp4" })
        }
        _ => Err(Refused::Other(
            "This source's video format is not supported yet.",
        )),
    }
}

/// `bytes 0-9/100` as its first byte and the whole size.
fn content_range(value: &str) -> Option<(u64, &str)> {
    let (span, size) = value.strip_prefix("bytes ")?.split_once('/')?;
    let start = span.split_once('-')?.0.parse().ok()?;
    (size == "*" || number(size).is_some()).then_some((start, size))
}

/// Up to `CHUNK` bytes of a video.
fn part(
    fetcher: &Fetcher,
    video: &Video,
    asked: (Option<u64>, Option<u64>),
) -> Result<Part, Refused> {
    let (wanted, first) = match asked {
        (None, Some(suffix)) => (format!("bytes=-{}", suffix.min(CHUNK)), None),
        (from, to) => {
            let from = from.unwrap_or(0);
            let last = from.saturating_add(CHUNK - 1);
            let to = to.map_or(last, |t| t.min(last));
            (format!("bytes={from}-{to}"), Some(from))
        }
    };
    let mut headers: Vec<(&str, &str)> = video
        .headers
        .iter()
        .map(|(n, v)| (*n, v.as_str()))
        .collect();
    headers.push(("range", &wanted));
    let failed = |e: &dyn std::fmt::Display| {
        eprintln!("online video: {e}");
        Refused::Other("The video could not be fetched from the source.")
    };
    let response = fetcher
        .get(&video.url, &headers)
        .map_err(|e| failed(&format!("{e:#}")))?;
    let header = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
    match response.status().as_u16() {
        206 => {}
        416 => return Err(Refused::Range),
        code @ (401 | 403 | 404 | 410) => return Err(Refused::Stale(code)),
        200 => {
            return Err(Refused::Other(
                "The source cannot send this video in parts.",
            ));
        }
        code => return Err(failed(&format!("answered {code}"))),
    }
    let kind = video_kind(header("content-type").unwrap_or(""), &video.url)?;
    let (start, size) = header("content-range")
        .and_then(content_range)
        .filter(|(start, _)| first.is_none_or(|first| *start == first))
        .map(|(start, size)| (start, size.to_owned()))
        .ok_or_else(|| failed(&"a part other than the one asked for"))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(CHUNK)
        .read_to_end(&mut bytes)
        .map_err(|e| failed(&e))?;
    let end = (bytes.len() as u64)
        .checked_sub(1)
        .and_then(|n| start.checked_add(n))
        .ok_or_else(|| failed(&"an empty part"))?;
    Ok(Part {
        kind,
        range: format!("bytes {start}-{end}/{size}"),
        bytes,
    })
}

pub(super) async fn video(app: Shared, online: Online, which: Which, headers: HeaderMap) -> Reply {
    let asked = range(&headers).unwrap_or((Some(0), None));
    blocking(move || {
        let db = database(&app.data)?;
        let Some(series) = series(&db, &which.s)? else {
            return Ok(missing());
        };
        let listed = stored(&db, series.id)?;
        let Some((episode, url, _)) = listed.iter().find(|e| e.0.to_string() == which.e) else {
            return Ok(missing());
        };
        let (mut found, kept) = ok!(online.resolve(&series, (*episode, url), false));
        let pick = |found: &Found| {
            which
                .q
                .filter(|&q| q < found.videos.len())
                .unwrap_or_else(|| best(&found.videos))
        };
        let Some(chosen) = found.videos.get(pick(&found)) else {
            return Ok(refuse(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                why_not(&found).unwrap_or("no video"),
            ));
        };
        let mut answer = part(&online.fetcher, chosen, asked);
        if kept && matches!(answer, Err(Refused::Stale(_))) {
            (found, _) = ok!(online.resolve(&series, (*episode, url), true));
            if let Some(chosen) = found.videos.get(pick(&found)) {
                answer = part(&online.fetcher, chosen, asked);
            }
        }
        Ok(match answer {
            Ok(part) => video_response(
                StatusCode::PARTIAL_CONTENT,
                part.kind,
                part.bytes.len() as u64,
                Some(part.range),
                Body::from(part.bytes),
            ),
            Err(Refused::Range) => StatusCode::RANGE_NOT_SATISFIABLE.into_response(),
            Err(Refused::Stale(code)) => gateway(format!(
                "The source refused to send the video (it answered {code})."
            )),
            Err(Refused::Other(why)) => gateway(why.to_owned()),
        })
    })
    .await
}

async fn cover(
    State(app): State<Shared>,
    Extension(online): Extension<Online>,
    Query(which): Query<Which>,
) -> Reply {
    blocking(move || {
        let found = series(&database(&app.data)?, &which.s)?;
        let Some(url) = found.and_then(|s| s.cover) else {
            return Ok(missing());
        };
        let Ok(response) = online.fetcher.get(&url, &[]) else {
            return Ok(missing());
        };
        if !response.status().is_success() {
            return Ok(missing());
        }
        let mut bytes = Vec::new();
        let read = response
            .into_body()
            .into_reader()
            .take(MAX_COVER + 1)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() as u64 > MAX_COVER {
            return Ok(missing());
        }
        Ok(match picture(bytes) {
            Ok(found) => image_response(found),
            Err(e) => e.into_response(),
        })
    })
    .await
}

async fn sources(Extension(online): Extension<Online>) -> Reply {
    blocking(move || {
        let listed = ok!(ok!(online.server()).sources().map_err(gateway));
        let mut found: Vec<(bool, String, Value)> = listed
            .iter()
            .filter_map(|s| {
                let id = s["id"].as_str().filter(|id| source_id(id))?;
                let (name, lang) = (line(&s["name"]), line(&s["lang"]));
                let order = (lang != "ja", name.to_lowercase());
                Some((
                    order.0,
                    order.1,
                    json!({ "id": id, "name": name, "lang": lang }),
                ))
            })
            .collect();
        found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let found: Vec<Value> = found.into_iter().map(|s| s.2).collect();
        Ok(Json(json!({ "sources": found })).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Search {
    source: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    page: u32,
}

/// A POST: it keeps what was found, so that it can be named afterwards.
async fn search(
    State(app): State<Shared>,
    Extension(online): Extension<Online>,
    Json(search): Json<Search>,
) -> Reply {
    blocking(move || {
        let server = ok!(online.server());
        if !source_id(&search.source) || search.query.len() > 500 {
            return Ok(missing());
        }
        let (listed, more) = ok!(server
            .search(&search.source, search.query.trim(), search.page)
            .map_err(gateway));
        let mut db = database(&app.data)?;
        let change = db.transaction()?;
        let mut found = Vec::new();
        for anime in listed.iter().take(200) {
            let Some(url) = exact(&anime["url"]) else {
                continue;
            };
            let title = Some(line(&anime["title"]))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Untitled".into());
            let cover = exact(&anime["thumbnail_url"]);
            let (id, cover): (i64, bool) = change.query_row(
                "INSERT INTO online_series (source, url, title, cover) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (source, url) DO UPDATE
                 SET title = ?3, cover = coalesce(?4, cover)
                 RETURNING id, cover IS NOT NULL",
                params![search.source, url, title, cover],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            found.push(json!({ "key": format!("o:{id}"), "title": title, "cover": cover }));
        }
        change.commit()?;
        Ok(Json(json!({ "series": found, "more": more })).into_response())
    })
    .await
}

/// Every extension the repositories offer and every installed one, as the library's
/// extensions page takes them.
fn offered(server: &Miwayomi) -> Result<Value, String> {
    let repos = server.repositories()?;
    let installed = server.installed()?;
    let have: HashMap<String, &Value> = installed
        .iter()
        .filter_map(|e| Some((exact(&e["pkg"])?, e)))
        .collect();
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut error = None;
    let row = |e: &Value, pkg: &str, installed: bool| {
        json!({ "id": pkg, "name": line(&e["name"]), "lang": line(&e["lang"]),
                "version": line(&e["version"]), "nsfw": e["nsfw"] == true, "repo": "",
                "installed": installed, "update": false, "obsolete": false, "icon": null })
    };
    for repo in &repos {
        match server.offered(repo) {
            Ok(offered) => {
                for e in &offered {
                    let Some(pkg) = exact(&e["pkg"]).filter(|p| extensions::id(p).is_ok()) else {
                        continue;
                    };
                    if seen.insert(pkg.clone()) {
                        found.push(row(e, &pkg, have.contains_key(&pkg)));
                    }
                }
            }
            Err(e) => error = Some(e),
        }
    }
    for (pkg, e) in &have {
        if extensions::id(pkg).is_ok() && !seen.contains(pkg) {
            found.push(row(e, pkg, true));
        }
    }
    found.sort_by_cached_key(|e| {
        (
            e["installed"] != true,
            e["lang"] != "ja",
            line(&e["name"]).to_lowercase(),
        )
    });
    Ok(json!({ "server": "miwayomi", "repos": repos, "extensions": found, "error": error }))
}

async fn list_extensions(Extension(online): Extension<Online>) -> Reply {
    blocking(move || {
        let found = ok!(offered(ok!(online.server())).map_err(gateway));
        Ok(Json(found).into_response())
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Change {
    /// Nothing to do: the repositories are asked every time they are listed.
    Refresh,
    Install {
        id: String,
    },
    Uninstall {
        id: String,
    },
}

/// Installs from what an added repository offers under this package name: no address is
/// taken from the caller.
fn install(server: &Miwayomi, pkg: &str) -> Result<(), String> {
    let mut error = None;
    for repo in server.repositories()? {
        match server.offered(&repo) {
            Ok(offered) => {
                let apk = offered
                    .iter()
                    .find(|e| e["pkg"] == pkg)
                    .and_then(|e| exact(&e["apk"]));
                if let Some(apk) = apk {
                    return server.install(&repo, &apk);
                }
            }
            Err(e) => error = Some(e),
        }
    }
    Err(error.unwrap_or_else(|| "No added repository offers this extension.".into()))
}

async fn change_extension(
    Extension(online): Extension<Online>,
    Json(change): Json<Change>,
) -> Reply {
    blocking(move || {
        let server = ok!(online.server());
        match change {
            Change::Refresh => {}
            Change::Install { id } => {
                if extensions::id(&id).is_err() {
                    return Ok(missing());
                }
                ok!(install(server, &id).map_err(gateway));
            }
            Change::Uninstall { id } => {
                if extensions::id(&id).is_err() {
                    return Ok(missing());
                }
                ok!(server.uninstall(&id).map_err(gateway));
            }
        }
        // The sources have changed.
        online.resolved.lock().expect("videos").clear();
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Repository {
    url: String,
    add: bool,
}

async fn repos(Extension(online): Extension<Online>, Json(repo): Json<Repository>) -> Reply {
    blocking(move || {
        let server = ok!(online.server());
        let Ok(url) = extensions::repository(&repo.url) else {
            let message = "a repository link starts with http:// or https://";
            return Ok(refuse(StatusCode::BAD_REQUEST, message));
        };
        let mut all = ok!(server.repositories().map_err(gateway));
        all.retain(|r| r != url);
        if repo.add {
            all.push(url.to_owned());
        }
        ok!(server.set_repositories(&all).map_err(gateway));
        Ok(Json(json!({ "repos": all })).into_response())
    })
    .await
}

/// The routes only online anime has. The rest are shared with local anime, in `anime.rs`.
pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/anime/sources", get(sources))
        .route("/api/anime/search", post(search))
        .route("/api/anime/cover", get(cover))
        .route(
            "/api/anime/extensions",
            get(list_extensions).post(change_extension),
        )
        .route("/api/anime/repos", post(repos))
}
