//! Yomitan dictionaries and lookup.

mod deinflect;
mod gloss;
mod import;
mod lookup;
mod segment;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::Connection;

use crate::web::{Failure, Shared};

pub use import::import;

/// The longest text a lookup accepts, in bytes.
const MAX_TEXT: usize = 4_000;

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS dictionaries (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL UNIQUE,
    revision TEXT NOT NULL,
    priority INTEGER NOT NULL,
    occurrence INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS terms (
    id INTEGER PRIMARY KEY,
    dictionary INTEGER NOT NULL,
    term TEXT NOT NULL,
    reading TEXT NOT NULL,
    definition_tags TEXT NOT NULL,
    rules TEXT NOT NULL,
    score REAL NOT NULL,
    glossary TEXT NOT NULL,
    term_tags TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS terms_term ON terms (term);
CREATE INDEX IF NOT EXISTS terms_reading ON terms (reading) WHERE reading <> '';
CREATE INDEX IF NOT EXISTS terms_dictionary ON terms (dictionary);
CREATE TABLE IF NOT EXISTS frequencies (
    dictionary INTEGER NOT NULL,
    term TEXT NOT NULL,
    reading TEXT NOT NULL,
    value REAL,
    display TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS frequencies_term ON frequencies (term);
CREATE INDEX IF NOT EXISTS frequencies_dictionary ON frequencies (dictionary);
CREATE TABLE IF NOT EXISTS tags (
    dictionary INTEGER NOT NULL,
    name TEXT NOT NULL,
    category TEXT NOT NULL,
    position REAL NOT NULL,
    notes TEXT NOT NULL,
    PRIMARY KEY (dictionary, name)
);
";

fn database(data: &Path) -> PathBuf {
    data.join("dictionaries.sqlite")
}

fn create(data: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data)?;
    let db = Connection::open(database(data))?;
    db.busy_timeout(Duration::from_secs(30))?;
    db.execute_batch(SCHEMA)?;
    Ok(db)
}

async fn lookup_handler(
    State(app): State<Shared>,
    Query(query): Query<lookup::Params>,
) -> Result<Response, Failure> {
    if query.text.len() > MAX_TEXT {
        return Ok((StatusCode::BAD_REQUEST, "text is too long").into_response());
    }
    let found = tokio::task::block_in_place(|| {
        let file = database(&app.data);
        if !file.exists() {
            return Ok(lookup::Response::default());
        }
        lookup::lookup(&open(&file)?, &query)
    })?;
    Ok(Json(found).into_response())
}

#[derive(serde::Serialize)]
struct Installed {
    dictionaries: Vec<String>,
    /// Whether one of them is large and in English, so that ordinary words can be looked up.
    general: bool,
}

/// A general dictionary has at least this many entries.
const GENERAL: i64 = 10_000;

fn installed(db: &Connection) -> Result<Installed> {
    let mut query = db.prepare("SELECT id, title FROM dictionaries ORDER BY priority")?;
    let all = query
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut large =
        db.prepare("SELECT glossary FROM terms WHERE dictionary = ?1 LIMIT 20 OFFSET ?2")?;
    let mut general = false;
    for (id, _) in &all {
        let mut rows = large.query((id, GENERAL))?;
        while let Some(row) = rows.next()? {
            general |= gloss::meaning(&row.get::<_, String>(0)?).is_some();
        }
    }
    Ok(Installed {
        dictionaries: all.into_iter().map(|(_, title)| title).collect(),
        general,
    })
}

async fn dictionaries_handler(State(app): State<Shared>) -> Result<Response, Failure> {
    let found = tokio::task::block_in_place(|| {
        let file = database(&app.data);
        if !file.exists() {
            return Ok(Installed {
                dictionaries: Vec::new(),
                general: false,
            });
        }
        installed(&open(&file)?)
    })?;
    Ok(Json(found).into_response())
}

fn asset(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route(
            "/dictionary",
            get(|| async {
                asset(
                    "text/html; charset=utf-8",
                    include_str!("../web/dictionary.html"),
                )
            }),
        )
        .route(
            "/dictionary.js",
            get(|| async { asset("text/javascript", include_str!("../web/dictionary.js")) }),
        )
        .route(
            "/dictionary.css",
            get(|| async { asset("text/css", include_str!("../web/dictionary.css")) }),
        )
        .route("/api/dictionaries", get(dictionaries_handler))
        .route("/api/popup-dictionary/lookup", get(lookup_handler))
}

/// One piece of a text cut into words.
#[allow(dead_code)]
pub struct Token {
    /// As written.
    pub text: String,
    /// The dictionary form, when the dictionary knows the word.
    pub term: Option<String>,
    pub reading: Option<String>,
    /// A few English words for it.
    pub gloss: Option<String>,
}

/// Cuts Japanese text into words. The tokens add up to the text.
#[allow(dead_code)]
pub fn segment(data: &Path, text: &str) -> Result<Vec<Token>> {
    let file = database(data);
    if !file.exists() {
        return Ok(segment::unsegmented(text));
    }
    segment::segment(&open(&file)?, text)
}

/// The readings of each of these terms, for the ones the dictionary has. Empty when there is no
/// dictionary.
pub fn readings(data: &Path, terms: &[&str]) -> HashMap<String, Vec<String>> {
    let mut found = HashMap::new();
    let file = database(data);
    if !file.exists() {
        return found;
    }
    let Ok(db) = open(&file) else { return found };
    let Ok(mut query) = db.prepare("SELECT DISTINCT reading FROM terms WHERE term = ?1") else {
        return found;
    };
    for term in terms {
        let Ok(rows) = query.query_map([term], |r| r.get::<_, String>(0)) else {
            continue;
        };
        let rows: Vec<String> = rows.flatten().filter(|r| !r.is_empty()).collect();
        if !rows.is_empty() {
            found.insert((*term).to_owned(), rows);
        }
    }
    found
}

fn open(file: &Path) -> Result<Connection> {
    let db = Connection::open(file)?;
    db.busy_timeout(Duration::from_secs(5))?;
    // Read through the page cache of the system, which outlives the connection.
    db.pragma_update(None, "mmap_size", 1_i64 << 30)?;
    Ok(db)
}

#[cfg(test)]
mod tests;
