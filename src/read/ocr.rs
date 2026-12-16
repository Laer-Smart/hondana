//! Recognised pages, and text recognition by a Manatan at `HONDANA_MANATAN`.
//!
//! The answer is untrusted: every number is clamped and every list and string is cut.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use crate::ai::furigana::{is_kana, is_kanji};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_ANSWER: u64 = 8 * 1024 * 1024;
const MAX_BLOCKS: usize = 200;
const MAX_TEXT: usize = 600;
const MAX_PAGE_TEXT: usize = 6_000;
const MAX_LINES: usize = 40;
const MAX_SEGMENTS: usize = 300;

/// `[x, y, width, height]` as fractions of the page.
pub type Rect = [f64; 4];

#[derive(Serialize, Deserialize, Default)]
pub struct Page {
    /// Width over height of the picture.
    pub aspect: f64,
    pub blocks: Vec<Block>,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Block {
    /// As recognised, with a newline between lines.
    pub text: String,
    pub rect: Rect,
    pub vertical: bool,
    pub lines: Vec<Rect>,
    /// Word-like pieces in reading order.
    pub segments: Vec<(String, Rect)>,
}

fn rect(value: &Value) -> Option<Rect> {
    let number = |name| value.get(name)?.as_f64().filter(|n| n.is_finite());
    let x = number("x")?.clamp(0.0, 1.0);
    let y = number("y")?.clamp(0.0, 1.0);
    let width = number("width")?.clamp(0.0, 1.0 - x);
    let height = number("height")?.clamp(0.0, 1.0 - y);
    Some([x, y, width, height])
}

fn text(value: &Value) -> String {
    value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .take(MAX_TEXT)
        .collect()
}

fn list<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn block(value: &Value, aspect: f64) -> Option<Block> {
    let text_ = text(value);
    if text_.trim().is_empty() {
        return None;
    }
    let outer = value.get("tightBoundingBox").and_then(rect)?;
    let lines: Vec<Rect> = list(value, "lineGeometries")
        .filter_map(rect)
        .take(MAX_LINES)
        .collect();
    let segments = list(value, "characterGeometries")
        .take(MAX_SEGMENTS)
        .filter_map(|g| Some((text(g), rect(g)?)))
        .collect();
    let tall = |r: &Rect| r[3] > r[2] * aspect;
    let vertical = match value.get("forcedOrientation").and_then(Value::as_str) {
        Some("vertical") => true,
        Some("horizontal") => false,
        _ if lines.is_empty() => tall(&outer),
        _ => lines.iter().filter(|r| tall(r)).count() * 2 > lines.len(),
    };
    Some(Block {
        text: text_,
        rect: outer,
        vertical,
        lines,
        segments,
    })
}

/// Furigana is sometimes recognised a second time, often wrongly, as a little block of its own
/// lying inside the bubble it belongs to.
fn is_stray_reading(small: &Block, blocks: &[Block]) -> bool {
    let kana = small
        .text
        .chars()
        .all(|c| is_kana(c) || !c.is_alphanumeric());
    if !kana || small.text.chars().count() > 6 {
        return false;
    }
    let [x, y, width, height] = small.rect;
    blocks.iter().any(|b| {
        let [bx, by, bw, bh] = b.rect;
        let across = (x + width).min(bx + bw) - x.max(bx);
        let down = (y + height).min(by + bh) - y.max(by);
        b.text.chars().any(is_kanji)
            && bw * bh > 2.0 * width * height
            && across.max(0.0) * down.max(0.0) >= 0.8 * width * height
    })
}

/// Manga order: rows from the top, each row from the right.
fn in_reading_order(mut blocks: Vec<Block>) -> Vec<Block> {
    blocks.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
    let mut ordered = Vec::with_capacity(blocks.len());
    let mut row: Vec<Block> = Vec::new();
    let right = |b: &Block| b.rect[0] + b.rect[2];
    for block in blocks {
        let below = row.first().is_some_and(|first| {
            block.rect[1] + block.rect[3] / 2.0 > first.rect[1] + first.rect[3]
        });
        if below {
            row.sort_by(|a, b| right(b).total_cmp(&right(a)));
            ordered.append(&mut row);
        }
        row.push(block);
    }
    row.sort_by(|a, b| right(b).total_cmp(&right(a)));
    ordered.append(&mut row);
    ordered
}

/// Reads a list of blocks in Manatan's shape.
pub fn parse(answer: &Value, aspect: f64) -> Result<Page> {
    let Some(found) = answer.as_array() else {
        bail!("the OCR answer is not a list");
    };
    let mut left = MAX_PAGE_TEXT;
    let mut blocks: Vec<Block> = found
        .iter()
        .take(MAX_BLOCKS)
        .filter_map(|b| block(b, aspect))
        .take_while(|b| {
            let fits = b.text.chars().count() <= left;
            left = left.saturating_sub(b.text.chars().count());
            fits
        })
        .collect();
    let stray: Vec<bool> = blocks
        .iter()
        .map(|b| is_stray_reading(b, &blocks))
        .collect();
    let mut stray = stray.into_iter();
    blocks.retain(|_| !stray.next().unwrap_or(false));
    Ok(Page {
        aspect,
        blocks: in_reading_order(blocks),
    })
}

/// Sends one picture and returns the answer as it came.
pub fn recognise(base: &str, name: &str, kind: &str, picture: &[u8]) -> Result<Value> {
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        bail!("HONDANA_MANATAN is not an http or https address");
    }
    let boundary = format!("hondana-{:032x}", u128::from_be_bytes(random()?));
    let mut body = Vec::with_capacity(picture.len() + 1024);
    for (field, value) in [
        ("source_url", name),
        ("content_type", kind),
        ("add_space_on_merge", "false"),
        ("language", "japanese"),
        ("backend", "lens"),
    ] {
        let part = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"
        );
        body.extend_from_slice(part.as_bytes());
    }
    let part = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"page\"\r\n\
         Content-Type: {kind}\r\n\r\n"
    );
    body.extend_from_slice(part.as_bytes());
    body.extend_from_slice(picture);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .max_redirects(0)
        .proxy(None)
        .build()
        .into();
    let mut response = agent
        .post(format!("{}/api/ocr/ocr-image", base.trim_end_matches('/')))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])?;
    if !response.status().is_success() {
        bail!("the OCR server answered {}", response.status());
    }
    Ok(response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER)
        .read_json()?)
}

