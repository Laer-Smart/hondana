//! Explained page images, and the cards made from them.
//!
//! Each image is kept under the hash of its bytes, so the same picture is explained once.
//! A lock file per page says whether someone is working on it, and one more lets only one
//! agent run at a time, across the web app and `hondana mcp`.

use std::collections::HashSet;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::agent::{self, Bubble, Explanation, Settings, Word};
use super::{furigana, speech};
use crate::store::{NewCard, Schedule, Store};

pub const DECK: &str = "Paperback";
pub const MAX_IMAGE: usize = 15 * 1024 * 1024;
const MAX_WAITING: usize = 30;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Page {
    pub id: String,
    pub created: i64,
    /// waiting, reading, speech, cards, done, error or stopped
    pub stage: String,
    pub error: Option<String>,
    pub context: String,
    pub make_cards: bool,
    pub cards_done: bool,
    pub added: Vec<String>,
    pub skipped: usize,
    pub failed: Vec<String>,
    pub done: usize,
    pub total: usize,
    pub explanation: Option<Explanation>,
    /// A sound file per bubble, when there is a speech engine.
    pub audio: Vec<Option<String>>,
}

pub fn hash(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, data).as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The kind of picture, going by its first bytes.
pub fn image_type(data: &[u8]) -> Option<(&'static str, &'static str)> {
    if data.starts_with(b"\xff\xd8\xff") {
        Some(("jpg", "image/jpeg"))
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("png", "image/png"))
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

fn folder(data: &Path) -> PathBuf {
    data.join("ai/pages")
}

/// Write a file so that a reader never sees half of it.
pub fn write(path: &Path, content: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let part = path.with_extension(format!(
        "{}-{}.part",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&part, content)?;
    std::fs::rename(&part, path)?;
    Ok(())
}

fn save(data: &Path, page: &Page) -> Result<()> {
    write(
        &folder(data).join(format!("{}.json", page.id)),
        &serde_json::to_vec(page)?,
    )
}

fn read(data: &Path, id: &str) -> Option<Page> {
    if !valid_id(id) {
        return None;
    }
    let text = std::fs::read(folder(data).join(format!("{id}.json"))).ok()?;
    serde_json::from_slice(&text).ok()
}

fn lock_file(path: &Path) -> Result<File> {
    File::options()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))
}

fn finished(page: &Page) -> bool {
    page.stage == "done" || page.stage == "error"
}

/// A page as it stands, or `None` if there is no such page.
pub fn load(data: &Path, id: &str) -> Option<Page> {
    let mut page = read(data, id)?;
    if !finished(&page) {
        let lock = lock_file(&folder(data).join(format!("{id}.lock"))).ok()?;
        if lock.try_lock().is_ok() {
            // Nobody holds it, so whoever was working on it is gone. It may also just have finished.
            page = read(data, id)?;
            if !finished(&page) {
                page.stage = "stopped".into();
            }
        }
    }
    Some(page)
}

/// Every page, oldest first.
pub fn list(data: &Path) -> Vec<Page> {
    let Ok(entries) = std::fs::read_dir(folder(data)) else {
        return Vec::new();
    };
    let mut pages: Vec<Page> = entries
        .filter_map(|e| {
            let name = e.ok()?.file_name();
            load(data, name.to_str()?.strip_suffix(".json")?)
        })
        .collect();
    pages.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
    pages
}

pub fn image(data: &Path, id: &str) -> Option<(PathBuf, &'static str)> {
    if !valid_id(id) {
        return None;
    }
    [
        ("jpg", "image/jpeg"),
        ("png", "image/png"),
        ("webp", "image/webp"),
    ]
    .into_iter()
    .map(|(ext, kind)| (folder(data).join(format!("{id}.{ext}")), kind))
    .find(|(path, _)| path.is_file())
}

/// Keep a picture. Returns its id, the same for the same bytes.
pub fn add(data: &Path, picture: &[u8]) -> Result<String> {
    if picture.len() > MAX_IMAGE {
        bail!("the picture is too large");
    }
    let Some((extension, _)) = image_type(picture) else {
        bail!("not a JPEG, PNG or WebP picture");
    };
    std::fs::create_dir_all(folder(data))?;
    let id = hash(picture);
    let path = folder(data).join(format!("{id}.{extension}"));
    if !path.exists() {
        write(&path, picture)?;
    }
    if read(data, &id).is_none() {
        let page = Page {
            id: id.clone(),
            created: Utc::now().timestamp_millis(),
            stage: "waiting".into(),
            ..Page::default()
        };
        save(data, &page)?;
    }
    Ok(id)
}

