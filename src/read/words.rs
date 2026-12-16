//! A recognised bubble cut into words, with a box for each place a word is printed.

use std::path::Path;

use anyhow::Result;

use super::ocr::{Block, Rect};
use crate::ai::Explained;
use crate::ai::furigana::{self, Chunk, is_kana, is_kanji};
use crate::dictionary::{self, Token};

/// How far to look for a character the two readings of a bubble do not agree on.
const WINDOW: usize = 8;

/// Particles and auxiliaries: grammar, not words to collect.
const GRAMMAR: &[&str] = &[
    "んです",
    "んだ",
    "じゃん",
    "なんだ",
    "でしょ",
    "でしょう",
    "だった",
    "だろ",
    "だろう",
    "じゃない",
    "です",
    "でした",
    "ました",
    "ません",
    "から",
    "まで",
    "より",
    "ので",
    "のに",
    "けど",
    "けれど",
    "けれども",
    "だけ",
    "しか",
    "ばかり",
    "ほど",
    "くらい",
    "ぐらい",
    "など",
    "なんて",
    "って",
    "とか",
    "でも",
    "ても",
    "たら",
    "なら",
    "ながら",
    "つつ",
    "たり",
    "です",
    "ます",
    "だっ",
    "ない",
    "ぬ",
    "れる",
    "られる",
    "せる",
    "させる",
    "たい",
    "てる",
    "でる",
    "ている",
    "でいる",
    "ちゃう",
    "じゃう",
    "よう",
    "まい",
    "らしい",
    "そうだ",
    "ようだ",
    "みたい",
    "だろう",
    "でしょう",
    "かな",
    "かしら",
    "よね",
    "じゃ",
    "では",
    "には",
    "とは",
    "のか",
    "んだ",
    "のだ",
];

pub struct Word {
    pub token: Token,
    pub boxes: Vec<Rect>,
    /// Whether it is something to learn.
    pub learnable: bool,
    /// What it means in this sentence, once the page is explained.
    pub here: Option<String>,
    /// The printed text in pieces, with readings over the kanji.
    pub ruby: Vec<Chunk>,
}

pub struct Bubble {
    pub rect: Rect,
    pub vertical: bool,
    /// Without newlines.
    pub text: String,
    pub words: Vec<Word>,
    pub explained: Option<Explained>,
    /// Whether the text is the agent's rather than the recognised one.
    pub corrected: bool,
}

fn japanese_or_digits(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| is_kana(c) || is_kanji(c) || c.is_ascii_digit())
}

/// The readings of the dictionary form that still hold for the word as written.
pub fn readings(token: &Token) -> Vec<Chunk> {
    let surface = token.text.as_str();
    let plain = || vec![(surface.to_owned(), None)];
    let (Some(term), Some(reading)) = (&token.term, &token.reading) else {
        return plain();
    };
    // 来 is read differently in each of its forms.
    if !japanese_or_digits(term)
        || !japanese_or_digits(reading)
        || (surface != term && term.starts_with('来'))
    {
        return plain();
    }
    let mut out = Vec::new();
    let mut rest = surface;
    for (base, read) in furigana::chunks(term, reading) {
        let Some(after) = rest.strip_prefix(&base) else {
            break;
        };
        out.push((base, read));
        rest = after;
    }
    if !rest.is_empty() {
        out.push((rest.to_owned(), None));
    }
    out
}

/// Punctuation, numbers, grammar and lone kana are not words to learn.
pub fn learnable(term: &str) -> bool {
    let number = |c: char| c.is_numeric() || "〇一二三四五六七八九十百千万億兆".contains(c);
    let letter = |c: char| is_kana(c) || is_kanji(c) || c.is_alphabetic();
    let mut chars = term.chars();
    let lone_kana = chars.next().is_some_and(is_kana) && chars.next().is_none();
    term.chars().any(|c| letter(c) && c != 'ー')
        && !term.chars().all(number)
        && !lone_kana
        && !GRAMMAR.contains(&term)
}

