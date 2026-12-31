//! The Shorts helper (`deploy/shorts-helper.py`, run by `deploy/shorts.sh`) lists videos with
//! yt-dlp. Everything it answers comes from YouTube, so it is strangers' text: titles are made
//! one short line and only well-formed video ids are kept. What this machine does with them is
//! show the title as text and put the id in an embed address, nothing else.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ureq::Agent;

use super::sources::{Kind, Source};

/// A Short runs three minutes at most, with a little room. Longer videos are shown wide.
const SHORT_SECONDS: f64 = 181.0;
/// The longest video the feed takes: it is for quick watching, not films or live streams.
const MAX_SECONDS: f64 = 20.0 * 60.0;
const MAX_ANSWER: u64 = 2 * 1024 * 1024;
/// The longest a request for captions waits, and the most of them that is kept.
const CAPTIONS_WAIT: u64 = 40;
pub(super) const MAX_CAPTION_CHARS: usize = 4000;
pub(super) const PER_SOURCE: usize = 40;
/// Most videos in the feed: every source's list, whole.
const FEED: usize = PER_SOURCE * super::sources::MOST;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(super) struct Video {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) channel: String,
    pub(super) duration: Option<u32>,
    /// Not a Short: it is shown as a wide picture.
    pub(super) wide: bool,
}

/// What the helper says about one video.
#[derive(Debug, Default)]
pub(super) struct Candidate {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) channel: String,
    pub(super) duration: Option<f64>,
    pub(super) language: Option<String>,
    pub(super) url: Option<String>,
}

/// An id YouTube could have made: 11 letters, digits, `-` and `_`. Anything else never gets
/// near an address.
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn japanese(c: char) -> bool {
    matches!(c,
        '\u{3041}'..='\u{309F}'  // hiragana
        | '\u{30A0}'..='\u{30FF}' // katakana
        | '\u{31F0}'..='\u{31FF}' // small katakana
        | '\u{FF66}'..='\u{FF9F}' // half-width katakana
        | '\u{3400}'..='\u{4DBF}' // kanji, extension A
        | '\u{4E00}'..='\u{9FFF}' // kanji
    )
}

pub(super) fn has_japanese(text: &str) -> bool {
    text.chars().any(japanese)
}

fn is_japanese_language(language: &str) -> bool {
    let language = language.to_ascii_lowercase();
    language == "ja" || language.starts_with("ja-") || language.starts_with("ja_")
}

/// Whether a video belongs in the feed: Japanese (the language it says, or Japanese letters in
/// the title or channel) and not endless (up to twenty minutes, or listed as a Short).
pub(super) fn keep(c: &Candidate) -> bool {
    clean(c) && wanted(c)
}

/// Titles that give a video away as not for this: mostly Latin letters (an English or
/// bilingual lesson), or words for English, subtitles, or machine-made voices.
fn clean(c: &Candidate) -> bool {
    clean_text(&c.title, &c.channel)
}

/// Three English words in a row, as in a translated title.
fn has_english_phrase(title: &str) -> bool {
    let (mut words, mut in_word) = (0, false);
    for ch in title.chars() {
        if ch.is_ascii_alphabetic() {
            if !in_word {
                words += 1;
                in_word = true;
            }
            if words >= 3 {
                return true;
            }
        } else if ch == ' ' {
            in_word = false;
        } else {
            (words, in_word) = (0, false);
        }
    }
    false
}

pub(super) fn clean_text(title: &str, channel: &str) -> bool {
    if has_english_phrase(title) {
        return false;
    }
    let text = format!("{title} {channel}");
    // The share is the title's: a channel's name is often written in Latin letters.
    let (latin, letters) = title.chars().fold((0u32, 0u32), |(l, a), ch| {
        (
            l + u32::from(ch.is_ascii_alphabetic()),
            a + u32::from(ch.is_alphabetic()),
        )
    });
    if letters > 0 && f64::from(latin) / f64::from(letters) > 0.5 {
        return false;
    }
    let lower = text.to_lowercase();
    const WORDS: [&str; 10] = [
        "english",
        "英語",
        "英会話",
        "bilingual",
        "subtitle",
        "字幕",
        "生成",
        "ずんだもん",
        "voicevox",
        "ai voice",
    ];
    if WORDS.iter().any(|w| lower.contains(w)) {
        return false;
    }
    // "AI" as a word of its own: not the letters inside other words.
    !lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|w| w == "ai")
}

fn wanted(c: &Candidate) -> bool {
    let japanese = c.language.as_deref().is_some_and(is_japanese_language)
        || has_japanese(&c.title)
        || has_japanese(&c.channel);
    let short = c.duration.is_some_and(|d| d > 0.0 && d <= MAX_SECONDS)
        || c.url.as_deref().is_some_and(|u| u.contains("/shorts/"));
    valid_id(&c.id) && japanese && short
}

