//! The word-tapping reader: see `docs/reader.md`.

mod card;
mod ocr;
mod words;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::sync::MutexGuard;

use axum::extract::{Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ai::{Settings, speech};
use crate::cards_api::{self, MATURE_DAYS, escaped, knowledge};
use crate::library::{self, Key};
use crate::store::{Collected, PageKey, Store};
use crate::web::{Failure, Shared};

const LANGUAGE: &str = "japanese";
const MAX_WORD: usize = 600;
const MAX_NAME: usize = 500;
const MAX_PAGES: usize = 100_000;
const DAYS_SHOWN: u64 = 14;
const RECENT: i64 = 24;

type Reply = Result<Response, Failure>;

/// Where Manatan is, and how to make sound.
#[cfg(not(test))]
fn services(_data: &Path) -> (Option<String>, Settings) {
    let manatan = std::env::var("HONDANA_MANATAN")
        .ok()
        .filter(|url| !url.is_empty());
    (manatan, Settings::from_env())
}

/// In tests each data folder names its own made-up servers, so the environment of whoever
/// runs them never sends anything to a real one.
#[cfg(test)]
fn services(data: &Path) -> (Option<String>, Settings) {
    let (manatan, voicevox) = tests::services(data);
    let mut settings = Settings::from_env();
    settings.voicevox = voicevox;
    (manatan, settings)
}

fn store(app: &Shared) -> MutexGuard<'_, Store> {
    app.store.lock().expect("store lock")
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// File, network and dictionary work, kept off the request threads.
async fn blocking(work: impl FnOnce() -> anyhow::Result<Response> + Send + 'static) -> Reply {
    Ok(tokio::task::spawn_blocking(work).await??)
}

#[derive(Deserialize, Clone)]
struct At {
    m: String,
    c: String,
    p: usize,
}

impl At {
    fn key(&self) -> PageKey<'_> {
        PageKey {
            manga: &self.m,
            chapter: &self.c,
            page: self.p,
        }
    }

    fn valid(&self) -> bool {
        valid_chapter(&self.m, &self.c) && self.p < MAX_PAGES
    }
}

fn valid_chapter(m: &str, c: &str) -> bool {
    m.len() <= MAX_NAME && c.len() <= MAX_NAME && !c.is_empty() && Key::parse(m).is_ok()
}

fn cached(app: &Shared, at: &At) -> anyhow::Result<Option<ocr::Page>> {
    let found = store(app).ocr(at.key())?;
    Ok(found.map(|text| serde_json::from_str(&text)).transpose()?)
}

/// The recognised page, from the cache or from Manatan. `None` when there is no OCR.
/// A failure is not cached.
fn recognised(app: &Shared, at: &At) -> anyhow::Result<Option<ocr::Page>> {
    if let Some(page) = cached(app, at)? {
        return Ok(Some(page));
    }
    let (Some(manatan), _) = services(&app.data) else {
        return Ok(None);
    };
    let name = format!("hondana/{}/{}/{}", at.m, at.c, at.p);
    ocr::one_at_a_time(&format!("{}\n{name}", app.data.display()), || {
        // Someone else may have done it while we waited.
        if let Some(page) = cached(app, at)? {
            return Ok(Some(page));
        }
        let page = library::picture_of(&app.data, &at.m, &at.c, at.p)
            .map_err(|_| anyhow::anyhow!("cannot get the picture"))
            .and_then(|(kind, picture)| {
                let answer = ocr::recognise(&manatan, &name, kind, &picture)?;
                ocr::parse(&answer, aspect(&picture))
            });
        match page {
            Ok(page) => {
                store(app).save_ocr(at.key(), &serde_json::to_string(&page)?)?;
                Ok(Some(page))
            }
            Err(e) => {
                eprintln!("ocr: {e:#}");
                Ok(None)
            }
        }
    })
}

/// Width over height, or that of a usual manga page if the picture does not say.
fn aspect(picture: &[u8]) -> f64 {
    image::ImageReader::new(Cursor::new(picture))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .filter(|&(_, height)| height > 0)
        .map_or(0.7, |(width, height)| f64::from(width) / f64::from(height))
}

/// What a word is to the reader.
fn status(store: &Store, term: &str) -> anyhow::Result<&'static str> {
    let found = store.word_cards(LANGUAGE, term, &escaped(term), MATURE_DAYS)?;
    Ok(match knowledge(&found) {
        "known" => "known",
        "learning" => "learning",
        "blacklisted" => "ignored",
        _ => "new",
    })
}

fn statuses<'a>(
    store: &Store,
    terms: impl Iterator<Item = &'a str>,
) -> anyhow::Result<HashMap<&'a str, &'static str>> {
    let mut found = HashMap::new();
    for term in terms {
        if !found.contains_key(term) {
            found.insert(term, status(store, term)?);
        }
    }
    Ok(found)
}

