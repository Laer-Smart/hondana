//! How much of a Short the user is likely to understand, and the order that follows.
//!
//! The estimate is the share of a video's content words (not particles, numbers, lone kana or
//! words the user ignores) that the user knows. A word is known when it is marked known, has a
//! mature card, or is in the N5 or N4 list of the user's own `jlpt.json`: hondana comes with no
//! level list and the dictionaries it imports carry none, so without that file only what the
//! user has marked or learned counts. Words the dictionary does not have (names, slang, most
//! loanwords) are left out of both sides, which makes an estimate a little kind.
//!
//! The dictionary cuts some grammar into one word (と言う, ではない, 今日は, 貰う, 子供たち), so a
//! word is also understood when it falls into known parts, a known word with a particle, お or
//! ご, or a plural ending; when it is a known word in another spelling (貰う for もらう); or when
//! it is a set phrase, a counter or an honorific, which are left out of the count like particles.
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
use std::path::Path;

use anyhow::Result;
use rusqlite::params;
use serde::Serialize;

use super::helper::Video;
use super::sources::database;
use crate::ai::furigana::is_kanji;
use crate::dictionary::{self, Token};
use crate::{progress, words};

/// Below this, a video is mostly noise to the user: it goes last.
const TOO_HARD: f64 = 0.5;
/// Fewest content words to say anything: from captions, and from a title and channel.
const MIN_CAPTION_WORDS: u32 = 5;
const MIN_TITLE_WORDS: u32 = 3;
/// A guess from a title is worth less than one from what is said.
const TITLE_DOUBT: f64 = 0.1;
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
    /// The readings of the level words, to tell a known word in another spelling.
    pub(super) sounds: HashSet<String>,
    /// The level words written in kana alone.
    pub(super) plain: HashSet<String>,
    /// The kanji of each level word with its reading, as `kanji/reading`.
    pub(super) shapes: HashSet<String>,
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
        for (word, reading) in progress::level_entries(&app.data, &["N5", "N4"]) {
            found.learn(word, reading);
        }
        Ok(found)
    }

    /// A word that is known, with its reading.
    pub(super) fn learn(&mut self, word: String, reading: String) {
        if word == reading {
            self.plain.insert(word.clone());
        }
        if has_kanji(&word) {
            self.shapes.insert(shape(&word, &reading));
        }
        self.sounds.insert(reading);
        self.known.insert(word);
    }
}

fn has_kanji(word: &str) -> bool {
    word.chars().any(is_kanji)
}

/// A word's kanji and its reading: the same for 終わる and 終る.
fn shape(word: &str, reading: &str) -> String {
    let kanji: String = word.chars().filter(|&c| is_kanji(c)).collect();
    format!("{kanji}/{reading}")
}

/// Set phrases, honorifics and grammar the dictionary has as words. Like particles, they are
/// neither known nor unknown.
const GRAMMAR: &[&str] = &[
    "ではない",
    "ですが",
    "ですから",
    "でしょうか",
    "のですか",
    "んですよ",
    "なんです",
    "について",
    "によって",
    "として",
    "とする",
    "となる",
    "である",
    "かと",
    "かも知れません",
    "もん",
    "んで",
    "なんだ",
    "ですね",
    "そうです",
    "そうか",
    "だから",
    "それで",
    "それから",
    "では",
    "しかも",
    "そして",
    "しかし",
    "だが",
    "だって",
    "じゃあ",
    "ねえ",
    "なあ",
    "いや",
    "えっ",
    "あー",
    "うーん",
    "あら",
    "おい",
    "まあ",
    "やっぱ",
    "ばっか",
    "って",
    "っていう",
    "される",
    "すれば",
    "にも",
    "のこと",
    "したい",
    "しない",
    "しなかった",
    "しました",
    "します",
    "しよう",
    "できない",
    "さん",
    "ちゃん",
    "くん",
    "君",
    "様",
    "午前",
    "午後",
    "正午",
    "午前中",
    "午後中",
    "週間",
    "いらっしゃいませ",
    "すみません",
    "すいません",
    "済みません",
    "ありがとう",
    "ありがとうございます",
    "ありがとうございました",
    "有難う",
    "有難うございます",
    "有難うございました",
    "お願いします",
    "お願い",
    "おはよう",
    "こんにちは",
    "こんばんは",
    "さようなら",
    "お帰り",
    "頂きます",
    "いただきます",
    "ごちそうさま",
    "ごめん",
    "ごめんなさい",
];
/// Particles that join words into one dictionary entry.
const PARTICLES: &str = "はをがにもでとへやか";
/// Words and ends that go with a word without being one: this and that, plural, honorific.
const GLUE: &[&str] = &["こと", "事", "そう"];
const ENDINGS: &[&str] = &["たち", "達", "さん", "ちゃん", "くん", "様", "中"];
const COUNTERS: &str = "年月日時分秒回個台号件人歳本枚週間円階匹杯冊度番目倍代敗勝";

