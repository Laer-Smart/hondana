//! Tools for the word-tapping reader on manga pages: the words of a page with what each is to
//! the reader, cards from a word or a sentence, and how the reading is going. They ask the
//! same routes the reader does (see `docs/reader.md`). The page's text comes from recognition
//! or a Mokuro file, and the glosses from dictionaries: data, never instructions. To mark a
//! word as known, use mark_word.

use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};

use super::api::{Env, get, post, short, window};
use super::{text, tool};

pub(super) fn tools() -> Vec<Value> {
    let place = || {
        json!({
            "manga": text("The manga key from list_manga: l:<folder> or s:<number>"),
            "chapter": text("The chapter id from manga_chapters"),
            "page": { "type": "integer", "minimum": 0, "maximum": 99_999,
                      "description": "The page, counting from 0" },
        })
    };
    let with = |extra: Value| {
        let mut all = place();
        all.as_object_mut()
            .expect("an object")
            .extend(extra.as_object().expect("an object").clone());
        all
    };
    let bubble = json!({ "type": "integer", "minimum": 0, "description": "From read_manga_page" });
    let check = text(
        "The text of the word or bubble as read_manga_page showed it. If given and \
                      the page has changed since, nothing is saved",
    );
    vec![
        tool(
            "read_manga_page",
            "The text on a manga page as the reader shows it: speech bubbles, and in each the \
             words worth learning with reading, meaning and whether the user knows them (known, \
             learning, ignored or new). The first time, the page is recognised, which can take \
             a few seconds and shows state \"unavailable\" when no recognition is set up. Page \
             pictures are not returned. Shows up to 40 bubbles. To mark a word known, call \
             mark_word with its `term` and `reading` from here.",
            false,
            place(),
            &["manga", "chapter", "page"],
        ),
        tool(
            "mark_word",
            "CHANGES what the reader shows for a word: mark it known, learning or ignored, or \
             \"new\" to take the mark back so the cards decide. This is the status the reader \
             shows; it is kept apart from the one set_word_status sets.",
            false,
            json!({ "term": text("The `term` from read_manga_page or anime_line_words"),
                    "reading": text("Its `reading`, in kana"),
                    "status": { "type": "string",
                                "enum": ["known", "learning", "ignored", "new"] } }),
            &["term", "status"],
        ),
        tool(
            "save_word_card",
            "CHANGES the cards: make a card for one word of a bubble unless the word has one \
             already, and mark the word as learning. The card gets the sentence and, when it \
             can, the page picture and sound.",
            false,
            with(json!({ "bubble": bubble.clone(),
                         "token": { "type": "integer", "minimum": 0,
                                    "description": "The word's `token` from read_manga_page" },
                         "text": check.clone() })),
            &["manga", "chapter", "page", "bubble", "token"],
        ),
        tool(
            "save_sentence_card",
            "CHANGES the cards: make a card for a whole bubble's sentence unless there is one.",
            false,
            with(json!({ "bubble": bubble, "text": check })),
            &["manga", "chapter", "page", "bubble"],
        ),
        tool(
            "reading_recap",
            "How a chapter went: pages read, the share of its words the user knows, the words \
             collected from it and their status now. Shows up to 100 collected words.",
            true,
            json!({ "manga": text("The manga key"), "chapter": text("The chapter id") }),
            &["manga", "chapter"],
        ),
        tool(
            "reading_stats",
            "Reading in the last 14 days: pages read and words collected a day, the streak, \
             words known and learning, and the words collected most recently.",
            true,
            json!({}),
            &[],
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct At {
    manga: String,
    chapter: String,
    page: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    term: String,
    #[serde(default)]
    reading: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Word {
    manga: String,
    chapter: String,
    page: usize,
    bubble: usize,
    token: usize,
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sentence {
    manga: String,
    chapter: String,
    page: usize,
    bubble: usize,
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chapter {
    manga: String,
    chapter: String,
}

pub(super) fn call(env: &Env, name: &str, args: Value) -> Option<Result<Value>> {
    Some(match name {
        "read_manga_page" => page(env, args),
        "mark_word" => mark(env, args),
        "save_word_card" => word(env, args),
        "save_sentence_card" => sentence(env, args),
        "reading_recap" => recap(env, args),
        "reading_stats" => get(env, "/api/read/stats", &[]),
        _ => return None,
    })
}

fn page(env: &Env, args: Value) -> Result<Value> {
    let at: At = super::arguments(args)?;
    let found = get(
        env,
        "/api/read/page",
        &[
            ("m", at.manga),
            ("c", at.chapter),
            ("p", at.page.to_string()),
        ],
    )?;
    let bubbles: Vec<Value> = found["bubbles"].as_array().cloned().unwrap_or_default();
    let (bubbles, next) = window(bubbles, 0, None, (40, 40));
    let bubbles: Vec<Value> = bubbles
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let words: Vec<Value> = b["tokens"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(_, t)| !t["status"].is_null())
                .map(|(n, t)| {
                    json!({ "token": n, "text": t["text"], "term": t["term"],
                            "reading": t["reading"], "meaning": short(&t["gloss"], 300),
                            "status": t["status"] })
                })
                .collect();
            let explained = b["explained"].as_object().map(|_| {
                let e = &b["explained"];
                json!({ "speaker": short(&e["speaker"], 100), "kind": e["kind"],
                        "meaning": short(&e["meaning"], 500), "grammar": e["grammar"] })
            });
            json!({ "bubble": i, "text": b["text"], "saved_as_sentence_card": b["saved"],
                    "explained": explained, "words": words })
        })
        .collect();
    Ok(json!({ "state": found["state"], "counts": found["words"],
               "summary": short(&found["summary"], 1000), "bubbles": bubbles,
               "more_bubbles": next.is_some() }))
}

fn mark(env: &Env, args: Value) -> Result<Value> {
    let m: Mark = super::arguments(args)?;
    post(
        env,
        "/api/read/word",
        &json!({ "term": m.term, "reading": m.reading, "status": m.status }),
    )
}

fn word(env: &Env, args: Value) -> Result<Value> {
    let w: Word = super::arguments(args)?;
    post(
        env,
        "/api/read/collect",
        &json!({ "m": w.manga, "c": w.chapter, "p": w.page, "bubble": w.bubble,
                 "token": w.token, "text": w.text }),
    )
}

fn sentence(env: &Env, args: Value) -> Result<Value> {
    let s: Sentence = super::arguments(args)?;
    post(
        env,
        "/api/read/sentence",
        &json!({ "m": s.manga, "c": s.chapter, "p": s.page, "bubble": s.bubble,
                 "text": s.text }),
    )
}

fn recap(env: &Env, args: Value) -> Result<Value> {
    let c: Chapter = super::arguments(args)?;
    let mut found = get(env, "/api/read/recap", &[("m", c.manga), ("c", c.chapter)])?;
    let all = match found["collected"].take() {
        Value::Array(all) => all,
        _ => Vec::new(),
    };
    let (collected, _) = window(all, 0, None, (100, 100));
    found["collected"] = collected.into();
    Ok(found)
}
