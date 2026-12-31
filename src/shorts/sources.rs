//! The channels and search terms the feed is made from, and the place left in it, in
//! `shorts.db` in the data folder. What a person types is checked here before it is kept.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::helper::valid_id;

pub(super) const MOST: usize = 30;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Channel,
    Search,
}

impl Kind {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "channel" => Some(Self::Channel),
            "search" => Some(Self::Search),
            _ => None,
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Channel => "channel",
            Self::Search => "search",
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub(super) struct Source {
    pub(super) id: i64,
    pub(super) kind: Kind,
    pub(super) value: String,
}

pub(super) fn database(data: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data)?;
    let db = Connection::open(data.join("shorts.db"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS sources (id INTEGER PRIMARY KEY, kind TEXT NOT NULL,
         value TEXT NOT NULL, UNIQUE (kind, value));
         CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS hidden (kind TEXT NOT NULL, value TEXT NOT NULL,
         UNIQUE (kind, value))",
    )?;
    Ok(db)
}

pub(super) fn list(data: &Path) -> Result<Vec<Source>> {
    let db = database(data)?;
    let mut query = db.prepare("SELECT id, kind, value FROM sources ORDER BY id")?;
    let found = query
        .query_map([], |r| {
            let kind: String = r.get(1)?;
            Ok((r.get(0)?, kind, r.get(2)?))
        })?
        .collect::<rusqlite::Result<Vec<(i64, String, String)>>>()?;
    Ok(found
        .into_iter()
        .filter_map(|(id, kind, value)| {
            Some(Source {
                id,
                kind: Kind::parse(&kind)?,
                value,
            })
        })
        .collect())
}

/// Keeps a source, or says why not. Adding one that is there already changes nothing.
pub(super) fn add(data: &Path, kind: Kind, value: &str) -> Result<Result<Source, String>> {
    let (kept, said) = match kind {
        Kind::Channel => (
            channel_address(value),
            "That is not a YouTube channel. Use its @name or its address, such as https://www.youtube.com/@name.",
        ),
        Kind::Search => (
            search_term(value),
            "A search term is 1 to 100 letters on one line.",
        ),
    };
    let Some(value) = kept else {
        return Ok(Err(said.to_owned()));
    };
    let db = database(data)?;
    let found: Option<i64> = db
        .query_row(
            "SELECT id FROM sources WHERE kind = ?1 AND value = ?2",
            params![kind.name(), value],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = found {
        return Ok(Ok(Source { id, kind, value }));
    }
    let count: i64 = db.query_row("SELECT count(*) FROM sources", [], |r| r.get(0))?;
    if count >= MOST as i64 {
        return Ok(Err(format!(
            "There are {MOST} sources already. Remove one first."
        )));
    }
    db.execute(
        "INSERT INTO sources (kind, value) VALUES (?1, ?2)",
        params![kind.name(), value],
    )?;
    let id = db.last_insert_rowid();
    Ok(Ok(Source { id, kind, value }))
}

pub(super) fn remove(data: &Path, id: i64) -> Result<bool> {
    Ok(database(data)?.execute("DELETE FROM sources WHERE id = ?1", [id])? > 0)
}

/// Hides a video (kind "video", its id) or every video of a channel (kind "channel", its name)
/// from the feed for good.
pub(super) fn hide(data: &Path, kind: &str, value: &str) -> Result<()> {
    database(data)?.execute(
        "INSERT OR IGNORE INTO hidden VALUES (?1, ?2)",
        [kind, value],
    )?;
    Ok(())
}

/// The ids of the hidden videos and the names of the hidden channels.
pub(super) fn hidden(data: &Path) -> Result<(HashSet<String>, HashSet<String>)> {
    let db = database(data)?;
    let mut query = db.prepare("SELECT kind, value FROM hidden")?;
    let (mut videos, mut channels) = (HashSet::new(), HashSet::new());
    for row in query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (kind, value) = row?;
        if kind == "video" {
            videos.insert(value);
        } else {
            channels.insert(value);
        }
    }
    Ok((videos, channels))
}

/// The id of the video last on show.
pub(super) fn position(data: &Path) -> Result<Option<String>> {
    let found: Option<String> = database(data)?
        .query_row("SELECT value FROM state WHERE key = 'position'", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(found.filter(|id| valid_id(id)))
}

pub(super) fn set_position(data: &Path, id: &str) -> Result<()> {
    database(data)?.execute(
        "INSERT INTO state VALUES ('position', ?1)
         ON CONFLICT (key) DO UPDATE SET value = ?1",
        [id],
    )?;
    Ok(())
}

fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// A YouTube channel as `https://www.youtube.com/...`, from `@name` or an address on youtube.com;
/// nothing else is kept, so the helper is only ever pointed at a channel.
pub(super) fn channel_address(text: &str) -> Option<String> {
    let text = text.trim();
    let path = if text.starts_with('@') {
        text.to_owned()
    } else {
        let rest = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))
            .unwrap_or(text);
        let (host, path) = rest.split_once('/')?;
        if !["youtube.com", "www.youtube.com", "m.youtube.com"].contains(&host) {
            return None;
        }
        path.split(['?', '#']).next()?.to_owned()
    };
    let mut parts = path.split('/');
    let first = percent_decoded(parts.next()?)?;
    let name = |t: Option<&str>| {
        let t = percent_decoded(t?)?;
        ((1..=100).contains(&t.chars().count()) && t.chars().all(name_char)).then_some(t)
    };
    let canonical = match first.as_str() {
        f if f.starts_with('@') => {
            let handle = f.strip_prefix('@')?;
            name(Some(handle))?;
            format!("@{handle}")
        }
        "channel" | "c" | "user" => format!("{first}/{}", name(parts.next())?),
        _ => return None,
    };
    Some(format!("https://www.youtube.com/{canonical}"))
}

pub(super) fn search_term(text: &str) -> Option<String> {
    let term = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let fine = (1..=100).contains(&term.chars().count()) && !term.chars().any(char::is_control);
    fine.then_some(term)
}