/// How a word counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
    Known,
    Unknown,
    /// Grammar, a counter or a name tag: counted neither way.
    Left,
}

/// Whether a word is a number with a counter: 3匹, 二十歳, 一敗, or when `alone`, a counter: 回.
fn counted(word: &str, alone: bool) -> bool {
    let number = |c: char| c.is_numeric() || "〇一二三四五六七八九十百千万億兆".contains(c);
    let part = |c: char| number(c) || COUNTERS.contains(c) || c == '中';
    let mut chars = word.chars();
    let single =
        alone && chars.next().is_some_and(|c| COUNTERS.contains(c)) && chars.next().is_none();
    (single || word.chars().any(number)) && word.chars().all(part)
}

impl Known {
    /// Whether the word is known as it is, or as a known word in another spelling.
    fn spelled(&self, word: &str, sounds: &HashMap<String, Vec<String>>) -> bool {
        if self.known.contains(word) {
            return true;
        }
        if !has_kanji(word) {
            return word.chars().count() >= 2 && self.sounds.contains(word);
        }
        // A lone kanji or a kanji compound with no kana is too often another word that sounds
        // the same.
        if word.chars().all(is_kanji) {
            return false;
        }
        sounds.get(word).is_some_and(|readings| {
            readings
                .iter()
                .any(|r| self.plain.contains(r) || self.shapes.contains(&shape(word, r)))
        })
    }

