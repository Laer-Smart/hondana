//! Manga library and reader.
//!
//! Manga come from folders and CBZ files under `manga/` in the data folder, from a
//! Suwayomi-Server at `HONDANA_SUWAYOMI` and from a Manatan at `HONDANA_MANATAN`. A manga is
//! named by a key (`l:<folder>`, `s:<Suwayomi id>` or `m:<Manatan id>`), a chapter by a string (file name, or Suwayomi's source order) and a page
//! by its number, so the browser never hands the server a path or an address.

mod extensions;
mod local;
mod manatan;
mod migrate;
mod suwayomi;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::{Query, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::web::Shared;
use extensions::Extension as Listed;
use manatan::Manatan;
pub(crate) use migrate::{count, migrate};
use suwayomi::Suwayomi;

type Source = Extension<Arc<Option<Suwayomi>>>;
type Bridge = Extension<Arc<Option<Manatan>>>;

/// What went wrong, in words that can be shown to the reader.
pub(crate) struct Error(StatusCode, String);

impl Error {
    fn not_found() -> Self {
        Self(StatusCode::NOT_FOUND, "not found".into())
    }

    fn internal(e: impl std::fmt::Display) -> Self {
        eprintln!("error: {e}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "something went wrong".into(),
        )
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

pub(crate) type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq)]
pub(crate) enum Key {
    Local(String),
    Suwayomi(i64),
    Manatan(i64),
}

impl Key {
    pub(crate) fn parse(key: &str) -> Result<Self> {
        match key.split_once(':') {
            Some(("l", name)) if local::is_name(name) => Ok(Self::Local(name.to_owned())),
            Some(("s", id)) => number(id).map(Self::Suwayomi),
            // Manatan's ids do not fit in 32 bits.
            Some(("m", id)) => id
                .parse::<u64>()
                .ok()
                .and_then(|n| i64::try_from(n).ok())
                .map(Self::Manatan)
                .ok_or_else(Error::not_found),
            _ => Err(Error::not_found()),
        }
    }
}

fn number(text: &str) -> Result<i64> {
    match text.parse::<i32>() {
        Ok(n) if n >= 0 => Ok(n.into()),
        _ => Err(Error::not_found()),
    }
}

fn need(source: &Option<Suwayomi>) -> Result<&Suwayomi> {
    source.as_ref().ok_or_else(|| {
        Error(
            StatusCode::NOT_FOUND,
            "set HONDANA_SUWAYOMI to read from online sources".into(),
        )
    })
}

fn bridge(manatan: &Option<Manatan>) -> Result<&Manatan> {
    manatan.as_ref().ok_or_else(Error::not_found)
}

/// File and network work, kept off the request threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(Error::internal)?
}

/// The picture of one page, and its content type. This is also where OCR would get its input.
pub(crate) fn page_image(
    data: &std::path::Path,
    source: Option<&Suwayomi>,
    manatan: Option<&Manatan>,
    key: &Key,
    chapter: &str,
    page: usize,
) -> Result<(&'static str, Vec<u8>)> {
    let bytes = match key {
        Key::Local(series) => local::page(data, series, chapter, page)?,
        Key::Suwayomi(id) => {
            source
                .ok_or_else(Error::not_found)?
                .page(*id, number(chapter)?, page)?
        }
        Key::Manatan(id) => {
            manatan
                .ok_or_else(Error::not_found)?
                .page(*id, number(chapter)?, page)?
        }
    };
    picture(bytes)
}

/// A page's picture by key, for code outside the library. It asks the same sources the library
/// does, and blocks.
pub(crate) fn picture_of(
    data: &std::path::Path,
    key: &str,
    chapter: &str,
    page: usize,
) -> Result<(&'static str, Vec<u8>)> {
    let env = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
    let source = env("HONDANA_SUWAYOMI").and_then(|url| Suwayomi::new(&url));
    let manatan = env("HONDANA_MANATAN").and_then(|url| Manatan::new(&url));
    let key = Key::parse(key)?;
    page_image(data, source.as_ref(), manatan.as_ref(), &key, chapter, page)
}