/// Cuts a box into `count` equal parts, down it or across it.
fn split(rect: Rect, count: usize, vertical: bool) -> impl Iterator<Item = Rect> {
    let [x, y, width, height] = rect;
    let n = count.max(1) as f64;
    (0..count).map(move |i| {
        if vertical {
            [x, y + height * i as f64 / n, width, height / n]
        } else {
            [x + width * i as f64 / n, y, width / n, height]
        }
    })
}

/// Every printed character with its box, from the word pieces, or from the lines without them.
fn printed(block: &Block) -> Vec<(char, Rect)> {
    let pieces: Vec<(&str, Rect)> = if block.segments.is_empty() {
        block
            .text
            .lines()
            .zip(block.lines.iter().copied())
            .collect()
    } else {
        block
            .segments
            .iter()
            .map(|(text, rect)| (text.as_str(), *rect))
            .collect()
    };
    let mut out = Vec::new();
    for (text, rect) in pieces {
        let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
        out.extend(
            chars
                .iter()
                .copied()
                .zip(split(rect, chars.len(), block.vertical)),
        );
    }
    out
}

/// A box for each character of `text` that can be found among the printed ones.
fn char_boxes(text: &str, printed: &[(char, Rect)]) -> Vec<Option<Rect>> {
    let mut at = 0;
    text.chars()
        .map(|c| {
            if c.is_whitespace() {
                return None;
            }
            let ahead = printed.get(at..)?.iter().take(WINDOW);
            let found = at + ahead.map(|p| p.0).position(|p| p == c)?;
            at = found + 1;
            Some(printed[found].1)
        })
        .collect()
}

/// One box per line: characters are joined while they stay in the same column or row.
fn merge(chars: impl Iterator<Item = Rect>, vertical: bool) -> Vec<Rect> {
    // The axis across the line: x for columns, y for rows.
    let cross = usize::from(!vertical);
    let mut out: Vec<Rect> = Vec::new();
    for next in chars {
        match out.last_mut() {
            Some(last)
                if (next[cross] + next[cross + 2] / 2.0 - last[cross] - last[cross + 2] / 2.0)
                    .abs()
                    < last[cross + 2].max(next[cross + 2]) / 2.0 =>
            {
                let x = last[0].min(next[0]);
                let y = last[1].min(next[1]);
                let right = (last[0] + last[2]).max(next[0] + next[2]);
                let bottom = (last[1] + last[3]).max(next[1] + next[3]);
                *last = [x, y, right - x, bottom - y];
            }
            _ => out.push(next),
        }
    }
    out
}

fn plain(text: &str) -> Token {
    Token {
        text: text.to_owned(),
        term: None,
        reading: None,
        gloss: None,
    }
}

/// Makes sure the tokens cover the text in order, whatever the segmenter did.
fn cover(text: &str, tokens: Vec<Token>) -> Vec<(usize, Token)> {
    let mut out = Vec::new();
    let mut at = 0;
    for token in tokens {
        if token.text.is_empty() {
            continue;
        }
        let Some(start) = text[at..].find(&token.text).map(|i| at + i) else {
            continue;
        };
        if start > at {
            out.push((at, plain(&text[at..start])));
        }
        at = start + token.text.len();
        out.push((start, token));
    }
    if at < text.len() {
        out.push((at, plain(&text[at..])));
    }
    out
}

#[cfg(not(test))]
use dictionary::segment;

/// Tests name the words of their own data folder, so they do not hang on a dictionary.
#[cfg(test)]
fn segment(data: &Path, text: &str) -> Result<Vec<Token>> {
    super::tests::segment(data, text).map_or_else(|| dictionary::segment(data, text), Ok)
}