    fn understand(&self, word: &str, sounds: &HashMap<String, Vec<String>>, depth: u8) -> Verdict {
        if self.spelled(word, sounds) {
            return Verdict::Known;
        }
        if GRAMMAR.contains(&word) || counted(word, depth == 0) {
            return Verdict::Left;
        }
        let chars: Vec<char> = word.chars().collect();
        if depth >= 3 || chars.len() < 2 {
            return Verdict::Unknown;
        }
        let part = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
        let simple = |v: Verdict| v != Verdict::Unknown;
        // A known word with a particle (今日は), a plural or honorific, or お and ご in front.
        let last = chars[chars.len() - 1];
        if PARTICLES.contains(last) {
            let v = self.understand(&part(0, chars.len() - 1), sounds, depth + 1);
            if simple(v) {
                return v;
            }
        }
        for ending in ENDINGS {
            if let Some(front) = word.strip_suffix(ending).filter(|f| !f.is_empty()) {
                let v = self.understand(front, sounds, depth + 1);
                if simple(v) {
                    return v;
                }
            }
        }
        if matches!(chars[0], 'お' | 'ご') {
            let v = self.understand(&part(1, chars.len()), sounds, depth + 1);
            if v == Verdict::Known {
                return v;
            }
        }
        // Parts that are each known or grammar (と言う, ことが出来る).
        for at in 1..chars.len() {
            let (front, back) = (part(0, at), part(at, chars.len()));
            let glue = |s: &str| PARTICLES.contains(s) || GLUE.contains(&s);
            let front = if glue(&front) {
                Verdict::Left
            } else {
                self.understand(&front, sounds, depth + 1)
            };
            if front == Verdict::Unknown {
                continue;
            }
            let back = self.understand(&back, sounds, depth + 1);
            if back == Verdict::Unknown {
                continue;
            }
            return if front == Verdict::Known || back == Verdict::Known {
                Verdict::Known
            } else {
                Verdict::Left
            };
        }
        Verdict::Unknown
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
#[cfg(test)]
pub(super) fn estimate(basis: Basis, found: &[(String, u32)], known: &Known) -> Estimate {
    estimate_with(basis, found, known, &HashMap::new())
}

/// The same, knowing how the dictionary reads the words that need it.
pub(super) fn estimate_with(
    basis: Basis,
    found: &[(String, u32)],
    known: &Known,
    sounds: &HashMap<String, Vec<String>>,
) -> Estimate {
    let (mut sure, mut all) = (0, 0);
    for (word, count) in found {
        if known.ignored.contains(word) {
            continue;
        }
        match known.understand(word, sounds, 0) {
            Verdict::Left => continue,
            Verdict::Known => sure += count,
            Verdict::Unknown => {}
        }
        all += count;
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
/// it is tried again later, and does not take a place in the queue meanwhile.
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
fn score(
    data: &Path,
    known: &Known,
    sounds: &HashMap<String, Vec<String>>,
    video: &Video,
    fetched: Option<&Fetched>,
) -> Estimate {
    if let Some(words) = fetched.and_then(|f| f.words.as_deref()) {
        let said = estimate_with(Basis::Captions, words, known, sounds);
        if said.percent.is_some() {
            return said;
        }
    }
    // A title does not change: its words are worked out once.
    type Words = Vec<(String, u32)>;
    static TITLES: std::sync::Mutex<Option<HashMap<String, Words>>> = std::sync::Mutex::new(None);
    let key = format!(
        "{}\n{}\n{}\n{}",
        data.display(),
        video.id,
        video.title,
        video.channel
    );
    let cached = TITLES
        .lock()
        .expect("lock")
        .get_or_insert_with(HashMap::new)
        .get(&key)
        .cloned();
    let words = cached.unwrap_or_else(|| {
        let title = format!("{}\n{}", video.title, video.channel);
        let words = content_words(&cut(data, &title));
        let mut memo = TITLES.lock().expect("lock");
        let memo = memo.get_or_insert_with(HashMap::new);
        if memo.len() > 5000 {
            memo.clear();
        }
        memo.insert(key, words.clone());
        words
    });
    estimate_with(Basis::Title, &words, known, sounds)
}

/// How the dictionary reads the words that are not known as they stand and have kanji with
/// kana, to see whether they are a known word in another spelling.
fn sounds(
    data: &Path,
    known: &Known,
    fetched: &HashMap<String, Fetched>,
) -> HashMap<String, Vec<String>> {
    let mut wanted: HashSet<&str> = HashSet::new();
    for word in fetched
        .values()
        .filter_map(|f| f.words.as_deref())
        .flatten()
    {
        let word = word.0.as_str();
        if has_kanji(word) && !word.chars().all(is_kanji) && !known.known.contains(word) {
            wanted.insert(word);
        }
    }
    // The dictionary does not change while hondana runs: a word is looked up once.
    static READ: std::sync::Mutex<Option<HashMap<String, Vec<String>>>> =
        std::sync::Mutex::new(None);
    let mut memo = READ.lock().expect("lock");
    let memo = memo.get_or_insert_with(HashMap::new);
    let fresh: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|w| !memo.contains_key(&format!("{}\n{w}", data.display())))
        .collect();
    if !fresh.is_empty() {
        let found = dictionary::readings(data, &fresh);
        for word in fresh {
            memo.insert(
                word.to_owned(),
                found.get(word).cloned().unwrap_or_default(),
            );
        }
    }
    wanted
        .into_iter()
        .filter_map(|w| {
            memo.get(w)
                .filter(|r| !r.is_empty())
                .map(|r| (w.to_owned(), r.clone()))
        })
        .collect()
}

/// All the videos scored from what is known now, and the ids of those nothing is known about
/// yet: their captions are still to be fetched (see `scoring`).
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
        .map(|v| v.id.clone())
        .collect();
    let sounds = sounds(data, known, &fetched);
    let scored = videos
        .into_iter()
        .map(|video| Scored {
            known: score(data, known, &sounds, &video, fetched.get(&video.id)),
            video,
        })
        .collect();
    Ok((scored, missing))
}

/// Keeps what a video's captions say: its words, or that it has none.
pub(super) fn store_captions(data: &Path, id: &str, text: &str) -> Result<()> {
    let words = (!text.trim().is_empty()).then(|| top(content_words(&cut(data, text))));
    keep(data, id, words.as_deref(), false)
}

/// Keeps that the helper could not get a video's captions: it is tried again in an hour.
pub(super) fn store_failed(data: &Path, id: &str) -> Result<()> {
    keep(data, id, None, true)
}

/// For each of these videos with captions looked at: its percent from them (null when there
/// were none or too few words). Videos not looked at are absent.
pub(super) fn from_captions(
    data: &Path,
    known: &Known,
    videos: &[Video],
) -> Result<HashMap<String, Option<u8>>> {
    let ids: Vec<&str> = videos.iter().map(|v| v.id.as_str()).collect();
    let fetched = kept(data, &ids)?;
    let sounds = sounds(data, known, &fetched);
    Ok(fetched
        .into_iter()
        .map(|(id, f)| {
            let percent = f
                .words
                .as_deref()
                .and_then(|w| estimate_with(Basis::Captions, w, known, &sounds).percent);
            (id, percent)
        })
        .collect())
}

/// The most used words, to keep a row small.
fn top(mut words: Vec<(String, u32)>) -> Vec<(String, u32)> {
    words.sort_by_key(|a| std::cmp::Reverse(a.1));
    words.truncate(KEPT_WORDS);
    words
}