fn random() -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| anyhow::anyhow!("no random numbers"))?;
    Ok(bytes)
}

type Locks = Mutex<HashMap<String, Arc<Mutex<()>>>>;

/// Runs `work` while no other call with the same name is running.
pub fn one_at_a_time<T>(name: &str, work: impl FnOnce() -> T) -> T {
    static BUSY: LazyLock<Locks> = LazyLock::new(Locks::default);
    let busy = || BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    let lock = busy().entry(name.to_owned()).or_default().clone();
    let result = {
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        work()
    };
    let mut all = busy();
    // Two owners: the map and this call, so nobody is waiting.
    if Arc::strong_count(&lock) == 2 {
        all.remove(name);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn a_block(text: &str, x: f64, y: f64) -> Value {
        json!({ "text": text, "tightBoundingBox": { "x": x, "y": y, "width": 0.1, "height": 0.2 } })
    }

    #[test]
    fn stray_furigana_is_dropped() {
        let answer = json!([
            { "text": "懐かしい", "tightBoundingBox": { "x": 0.4, "y": 0.6, "width": 0.06, "height": 0.08 } },
            { "text": "ぐわ", "tightBoundingBox": { "x": 0.43, "y": 0.61, "width": 0.03, "height": 0.015 } },
            { "text": "ねえ", "tightBoundingBox": { "x": 0.1, "y": 0.1, "width": 0.05, "height": 0.05 } }
        ]);
        let page = parse(&answer, 0.7).unwrap();
        let texts: Vec<_> = page.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, ["ねえ", "懐かしい"]);
    }

    #[test]
    fn bubbles_go_right_to_left_then_down() {
        let answer = json!([
            a_block("下", 0.8, 0.6),
            a_block("左", 0.1, 0.1),
            a_block("右", 0.7, 0.12),
        ]);
        let page = parse(&answer, 0.7).unwrap();
        let order: Vec<&str> = page.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(order, ["右", "左", "下"]);
    }

    #[test]
    fn the_answer_is_not_trusted() {
        let answer = json!([
            { "text": "x".repeat(10_000) + "\u{7}", "tightBoundingBox":
                { "x": -3.0, "y": 0.5, "width": 9.0, "height": 1e300 },
              "lineGeometries": "no", "characterGeometries": [null, { "text": 3 }] },
            { "text": "no box" },
            { "text": "  ", "tightBoundingBox": { "x": 0, "y": 0, "width": 1, "height": 1 } },
            7,
        ]);
        let page = parse(&answer, 1.0).unwrap();
        assert_eq!(page.blocks.len(), 1);
        assert_eq!(page.blocks[0].text.len(), MAX_TEXT);
        assert_eq!(page.blocks[0].rect, [0.0, 0.5, 1.0, 0.5]);
        assert!(page.blocks[0].segments.is_empty());
        assert!(parse(&json!({ "error": "x" }), 1.0).is_err());
    }
}