/// Text from outside, made fit to show: one line, not endless.
fn line(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(super) fn candidate(v: &Value) -> Option<Candidate> {
    Some(Candidate {
        id: v["id"].as_str().filter(|id| valid_id(id))?.to_owned(),
        title: line(&v["title"]),
        channel: line(&v["channel"]),
        duration: v["duration"].as_f64(),
        language: v["language"].as_str().map(|l| l.chars().take(20).collect()),
        url: v["url"].as_str().map(|u| u.chars().take(300).collect()),
    })
}

fn video(c: Candidate) -> Video {
    let wide = !c.url.as_deref().is_some_and(|u| u.contains("/shorts/"))
        && c.duration.is_some_and(|d| d > SHORT_SECONDS);
    Video {
        wide,
        title: if c.title.is_empty() {
            "(no title)".into()
        } else {
            c.title
        },
        id: c.id,
        channel: c.channel,
        duration: c
            .duration
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| d.round() as u32),
    }
}

pub(super) struct Helper {
    base: String,
    agent: Agent,
}

impl Helper {
    /// Takes `http://host:port`.
    fn new(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let host = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))?;
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(70)))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build();
        (!host.is_empty()).then(|| Self {
            base: url.to_owned(),
            agent: config.into(),
        })
    }

    fn ask(&self, path: &str, name: &str, value: &str) -> Result<Vec<Value>, String> {
        let body = self.get(path, name, value, None, MAX_ANSWER)?;
        body["videos"]
            .as_array()
            .cloned()
            .ok_or_else(|| "the Shorts helper sent an answer that is not understood".to_owned())
    }

    /// The captions of one video as plain text, or "" when it has none. Strangers' words: made
    /// one capped text without control characters, and only ever cut into words.
    fn captions(&self, id: &str) -> Result<String, String> {
        if !valid_id(id) {
            return Err("not a video id".into());
        }
        let body = self.get(
            "/captions",
            "id",
            id,
            Some(Duration::from_secs(CAPTIONS_WAIT)),
            64 * 1024,
        )?;
        let text = body["text"]
            .as_str()
            .ok_or("the Shorts helper sent an answer that is not understood")?;
        Ok(text
            .chars()
            .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
            .take(MAX_CAPTION_CHARS)
            .collect())
    }

    fn get(
        &self,
        path: &str,
        name: &str,
        value: &str,
        wait: Option<Duration>,
        most: u64,
    ) -> Result<Value, String> {
        let mut request = self
            .agent
            .get(format!("{}{path}", self.base))
            .query(name, value);
        if let Some(wait) = wait {
            request = request.config().timeout_global(Some(wait)).build();
        }
        let mut response = request.call().map_err(|e| {
            eprintln!("shorts helper: {e}");
            "the Shorts helper did not answer".to_owned()
        })?;
        let status = response.status();
        let body: Value = response
            .body_mut()
            .with_config()
            .limit(most)
            .read_json()
            .map_err(|_| "the Shorts helper sent an answer that is not understood".to_owned())?;
        if !status.is_success() {
            let said: String = body["error"]
                .as_str()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect();
            return Err(format!("the Shorts helper failed: {said}"));
        }
        Ok(body)
    }
}

/// What was listed for a source, when, and what went wrong the last time it was tried.
#[derive(Clone, Default)]
pub(super) struct Entry {
    /// Unix seconds of the last good listing, 0 when there is none.
    pub(super) at: i64,
    pub(super) videos: Vec<Video>,
    /// Unix seconds of the last failure, and what it was.
    pub(super) failed_at: i64,
    pub(super) error: Option<String>,
}

pub(super) type Listed = HashMap<(Kind, String), Entry>;

/// The helper, what it listed (kept in memory and in `shorts.db`), and the background work.
pub(crate) struct Service {
    helper: Option<Helper>,
    pub(super) lists: Mutex<Listed>,
    /// Videos whose captions are being fetched now.
    pub(super) working: Mutex<HashSet<String>>,
    pub(super) sched: super::scoring::Sched,
}

fn table(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS listings (kind TEXT NOT NULL, value TEXT NOT NULL,
         at INTEGER NOT NULL, videos TEXT NOT NULL, PRIMARY KEY (kind, value))",
    )
}

impl Service {
    pub(super) fn new(address: Option<&str>) -> Self {
        Self::with(address, super::scoring::Timing::default())
    }

    pub(super) fn with(address: Option<&str>, timing: super::scoring::Timing) -> Self {
        Self {
            helper: address.and_then(Helper::new),
            lists: Mutex::default(),
            working: Mutex::default(),
            sched: super::scoring::Sched::new(timing),
        }
    }