#[derive(Serialize)]
struct TokenView<'a> {
    text: &'a str,
    term: Option<&'a str>,
    reading: Option<&'a str>,
    gloss: Option<&'a str>,
    status: Option<&'static str>,
    boxes: &'a [ocr::Rect],
}

#[derive(Serialize)]
struct BubbleView<'a> {
    #[serde(rename = "box")]
    rect: ocr::Rect,
    vertical: bool,
    text: &'a str,
    tokens: Vec<TokenView<'a>>,
}

fn unavailable() -> Response {
    Json(json!({
        "state": "unavailable", "bubbles": [],
        "words": { "total": 0, "known": 0, "learning": 0, "new": 0 },
    }))
    .into_response()
}

fn analyse(app: &Shared, page: &ocr::Page) -> anyhow::Result<Vec<words::Bubble>> {
    page.blocks
        .iter()
        .map(|b| words::bubble(&app.data, b))
        .collect()
}

fn show(app: &Shared, at: &At) -> anyhow::Result<Response> {
    let Some(page) = recognised(app, at)? else {
        return Ok(unavailable());
    };
    let bubbles = analyse(app, &page)?;
    let terms: Vec<&str> = bubbles
        .iter()
        .flat_map(|b| &b.words)
        .filter(|w| w.learnable)
        .filter_map(|w| w.token.term.as_deref())
        .collect();
    let found = {
        let store = store(app);
        store.save_page_words(at.key(), &terms)?;
        statuses(&store, terms.iter().copied())?
    };
    let count = |status| found.values().filter(|&&s| s == status).count();
    let (known, learning, new) = (count("known"), count("learning"), count("new"));
    let views: Vec<BubbleView> = bubbles
        .iter()
        .map(|b| BubbleView {
            rect: b.rect,
            vertical: b.vertical,
            text: &b.text,
            tokens: b
                .words
                .iter()
                .map(|w| TokenView {
                    text: &w.token.text,
                    term: w.token.term.as_deref(),
                    reading: w.token.reading.as_deref(),
                    gloss: w.token.gloss.as_deref(),
                    status: w
                        .token
                        .term
                        .as_deref()
                        .filter(|_| w.learnable)
                        .and_then(|t| found.get(t).copied()),
                    boxes: &w.boxes,
                })
                .collect(),
        })
        .collect();
    Ok(Json(json!({
        "state": "ready",
        "bubbles": views,
        "words": { "total": known + learning + new, "known": known, "learning": learning,
                   "new": new },
    }))
    .into_response())
}

async fn page(State(app): State<Shared>, Query(at): Query<At>) -> Reply {
    if !at.valid() {
        return Ok(refuse(StatusCode::NOT_FOUND, "not found"));
    }
    blocking(move || show(&app, &at)).await
}

#[derive(Deserialize)]
struct SetWord {
    term: String,
    #[serde(default)]
    reading: Option<String>,
    status: String,
}

async fn word(State(app): State<Shared>, Json(set): Json<SetWord>) -> Reply {
    let reading = set.reading.unwrap_or_default();
    if set.term.is_empty() || set.term.len() > MAX_WORD || reading.len() > MAX_WORD {
        return Ok(refuse(StatusCode::BAD_REQUEST, "bad word"));
    }
    // "new" takes back what was set by hand, so the cards decide again.
    let state = match set.status.as_str() {
        "known" => Some("known"),
        "learning" => Some("learning"),
        "ignored" => Some("blacklisted"),
        "new" => None,
        _ => return Ok(refuse(StatusCode::BAD_REQUEST, "unknown status")),
    };
    let store = store(&app);
    store.set_word(LANGUAGE, &set.term, &reading, state)?;
    let now = status(&store, &set.term)?;
    Ok(Json(json!({ "term": set.term, "status": now })).into_response())
}

#[derive(Deserialize)]
struct Collect {
    m: String,
    c: String,
    p: usize,
    bubble: usize,
    token: usize,
}

/// A text that was not photographed, cut into words as a bubble is.
pub(crate) fn bubble_of(data: &Path, text: String) -> anyhow::Result<words::Bubble> {
    let block = ocr::Block {
        text,
        rect: Default::default(),
        vertical: false,
        lines: Vec::new(),
        segments: Vec::new(),
    };
    words::bubble(data, &block)
}

