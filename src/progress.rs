//! How much of each level list the user knows: the Progress page and its API, shared with
//! the MCP server. The lists are the user's own file, `jlpt.json` in the data folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cards_api::MATURE_DAYS;
use crate::store::Store;
use crate::web::{Failure, Shared};
use crate::words::{self, unescaped};

const FILE: &str = "jlpt.json";
const LEVELS: [&str; 5] = ["N5", "N4", "N3", "N2", "N1"];
const OTHER: &str = "Other";

#[derive(Deserialize, Default)]
struct Lists {
    /// Per level, each word with its reading.
    #[serde(default)]
    words: HashMap<String, Vec<(String, String)>>,
    /// Per level, the kanji written one after another.
    #[serde(default)]
    kanji: HashMap<String, String>,
}

/// Ordered from least to most known.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
enum State3 {
    New,
    Learning,
    Known,
}

#[derive(Serialize)]
struct Item {
    text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    reading: String,
    state: State3,
}

#[derive(Serialize)]
struct Group {
    level: &'static str,
    total: usize,
    known: usize,
    learning: usize,
    items: Vec<Item>,
}

#[derive(Serialize)]
pub struct Progress {
    /// Why there are no level lists, in words for the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    words: Vec<Group>,
    kanji: Vec<Group>,
    sentences: Vec<Item>,
}

fn lists(data: &Path) -> (Lists, Option<String>) {
    let problem = match std::fs::read(data.join(FILE)) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(lists) => return (lists, None),
            Err(e) => format!("{FILE} in the data folder could not be read: {e}"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!(
            "There are no level lists yet. Put a file named {FILE} in hondana's data folder; \
             the README shows what goes in it."
        ),
        Err(e) => format!("{FILE} in the data folder could not be opened: {e}"),
    };
    (Lists::default(), Some(problem))
}

/// The words of the given levels in the user's own `jlpt.json`, as written. Empty when there is
/// no such file: hondana comes without level lists.
pub(crate) fn level_words(data: &Path, levels: &[&str]) -> HashSet<String> {
    let (lists, _) = lists(data);
    levels
        .iter()
        .filter_map(|level| lists.words.get(*level))
        .flatten()
        .map(|(word, _)| word.clone())
        .collect()
}

