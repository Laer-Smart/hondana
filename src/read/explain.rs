//! What the agent says about a page: run when asked, once at a time, kept in the data folder,
//! and laid over the recognised bubbles. All of it is untrusted text.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result};

use super::ocr::Block;
use super::words::{self, Bubble};
use super::{At, japanese};
use crate::ai::furigana::{self, Chunk, is_kana, is_kanji};
use crate::ai::{self, Explained, Explanation};
use crate::web::Shared;

/// Earlier pages whose summaries go with the question.
const BEFORE: usize = 3;
const SUMMARY_SHOWN: usize = 400;
/// Less alike than this, and the two are not the same bubble.
const SAME: f64 = 0.5;
/// Only this much of a bubble is compared.
const COMPARED: usize = 200;

fn id(at: &At) -> String {
    ai::hash(format!("{}\0{}\0{}", at.m, at.c, at.p).as_bytes())
}

fn folder(data: &Path) -> PathBuf {
    data.join("ai/read")
}

pub fn load(data: &Path, at: &At) -> Option<Explanation> {
    let text = std::fs::read(folder(data).join(format!("{}.json", id(at)))).ok()?;
    serde_json::from_slice(&text).ok()
}

/// What the agent is told besides the picture.
fn notes(data: &Path, at: &At, title: &str) -> String {
    let mut out = String::new();
    if !title.is_empty() {
        out += &format!("Manga title: {title}\n");
    }
    for p in at.p.saturating_sub(BEFORE)..at.p {
        let earlier = At { p, ..at.clone() };
        if let Some(found) = load(data, &earlier) {
            let summary: String = found.summary.chars().take(SUMMARY_SHOWN).collect();
            out += &format!("Earlier, page {}: {}\n", p + 1, summary.replace('\n', " "));
        }
    }
    out
}

/// The run going on in each data folder, and why earlier ones failed.
#[derive(Default)]
struct Jobs {
    running: HashMap<PathBuf, String>,
    failed: HashMap<(PathBuf, String), String>,
}

fn jobs() -> MutexGuard<'static, Jobs> {
    static JOBS: LazyLock<Mutex<Jobs>> = LazyLock::new(Mutex::default);
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Frees the place for the next run, even if this one panics.
struct Running(PathBuf);

impl Drop for Running {
    fn drop(&mut self) {
        jobs().running.remove(&self.0);
    }
}

/// `done`, `working`, `error` with why, or `none`.
pub fn state(data: &Path, at: &At) -> (&'static str, Option<String>) {
    let id = id(at);
    {
        let jobs = jobs();
        if jobs.running.get(data) == Some(&id) {
            return ("working", None);
        }
        if let Some(why) = jobs.failed.get(&(data.to_owned(), id)) {
            return ("error", Some(why.clone()));
        }
    }
    match load(data, at) {
        Some(_) => ("done", None),
        None => ("none", None),
    }
}

fn run(app: &Shared, at: &At, title: &str) -> Result<()> {
    super::recognised(app, at)?.context("the text on this page could not be read")?;
    let (_, picture) = crate::library::picture_of(&app.data, &at.m, &at.c, at.p)
        .map_err(|_| anyhow::anyhow!("cannot get the picture"))?;
    let extension = image::guess_format(&picture)
        .ok()
        .and_then(|f| f.extensions_str().first().copied())
        .unwrap_or("jpg");
    std::fs::create_dir_all(folder(&app.data))?;
    let copy = folder(&app.data).join(format!("{}.{extension}", id(at)));
    ai::write(&copy, &picture)?;
    let settings = super::services(&app.data).1;
    let notes = notes(&app.data, at, title);
    let answer = ai::explain(&app.data, &settings, &copy, &notes);
    let _ = std::fs::remove_file(&copy);
    ai::write(
        &folder(&app.data).join(format!("{}.json", id(at))),
        &serde_json::to_vec(&answer?)?,
    )
}

/// Explain a page in the background: `done` if it already is, `busy` if another page is being
/// explained, else `working`.
pub fn start(app: Shared, at: At, title: String) -> &'static str {
    let id = id(&at);
    {
        let mut jobs = jobs();
        match jobs.running.get(&app.data) {
            Some(running) if *running == id => return "working",
            _ if load(&app.data, &at).is_some() => return "done",
            Some(_) => return "busy",
            None => {}
        }
        jobs.failed.remove(&(app.data.clone(), id.clone()));
        jobs.running.insert(app.data.clone(), id.clone());
    }
    tokio::task::spawn_blocking(move || {
        let held = Running(app.data.clone());
        if let Err(e) = run(&app, &at, &title) {
            eprintln!("explain: {e:#}");
            jobs().failed.insert((app.data.clone(), id), e.to_string());
        }
        drop(held);
    });
    "working"
}

/// Without spaces and punctuation, and with every run of dashes as one long sound.
fn plain(text: &str) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    for c in text.chars() {
        if c.is_whitespace() || "・…。、,.!！?？「」『』\"“”'/".contains(c) {
            continue;
        }
        let c = if "ー―—─━‐−~〜～-".contains(c) {
            'ー'
        } else {
            c
        };
        if !(c == 'ー' && out.last() == Some(&'ー')) {
            out.push(c);
        }
    }
    out
}

/// Twice the longest common subsequence over both lengths: 1 for the same text.
fn alike(a: &[char], b: &[char]) -> f64 {
    let (a, b) = (&a[..a.len().min(COMPARED)], &b[..b.len().min(COMPARED)]);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut row = vec![0usize; b.len() + 1];
    for &x in a {
        let mut corner = 0;
        for (j, &y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y {
                corner + 1
            } else {
                above.max(row[j])
            };
            corner = above;
        }
    }
    2.0 * row[b.len()] as f64 / (a.len() + b.len()) as f64
}

