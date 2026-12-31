//! How much of a Short the user is likely to understand, and the order that follows.
//!
//! The estimate is the share of a video's content words (not particles, numbers, lone kana or
//! words the user ignores) that the user knows. A word is known when it is marked known, has a
//! mature card, or is in the N5 or N4 list of the user's own `jlpt.json`: hondana comes with no
//! level list and the dictionaries it imports carry none, so without that file only what the
//! user has marked or learned counts. Words the dictionary does not have (names, slang, most
//! loanwords) are left out of both sides, which makes an estimate a little kind.
//!
//! The text is the video's Japanese captions when the helper could get them (`start` fetches
//! them in the background and keeps the words, not the text), else its title and channel, which
//! is a weak guide and says so. Captions and titles are strangers' text: they are only cut into
//! words here and never shown.
//!
//! The best video is one understood about four words in five: enough to follow, enough left to
//! learn from. Closeness to that comes first, with very hard ones last and very easy ones after
//! the sweet spot. Videos that cannot be scored come after all that can.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use rusqlite::params;
use serde::Serialize;

use super::helper::{Service, Video};
use super::sources::database;
use crate::dictionary::{self, Token};
use crate::{progress, words};

/// Below this, a video is mostly noise to the user: it goes last.
const TOO_HARD: f64 = 0.5;
/// Fewest content words to say anything: from captions, and from a title and channel.
const MIN_CAPTION_WORDS: u32 = 5;
const MIN_TITLE_WORDS: u32 = 3;
/// A guess from a title is worth less than one from what is said.
const TITLE_DOUBT: f64 = 0.1;
/// Videos whose captions are fetched in one go, and the longest that takes, in all.
pub(super) const PER_BUILD: usize = 15;
const BUDGET: Duration = Duration::from_secs(90);
/// Failures in a row after which fetching stops until the next build.
const GIVE_UP: u32 = 3;
/// Distinct words kept for a video.
const KEPT_WORDS: usize = 300;
/// How long what was found stays: a video with no captions may get them.
const DAYS_WITH: i64 = 90;
const DAYS_WITHOUT: i64 = 7;

/// What the estimate is made from.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub(super) enum Basis {
    /// What is said, from Japanese captions.
    Captions,
    /// Only the title and channel: weak.
    Title,
    /// Nothing to go on, as in a video that is only spoken and has no useful title.
    None,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
pub(super) struct Estimate {
    /// Per cent of the content words that are known, or null when there is no estimate.
    pub(super) percent: Option<u8>,
    pub(super) basis: Basis,
    /// How many content words it was made from.
    pub(super) words: u32,
}

#[derive(Serialize, Clone, Debug)]
pub(super) struct Scored {
    #[serde(flatten)]
    pub(super) video: Video,
    pub(super) known: Estimate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Order {
    /// Nearest to four words in five first.
    Best,
    /// As the sources list them.
    Listed,
}

impl Order {
    pub(super) fn parse(text: Option<&str>) -> Option<Self> {
        match text {
            None | Some("best") => Some(Self::Best),
            Some("listed") => Some(Self::Listed),
            _ => None,
        }
    }
}

/// What the user knows.
#[derive(Default)]
pub(super) struct Known {
    pub(super) known: HashSet<String>,
    /// Words to leave out of the count: marked ignored.
    pub(super) ignored: HashSet<String>,
}

impl Known {
    pub(super) fn load(app: &crate::web::Shared) -> Result<Self> {
        let mut found = Self::default();
        for (word, (_, state, _)) in words::all(&app.store.lock().expect("store lock"))? {
            match state.as_str() {
                "known" => {
                    found.known.insert(word);
                }
                "blacklisted" => {
                    found.ignored.insert(word);
                }
                _ => {}
            }
        }
        found
            .known
            .extend(progress::level_words(&app.data, &["N5", "N4"]));
        Ok(found)
    }
}

/// The words to learn in a text, as their dictionary forms, with how often each came.
pub(super) fn content_words(tokens: &[Token]) -> Vec<(String, u32)> {
    let mut counts: HashMap<&str, u32> = HashMap::new();
    let mut order = Vec::new();
    for token in tokens {
        if let Some(term) = token
            .term
            .as_deref()
            .filter(|t| crate::read::learnable(t) && crate::read::learnable(&token.text))
        {
            let n = counts.entry(term).or_insert(0);
            if *n == 0 {
                order.push(term);
            }
            *n += 1;
        }
    }
    order
        .into_iter()
        .map(|t| (t.to_owned(), counts[t]))
        .collect()
}

/// The estimate from a text's words, or `None` basis when there are too few to say.
pub(super) fn estimate(basis: Basis, found: &[(String, u32)], known: &Known) -> Estimate {
    let (mut sure, mut all) = (0, 0);
    for (word, count) in found {
        if known.ignored.contains(word) {
            continue;
        }
        all += count;
        if known.known.contains(word) {
            sure += count;
        }
    }
    let fewest = match basis {
        Basis::Captions => MIN_CAPTION_WORDS,
        _ => MIN_TITLE_WORDS,
    };
    if all < fewest {
        return Estimate {
            percent: None,
            basis: Basis::None,
            words: all,
        };
    }
    Estimate {
        percent: Some((f64::from(sure) * 100.0 / f64::from(all)).round() as u8),
        basis,
        words: all,
    }
}

/// How far a video is from the best one to watch: smaller is nearer.
pub(super) fn distance(e: &Estimate) -> f64 {
    let Some(percent) = e.percent else {
        return 10.0;
    };
    // Whole per cents, so that equally near ones are exactly equal.
    let mut far = f64::from((i32::from(percent) - 80).abs()) / 100.0;
    if f64::from(percent) / 100.0 < TOO_HARD {
        far += 1.0;
    }
    if e.basis == Basis::Title {
        far += TITLE_DOUBT;
    }
    far
}

/// The least a video may be understood to show up in the best order.
pub(super) const ENOUGH: u8 = 80;

/// The videos in the order asked for. `Best` keeps only the ones understood at least `ENOUGH`
/// per cent, nearest to that first; `Listed` shows everything, as the sources listed it. Equally
/// good ones stay as the sources listed them.
pub(super) fn arrange(mut scored: Vec<Scored>, order: Order) -> Vec<Scored> {
    if order == Order::Best {
        scored.retain(|s| s.known.percent.is_some_and(|p| p >= ENOUGH));
        scored.sort_by(|a, b| distance(&a.known).total_cmp(&distance(&b.known)));
    }
    scored
}

fn cut(data: &Path, text: &str) -> Vec<Token> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| dictionary::segment(data, line).ok())
        .flatten()
        .collect()
}

