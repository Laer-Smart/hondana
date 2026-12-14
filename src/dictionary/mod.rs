//! Yomitan dictionaries and lookup.

mod deinflect;
mod import;
mod lookup;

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
        let db = Connection::open(file)?;
        db.busy_timeout(Duration::from_secs(5))?;
        lookup::lookup(&db, &query)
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

/// Cuts Japanese text into words, longest match first. A placeholder that returns the text
/// whole until the real one is written.
#[allow(dead_code)]
pub fn segment(_data: &Path, text: &str) -> Result<Vec<Token>> {
    Ok(vec![Token {
        text: text.to_owned(),
        term: None,
        reading: None,
        gloss: None,
    }])
}

#[cfg(test)]
mod tests;