/// For a page of a local manga: the file with this extension beside its volume, if there is
/// one, and the name of the page's picture.
pub(crate) fn beside(
    data: &std::path::Path,
    key: &str,
    chapter: &str,
    page: usize,
    extension: &str,
) -> Option<(PathBuf, String)> {
    match Key::parse(key).ok()? {
        Key::Local(series) => local::beside(data, &series, chapter, page, extension),
        _ => None,
    }
}

/// Only what looks like a raster picture is passed on, whatever its name or sender says.
pub(crate) fn picture(bytes: Vec<u8>) -> Result<(&'static str, Vec<u8>)> {
    let kind = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        [
            _,
            _,
            _,
            _,
            b'f',
            b't',
            b'y',
            b'p',
            b'a',
            b'v',
            b'i',
            b'f' | b's',
            ..,
        ] => "image/avif",
        _ => return Err(Error(StatusCode::BAD_GATEWAY, "not a picture".into())),
    };
    Ok((kind, bytes))
}

fn image_response((kind, bytes): (&'static str, Vec<u8>)) -> Response {
    (
        [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "private, max-age=3600"),
            (
                header::HeaderName::from_static("cross-origin-resource-policy"),
                "same-origin",
            ),
        ],
        bytes,
    )
        .into_response()
}

#[derive(Serialize)]
pub(crate) struct Entry {
    key: String,
    title: String,
    unread: Option<i64>,
    #[serde(rename = "inLibrary")]
    in_library: bool,
}

#[derive(Serialize)]
pub(crate) struct Chapter {
    id: String,
    name: String,
    read: bool,
    /// The page to carry on from, counting from 0.
    page: usize,
}

#[derive(Serialize)]
pub(crate) struct Manga {
    title: String,
    author: Option<String>,
    description: Option<String>,
    #[serde(rename = "inLibrary")]
    in_library: bool,
    /// In reading order.
    chapters: Vec<Chapter>,
}

#[derive(Serialize)]
pub(crate) struct Opened {
    title: String,
    name: String,
    pages: usize,
    page: usize,
    prev: Option<String>,
    next: Option<String>,
}

/// Finds a chapter in reading order and says where to start it.
fn opened(manga: Manga, chapter: &str, pages: usize) -> Result<Opened> {
    let at = manga
        .chapters
        .iter()
        .position(|c| c.id == chapter)
        .ok_or_else(Error::not_found)?;
    let here = &manga.chapters[at];
    let page = if here.read {
        0
    } else {
        here.page.min(pages.saturating_sub(1))
    };
    Ok(Opened {
        name: here.name.clone(),
        pages,
        page,
        prev: at.checked_sub(1).map(|i| manga.chapters[i].id.clone()),
        next: manga.chapters.get(at + 1).map(|c| c.id.clone()),
        title: manga.title,
    })
}

async fn shelf(
    State(app): State<Shared>,
    Extension(source): Source,
    Extension(manatan): Bridge,
) -> Result<Response> {
    blocking(move || {
        let mut manga = local::library(&app.data)?;
        let mut error = None;
        if let Some(source) = source.as_ref() {
            match source.library() {
                Ok(online) => manga.extend(online),
                Err(e) => error = Some(e.1),
            }
        }
        if let Some(manatan) = manatan.as_ref() {
            match manatan.library() {
                Ok(followed) => manga.extend(followed),
                Err(e) => error = Some(e.1),
            }
        }
        Ok(Json(json!({
            "suwayomi": source.is_some(), "manatan": manatan.is_some(),
            "error": error, "manga": manga
        }))
        .into_response())
    })
    .await
}

/// A source to search. The id says which server it is in: `s:<id>` or `m:<id>`.
#[derive(Deserialize, Serialize)]
struct SourceInfo {
    id: String,
    name: String,
    lang: String,
    #[serde(default)]
    nsfw: bool,
}

