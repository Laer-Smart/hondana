//! The words the user knows: the Words page and its API, shared with the MCP server.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cards_api::{self, MATURE_DAYS};
use crate::store::Store;
use crate::web::{Failure, Shared};

pub(crate) const LANGUAGE: &str = "ja";
const PAGE: usize = 100;
const MAX_PAGE: usize = 500;
/// The longest thing taken for a word, in characters.
const MAX_WORD: usize = 100;
const MAX_WORDS: usize = 20_000;

#[derive(Serialize)]
pub struct Word {
    word: String,
    reading: String,
    state: String,
    /// "hand", "manatan" or "cards".
    by: &'static str,
}

#[derive(Serialize, Default)]
pub struct Counts {
    known: usize,
    learning: usize,
    blacklisted: usize,
}

#[derive(Serialize)]
pub struct Listing {
    /// How many match; `words` holds one page of them.
    total: usize,
    /// How many match the search, by state.
    counts: Counts,
    words: Vec<Word>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    #[serde(default)]
    query: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

/// The reverse of how a word is written into a card field.
pub(crate) fn unescaped(field: &str) -> String {
    [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#x27;", "'"),
        ("&#39;", "'"),
        ("&#91;", "["),
        ("&#93;", "]"),
        ("&amp;", "&"),
    ]
    .iter()
    .fold(field.trim().to_owned(), |s, (from, to)| s.replace(from, to))
}

/// Every word with a status or a card: its reading, state and who said so. A status that was
/// set wins over the cards.
pub(crate) fn all(store: &Store) -> Result<BTreeMap<String, (String, String, &'static str)>> {
    let mut all = BTreeMap::new();
    for (front, reading, mature) in store.card_words(MATURE_DAYS)? {
        // A front with markup is not a word.
        if front.is_empty() || front.contains('<') || front.chars().count() > MAX_WORD {
            continue;
        }
        let state = if mature { "known" } else { "learning" };
        let word = unescaped(&front);
        all.insert(word, (reading, state.to_owned(), "cards"));
    }
    for (word, reading, state, imported) in store.set_words(LANGUAGE)? {
        let by = if imported { "manatan" } else { "hand" };
        let entry = all
            .entry(word)
            .or_insert((String::new(), String::new(), by));
        if !reading.is_empty() {
            entry.0 = reading;
        }
        (entry.1, entry.2) = (state, by);
    }
    Ok(all)
}

/// One page of the words that match, in order.
pub fn list(store: &Store, wanted: &Wanted) -> Result<Listing> {
    let query = wanted.query.trim().to_lowercase();
    let limit = wanted.limit.unwrap_or(PAGE).clamp(1, MAX_PAGE);
    let mut listing = Listing {
        total: 0,
        counts: Counts::default(),
        words: Vec::new(),
    };
    for (word, (reading, state, by)) in all(store)? {
        if !word.to_lowercase().contains(&query) && !reading.contains(&query) {
            continue;
        }
        match state.as_str() {
            "known" => listing.counts.known += 1,
            "learning" => listing.counts.learning += 1,
            _ => listing.counts.blacklisted += 1,
        }
        if !wanted.state.is_empty() && wanted.state != state {
            continue;
        }
        if listing.total >= wanted.offset && listing.words.len() < limit {
            listing.words.push(Word {
                word,
                reading,
                state,
                by,
            });
        }
        listing.total += 1;
    }
    Ok(listing)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// A pasted list.
    words: String,
    state: String,
}

/// The words of a pasted list, each with its reading if the line gives one after a tab.
fn parse(text: &str) -> Vec<(&str, &str)> {
    let mut words = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        if let Some((word, rest)) = line.split_once('\t') {
            let reading = rest.split('\t').next().unwrap_or("");
            words.push((word.trim(), reading.trim()));
        } else {
            let split = |c: char| c.is_whitespace() || ",、，;；".contains(c);
            words.extend(line.split(split).map(|w| (w, "")));
        }
    }
    words.retain(|(word, _)| !word.is_empty());
    words
}

