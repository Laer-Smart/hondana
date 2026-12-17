//! Text recognition by Google Lens, which Manatan uses too. The page picture is sent to Google.
//! Lens has no public API for this, so it can stop working at any time.
//!
//! The request and response format come from `chrome_lens_ocr` and the joining of lines from
//! Manatan, both MIT licensed, Copyright (c) 2025 Kolby Moroz Liebl: see `NOTICE`.
//!
//! The answer has the shape of Manatan's, so `ocr::parse` checks both the same way.

mod merge;
#[cfg(test)]
mod tests;
mod wire;

use std::io::Cursor;
use std::ops::Range;
use std::time::Duration;

use anyhow::{Result, bail};
use image::{ImageFormat, ImageReader, imageops::FilterType};
use serde_json::{Value, json};

const ENDPOINT: &str = "https://lensfrontend-pa.googleapis.com/v1/crupload";
/// Not a secret of ours: the key Chromium ships for Lens, the same for everyone.
const KEY: &str = "AIzaSyDr2UxVnv_U85AbhhY8XSHSIavUW0DC-sY";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const MAX_ANSWER: u64 = 8 * 1024 * 1024;
/// Tall strips are read a piece at a time, so their text stays large enough to read.
const CHUNK: u32 = 3000;
/// How much each piece shares with the next, so that a bubble on the cut is whole in one of them.
const OVERLAP: u32 = 500;
const MAX_CHUNKS: u32 = 10;
const MAX_SIDE: u32 = 1500;

/// Off unless `HONDANA_LENS` turns it on. Never on in tests: they must not reach Google.
pub fn enabled() -> bool {
    !cfg!(test) && std::env::var("HONDANA_LENS").is_ok_and(|v| turns_on(&v))
}

fn turns_on(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "on" | "1" | "true" | "yes"
    )
}

/// Reads one picture and returns its bubbles.
pub fn recognise(picture: &[u8]) -> Result<Value> {
    let mut reader = ImageReader::new(Cursor::new(picture)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(CHUNK * MAX_CHUNKS);
    reader.limits(limits);
    let page = reader.decode()?;
    let (width, height) = (page.width(), page.height());

    let mut bubbles = Vec::new();
    for (top, tall, own) in pieces(height) {
        let mut piece = page.crop_imm(0, top, width, tall);
        if width > MAX_SIDE || tall > MAX_SIDE {
            piece = piece.resize(MAX_SIDE, MAX_SIDE, FilterType::Lanczos3);
        }
        let mut png = Vec::new();
        piece.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
        let answer = send(&wire::request(&png, piece.width(), piece.height())?)?;
        let lines = wire::lines(&answer, f64::from(width), f64::from(tall))?;
        for bubble in merge::bubbles(lines, f64::from(width) * f64::from(tall)) {
            let middle = f64::from(top) + bubble.rect.y + bubble.rect.h / 2.0;
            if !own.contains(&middle) {
                continue;
            }
            bubbles.push(shape(
                &bubble,
                f64::from(top),
                f64::from(width),
                f64::from(height),
            ));
        }
    }
    Ok(Value::Array(bubbles))
}

/// The pieces of a picture `height` pixels tall: where each starts, how tall it is, and which
/// bubbles are its own, by the height of their middle. The others are its neighbour's.
fn pieces(height: u32) -> Vec<(u32, u32, Range<f64>)> {
    let mut found = Vec::new();
    let mut top = 0;
    loop {
        let tall = CHUNK.min(height - top);
        let last = top + tall >= height;
        let from = if top == 0 { 0 } else { top + OVERLAP / 2 };
        let to = if last {
            f64::INFINITY
        } else {
            f64::from(top + CHUNK - OVERLAP / 2)
        };
        found.push((top, tall, f64::from(from)..to));
        if last {
            return found;
        }
        top += CHUNK - OVERLAP;
    }
}

fn send(request: &[u8]) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .max_redirects(0)
        .build()
        .into();
    let mut response = agent
        .post(ENDPOINT)
        .header("content-type", "application/x-protobuf")
        .header("user-agent", USER_AGENT)
        .header("x-goog-api-key", KEY)
        .send(request)?;
    if !response.status().is_success() {
        bail!("Google Lens answered {}", response.status());
    }
    Ok(response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER)
        .read_to_vec()?)
}

/// A bubble in pixels of the piece at `top`, as fractions of the whole page.
fn shape(bubble: &merge::Bubble, top: f64, width: f64, height: f64) -> Value {
    let rect = |r: &wire::Rect| {
        json!({ "x": r.x / width, "y": (r.y + top) / height,
                "width": r.w / width, "height": r.h / height })
    };
    let lines = &bubble.lines;
    let words: Vec<Value> = lines
        .iter()
        .flat_map(|l| &l.words)
        .map(|(text, r)| {
            let mut word = rect(r);
            word["text"] = text.as_str().into();
            word
        })
        .collect();
    json!({
        "text": lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
        "tightBoundingBox": rect(&bubble.rect),
        "forcedOrientation": if bubble.vertical { "vertical" } else { "horizontal" },
        "lineGeometries": lines.iter().map(|l| rect(&l.rect)).collect::<Vec<_>>(),
        "characterGeometries": words,
    })
}