pub fn bubble(data: &Path, block: &Block) -> Result<Bubble> {
    let text: String = block.text.chars().filter(|&c| c != '\n').collect();
    let boxes = char_boxes(&text, &printed(block));
    cut_up(data, block, text, boxes)
}

/// The bubble again with `text` in place of what was recognised.
pub fn reread(data: &Path, block: &Block, text: &str) -> Result<Bubble> {
    let printed = printed(block);
    let shown = text.chars().filter(|c| !c.is_whitespace()).count();
    // As many characters as were seen: each sits where the one before it did.
    let boxes = if shown == printed.len() {
        let mut places = printed.iter().map(|p| p.1);
        text.chars()
            .map(|c| (!c.is_whitespace()).then(|| places.next()).flatten())
            .collect()
    } else {
        char_boxes(text, &printed)
    };
    cut_up(data, block, text.to_owned(), boxes)
}

fn cut_up(data: &Path, block: &Block, text: String, boxes: Vec<Option<Rect>>) -> Result<Bubble> {
    let mut index = 0;
    let words = cover(&text, segment(data, &text)?)
        .into_iter()
        .map(|(_, token)| {
            let count = token.text.chars().count();
            let of_word = boxes[index..index + count].iter().flatten().copied();
            index += count;
            Word {
                boxes: merge(of_word, block.vertical),
                // A lone kana on the page is a sound or an ending, whatever it was taken for.
                learnable: token.term.as_deref().is_some_and(learnable) && learnable(&token.text),
                here: None,
                ruby: readings(&token),
                token,
            }
        })
        .collect();
    Ok(Bubble {
        rect: block.rect,
        vertical: block.vertical,
        text,
        words,
        explained: None,
        corrected: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[Rect], b: &[Rect]) -> bool {
        a.len() == b.len()
            && a.iter()
                .flatten()
                .zip(b.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 1e-9)
    }

    #[test]
    fn a_word_over_two_columns_gets_two_boxes() {
        // Two columns read from the right: 懐か, then しい.
        let block = Block {
            text: "懐か\nしい".into(),
            rect: [0.4, 0.1, 0.2, 0.2],
            vertical: true,
            lines: vec![],
            segments: vec![
                ("懐か".into(), [0.5, 0.1, 0.1, 0.2]),
                ("しい".into(), [0.4, 0.1, 0.1, 0.2]),
            ],
        };
        let boxes = char_boxes("懐かしい", &printed(&block));
        let merged = merge(boxes.into_iter().flatten(), true);
        assert!(close(
            &merged,
            &[[0.5, 0.1, 0.1, 0.2], [0.4, 0.1, 0.1, 0.2]]
        ));
    }

    #[test]
    fn lines_stand_in_for_missing_word_pieces() {
        let block = Block {
            text: "ねこ".into(),
            rect: [0.1, 0.1, 0.4, 0.1],
            vertical: false,
            lines: vec![[0.1, 0.1, 0.4, 0.1]],
            segments: vec![],
        };
        let boxes = char_boxes("ねこ", &printed(&block));
        assert!(close(
            &boxes.into_iter().flatten().collect::<Vec<_>>(),
            &[[0.1, 0.1, 0.2, 0.1], [0.3, 0.1, 0.2, 0.1]]
        ));
    }

    #[test]
    fn what_is_worth_learning() {
        for word in ["懐かしい", "ねこ", "本", "コーヒー", "いる", "一番"] {
            assert!(learnable(word), "{word}");
        }
        for word in [
            "は", "を", "。", "！？", "…", "ー", "ーー", "123", "１０", "三", "から", "です", "",
        ] {
            assert!(!learnable(word), "{word}");
        }
    }

    #[test]
    fn tokens_always_cover_the_text() {
        let found = cover("あいうえ", vec![plain("い"), plain("ず"), plain("う")]);
        let texts: Vec<&str> = found.iter().map(|(_, t)| t.text.as_str()).collect();
        assert_eq!(texts, ["あ", "い", "う", "え"]);
    }
}