/// What was learned about a video's captions.
struct Fetched {
    /// `None`: it has no captions.
    words: Option<Vec<(String, u32)>>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn table(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS captions (id TEXT PRIMARY KEY, words TEXT, at INTEGER NOT NULL)",
    )
}

/// What is kept for these videos and still fresh.
fn kept(data: &Path, ids: &[&str]) -> Result<HashMap<String, Fetched>> {
    let db = database(data)?;
    table(&db)?;
    let mut query = db.prepare("SELECT words, at FROM captions WHERE id = ?1")?;
    let mut found = HashMap::new();
    for id in ids {
        let row = query.query_row([id], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        });
        let Ok((words, at)) = row else { continue };
        let words = words.and_then(|w| serde_json::from_str(&w).ok());
        let days = if words.is_some() {
            DAYS_WITH
        } else {
            DAYS_WITHOUT
        };
        if now() - at < days * 86_400 {
            found.insert((*id).to_owned(), Fetched { words });
        }
    }
    Ok(found)
}

/// An hour, for a video the helper could not get captions for (private, removed, blocked):
/// it is tried again later, and does not take a place in every build meanwhile.
const RETRY: i64 = 3600;

fn keep(data: &Path, id: &str, words: Option<&[(String, u32)]>, later: bool) -> Result<()> {
    let db = database(data)?;
    table(&db)?;
    let text = words.map(serde_json::to_string).transpose()?;
    db.execute(
        "INSERT INTO captions (id, words, at) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET words = ?2, at = ?3",
        params![
            id,
            text,
            now()
                - if later {
                    DAYS_WITHOUT * 86_400 - RETRY
                } else {
                    0
                }
        ],
    )?;
    // What nobody asks about any more does not stay.
    db.execute(
        "DELETE FROM captions WHERE at < ?1",
        [now() - DAYS_WITH * 86_400],
    )?;
    Ok(())
}

/// The estimate for one video from what is known about it now: no waiting.
fn score(data: &Path, known: &Known, video: &Video, fetched: Option<&Fetched>) -> Estimate {
    if let Some(words) = fetched.and_then(|f| f.words.as_deref()) {
        let said = estimate(Basis::Captions, words, known);
        if said.percent.is_some() {
            return said;
        }
    }
    let title = format!("{}\n{}", video.title, video.channel);
    estimate(Basis::Title, &content_words(&cut(data, &title)), known)
}

/// All the videos scored from what is known now, and which of them to fetch captions for: the
/// first few in the order listed that nothing is known about.
pub(super) fn scored(
    data: &Path,
    known: &Known,
    videos: Vec<Video>,
) -> Result<(Vec<Scored>, Vec<String>)> {
    let ids: Vec<&str> = videos.iter().map(|v| v.id.as_str()).collect();
    let fetched = kept(data, &ids)?;
    let missing = videos
        .iter()
        .filter(|v| !fetched.contains_key(&v.id))
        .take(PER_BUILD)
        .map(|v| v.id.clone())
        .collect();
    let scored = videos
        .into_iter()
        .map(|video| Scored {
            known: score(data, known, &video, fetched.get(&video.id)),
            video,
        })
        .collect();
    Ok((scored, missing))
}

/// Fetches captions for these videos in the background, one at a time, for at most a minute and
/// a half, and keeps their words. The next feed is better for it. Videos already being fetched
/// are left alone, and a helper that keeps failing is given up on.
pub(super) fn start(service: &Arc<Service>, data: PathBuf, ids: Vec<String>) {
    let ids: Vec<String> = {
        let mut working = service.working.lock().expect("lock");
        ids.into_iter()
            .filter(|id| working.insert(id.clone()))
            .collect()
    };
    if ids.is_empty() {
        return;
    }
    let service = service.clone();
    std::thread::spawn(move || {
        let (begun, mut failed) = (Instant::now(), 0);
        for id in &ids {
            if begun.elapsed() < BUDGET && failed < GIVE_UP {
                match service.captions(id) {
                    Ok(text) => {
                        failed = 0;
                        let words = (!text.trim().is_empty())
                            .then(|| top(content_words(&cut(&data, &text))));
                        if let Err(e) = keep(&data, id, words.as_deref(), false) {
                            eprintln!("shorts captions: {e:#}");
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        eprintln!("shorts captions: {e}");
                        // The helper answered but could not: not the same as not answering.
                        if e.starts_with("the Shorts helper failed") {
                            keep(&data, id, None, true).ok();
                        }
                    }
                }
            }
            service.working.lock().expect("lock").remove(id);
        }
    });
}

/// The most used words, to keep a row small.
fn top(mut words: Vec<(String, u32)>) -> Vec<(String, u32)> {
    words.sort_by_key(|a| std::cmp::Reverse(a.1));
    words.truncate(KEPT_WORDS);
    words
}