/// For each recognised text, the explained bubble that is most like it. Each is used once.
fn attach(recognised: &[&str], explained: &[Explained]) -> Vec<Option<usize>> {
    let theirs: Vec<Vec<char>> = explained.iter().map(|b| plain(&b.text)).collect();
    let mut pairs = Vec::new();
    for (i, text) in recognised.iter().enumerate() {
        let ours = plain(text);
        for (j, other) in theirs.iter().enumerate() {
            let score = alike(&ours, other);
            if score >= SAME {
                pairs.push((score, i, j));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut out = vec![None; recognised.len()];
    let mut used = vec![false; explained.len()];
    for (_, i, j) in pairs {
        if out[i].is_none() && !used[j] {
            out[i] = Some(j);
            used[j] = true;
        }
    }
    out
}

/// The text to show instead of the recognised one, when the agent read it differently and
/// the two still cover about the same.
fn correction(recognised: &str, read: &str) -> Option<String> {
    let read: String = read.chars().filter(|c| !c.is_whitespace()).collect();
    let (a, b) = (plain(recognised), plain(&read));
    let similar_length = b.len() * 10 >= a.len() * 7 && b.len() * 10 <= a.len() * 14;
    (a != b && similar_length && alike(&a, &b) >= 0.6).then_some(read)
}

/// A reading per kanji run of the whole line, placed on the token that holds the run.
fn line_readings(bubble: &mut Bubble, reading: &str) {
    let chunks = furigana::chunks(&bubble.text, reading);
    let spaceless = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    let mut start = 0;
    for word in &mut bubble.words {
        let end = start + spaceless(&word.token.text);
        let mut own: Vec<Chunk> = Vec::new();
        let (mut at, mut whole, mut read) = (0, true, false);
        for (base, over) in &chunks {
            let after = at + base.chars().count();
            if after > start && at < end {
                if base.chars().any(is_kanji) {
                    whole &= at >= start && after <= end && over.is_some();
                    read = true;
                }
                let part: String = base
                    .chars()
                    .skip(start.saturating_sub(at))
                    .take(end.min(after) - start.max(at))
                    .collect();
                own.push((part, over.clone()));
            }
            at = after;
        }
        if whole && read && word.token.text.chars().all(|c| !c.is_whitespace()) {
            word.ruby = own;
        }
        start = end;
    }
}

/// Let the explanation correct the words: what each means here, and which word a kana
/// spelling stands for.
fn refine(bubble: &mut Bubble, explained: &Explained) {
    for word in &mut bubble.words {
        let Some(term) = word.token.term.clone() else {
            continue;
        };
        let surface = word.token.text.clone();
        let found = explained
            .words
            .iter()
            .find(|w| w.surface == surface)
            .or_else(|| {
                explained
                    .words
                    .iter()
                    .find(|w| w.word == term || w.word == surface)
            });
        let Some(found) = found.filter(|w| !w.meaning.is_empty()) else {
            continue;
        };
        let readable = !found.reading.is_empty() && found.reading.chars().all(is_kana);
        let kana = surface.chars().all(is_kana);
        if kana
            && found.surface == surface
            && found.word != term
            && japanese(&found.word)
            && readable
            && words::learnable(&surface)
        {
            word.token.term = Some(found.word.clone());
            word.token.reading = Some(found.reading.clone());
            word.token.gloss = Some(found.meaning.clone());
            word.learnable = words::learnable(&found.word);
        } else if found.word == term && readable {
            word.token.reading = Some(found.reading.clone());
        }
        word.here = Some(found.meaning.clone());
        word.ruby = words::readings(&word.token);
    }
}

/// The page's bubbles, with the explanation laid over them if there is one. Everything that
/// takes a bubble or token number goes through here, so that the numbers agree.
pub fn bubbles(data: &Path, at: &At, blocks: &[Block]) -> Result<Vec<Bubble>> {
    let explanation = load(data, at).unwrap_or_default();
    let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
    let matched = attach(&texts, &explanation.bubbles);
    blocks
        .iter()
        .zip(matched)
        .map(|(block, found)| {
            let Some(explained) = found.map(|j| &explanation.bubbles[j]) else {
                return words::bubble(data, block);
            };
            let corrected = correction(&block.text, &explained.text);
            let mut bubble = match &corrected {
                Some(text) => words::reread(data, block, text)?,
                None => words::bubble(data, block)?,
            };
            bubble.corrected = corrected.is_some();
            refine(&mut bubble, explained);
            line_readings(&mut bubble, &explained.reading);
            bubble.explained = Some(explained.clone());
            Ok(bubble)
        })
        .collect()
}

pub fn summary(data: &Path, at: &At) -> Option<String> {
    load(data, at).map(|e| e.summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubbles_are_matched_by_likeness() {
        let explained: Vec<Explained> = ["そうだね", "えーっ！？", "全然ちがう話"]
            .into_iter()
            .map(|text| Explained {
                text: text.into(),
                ..Explained::default()
            })
            .collect();
        let found = attach(&["え〜〜っ", "そうだぬ", "ドン"], &explained);
        assert_eq!(found, [Some(1), Some(0), None]);
    }

    #[test]
    fn only_a_real_misreading_is_corrected() {
        assert_eq!(correction("えーっ！", "え――っ"), None);
        assert_eq!(correction("猫が寝て\nいる", "猫が寝ている。"), None);
        assert_eq!(
            correction("描が寝ている", "猫が寝ている"),
            Some("猫が寝ている".into())
        );
        // Half a bubble is not a correction.
        assert_eq!(correction("猫が寝ているのを見た", "猫が寝て"), None);
    }
}