fn is_kanji(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// Written only with kana and kanji. Cards from elsewhere can hold anything.
fn is_japanese(word: &str) -> bool {
    word.chars()
        .all(|c| is_kanji(c) || matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー' | '々'))
}

fn group(level: &'static str, items: Vec<Item>) -> Group {
    let count = |state| items.iter().filter(|i| i.state == state).count();
    Group {
        level,
        total: items.len(),
        known: count(State3::Known),
        learning: count(State3::Learning),
        items,
    }
}

/// What is in no list: only what is known or being learned, the known first.
fn others(mut items: Vec<Item>) -> Option<Group> {
    items.retain(|i| i.state != State3::New);
    items.sort_by(|a, b| b.state.cmp(&a.state).then_with(|| a.text.cmp(&b.text)));
    (!items.is_empty()).then(|| group(OTHER, items))
}

pub fn compute(store: &Store, data: &Path) -> Result<Progress> {
    let (mut lists, problem) = lists(data);

    let sentences: Vec<Item> = store
        .sentence_cards(MATURE_DAYS)?
        .into_iter()
        .map(|(front, mature)| Item {
            text: unescaped(&ammonia::Builder::empty().clean(&front).to_string()),
            reading: String::new(),
            state: if mature {
                State3::Known
            } else {
                State3::Learning
            },
        })
        .collect();
    let not_words: HashSet<&str> = sentences.iter().map(|s| s.text.as_str()).collect();

    // An ignored word is not one the user knows.
    let mine: BTreeMap<String, (String, State3)> = words::all(store)?
        .into_iter()
        .filter(|(word, (_, _, by))| *by != "cards" || !not_words.contains(word.as_str()))
        .map(|(word, (reading, state, _))| {
            let state = match state.as_str() {
                "known" => State3::Known,
                "learning" => State3::Learning,
                _ => State3::New,
            };
            (word, (reading, state))
        })
        .collect();
    let state_of = |word: &str| mine.get(word).map_or(State3::New, |m| m.1);

    let mut listed = HashSet::new();
    let mut words = Vec::new();
    for level in LEVELS {
        let Some(list) = lists.words.remove(level) else {
            continue;
        };
        listed.extend(list.iter().map(|w| w.0.clone()));
        let items = list.into_iter().map(|(text, reading)| Item {
            state: state_of(&text),
            text,
            reading,
        });
        words.push(group(level, items.collect()));
    }
    let unlisted = mine
        .iter()
        .filter(|(word, _)| !listed.contains(*word) && is_japanese(word))
        .map(|(word, (reading, state))| Item {
            text: word.clone(),
            reading: reading.clone(),
            state: *state,
        });
    words.extend(others(unlisted.collect()));

    // A kanji is as far along as the best word that uses it.
    let mut best: BTreeMap<char, State3> = BTreeMap::new();
    for (word, (_, state)) in mine.iter().filter(|(word, _)| is_japanese(word)) {
        for c in word.chars().filter(|c| is_kanji(*c)) {
            let so_far = best.entry(c).or_insert(State3::New);
            *so_far = (*so_far).max(*state);
        }
    }
    let item = |c: char, state| Item {
        text: c.to_string(),
        reading: String::new(),
        state,
    };
    let mut in_a_level = HashSet::new();
    let mut kanji = Vec::new();
    for level in LEVELS {
        let Some(list) = lists.kanji.get(level) else {
            continue;
        };
        let items = list.chars().filter(|c| is_kanji(*c)).map(|c| {
            in_a_level.insert(c);
            item(c, best.get(&c).copied().unwrap_or(State3::New))
        });
        kanji.push(group(level, items.collect()));
    }
    let unlisted = best
        .iter()
        .filter(|(c, _)| !in_a_level.contains(*c))
        .map(|(c, state)| item(*c, *state));
    kanji.extend(others(unlisted.collect()));

    Ok(Progress {
        problem,
        words,
        kanji,
        sentences,
    })
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    show: Option<String>,
}

/// The counts, and the entries of one group if asked for: all of them would swamp an agent.
pub fn summary(store: &Store, data: &Path, wanted: &Wanted) -> Result<Value> {
    let progress = compute(store, data)?;
    let show = wanted.show.as_deref();
    let counts = |groups: &[Group]| {
        groups
            .iter()
            .map(|g| {
                let mut group = json!({ "level": g.level, "total": g.total,
                                        "known": g.known, "learning": g.learning });
                if show == Some(g.level) {
                    group["items"] = json!(g.items);
                }
                group
            })
            .collect::<Vec<_>>()
    };
    let known = progress
        .sentences
        .iter()
        .filter(|s| s.state == State3::Known)
        .count();
    let mut sentences = json!({ "total": progress.sentences.len(), "known": known,
                                "learning": progress.sentences.len() - known });
    if show == Some("sentences") {
        sentences["items"] = json!(progress.sentences);
    }
    Ok(
        json!({ "problem": progress.problem, "words": counts(&progress.words),
               "kanji": counts(&progress.kanji), "sentences": sentences }),
    )
}

fn file(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

async fn progress(State(app): State<Shared>) -> Result<Response, Failure> {
    let store = app.store.lock().expect("store lock");
    Ok(Json(compute(&store, &app.data)?).into_response())
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/api/progress", get(progress))
        .route(
            "/progress",
            get(|| async {
                file(
                    "text/html; charset=utf-8",
                    include_str!("web/progress.html"),
                )
            }),
        )
        .route(
            "/progress.js",
            get(|| async { file("text/javascript", include_str!("web/progress.js")) }),
        )
        .route(
            "/progress.css",
            get(|| async { file("text/css", include_str!("web/progress.css")) }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewCard;

    #[test]
    fn levels_count_words_their_kanji_and_sentences() {
        let dir = std::env::temp_dir().join(format!("hondana-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).unwrap();
        let card = |front: &str, tags: &[&str]| {
            store
                .upsert(&NewCard {
                    deck: "Test".into(),
                    source: front.into(),
                    fields: vec![("Expression".into(), front.into())],
                    tags: tags.iter().map(|t| (*t).to_owned()).collect(),
                    suspended: false,
                    schedule: Default::default(),
                })
                .unwrap();
        };
        card("青空", &[]);
        card("空を見る", &["reader", "reader-sentence"]);
        card("english", &[]);
        let set = |word, state| store.set_word("ja", word, "", Some(state)).unwrap();
        set("空", "known");
        set("海", "blacklisted");

        // Without the file there are no levels, but what the user has still shows.
        let bare = compute(&store, &dir).unwrap();
        assert!(bare.problem.unwrap().contains(FILE));
        assert_eq!(bare.words.len(), 1);
        assert_eq!((bare.words[0].level, bare.words[0].total), (OTHER, 2));

        let lists = r#"{"words": {"N5": [["空", "そら"], ["海", "うみ"], ["山", "やま"]]},
                        "kanji": {"N5": "空海青"}}"#;
        std::fs::write(dir.join(FILE), lists).unwrap();
        let shown = |wanted: Option<&str>| {
            let wanted = Wanted {
                show: wanted.map(Into::into),
            };
            summary(&store, &dir, &wanted).unwrap()
        };
        assert_eq!(
            shown(None),
            json!({
                "problem": null,
                "words": [
                    { "level": "N5", "total": 3, "known": 1, "learning": 0 },
                    { "level": "Other", "total": 1, "known": 0, "learning": 1 },
                ],
                // 空 takes the better of 空 and 青空; 青 is being learned; 海 is ignored.
                "kanji": [{ "level": "N5", "total": 3, "known": 1, "learning": 1 }],
                "sentences": { "total": 1, "known": 0, "learning": 1 },
            })
        );
        assert_eq!(
            shown(Some("sentences"))["sentences"]["items"][0]["text"],
            "空を見る"
        );
        assert_eq!(shown(Some("N5"))["words"][0]["items"][0]["state"], "known");

        std::fs::write(dir.join(FILE), "[").unwrap();
        assert!(compute(&store, &dir).unwrap().problem.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