#[derive(Clone, Default)]
pub struct Options {
    pub make_cards: bool,
    /// Notes for the agent, such as the title of the book.
    pub context: String,
}

fn cancellable_lock(file: &File, cancel: &AtomicBool) -> Result<()> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(e)) => return Err(e.into()),
            Err(TryLockError::WouldBlock) if cancel.load(Ordering::Relaxed) => bail!("cancelled"),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Explain a stored page and, if asked, make its cards. Blocks until done. What is already
/// there is not done again.
pub fn process(
    data: &Path,
    settings: &Settings,
    id: &str,
    options: &Options,
    cancel: &AtomicBool,
) -> Result<Page> {
    if read(data, id).is_none() {
        bail!("no such page");
    }
    let lock = lock_file(&folder(data).join(format!("{id}.lock")))?;
    cancellable_lock(&lock, cancel)?;
    work(data, settings, id, options, cancel)
}

/// The same, for a caller that already holds the page's lock.
fn work(
    data: &Path,
    settings: &Settings,
    id: &str,
    options: &Options,
    cancel: &AtomicBool,
) -> Result<Page> {
    let mut page = read(data, id).context("no such page")?;
    page.make_cards |= options.make_cards;
    if !options.context.is_empty() {
        page.context.clone_from(&options.context);
    }
    page.error = None;
    let result = steps(data, settings, &mut page, cancel);
    match &result {
        Ok(()) => page.stage = "done".into(),
        Err(e) => {
            eprintln!("page {id}: {e:#}");
            page.stage = "error".into();
            page.error = Some(e.to_string());
        }
    }
    save(data, &page)?;
    result.map(|()| page)
}

fn steps(data: &Path, settings: &Settings, page: &mut Page, cancel: &AtomicBool) -> Result<()> {
    if page.explanation.is_none() {
        page.stage = "waiting".into();
        save(data, page)?;
        let one_at_a_time = lock_file(&data.join("ai/agent.lock"))?;
        cancellable_lock(&one_at_a_time, cancel)?;
        page.stage = "reading".into();
        save(data, page)?;
        let (path, _) = image(data, &page.id).context("the picture is gone")?;
        page.explanation = Some(agent::run(settings, &path, &page.context, cancel)?);
        save(data, page)?;
    }
    let explanation = page.explanation.clone().unwrap_or_default();
    let media = data.join("media");
    std::fs::create_dir_all(&media)?;
    if settings.voicevox.is_some() && page.audio.iter().all(Option::is_none) {
        page.stage = "speech".into();
        save(data, page)?;
        // A page without sound beats no page, so speech failures are only logged.
        page.audio = explanation
            .bubbles
            .iter()
            .map(|b| {
                speech::clip(settings, &media, &b.text, "")
                    .inspect_err(|e| eprintln!("speech: {e:#}"))
                    .ok()
            })
            .collect();
    }
    if page.make_cards && !page.cards_done {
        page.stage = "cards".into();
        make_cards(data, settings, page, &explanation)?;
        page.cards_done = page.failed.is_empty();
    }
    Ok(())
}

/// Start working on a page in the background, unless someone already is.
pub fn start(data: &Path, settings: Settings, id: &str, options: Options) -> Result<()> {
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    if read(data, id).is_none() {
        bail!("no such page");
    }
    let lock = lock_file(&folder(data).join(format!("{id}.lock")))?;
    // `load` holds the lock for an instant while it looks, so one refusal means little.
    let free = (0..10).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
        lock.try_lock().is_ok()
    });
    if !free {
        return Ok(());
    }
    // Read again: it may have been finished while we were not holding it.
    let mut page = read(data, id).context("no such page")?;
    let wanted = page.stage != "done" || (options.make_cards && !page.cards_done);
    if !wanted {
        return Ok(());
    }
    if WAITING.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING {
        WAITING.fetch_sub(1, Ordering::SeqCst);
        bail!("too many pages are waiting");
    }
    page.stage = "waiting".into();
    page.error = None;
    page.make_cards |= options.make_cards;
    save(data, &page)?;
    let (data, id) = (data.to_owned(), id.to_owned());
    std::thread::spawn(move || {
        let _held = lock;
        // The failure is logged and written into the page.
        let _ = work(&data, &settings, &id, &options, &AtomicBool::new(false));
        WAITING.fetch_sub(1, Ordering::SeqCst);
    });
    Ok(())
}