/// Set the status of every word in the list, all or none. Returns how many there were.
pub fn set(store: &Store, change: &Change) -> Result<usize> {
    let state = match change.state.as_str() {
        state @ ("known" | "learning" | "blacklisted") => Some(state),
        "unknown" => None,
        _ => bail!("the state is known, learning, blacklisted or unknown"),
    };
    let words = parse(&change.words);
    if words.is_empty() || words.len() > MAX_WORDS {
        bail!("give between 1 and {MAX_WORDS} words");
    }
    let fits = |s: &str| s.chars().count() <= MAX_WORD && !s.chars().any(char::is_control);
    if let Some((word, _)) = words.iter().find(|(w, r)| !fits(w) || !fits(r)) {
        let start: String = word.chars().take(20).collect();
        bail!("not a word: {start}");
    }
    store.set_all(LANGUAGE, &words, state)?;
    Ok(words.len())
}

fn file(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

async fn words(
    State(app): State<Shared>,
    Query(wanted): Query<Wanted>,
) -> Result<Response, Failure> {
    let store = app.store.lock().expect("store lock");
    Ok(Json(list(&store, &wanted)?).into_response())
}

async fn change(State(app): State<Shared>, Json(change): Json<Change>) -> Response {
    let store = app.store.lock().expect("store lock");
    match set(&store, &change) {
        Ok(changed) => Json(json!({ "changed": changed })).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/api/words", get(words).post(change))
        .route_layer(middleware::from_fn(cards_api::same_site))
        .route(
            "/words",
            get(|| async { file("text/html; charset=utf-8", include_str!("web/words.html")) }),
        )
        .route(
            "/words.js",
            get(|| async { file("text/javascript", include_str!("web/words.js")) }),
        )
        .route(
            "/words.css",
            get(|| async { file("text/css", include_str!("web/words.css")) }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards_api::escaped;
    use crate::store::NewCard;

    #[test]
    fn a_hand_set_status_outlives_imports() {
        let dir = std::env::temp_dir().join(format!("hondana-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).unwrap();
        store
            .upsert(&NewCard {
                deck: "Test".into(),
                source: "t".into(),
                fields: vec![("Expression".into(), "card".into())],
                tags: vec![],
                suspended: false,
                schedule: Default::default(),
            })
            .unwrap();
        let import = |words: &[(&str, &'static str)]| {
            let words: Vec<_> = words
                .iter()
                .map(|(w, s)| ((*w).to_owned(), String::new(), *s))
                .collect();
            store
                .import_words(LANGUAGE, &words, escaped, MATURE_DAYS)
                .unwrap()
        };
        let change = |words: &str, state: &str| {
            let change = Change {
                words: words.into(),
                state: state.into(),
            };
            set(&store, &change)
        };
        let shown = || {
            let all = list(&store, &Wanted::default()).unwrap().words;
            all.iter()
                .map(|w| format!("{} {} {}", w.word, w.state, w.by))
                .collect::<Vec<_>>()
        };

        assert_eq!(change("mine", "learning").unwrap(), 1);
        let theirs = [
            ("mine", "known"),
            ("theirs", "known"),
            ("gone", "known"),
            ("card", "learning"),
        ];
        assert_eq!(import(&theirs), 2, "the card already says learning");
        change("gone", "unknown").unwrap();
        assert_eq!(import(&theirs), 1);
        assert_eq!(
            shown(),
            [
                "card learning cards",
                "mine learning hand",
                "theirs known manatan"
            ]
        );
        assert_eq!(store.known_today(LANGUAGE, chrono::Utc::now()).unwrap(), 0);
        assert_eq!(import(&[]), 0);
        assert_eq!(shown().len(), 2);

        assert_eq!(change("a, b\u{3001}c\nd\te\n# no", "known").unwrap(), 4);
        assert!(change("x", "nonsense").is_err());
        assert!(change(&"x".repeat(MAX_WORD + 1), "known").is_err());
        assert!(change("  ", "known").is_err());
        let found = list(
            &store,
            &Wanted {
                query: "e".into(),
                state: "known".into(),
                ..Wanted::default()
            },
        )
        .unwrap();
        assert_eq!((found.total, found.words[0].word.as_str()), (1, "d"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