/// The words of a bubble with what each is to the reader, without boxes.
pub(crate) fn tokens(app: &Shared, bubble: &words::Bubble) -> anyhow::Result<serde_json::Value> {
    let store = store(app);
    let tokens = bubble
        .words
        .iter()
        .map(|w| {
            let t = &w.token;
            let status = match t.term.as_deref().filter(|_| w.learnable) {
                Some(term) => Some(status(&store, term)?),
                None => None,
            };
            Ok(
                json!({ "text": t.text, "term": t.term, "reading": t.reading,
                       "gloss": t.gloss, "status": status }),
            )
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(tokens.into())
}

fn save_word(app: &Shared, at: &At, bubble: usize, token: usize) -> anyhow::Result<Response> {
    let missing = || refuse(StatusCode::NOT_FOUND, "no such word on this page");
    let Some(page) = cached(app, at)? else {
        return Ok(missing());
    };
    let Some(block) = page.blocks.get(bubble) else {
        return Ok(missing());
    };
    let bubble = words::bubble(&app.data, block)?;
    keep(app, at.key(), &bubble, token, card::DECK, || {
        library::picture_of(&app.data, &at.m, &at.c, at.p)
            .ok()
            .map(|p| p.1)
    })
}

/// Makes the card for one word of a bubble, unless there is one, and marks it as being learned.
pub(crate) fn keep(
    app: &Shared,
    at: PageKey,
    bubble: &words::Bubble,
    token: usize,
    deck: &str,
    picture: impl FnOnce() -> Option<Vec<u8>>,
) -> anyhow::Result<Response> {
    let Some(word) = bubble.words.get(token) else {
        return Ok(refuse(StatusCode::NOT_FOUND, "no such word on this page"));
    };
    let Some(term) = word.token.term.as_deref().filter(|_| word.learnable) else {
        return Ok(refuse(StatusCode::BAD_REQUEST, "not a word to learn"));
    };
    let reading = word.token.reading.as_deref().unwrap_or("");
    let has_card = |store: &Store| {
        store
            .word_cards(LANGUAGE, term, &escaped(term), MATURE_DAYS)
            .map(|found| found.cards > 0)
    };
    let mut existed = has_card(&store(app))?;
    // Made without holding the store: sound can take a while.
    let new = if existed {
        None
    } else {
        let picture = picture();
        let (_, settings) = services(&app.data);
        let mut new = card::make(&app.media, &settings, picture.as_deref(), bubble, token)?;
        new.deck = deck.into();
        Some(new)
    };
    let store = store(app);
    if let Some(new) = new {
        existed = has_card(&store)?;
        if !existed {
            store.upsert(&new)?;
        }
    }
    // The card says "learning" by itself. A mature one has to be told.
    store.set_word(LANGUAGE, term, reading, None)?;
    if status(&store, term)? != "learning" {
        store.set_word(LANGUAGE, term, reading, Some("learning"))?;
    }
    let collected = Collected {
        term: term.to_owned(),
        reading: reading.to_owned(),
        gloss: word.token.gloss.clone().unwrap_or_default(),
    };
    store.record_collected(at, &collected, Utc::now())?;
    Ok(Json(json!({ "status": "learning", "existed": existed })).into_response())
}

async fn collect(State(app): State<Shared>, Json(c): Json<Collect>) -> Reply {
    let at = At {
        m: c.m,
        c: c.c,
        p: c.p,
    };
    if !at.valid() {
        return Ok(refuse(StatusCode::NOT_FOUND, "not found"));
    }
    blocking(move || save_word(&app, &at, c.bubble, c.token)).await
}

#[derive(Deserialize)]
struct Say {
    m: String,
    c: String,
    p: usize,
    bubble: usize,
    token: Option<usize>,
}

/// The media file that says a bubble or one of its words, if it can be made.
fn clip(app: &Shared, at: &At, say: (usize, Option<usize>)) -> anyhow::Result<Option<String>> {
    let (_, settings) = services(&app.data);
    if settings.voicevox.is_none() {
        return Ok(None);
    }
    let Some(page) = cached(app, at)? else {
        return Ok(None);
    };
    let Some(block) = page.blocks.get(say.0) else {
        return Ok(None);
    };
    let bubble = words::bubble(&app.data, block)?;
    let (text, reading) = match say.1 {
        None => (bubble.text.as_str(), ""),
        Some(n) => match bubble.words.get(n) {
            Some(word) => match (&word.token.term, &word.token.reading) {
                (Some(term), Some(reading)) => (term.as_str(), reading.as_str()),
                _ => (word.token.text.as_str(), ""),
            },
            None => return Ok(None),
        },
    };
    std::fs::create_dir_all(&app.media)?;
    Ok(speech::clip(&settings, &app.media, text, reading)
        .inspect_err(|e| eprintln!("speech: {e:#}"))
        .ok())
}

async fn audio(State(app): State<Shared>, Query(say): Query<Say>, request: Request) -> Reply {
    let at = At {
        m: say.m,
        c: say.c,
        p: say.p,
    };
    let not_found = || StatusCode::NOT_FOUND.into_response();
    if !at.valid() {
        return Ok(not_found());
    }
    let worker = app.clone();
    let which = (say.bubble, say.token);
    let name = tokio::task::spawn_blocking(move || clip(&worker, &at, which)).await??;
    Ok(match name {
        // Serves byte ranges, which Safari needs for sound.
        Some(name) => crate::web::media(State(app), axum::extract::Path(name), request).await,
        None => not_found(),
    })
}

#[derive(Deserialize)]
struct Seen {
    m: String,
    c: String,
    p: usize,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    chapter: Option<String>,
}

fn name(text: Option<String>) -> String {
    text.unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect()
}

async fn seen(State(app): State<Shared>, Json(seen): Json<Seen>) -> Reply {
    let at = At {
        m: seen.m,
        c: seen.c,
        p: seen.p,
    };
    if !at.valid() {
        return Ok(refuse(StatusCode::NOT_FOUND, "not found"));
    }
    store(&app).record_read(at.key(), &name(seen.title), &name(seen.chapter), Utc::now())?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
struct Chapter {
    m: String,
    c: String,
}

async fn recap(State(app): State<Shared>, Query(chapter): Query<Chapter>) -> Reply {
    let Chapter { m, c } = chapter;
    if !valid_chapter(&m, &c) {
        return Ok(refuse(StatusCode::NOT_FOUND, "not found"));
    }
    let store = store(&app);
    let (pages, words) = store.chapter_read(&m, &c)?;
    let found = statuses(&store, words.iter().map(String::as_str))?;
    // Every place a word is printed counts; ignored words count for neither side.
    let count = |status| words.iter().filter(|w| found[w.as_str()] == status).count();
    let known = count("known");
    let total = words.len() - count("ignored");
    let understood = (total > 0).then(|| (known * 100 + total / 2) / total);
    let on_pages: HashSet<&str> = words.iter().map(String::as_str).collect();
    let marked_known = store
        .marked_known(LANGUAGE, &m, &c)?
        .iter()
        .filter(|w| on_pages.contains(w.as_str()))
        .count();
    let mut collected = Vec::new();
    for word in store.collected(&m, &c)? {
        let status = status(&store, &word.term)?;
        collected.push(json!({ "term": word.term, "reading": word.reading,
                               "gloss": word.gloss, "status": status }));
    }
    Ok(Json(
        json!({ "pages": pages, "understood": understood, "collected": collected,
                    "marked_known": marked_known }),
    )
    .into_response())
}

async fn stats(State(app): State<Shared>) -> Reply {
    let now = Utc::now();
    let store = store(&app);
    let days = store.days(DAYS_SHOWN, now)?;
    let (pages, collected) = days.last().map_or((0, 0), |d| (d.pages, d.collected));
    let (known, learning) = store.word_totals(LANGUAGE, MATURE_DAYS)?;
    Ok(Json(json!({
        "today": { "pages": pages, "collected": collected,
                   "known": store.known_today(LANGUAGE, now)? },
        "streak": store.streak(now)?,
        "days": days,
        "totals": { "known": known, "learning": learning },
        "recent": store.recent(RECENT)?,
    }))
    .into_response())
}

fn file(kind: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, kind)], body)
}

fn api() -> Router<Shared> {
    Router::new()
        .route("/api/read/page", get(page))
        .route("/api/read/word", post(word))
        .route("/api/read/collect", post(collect))
        .route("/api/read/audio", get(audio))
        .route("/api/read/seen", post(seen))
        .route("/api/read/recap", get(recap))
        .route("/api/read/stats", get(stats))
        // Changes take JSON bodies only, and none another website asked for.
        .route_layer(middleware::from_fn(cards_api::same_site))
}

pub fn router() -> Router<Shared> {
    api()
        .route(
            "/read",
            get(|| async { file("text/html; charset=utf-8", include_str!("web/read.html")) }),
        )
        .route(
            "/read.js",
            get(|| async { file("text/javascript", include_str!("web/read.js")) }),
        )
        .route(
            "/read.css",
            get(|| async { file("text/css", include_str!("web/read.css")) }),
        )
        .route(
            "/tokens.css",
            get(|| async { file("text/css", include_str!("web/tokens.css")) }),
        )
        .route(
            "/gloss.js",
            get(|| async { file("text/javascript", include_str!("web/gloss.js")) }),
        )
        .route(
            "/palette.js",
            get(|| async { file("text/javascript", include_str!("web/palette.js")) }),
        )
}
