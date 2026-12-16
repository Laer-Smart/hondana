//! Import from a running Manatan through its local HTTP API. Only reads.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::cards_api::{MATURE_DAYS, escaped};
use crate::render::is_media_name;
use crate::store::{NewCard, Schedule, Store};

const PAGE: usize = 200;
const MAX_MEDIA: u64 = 100 * 1024 * 1024;

static MEDIA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\[sound:([^\]]+)\]|<img[^>]+src="([^"]+)""#).unwrap());

#[derive(Deserialize)]
struct Collection {
    id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Deck {
    id: i64,
    full_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct Card {
    id: i64,
    deck_path: String,
    state: u8,
    // Manatan sends null for these on some cards.
    due_at: Option<i64>,
    interval_days: Option<f64>,
    difficulty: Option<f64>,
    reps: i32,
    lapses: i32,
    suspended: bool,
}

#[derive(Deserialize)]
struct Note {
    fields: Vec<Field>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
struct Field {
    name: String,
    value: String,
}

pub struct Summary {
    pub decks: usize,
    pub cards: usize,
    pub media: usize,
    pub missing: usize,
    /// Words given a status, or why the statuses could not be read.
    pub words: Result<usize>,
}

/// The only list Manatan gives of word statuses: what its own reader loads before a page.
/// It takes a POST with no body and changes nothing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    known_words: Vec<String>,
    #[serde(default)]
    learning_words: Vec<String>,
    #[serde(default)]
    ignored_words: Vec<String>,
    /// Words whose status depends on the reading, listed in `reading_statuses`.
    #[serde(default)]
    reading_card_words: Vec<String>,
    #[serde(default)]
    reading_statuses: Vec<ReadingStatus>,
}

#[derive(Deserialize)]
struct ReadingStatus {
    word: String,
    #[serde(default)]
    reading: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

/// One status per word. Where lists or readings disagree, the most learned one counts.
fn statuses(snapshot: Snapshot) -> Vec<(String, String, &'static str)> {
    let mut found = BTreeMap::new();
    let lists = [
        (snapshot.ignored_words, "blacklisted"),
        (snapshot.learning_words, "learning"),
        (snapshot.known_words, "known"),
    ];
    for (words, state) in lists {
        for word in words {
            if !snapshot.reading_card_words.contains(&word) {
                found.insert(word, (String::new(), state));
            }
        }
    }
    let rank = |state| match state {
        "known" => 3,
        "learning" => 2,
        _ => 1,
    };
    for r in snapshot.reading_statuses {
        let state = match r.state.as_deref() {
            Some("known") => "known",
            Some("learning") => "learning",
            Some("ignored" | "blacklisted") => "blacklisted",
            _ => continue,
        };
        if found
            .get(&r.word)
            .is_none_or(|(_, s)| rank(s) < rank(state))
        {
            found.insert(r.word, (r.reading.unwrap_or_default(), state));
        }
    }
    found
        .into_iter()
        .filter(|(word, (reading, _))| {
            !word.is_empty() && word.chars().count() <= 100 && reading.len() <= 600
        })
        .map(|(word, (reading, state))| (word, reading, state))
        .collect()
}

fn import_words(store: &Store, api: &str) -> Result<usize> {
    let url = format!(
        "{api}/reader-learning-snapshot/language?language=ja&minStabilityDays={MATURE_DAYS}"
    );
    let snapshot: Snapshot = ureq::post(&url)
        .send_empty()
        .and_then(|mut r| r.body_mut().with_config().limit(MAX_MEDIA).read_json())
        .with_context(|| format!("POST {url}"))?;
    store.import_words("ja", &statuses(snapshot), escaped, MATURE_DAYS)
}

fn get<T: DeserializeOwned>(url: &str) -> Result<T> {
    ureq::get(url)
        .call()
        .and_then(|mut r| r.body_mut().read_json())
        .with_context(|| format!("GET {url}"))
}

/// Manatan reports the current interval, which stands in for FSRS stability.
fn schedule(card: &Card) -> Schedule {
    if card.state == 0 {
        return Schedule::default();
    }
    let interval = card.interval_days.unwrap_or(0.0).max(0.0);
    let due = card.due_at.unwrap_or(0);
    Schedule {
        state: card.state,
        due,
        stability: interval.max(0.1),
        difficulty: card.difficulty.unwrap_or(5.0).clamp(1.0, 10.0),
        elapsed_days: 0,
        scheduled_days: interval.round() as i64,
        reps: card.reps,
        lapses: card.lapses,
        last_review: due - (interval * 86_400.0) as i64,
    }
}

fn fetch_media(url: &str, to: &Path) -> Result<()> {
    let bytes = ureq::get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_MEDIA)
        .read_to_vec()?;
    let part = to.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(part, to)?;
    Ok(())
}

pub fn import(dir: &Path, url: &str) -> Result<Summary> {
    let api = format!("{}/api/v1/srs", url.trim_end_matches('/'));
    let store = Store::open(dir)?;
    let col = get::<Collection>(&format!("{api}/collections/active"))?.id;
    let decks: Vec<Deck> = get(&format!("{api}/collections/{col}/decks"))?;
    let mut summary = Summary {
        decks: decks.len(),
        cards: 0,
        media: 0,
        missing: 0,
        words: Ok(0),
    };

    for deck in &decks {
        let mut offset = 0;
        loop {
            let cards: Vec<Card> = get(&format!(
                "{api}/cards?collectionId={col}&deckId={}&includeSuspended=true&sort=id&limit={PAGE}&offset={offset}",
                deck.id
            ))?;
            // A deck's list can include its subdecks, which are imported on their own turn.
            for card in cards.iter().filter(|c| c.deck_path == deck.full_path) {
                let note: Note = get(&format!("{api}/cards/{}/note", card.id))?;
                for field in &note.fields {
                    for found in MEDIA.captures_iter(&field.value) {
                        let name = found.get(1).or(found.get(2)).map_or("", |m| m.as_str());
                        let path = dir.join("media").join(name);
                        if !is_media_name(name) || path.exists() {
                            continue;
                        }
                        match fetch_media(&format!("{api}/collections/{col}/media/{name}"), &path) {
                            Ok(()) => summary.media += 1,
                            Err(_) => summary.missing += 1,
                        }
                    }
                }
                store.upsert(&NewCard {
                    deck: deck.full_path.clone(),
                    source: format!("manatan:{}", card.id),
                    fields: note.fields.into_iter().map(|f| (f.name, f.value)).collect(),
                    tags: note.tags,
                    suspended: card.suspended,
                    schedule: schedule(card),
                })?;
                summary.cards += 1;
            }
            if cards.len() < PAGE {
                break;
            }
            offset += PAGE;
        }
    }
    // After the cards, so that what they already say is not stored twice.
    summary.words = import_words(&store, &api);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_with_nulls_are_read() {
        let json = r#"{"id":1,"deckPath":"a","state":0,"dueAt":null,"intervalDays":null,"difficulty":null}"#;
        let card: Card = serde_json::from_str(json).unwrap();
        assert_eq!(schedule(&card).state, 0);
    }

    #[test]
    fn word_statuses_are_read() {
        let json = r#"{"knownWords":["a","b"],"learningWords":["c","a"],"ignoredWords":["d"],
            "readingCardWords":["b"],
            "readingStatuses":[{"word":"b","reading":"r","state":"learning","tracked":false},
                               {"word":"e","reading":null,"state":"unknown"}]}"#;
        let got = statuses(serde_json::from_str(json).unwrap());
        let got: Vec<_> = got
            .iter()
            .map(|(w, r, s)| (w.as_str(), r.as_str(), *s))
            .collect();
        let want = [
            ("a", "", "known"),
            ("b", "r", "learning"),
            ("c", "", "learning"),
        ];
        assert_eq!(got[..3], want);
        assert_eq!(got[3..], [("d", "", "blacklisted")]);
    }
}
