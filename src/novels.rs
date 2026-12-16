//! Light novels: EPUB files under `novels/` in the data folder, and those kept in the Manatan
//! at `HONDANA_MANATAN`. A novel is named by a key (`l:<file>` or `m:<Manatan id>`), a chapter,
//! paragraph or picture by its number, so the browser never hands the server a path.
//! Manatan is only read; the place in a book is kept here.

mod epub;

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::read;
use crate::store::PageKey;
use crate::web::Shared;
use epub::{Block, Book, MAX_FILE};

const DECK: &str = "Novels";
const MAX_LIST: u64 = 10 * 1024 * 1024;
/// Paragraphs looked up in one request.
const MAX_ASKED: usize = 30;

pub(crate) struct Error(StatusCode, String);

impl Error {
    fn not_found() -> Self {
        Self(StatusCode::NOT_FOUND, "not found".into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// What is wrong with a book is worth telling; anything else is not.
impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        eprintln!("novels: {e:#}");
        if e.chain().any(|c| c.is::<std::io::Error>()) {
            return Self(
                StatusCode::INTERNAL_SERVER_ERROR,
                "something went wrong".into(),
            );
        }
        Self(StatusCode::UNPROCESSABLE_ENTITY, e.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        anyhow::Error::from(e).into()
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("novels: {e}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "something went wrong".into(),
        )
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type Result<T> = std::result::Result<T, Error>;

/// One file name, and nothing that leads elsewhere.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 250
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

// ---------- Manatan ----------

struct Manatan {
    base: String,
    agent: ureq::Agent,
}

impl Manatan {
    fn from_env() -> Option<Self> {
        Self::new(&std::env::var("HONDANA_MANATAN").ok()?)
    }

    fn new(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return None;
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .max_redirects(0)
            .proxy(None)
            .build();
        Some(Self {
            base: format!("{url}/api/novels"),
            agent: config.into(),
        })
    }

    fn get(&self, path: &str, limit: u64) -> Result<Vec<u8>> {
        let silent = || Error(StatusCode::BAD_GATEWAY, "Manatan did not answer".into());
        let failed = |what: ureq::Error| {
            eprintln!("Manatan: {what}");
            silent()
        };
        let mut response = self
            .agent
            .get(format!("{}{path}", self.base))
            .call()
            .map_err(failed)?;
        if !response.status().is_success() {
            return Err(silent());
        }
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(failed)
    }

    fn list(&self) -> Result<Vec<Listed>> {
        let found: Vec<Value> =
            serde_json::from_slice(&self.get("", MAX_LIST)?).map_err(anyhow::Error::from)?;
        Ok(found.iter().filter_map(listed).collect())
    }

    /// The book, kept in `cache` from the first time it is asked for.
    fn book(&self, cache: &Path, id: &str) -> Result<PathBuf> {
        let hash: String = ring::digest::digest(&ring::digest::SHA256, id.as_bytes()).as_ref()
            [..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = cache.join(format!("{hash}.epub"));
        if !path.is_file() {
            // Every byte that could mean something in an address is escaped.
            let escaped: String = id
                .bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-_".contains(&b) {
                        char::from(b).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect();
            let bytes = self.get(&format!("/{escaped}/file"), MAX_FILE)?;
            std::fs::create_dir_all(cache)?;
            let part = part(cache);
            std::fs::write(&part, bytes)?;
            std::fs::rename(&part, &path)?;
        }
        Ok(path)
    }
}

/// A name for a file being written. The dot keeps it off the shelf.
fn part(folder: &Path) -> PathBuf {
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let number = WRITTEN.fetch_add(1, Ordering::Relaxed);
    folder.join(format!(".part-{}-{number}", std::process::id()))
}

#[derive(Serialize, Debug, PartialEq)]
pub(crate) struct Listed {
    key: String,
    title: String,
    author: Option<String>,
}

fn listed(item: &Value) -> Option<Listed> {
    let field = |name: &str| {
        item[name]
            .as_str()
            .or_else(|| item["metadata"][name].as_str())
            .map(|s| s.chars().take(300).collect::<String>())
    };
    let id = field("id").filter(|id| is_name(id))?;
    Some(Listed {
        key: format!("m:{id}"),
        title: field("title").unwrap_or_else(|| id.clone()),
        author: field("author"),
    })
}

// ---------- The shelf ----------

fn folder(data: &Path) -> PathBuf {
    data.join("novels")
}

fn title_of(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn is_epub(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case("epub"))
}

fn local(data: &Path) -> Result<Vec<Listed>> {
    let root = folder(data);
    std::fs::create_dir_all(&root)?;
    let mut names: Vec<String> = std::fs::read_dir(&root)?
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_name(n) && is_epub(n))
        .collect();
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| {
            let book = Book::open(&root.join(&name)).ok();
            let title = book.as_ref().and_then(|b| b.title.clone());
            Listed {
                title: title.unwrap_or_else(|| title_of(&name).to_owned()),
                author: book.and_then(|b| b.author),
                key: format!("l:{name}"),
            }
        })
        .collect())
}

/// Every novel, and what went wrong with Manatan if something did.
pub(crate) fn shelf(data: &Path) -> Result<(Vec<Listed>, Option<String>)> {
    let mut all = local(data)?;
    match Manatan::from_env().map(|m| m.list()) {
        Some(Ok(more)) => all.extend(more),
        Some(Err(e)) => return Ok((all, Some(e.1))),
        None => {}
    }
    Ok((all, None))
}

fn open(data: &Path, key: &str) -> Result<Book> {
    let path = match key.split_once(':') {
        Some(("l", name)) if is_name(name) && is_epub(name) => folder(data).join(name),
        Some(("m", id)) if is_name(id) => Manatan::from_env()
            .ok_or_else(Error::not_found)?
            .book(&data.join("cache/novels"), id)?,
        _ => return Err(Error::not_found()),
    };
    if !path.is_file() {
        return Err(Error::not_found());
    }
    Ok(Book::open(&path)?)
}

// ---------- The place in a book ----------

fn database(data: &Path) -> Result<Connection> {
    let db = Connection::open(data.join("novels.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS position (
            novel TEXT PRIMARY KEY,
            chapter INTEGER NOT NULL,
            block INTEGER NOT NULL
        )",
    )?;
    Ok(db)
}

fn position(data: &Path, key: &str) -> Result<Option<(u32, u32)>> {
    Ok(database(data)?
        .query_row(
            "SELECT chapter, block FROM position WHERE novel = ?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

// ---------- What agents and pages ask for ----------

/// A novel: its title, its chapters and where the reader is.
pub(crate) fn about(data: &Path, key: &str) -> Result<Value> {
    let book = open(data, key)?;
    let chapters: Vec<&str> = book.chapters.iter().map(|c| c.1.as_str()).collect();
    let place =
        position(data, key)?.map(|(chapter, block)| json!({ "chapter": chapter, "block": block }));
    let title = book.title.clone().unwrap_or_else(|| {
        key.split_once(':')
            .map_or("", |(_, n)| title_of(n))
            .to_owned()
    });
    Ok(json!({
        "title": title, "author": book.author, "vertical": book.vertical,
        "chapters": chapters, "position": place,
    }))
}

/// The plain text of a chapter, one paragraph to a line, furigana left out.
pub(crate) fn text(data: &Path, key: &str, chapter: usize) -> Result<String> {
    let mut book = open(data, key)?;
    if chapter >= book.chapters.len() {
        return Err(Error::not_found());
    }
    let lines: Vec<String> = book
        .chapter(chapter)?
        .blocks
        .iter()
        .map(Block::text)
        .filter(|t| !t.is_empty())
        .collect();
    Ok(lines.join("\n"))
}

/// The sentence around the word at `token`, and the word's number within it.
fn sentence(words: &[&str], token: usize) -> (String, usize) {
    let ends = |n: usize| words[n].contains(['。', '！', '？', '!', '?']);
    let closes = |n: usize| words[n].chars().all(|c| "」』）。！？!?…".contains(c));
    let mut from = token;
    while from > 0 && !ends(from - 1) {
        from -= 1;
    }
    while from < token && closes(from) {
        from += 1;
    }
    let mut to = token;
    while to + 1 < words.len() && !ends(to) {
        to += 1;
    }
    while to + 1 < words.len() && closes(to + 1) {
        to += 1;
    }
    (words[from..=to].concat(), token - from)
}

// ---------- HTTP ----------

async fn blocking(work: impl FnOnce() -> Result<Response> + Send + 'static) -> Result<Response> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(anyhow::Error::from)?
}

async fn list(State(app): State<Shared>) -> Result<Response> {
    blocking(move || {
        let (novels, error) = shelf(&app.data)?;
        Ok(Json(json!({ "novels": novels, "error": error })).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Which {
    n: String,
    #[serde(default)]
    c: usize,
    #[serde(default)]
    i: usize,
    /// Paragraph numbers, with commas between.
    #[serde(default)]
    b: String,
}

async fn book(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || Ok(Json(about(&app.data, &which.n)?).into_response())).await
}

async fn chapter(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || {
        let mut book = open(&app.data, &which.n)?;
        let (_, name) = book.chapters.get(which.c).ok_or_else(Error::not_found)?;
        let name = name.clone();
        let blocks = book.chapter(which.c)?.blocks;
        Ok(Json(json!({ "name": name, "blocks": blocks })).into_response())
    })
    .await
}

async fn plain(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || Ok(text(&app.data, &which.n, which.c)?.into_response())).await
}

async fn words(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || {
        let blocks = open(&app.data, &which.n)?.chapter(which.c)?.blocks;
        let mut out = serde_json::Map::new();
        for n in which.b.split(',').take(MAX_ASKED) {
            let Some(block) = n.parse::<usize>().ok().and_then(|n| blocks.get(n)) else {
                continue;
            };
            let bubble = read::bubble_of(&app.data, block.text())?;
            out.insert(n.to_owned(), read::tokens(&app, &bubble)?);
        }
        Ok(Json(json!({ "blocks": out })).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct Collect {
    n: String,
    c: usize,
    b: usize,
    token: usize,
}

async fn collect(State(app): State<Shared>, Json(c): Json<Collect>) -> Result<Response> {
    blocking(move || {
        let blocks = open(&app.data, &c.n)?.chapter(c.c)?.blocks;
        let block = blocks.get(c.b).ok_or_else(Error::not_found)?;
        let paragraph = read::bubble_of(&app.data, block.text())?;
        let texts: Vec<&str> = paragraph
            .words
            .iter()
            .map(|w| w.token.text.as_str())
            .collect();
        let word = *texts.get(c.token).ok_or_else(Error::not_found)?;
        let (text, mut token) = sentence(&texts, c.token);
        let mut bubble = read::bubble_of(&app.data, text)?;
        // A sentence cut on its own could come apart differently; then keep the paragraph.
        if bubble.words.get(token).map(|w| w.token.text.as_str()) != Some(word) {
            (bubble, token) = (read::bubble_of(&app.data, block.text())?, c.token);
        }
        let chapter = c.c.to_string();
        let manga = format!("n:{}", c.n);
        let at = PageKey {
            manga: &manga,
            chapter: &chapter,
            page: c.b,
        };
        Ok(read::keep(
            &app,
            at,
            &bubble,
            token,
            || None,
            Some((DECK, "novel")),
        )?)
    })
    .await
}

#[derive(Deserialize)]
struct Place {
    n: String,
    c: u32,
    b: u32,
}

async fn place(State(app): State<Shared>, Json(at): Json<Place>) -> Result<Response> {
    blocking(move || {
        match at.n.split_once(':') {
            Some(("l" | "m", name)) if is_name(name) => {}
            _ => return Err(Error::not_found()),
        }
        database(&app.data)?.execute(
            "INSERT INTO position (novel, chapter, block) VALUES (?1, ?2, ?3)
             ON CONFLICT (novel) DO UPDATE SET chapter = ?2, block = ?3",
            params![at.n, at.c, at.b],
        )?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

fn picture(bytes: Vec<u8>) -> Result<Response> {
    let (kind, bytes) = crate::library::picture(bytes).map_err(|_| Error::not_found())?;
    Ok((
        [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        bytes,
    )
        .into_response())
}

async fn cover(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || picture(open(&app.data, &which.n)?.cover()?)).await
}

async fn image(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || picture(open(&app.data, &which.n)?.picture(which.c, which.i)?)).await
}

#[derive(Deserialize)]
struct Upload {
    name: String,
}

/// Keeps an uploaded book under its own name, or a numbered one: nothing is overwritten.
/// A file that cannot be read as a book is not kept.
fn add(data: &Path, name: &str, mut bytes: impl Read) -> Result<String> {
    // Only the last part of whatever was sent, so it cannot point anywhere.
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let stem: String = last
        .strip_suffix(".epub")
        .or_else(|| last.strip_suffix(".EPUB"))
        .unwrap_or(last)
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    let stem = stem.trim_start_matches(['.', ' ']).trim_end();
    let stem = if stem.is_empty() { "novel" } else { stem };
    let root = folder(data);
    std::fs::create_dir_all(&root)?;
    let part = part(&root);
    let kept = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        std::io::copy(&mut bytes, &mut file)?;
        file.flush()?;
        Book::open(&part)?;
        for n in 1..100 {
            let name = match n {
                1 => format!("{stem}.epub"),
                _ => format!("{stem}-{n}.epub"),
            };
            // A hard link is never made over an existing file.
            match std::fs::hard_link(&part, root.join(&name)) {
                Ok(()) => return Ok(name),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(Error(
            StatusCode::CONFLICT,
            "too many books with that name".into(),
        ))
    })();
    let _ = std::fs::remove_file(&part);
    kept
}

async fn upload(
    State(app): State<Shared>,
    Query(query): Query<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response> {
    // Another website cannot send this type without asking first.
    let sent_as = headers.get(header::CONTENT_TYPE).map(|v| v.as_bytes());
    if sent_as != Some(b"application/epub+zip") {
        return Err(Error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send an EPUB as application/epub+zip".into(),
        ));
    }
    blocking(move || {
        let name = add(&app.data, &query.name, body.as_ref())?;
        let key = format!("l:{name}");
        Ok((StatusCode::CREATED, Json(json!({ "key": key }))).into_response())
    })
    .await
}

fn file(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

fn api() -> Router<Shared> {
    Router::new()
        .route("/api/novels", get(list))
        .route("/api/novels/book", get(book))
        .route("/api/novels/chapter", get(chapter))
        .route("/api/novels/text", get(plain))
        .route("/api/novels/words", get(words))
        .route("/api/novels/collect", post(collect))
        .route("/api/novels/position", post(place))
        .route("/api/novels/cover", get(cover))
        .route("/api/novels/image", get(image))
        .route(
            "/api/novels/upload",
            post(upload).layer(DefaultBodyLimit::max(MAX_FILE as usize)),
        )
        .route_layer(middleware::from_fn(crate::cards_api::same_site))
}

pub fn router() -> Router<Shared> {
    api()
        .route(
            "/novel",
            get(|| async { file("text/html; charset=utf-8", include_str!("web/novel.html")) }),
        )
        .route(
            "/novel.js",
            get(|| async { file("text/javascript", include_str!("web/novel.js")) }),
        )
        .route(
            "/novel.css",
            get(|| async { file("text/css", include_str!("web/novel.css")) }),
        )
        .route(
            "/novel-shelf.js",
            get(|| async { file("text/javascript", include_str!("web/novel-shelf.js")) }),
        )
}

#[cfg(test)]
mod tests;
