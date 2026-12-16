//! The card made for a collected word: the sentence with the word marked, sound, and the
//! bubble cut from the page. Everything that goes into a field is HTML-escaped.

use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::{ImageReader, Limits};

use super::japanese;
use super::ocr::Rect;
use super::words::{Bubble, Word};
use crate::ai::furigana;
use crate::ai::{Settings, speech};
use crate::cards_api::{escaped, save_media};
use crate::store::{Fields, NewCard, Schedule};

pub const DECK: &str = "Manga";
/// Larger pages than this are not decoded.
const MAX_SIDE: u32 = 12_000;
const MAX_DECODED: u64 = 256 * 1024 * 1024;
const MAX_PICTURE_SIDE: u32 = 900;

fn escape(s: &str) -> String {
    // Square brackets would be taken for furigana or sound markers.
    escaped(s).replace('[', "&#91;").replace(']', "&#93;")
}

fn ruby(word: &Word) -> String {
    word.ruby
        .iter()
        .map(|(base, read)| match read {
            Some(read) => format!("<ruby>{}<rt>{}</rt></ruby>", escape(base), escape(read)),
            None => escape(base),
        })
        .collect()
}

/// The bubble's text with the collected word in bold, and optionally readings over the kanji.
fn sentence(bubble: &Bubble, collected: Option<usize>, with_readings: bool) -> String {
    bubble
        .words
        .iter()
        .enumerate()
        .map(|(n, word)| {
            let html = if with_readings {
                ruby(word)
            } else {
                escape(&word.token.text)
            };
            if Some(n) == collected {
                format!("<b>{html}</b>")
            } else {
                html
            }
        })
        .collect()
}

/// The bubble with some of the page around it, as a JPEG.
pub fn crop(picture: &[u8], rect: Rect) -> Result<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(picture)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let page = reader.decode().context("cannot read the page picture")?;
    let (width, height) = (f64::from(page.width()), f64::from(page.height()));
    let [x, y, w, h] = rect;
    let (side, over) = ((w * 0.25).max(0.02), (h * 0.25).max(0.02));
    let left = ((x - side).max(0.0) * width) as u32;
    let top = ((y - over).max(0.0) * height) as u32;
    let right = ((x + w + side).min(1.0) * width) as u32;
    let bottom = ((y + h + over).min(1.0) * height) as u32;
    let mut cut = page.crop_imm(left, top, (right - left).max(1), (bottom - top).max(1));
    if cut.width().max(cut.height()) > MAX_PICTURE_SIDE {
        cut = cut.thumbnail(MAX_PICTURE_SIDE, MAX_PICTURE_SIDE);
    }
    let mut out = Vec::new();
    cut.to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 85))?;
    Ok(out)
}

fn save_picture(media: &Path, picture: &[u8], rect: Rect) -> Result<String> {
    let cut = crop(picture, rect)?;
    let hash: String = ring::digest::digest(&ring::digest::SHA256, &cut).as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    save_media(media, &format!("read-{hash}.jpg"), &cut)?.context("no free picture name")
}

fn sound(media: &Path, settings: &Settings, text: &str, reading: &str) -> String {
    if settings.voicevox.is_none() {
        return String::new();
    }
    speech::clip(settings, media, text, reading)
        .inspect_err(|e| eprintln!("speech: {e:#}"))
        .map(|name| format!("[sound:{name}]"))
        .unwrap_or_default()
}

fn image_field(media: &Path, picture: Option<&[u8]>, rect: Rect) -> String {
    picture
        .and_then(|p| {
            save_picture(media, p, rect)
                .inspect_err(|e| eprintln!("card picture: {e:#}"))
                .ok()
        })
        .map(|name| format!("<img src=\"{name}\">"))
        .unwrap_or_default()
}

fn translation(bubble: &Bubble) -> String {
    bubble
        .explained
        .as_ref()
        .map_or(String::new(), |e| escape(&e.meaning))
}

/// Where a bubble's sentence card comes from: the same words are saved once.
pub fn sentence_source(bubble: &Bubble) -> String {
    format!("read-sentence:{}", bubble.text)
}

