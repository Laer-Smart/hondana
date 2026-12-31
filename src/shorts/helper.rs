//! The Shorts helper (`deploy/shorts-helper.py`, run by `deploy/shorts.sh`) lists videos with
//! yt-dlp. Everything it answers comes from YouTube, so it is strangers' text: titles are made
//! one short line and only well-formed video ids are kept. What this machine does with them is
//! show the title as text and put the id in an embed address, nothing else.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use ureq::Agent;

use super::sources::{Kind, Source};

/// A Short runs three minutes at most, with a little room. Longer videos are shown wide.
const SHORT_SECONDS: f64 = 181.0;
/// The longest video the feed takes: it is for quick watching, not films or live streams.
const MAX_SECONDS: f64 = 20.0 * 60.0;
/// How long a list from the helper is reused.
const KEPT: Duration = Duration::from_secs(10 * 60);
const MAX_ANSWER: u64 = 2 * 1024 * 1024;
/// The longest a request for captions waits, and the most of them that is kept.
const CAPTIONS_WAIT: u64 = 40;
pub(super) const MAX_CAPTION_CHARS: usize = 4000;
const PER_SOURCE: usize = 40;
const FEED: usize = 200;

#[derive(Serialize, Clone, Debug, PartialEq)]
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

/// What was listed for a source, and when.
type Listed = HashMap<(Kind, String), (Instant, Vec<Video>)>;

/// The helper and what it listed lately.
pub(super) struct Service {
    helper: Option<Helper>,
    kept: Mutex<Listed>,
    /// Videos whose captions are being fetched now, by `score::start`.
    pub(super) working: Mutex<HashSet<String>>,
}

impl Service {
    pub(super) fn new(address: Option<&str>) -> Self {
        Self {
            helper: address.and_then(Helper::new),
            kept: Mutex::default(),
            working: Mutex::default(),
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

    fn videos(&self, source: &Source) -> Result<Vec<Video>, String> {
        let key = (source.kind, source.value.clone());
        if let Some((when, found)) = self.kept.lock().expect("lock").get(&key)
            && when.elapsed() < KEPT
        {
            return Ok(found.clone());
        }
        let helper = self
            .helper
            .as_ref()
            .ok_or("the Shorts helper is not set up")?;
        let listed = match source.kind {
            Kind::Search => helper.ask("/search", "q", &source.value)?,
            Kind::Channel => helper.ask("/channel", "url", &source.value)?,
        };
        let found: Vec<Video> = listed
            .iter()
            .filter_map(candidate)
            .filter(keep)
            .map(video)
            .take(PER_SOURCE)
            .collect();
        self.kept
            .lock()
            .expect("lock")
            .insert(key, (Instant::now(), found.clone()));
        Ok(found)
    }

    /// One list from all the sources, taking a video from each in turn, and the first thing
    /// that went wrong, if anything did.
    pub(super) fn feed(&self, sources: &[Source]) -> (Vec<Video>, Option<String>) {
        let lists: Vec<Result<Vec<Video>, String>> = std::thread::scope(|scope| {
            let started: Vec<_> = sources
                .iter()
                .map(|source| scope.spawn(|| self.videos(source)))
                .collect();
            started
                .into_iter()
                .map(|t| {
                    t.join()
                        .unwrap_or_else(|_| Err("the listing failed".into()))
                })
                .collect()
        });
        let error = lists.iter().find_map(|l| l.as_ref().err().cloned());
        let lists: Vec<Vec<Video>> = lists.into_iter().filter_map(Result::ok).collect();
        let mut seen = HashSet::new();
        let mut feed = Vec::new();
        for at in 0..PER_SOURCE {
            for list in &lists {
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
}
