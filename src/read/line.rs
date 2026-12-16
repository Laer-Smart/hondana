//! The reader's words and cards for a line of text that is not on a page, such as a subtitle.

use std::path::Path;

use anyhow::Result;
use axum::response::Response;
use serde::Serialize;

use super::ocr::Block;
use super::words::{self, Bubble};
use crate::store::PageKey;
use crate::web::Shared;

#[derive(Serialize)]
pub(crate) struct Word {
    text: String,
    term: Option<String>,
    reading: Option<String>,
    gloss: Option<String>,
    /// `None`: not a word to learn.
    status: Option<&'static str>,
}

fn bubble(data: &Path, text: &str) -> Result<Bubble> {
    words::bubble(
        data,
        &Block {
            text: text.to_owned(),
            rect: [0.0, 0.0, 1.0, 1.0],
            vertical: false,
            lines: vec![[0.0, 0.0, 1.0, 1.0]],
            segments: Vec::new(),
        },
    )
}

/// The line cut into words, with what each is to the reader.
pub(crate) fn words(app: &Shared, text: &str) -> Result<Vec<Word>> {
    let bubble = bubble(&app.data, text)?;
    let store = super::store(app);
    bubble
        .words
        .into_iter()
        .map(|w| {
            let status = match w.token.term.as_deref().filter(|_| w.learnable) {
                Some(term) => Some(super::status(&store, term)?),
                None => None,
            };
            Ok(Word {
                text: w.token.text,
                term: w.token.term,
                reading: w.token.reading,
                gloss: w.token.gloss,
                status,
            })
        })
        .collect()
}

/// Collects a word of the line, as the manga reader does. `None` when there is no such word.
pub(crate) fn collect(
    app: &Shared,
    at: PageKey,
    text: &str,
    token: usize,
    deck: (&str, &str),
) -> Result<Option<Response>> {
    let bubble = bubble(&app.data, text)?;
    if token >= bubble.words.len() {
        return Ok(None);
    }
    super::keep(app, at, &bubble, token, || None, Some(deck)).map(Some)
}