    /// The captions of a video as plain text, "" when it has none.
    pub(super) fn captions(&self, id: &str) -> Result<String, String> {
        self.helper
            .as_ref()
            .ok_or("the Shorts helper is not set up")?
            .captions(id)
    }

    pub(super) fn is_set(&self) -> bool {
        self.helper.is_some()
    }

    /// Asks the helper for one source's videos: the network, slow. Keeps the answer.
    pub(super) fn refresh(&self, data: &Path, source: &Source) -> Result<bool, String> {
        let key = (source.kind, source.value.clone());
        let found = self.ask_list(source);
        let mut lists = self.lists.lock().expect("lock");
        let entry = lists.entry(key).or_default();
        match found {
            Ok(videos) => {
                let changed = entry.videos != videos;
                entry.at = chrono::Utc::now().timestamp();
                entry.failed_at = 0;
                entry.error = None;
                entry.videos = videos;
                if let Err(e) = save(data, source, entry) {
                    eprintln!("shorts listings: {e:#}");
                }
                Ok(changed)
            }
            Err(e) => {
                entry.failed_at = chrono::Utc::now().timestamp();
                entry.error = Some(e.clone());
                Err(e)
            }
        }
    }

    fn ask_list(&self, source: &Source) -> Result<Vec<Video>, String> {
        let helper = self
            .helper
            .as_ref()
            .ok_or("the Shorts helper is not set up")?;
        let listed = match source.kind {
            Kind::Search => helper.ask("/search", "q", &source.value)?,
            Kind::Channel => helper.ask("/channel", "url", &source.value)?,
        };
        Ok(listed
            .iter()
            .filter_map(candidate)
            .filter(keep)
            .map(video)
            .take(PER_SOURCE)
            .collect())
    }

    /// Loads what an earlier run listed, so the feed is there at once.
    pub(super) fn load(&self, data: &Path) {
        let found: anyhow::Result<Vec<(String, String, i64, String)>> = (|| {
            let db = super::sources::database(data)?;
            table(&db)?;
            let mut q = db.prepare("SELECT kind, value, at, videos FROM listings")?;
            let rows = q
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })();
        let Ok(rows) = found else { return };
        let mut lists = self.lists.lock().expect("lock");
        for (kind, value, at, videos) in rows {
            let (Some(kind), Ok(videos)) = (
                Kind::parse(&kind),
                serde_json::from_str::<Vec<Video>>(&videos),
            ) else {
                continue;
            };
            // Strangers' text once, strangers' text still: only well-formed ids stay.
            let videos = videos
                .into_iter()
                .filter(|v| valid_id(&v.id))
                .take(PER_SOURCE)
                .collect();
            lists.entry((kind, value)).or_insert(Entry {
                at,
                videos,
                ..Entry::default()
            });
        }
    }

    /// One list from the sources' kept lists, taking a video from each in turn, and the first
    /// thing that went wrong, if anything did. Never asks the helper.
    pub(super) fn feed(&self, sources: &[Source]) -> (Vec<Video>, Option<String>) {
        let lists = self.lists.lock().expect("lock");
        let mut error = None;
        let mut taken: Vec<&Vec<Video>> = Vec::new();
        for source in sources {
            if let Some(e) = lists.get(&(source.kind, source.value.clone())) {
                if e.at == 0 && error.is_none() {
                    error = e.error.clone();
                }
                taken.push(&e.videos);
            }
        }
        let mut seen = HashSet::new();
        let mut feed = Vec::new();
        for at in 0..PER_SOURCE {
            for list in &taken {
                if let Some(v) = list.get(at)
                    && seen.insert(v.id.clone())
                {
                    feed.push(v.clone());
                }
            }
        }
        feed.truncate(FEED);
        (feed, error)
    }

    /// Whether every source has been listed, well or badly, at least once.
    pub(super) fn all_tried(&self, sources: &[Source]) -> bool {
        let lists = self.lists.lock().expect("lock");
        sources
            .iter()
            .all(|s| lists.contains_key(&(s.kind, s.value.clone())))
    }
}

fn save(data: &Path, source: &Source, entry: &Entry) -> anyhow::Result<()> {
    let db = super::sources::database(data)?;
    table(&db)?;
    db.execute(
        "INSERT INTO listings (kind, value, at, videos) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (kind, value) DO UPDATE SET at = ?3, videos = ?4",
        rusqlite::params![
            source.kind.name(),
            source.value,
            entry.at,
            serde_json::to_string(&entry.videos)?
        ],
    )?;
    // What is no longer a source does not stay.
    db.execute(
        "DELETE FROM listings WHERE NOT EXISTS (SELECT 1 FROM sources s
         WHERE s.kind = listings.kind AND s.value = listings.value)",
        [],
    )?;
    Ok(())
}