/// The card for a whole bubble, with translation and grammar if the page is explained.
pub fn make_sentence(
    media: &Path,
    settings: &Settings,
    picture: Option<&[u8]>,
    bubble: &Bubble,
) -> Result<NewCard> {
    std::fs::create_dir_all(media)?;
    let grammar = bubble.explained.as_ref().map_or(String::new(), |e| {
        e.grammar
            .iter()
            .map(|g| format!("<b>{}</b> {}", escape(&g.pattern), escape(&g.note)))
            .collect::<Vec<_>>()
            .join("<br>")
    });
    let fields: Fields = [
        ("Expression", escaped(&bubble.text)),
        ("SentenceFurigana", sentence(bubble, None, true)),
        ("SentenceAudio", sound(media, settings, &bubble.text, "")),
        ("SentenceTranslation", translation(bubble)),
        ("Grammar", grammar),
        ("Picture", image_field(media, picture, bubble.rect)),
    ]
    .map(|(name, value)| (name.to_owned(), value))
    .into();
    Ok(NewCard {
        deck: DECK.into(),
        source: sentence_source(bubble),
        fields,
        tags: vec!["reader".into(), "reader-sentence".into()],
        suspended: false,
        schedule: Schedule::default(),
    })
}

/// The card for one word of a bubble. Sound and picture are left out if they cannot be made.
pub fn make(
    media: &Path,
    settings: &Settings,
    picture: Option<&[u8]>,
    bubble: &Bubble,
    index: usize,
) -> Result<NewCard> {
    let word = &bubble.words[index];
    let term = word.token.term.as_deref().context("not a word")?;
    let reading = word.token.reading.as_deref().unwrap_or("");
    std::fs::create_dir_all(media)?;
    let furigana = if japanese(term) && japanese(reading) {
        furigana::brackets(term, reading)
    } else {
        escape(term)
    };
    let picture = image_field(media, picture, bubble.rect);
    let gloss = word.token.gloss.as_deref().unwrap_or("");
    let definition = match word.here.as_deref() {
        Some(here) if here != gloss && !gloss.is_empty() => {
            format!("{}<br>{}", escape(here), escape(gloss))
        }
        Some(here) => escape(here),
        None => escape(gloss),
    };
    let fields: Fields = [
        // The front is escaped the way the card API looks words up.
        ("Expression", escaped(term)),
        ("ExpressionFurigana", furigana),
        ("ExpressionAudio", sound(media, settings, term, reading)),
        ("MainDefinition", definition),
        ("Sentence", sentence(bubble, Some(index), false)),
        ("SentenceFurigana", sentence(bubble, Some(index), true)),
        ("SentenceAudio", sound(media, settings, &bubble.text, "")),
        ("SentenceTranslation", translation(bubble)),
        ("Picture", picture),
    ]
    .map(|(name, value)| (name.to_owned(), value))
    .into();
    Ok(NewCard {
        deck: DECK.into(),
        source: format!("read:{term}"),
        fields,
        tags: vec!["reader".into()],
        suspended: false,
        schedule: Schedule::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::Token;

    fn word(text: &str, term: &str, reading: &str) -> Word {
        Word {
            token: Token {
                text: text.into(),
                term: Some(term.into()),
                reading: Some(reading.into()),
                gloss: None,
            },
            boxes: vec![],
            learnable: true,
            here: None,
            ruby: crate::read::words::readings(&Token {
                text: text.into(),
                term: Some(term.into()),
                reading: Some(reading.into()),
                gloss: None,
            }),
        }
    }

    #[test]
    fn the_sentence_marks_the_word_and_is_escaped() {
        let bubble = Bubble {
            rect: [0.0; 4],
            vertical: true,
            text: "<i>食べた[".into(),
            words: vec![
                word("<i>", "<i>", ""),
                word("食べた", "食べる", "たべる"),
                word("[", "[", ""),
            ],
            explained: None,
            corrected: false,
        };
        assert_eq!(
            sentence(&bubble, Some(1), false),
            "&lt;i&gt;<b>食べた</b>&#91;"
        );
        assert_eq!(
            sentence(&bubble, Some(1), true),
            "&lt;i&gt;<b><ruby>食<rt>た</rt></ruby>べた</b>&#91;"
        );
        assert_eq!(ruby(&word("来た", "来る", "くる")), "来た");
    }

    #[test]
    fn only_readable_pictures_are_cut() {
        assert!(crop(b"not a picture", [0.0, 0.0, 1.0, 1.0]).is_err());
        let mut png = Vec::new();
        image::RgbImage::new(40, 60)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let cut = crop(&png, [0.9, 0.9, 0.1, 0.1]).unwrap();
        assert!(cut.starts_with(b"\xff\xd8\xff"));
    }
}