/// The agent's words become card fronts without anyone looking first, so only Japanese with
/// kanji and a kana reading gets through.
fn card_word(w: &Word) -> Option<(String, String)> {
    let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let (word, reading) = (squash(&w.word), squash(&w.reading));
    let japanese = |c: char| {
        furigana::is_kana(c)
            || furigana::is_kanji(c)
            || c.is_ascii_digit()
            || matches!(c, '０'..='９')
    };
    (word.chars().any(furigana::is_kanji)
        && word.chars().all(japanese)
        && reading.chars().all(furigana::is_kana))
    .then_some((word, reading))
}

fn escape(s: &str) -> String {
    // Square brackets would be taken for furigana or sound markers.
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('[', "&#91;")
        .replace(']', "&#93;")
}

/// The bubble's text with the word in bold, and optionally readings over the kanji.
fn sentence(bubble: &Bubble, surface: &str, ruby: bool) -> String {
    let surface: String = surface.chars().filter(|c| !c.is_whitespace()).collect();
    let chunks = furigana::chunks(&bubble.text, if ruby { &bubble.reading } else { "" });
    let plain: String = chunks.iter().map(|c| c.0.as_str()).collect();
    let bold = match plain.find(&surface) {
        Some(at) if !surface.is_empty() => at..at + surface.len(),
        _ => 0..0,
    };
    let mut out = String::new();
    let mut at = 0;
    for (base, reading) in chunks {
        let mut marked = String::new();
        let mut inside = false;
        for c in base.chars() {
            if bold.contains(&at) != inside {
                inside = !inside;
                marked += if inside { "<b>" } else { "</b>" };
            }
            marked += &escape(&c.to_string());
            at += c.len_utf8();
        }
        if inside {
            marked += "</b>";
        }
        match reading {
            Some(reading) => out += &format!("<ruby>{marked}<rt>{}</rt></ruby>", escape(&reading)),
            None => out += &marked,
        }
    }
    out
}

fn known_words(store: &Store) -> Result<HashSet<String>> {
    let mut query = store.db().prepare(
        "SELECT json_extract(j.value, '$[1]') FROM cards, json_each(cards.fields) j
         WHERE j.key = 0 OR json_extract(j.value, '$[0]') = 'Expression'",
    )?;
    let words = query
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(words)
}

fn make_cards(
    data: &Path,
    settings: &Settings,
    page: &mut Page,
    explanation: &Explanation,
) -> Result<()> {
    let store = Store::open(data)?;
    let media = data.join("media");
    let mut known = known_words(&store)?;
    let (picture, _) = image(data, &page.id).context("the picture is gone")?;
    let picture_name = format!(
        "paperback-{}.{}",
        page.id,
        picture
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg")
    );
    std::fs::copy(&picture, media.join(&picture_name))?;

    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for bubble in &explanation.bubbles {
        for w in &bubble.words {
            if let Some((word, reading)) = card_word(w)
                && seen.insert(word.clone())
            {
                found.push((word, reading, w, bubble));
            }
        }
    }
    page.total = found.len();
    (page.done, page.skipped, page.failed) = (0, 0, Vec::new());
    save(data, page)?;

    for (word, reading, w, bubble) in found {
        if known.contains(&word) {
            // A word added by an earlier try at this page is still one of its new words.
            if !page.added.contains(&word) {
                page.skipped += 1;
            }
        } else {
            let sound = |text: &str, reading: &str| {
                speech::clip(settings, &media, text, reading)
                    .map(|name| format!("[sound:{name}]"))
                    .unwrap_or_default()
            };
            let surface = if w.surface.is_empty() {
                &word
            } else {
                &w.surface
            };
            let fields = [
                ("Expression", word.clone()),
                ("ExpressionFurigana", furigana::brackets(&word, &reading)),
                ("ExpressionAudio", sound(&word, &reading)),
                ("MainDefinition", escape(&w.meaning)),
                ("Sentence", sentence(bubble, surface, false)),
                ("SentenceFurigana", sentence(bubble, surface, true)),
                ("SentenceAudio", sound(&bubble.text, "")),
                ("SentenceTranslation", escape(&bubble.meaning)),
                ("Picture", format!("<img src=\"{picture_name}\">")),
            ];
            let card = NewCard {
                deck: DECK.into(),
                source: format!("paperback:{word}:{reading}"),
                fields: fields.map(|(n, v)| (n.to_owned(), v)).into(),
                tags: vec!["paperback".into()],
                suspended: false,
                schedule: Schedule::default(),
            };
            match store.upsert(&card) {
                Ok(()) => {
                    known.insert(word.clone());
                    page.added.push(word);
                }
                Err(e) => {
                    eprintln!("card {word}: {e:#}");
                    page.failed.push(word);
                }
            }
        }
        page.done += 1;
        save(data, page)?;
    }
    Ok(())
}