/// Every installed source, Japanese ones first. One server failing does not hide the other.
async fn sources(Extension(source): Source, Extension(manatan): Bridge) -> Result<Response> {
    blocking(move || {
        let mut found: Vec<SourceInfo> = Vec::new();
        let mut error = None;
        if let Some(source) = source.as_ref() {
            match source.sources() {
                Ok(listed) => {
                    let listed: Vec<SourceInfo> =
                        serde_json::from_value(listed).map_err(Error::internal)?;
                    found.extend(listed.into_iter().map(|s| SourceInfo {
                        id: format!("s:{}", s.id),
                        lang: match s.lang.as_str() {
                            "localsourcelang" => "local".into(),
                            _ => s.lang,
                        },
                        ..s
                    }));
                }
                Err(e) => error = Some(e.1),
            }
        }
        if let Some(manatan) = manatan.as_ref() {
            match manatan.sources() {
                Ok(listed) => {
                    found.extend(listed.into_iter().map(|(id, name, lang, nsfw)| SourceInfo {
                        id: format!("m:{id}"),
                        name,
                        lang,
                        nsfw,
                    }))
                }
                Err(e) => error = Some(e.1),
            }
        }
        found.sort_by_cached_key(|s| (s.lang != "ja", s.name.to_lowercase()));
        let extensions = source.is_some() || manatan.is_some();
        Ok(
            Json(json!({ "sources": found, "extensions": extensions, "error": error }))
                .into_response(),
        )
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

async fn search(
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(search): Json<Search>,
) -> Result<Response> {
    blocking(move || {
        let (manga, more) = match search.source.split_once(':') {
            Some(("s", id)) => {
                id.parse::<i64>().map_err(|_| Error::not_found())?;
                need(&source)?.search(id, &search.query, search.page)?
            }
            Some(("m", id)) => bridge(&manatan)?.search(id, &search.query, search.page)?,
            _ => return Err(Error::not_found()),
        };
        Ok(Json(json!({ "manga": manga, "more": more })).into_response())
    })
    .await
}

/// The one server whose extensions are managed. Suwayomi wins when both are set, so that an
/// id always means one thing; Manatan's are then managed in Manatan.
enum Extending<'a> {
    Suwayomi(&'a Suwayomi),
    Manatan(&'a Manatan),
}

impl<'a> Extending<'a> {
    fn pick(source: &'a Option<Suwayomi>, manatan: &'a Option<Manatan>) -> Result<Self> {
        match (source, manatan) {
            (Some(source), _) => Ok(Self::Suwayomi(source)),
            (None, Some(manatan)) => Ok(Self::Manatan(manatan)),
            (None, None) => Err(Error(
                StatusCode::NOT_FOUND,
                "set HONDANA_SUWAYOMI or HONDANA_MANATAN to manage extensions".into(),
            )),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Suwayomi(_) => "Suwayomi",
            Self::Manatan(_) => "Manatan",
        }
    }

    fn list(&self, refresh: bool) -> Result<Vec<Listed>> {
        match self {
            Self::Suwayomi(s) => s.extensions(refresh),
            Self::Manatan(m) => m.extensions(refresh),
        }
    }

    fn change(&self, action: &'static str, id: &str) -> Result<()> {
        match self {
            Self::Suwayomi(s) => s.change_extension(action, id),
            Self::Manatan(m) => m.change_extension(action, id),
        }
    }

    fn icon(&self, icon: &str) -> Result<Vec<u8>> {
        match self {
            Self::Suwayomi(s) => s.icon(icon),
            Self::Manatan(m) => m.icon(icon),
        }
    }

    fn repositories(&self) -> Result<Vec<String>> {
        match self {
            Self::Suwayomi(s) => s.repositories(),
            Self::Manatan(m) => m.repositories(),
        }
    }

    fn set_repository(&self, url: &str, add: bool) -> Result<Vec<String>> {
        match self {
            Self::Suwayomi(s) => s.set_repository(url, add),
            Self::Manatan(m) => m.set_repository(url, add),
        }
    }
}

/// The added repositories, the extensions on offer and the name of the server they are in.
async fn extensions(Extension(source): Source, Extension(manatan): Bridge) -> Result<Response> {
    blocking(move || {
        let target = Extending::pick(&source, &manatan)?;
        Ok(Json(json!({
            "server": target.name(),
            "repos": target.repositories()?, "extensions": target.list(false)?
        }))
        .into_response())
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Change {
    /// Asks the repositories what they offer now.
    Refresh,
    Install {
        id: String,
    },
    Update {
        id: String,
    },
    Uninstall {
        id: String,
    },
}

async fn change_extension(
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(change): Json<Change>,
) -> Result<Response> {
    blocking(move || {
        let target = Extending::pick(&source, &manatan)?;
        match change {
            Change::Refresh => drop(target.list(true)?),
            Change::Install { id } => target.change("install", &id)?,
            Change::Update { id } => target.change("update", &id)?,
            Change::Uninstall { id } => target.change("uninstall", &id)?,
        }
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Repository {
    url: String,
    add: bool,
}

async fn repos(
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(repo): Json<Repository>,
) -> Result<Response> {
    blocking(move || {
        let target = Extending::pick(&source, &manatan)?;
        let repos = target.set_repository(&repo.url, repo.add)?;
        Ok(Json(json!({ "repos": repos })).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Icon {
    /// Manatan's file name or Suwayomi's package name, as the list gave it.
    apk: String,
}

async fn icon(
    Extension(source): Source,
    Extension(manatan): Bridge,
    Query(icon): Query<Icon>,
) -> Result<Response> {
    blocking(move || {
        let bytes = Extending::pick(&source, &manatan)?.icon(&icon.apk)?;
        picture(bytes).map(image_response)
    })
    .await
}

/// The cover of an online manga is kept here once it has been fetched: sources hand out cover
/// links that expire, and Manatan goes on asking for the old one.
fn saved_cover(data: &std::path::Path, key: &Key) -> Option<PathBuf> {
    let name = match key {
        Key::Local(_) => return None,
        Key::Suwayomi(id) => format!("s-{id}"),
        Key::Manatan(id) => format!("m-{id}"),
    };
    Some(data.join("covers").join(name))
}

/// The saved cover if there is one and it is not being renewed, else a fetched one, which is
/// then saved. Only a picture is ever saved, so a failed renewal leaves the old one.
fn kept(
    path: &std::path::Path,
    renew: bool,
    fetch: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<(&'static str, Vec<u8>)> {
    if !renew && let Ok(found) = std::fs::read(path) {
        return picture(found);
    }
    let fetched = picture(fetch()?)?;
    if let Err(e) = keep(path, &fetched.1) {
        eprintln!("cover not saved: {e}");
    }
    Ok(fetched)
}

/// Writes beside the file and renames, so that half a cover is never read.
fn keep(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let partial = path.with_extension(format!("{}.part", NEXT.fetch_add(1, Ordering::Relaxed)));
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

fn cover_of(
    data: &std::path::Path,
    source: Option<&Suwayomi>,
    manatan: Option<&Manatan>,
    key: &Key,
    renew: bool,
) -> Result<(&'static str, Vec<u8>)> {
    let fetch = || match key {
        Key::Local(series) => local::cover(data, series),
        Key::Suwayomi(id) => source.ok_or_else(Error::not_found)?.cover(*id),
        Key::Manatan(id) => manatan.ok_or_else(Error::not_found)?.cover(*id),
    };
    match saved_cover(data, key) {
        Some(path) => kept(&path, renew, fetch),
        None => picture(fetch()?),
    }
}

#[derive(Deserialize)]
struct Show {
    key: String,
    #[serde(default)]
    refresh: bool,
}

async fn manga(
    State(app): State<Shared>,
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(show): Json<Show>,
) -> Result<Response> {
    blocking(move || {
        let key = Key::parse(&show.key)?;
        let manga = match &key {
            Key::Local(series) => local::manga(&app.data, series)?,
            Key::Suwayomi(id) => need(&source)?.manga(*id, show.refresh)?,
            Key::Manatan(id) => bridge(&manatan)?.manga(*id, show.refresh)?,
        };
        if show.refresh && saved_cover(&app.data, &key).is_some() {
            let (source, manatan) = (source.as_ref().as_ref(), manatan.as_ref().as_ref());
            // A cover that cannot be renewed is no reason to hold back the chapters.
            drop(cover_of(&app.data, source, manatan, &key, true));
        }
        Ok(Json(manga).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Add {
    key: String,
    add: bool,
}

async fn add(
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(add): Json<Add>,
) -> Result<Response> {
    blocking(move || {
        match Key::parse(&add.key)? {
            Key::Suwayomi(id) => need(&source)?.set_in_library(id, add.add)?,
            Key::Manatan(id) => bridge(&manatan)?.set_in_library(id, add.add)?,
            Key::Local(_) => return Err(Error::not_found()),
        }
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Open {
    key: String,
    chapter: String,
}

async fn open(
    State(app): State<Shared>,
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(open): Json<Open>,
) -> Result<Response> {
    blocking(move || {
        let chapter = match Key::parse(&open.key)? {
            Key::Local(series) => {
                let pages = local::page_count(&app.data, &series, &open.chapter)?;
                opened(local::manga(&app.data, &series)?, &open.chapter, pages)?
            }
            Key::Suwayomi(id) => {
                let source = need(&source)?;
                let pages = source.page_count(id, number(&open.chapter)?)?;
                opened(source.manga(id, false)?, &open.chapter, pages)?
            }
            Key::Manatan(id) => {
                let manatan = bridge(&manatan)?;
                // Listing before fetching pages; see `Manatan::unwrap_meta`.
                let manga = manatan.manga(id, false)?;
                let pages = manatan.page_count(id, number(&open.chapter)?)?;
                opened(manga, &open.chapter, pages)?
            }
        };
        Ok(Json(chapter).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Progress {
    key: String,
    chapter: String,
    page: u32,
    read: bool,
}

async fn progress(
    State(app): State<Shared>,
    Extension(source): Source,
    Extension(manatan): Bridge,
    Json(at): Json<Progress>,
) -> Result<Response> {
    blocking(move || {
        match Key::parse(&at.key)? {
            Key::Local(series) => {
                local::save(&app.data, &series, &at.chapter, at.page, at.read)?;
            }
            Key::Suwayomi(id) => {
                need(&source)?.save(id, number(&at.chapter)?, at.page, at.read)?;
            }
            Key::Manatan(id) => {
                bridge(&manatan)?.save(id, number(&at.chapter)?, at.page, at.read)?;
            }
        }
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Cover {
    m: String,
}

async fn cover(
    State(app): State<Shared>,
    Extension(source): Source,
    Extension(manatan): Bridge,
    Query(cover): Query<Cover>,
) -> Result<Response> {
    blocking(move || {
        let key = Key::parse(&cover.m)?;
        let (source, manatan) = (source.as_ref().as_ref(), manatan.as_ref().as_ref());
        cover_of(&app.data, source, manatan, &key, false).map(image_response)
    })
    .await
}

#[derive(Deserialize)]
struct Page {
    m: String,
    c: String,
    p: usize,
}

async fn page(
    State(app): State<Shared>,
    Extension(source): Source,
    Extension(manatan): Bridge,
    Query(page): Query<Page>,
) -> Result<Response> {
    blocking(move || {
        let key = Key::parse(&page.m)?;
        let (source, manatan) = (source.as_ref().as_ref(), manatan.as_ref().as_ref());
        page_image(&app.data, source, manatan, &key, &page.c, page.p).map(image_response)
    })
    .await
}

/// Refuses changes asked for by another website. The JSON body every change takes already
/// cannot be sent across sites without the server's consent; this is the second lock.
async fn same_site(request: Request, next: Next) -> Response {
    let site = request.headers().get("sec-fetch-site");
    if request.method() != Method::GET && site.is_some_and(|s| s != "same-origin" && s != "none") {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

fn file(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

fn routes(source: Option<Suwayomi>, manatan: Option<Manatan>) -> Router<Shared> {
    Router::new()
        .route(
            "/library",
            get(|| async { file("text/html; charset=utf-8", include_str!("web/library.html")) }),
        )
        .route(
            "/library.js",
            get(|| async { file("text/javascript", include_str!("web/library.js")) }),
        )
        .route(
            "/library.css",
            get(|| async { file("text/css", include_str!("web/library.css")) }),
        )
        .route("/api/library", get(shelf))
        .route("/api/library/sources", get(sources))
        .route("/api/library/search", post(search))
        .route("/api/library/manga", post(manga))
        .route("/api/library/add", post(add))
        .route(
            "/api/library/extensions",
            get(extensions).post(change_extension),
        )
        .route("/api/library/extensions/icon", get(icon))
        .route("/api/library/repos", post(repos))
        .route(
            "/extensions.js",
            get(|| async { file("text/javascript", include_str!("web/extensions.js")) }),
        )
        .route("/api/library/open", post(open))
        .route("/api/library/progress", post(progress))
        .route("/api/library/cover", get(cover))
        .route("/api/library/page", get(page))
        .route_layer(middleware::from_fn(same_site))
        .layer(Extension(Arc::new(source)))
        .layer(Extension(Arc::new(manatan)))
}

pub fn router() -> Router<Shared> {
    let source = std::env::var("HONDANA_SUWAYOMI")
        .ok()
        .filter(|url| !url.is_empty())
        .and_then(|url| {
            let source = Suwayomi::new(&url);
            if source.is_none() {
                eprintln!(
                    "HONDANA_SUWAYOMI is not an http or https address; online sources are off"
                );
            }
            source
        });
    let manatan = std::env::var("HONDANA_MANATAN")
        .ok()
        .filter(|url| !url.is_empty())
        .and_then(|url| Manatan::new(&url));
    routes(source, manatan)
}

/// Where local manga are kept.
fn manga_dir(data: &std::path::Path) -> PathBuf {
    data.join("manga")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(Key::parse("s:12").ok(), Some(Key::Suwayomi(12)));
        assert_eq!(
            Key::parse("l:つくりもの").ok(),
            Some(Key::Local("つくりもの".into()))
        );
        assert_eq!(
            Key::parse("m:2500725483092263").ok(),
            Some(Key::Manatan(2_500_725_483_092_263))
        );
        for bad in [
            "m:-1", "m:1/2", "", "12", "s:", "s:-1", "s:1/2", "l:", "l:..", "l:a/b", "l:.x",
        ] {
            assert!(Key::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_pictures_pass() {
        assert_eq!(
            picture(b"\x89PNG\r\n".to_vec()).ok().map(|p| p.0),
            Some("image/png")
        );
        assert!(picture(b"<svg xmlns=".to_vec()).is_err());
        assert!(picture(b"<!doctype html>".to_vec()).is_err());
    }

    #[test]
    fn a_saved_cover_outlives_its_source() {
        let data = std::env::temp_dir().join(format!("hondana-covers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let path = saved_cover(&data, &Key::Manatan(7)).unwrap();
        let gone = || Err(Error(StatusCode::BAD_GATEWAY, "expired".into()));
        let first = b"\x89PNG first".to_vec();
        let second = b"\x89PNG second".to_vec();

        assert!(kept(&path, false, gone).is_err());
        assert!(kept(&path, false, || Ok(b"<html>".to_vec())).is_err());
        assert!(!path.exists());
        assert!(kept(&path, false, || Ok(first.clone())).is_ok());
        assert_eq!(kept(&path, false, gone).ok().unwrap().1, first);
        assert!(kept(&path, true, gone).is_err());
        assert_eq!(kept(&path, false, gone).ok().unwrap().1, first);
        assert!(kept(&path, true, || Ok(second.clone())).is_ok());
        assert_eq!(kept(&path, false, gone).ok().unwrap().1, second);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn where_a_chapter_starts() {
        let chapter = |id: &str, read, page| Chapter {
            id: id.into(),
            name: id.into(),
            read,
            page,
        };
        let manga = || Manga {
            title: "t".into(),
            author: None,
            description: None,
            in_library: true,
            chapters: vec![chapter("1", true, 4), chapter("2", false, 9)],
        };
        let first = opened(manga(), "1", 5).ok().unwrap();
        assert_eq!(
            (first.page, first.prev, first.next.as_deref()),
            (0, None, Some("2"))
        );
        let second = opened(manga(), "2", 5).ok().unwrap();
        assert_eq!(
            (second.page, second.prev.as_deref(), second.next),
            (4, Some("1"), None)
        );
        assert!(opened(manga(), "3", 5).is_err());
    }
}
