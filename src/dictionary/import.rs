//! Reads a Yomitan dictionary zip (format 3) into SQLite.
//!
//! The zip is untrusted. Nothing is extracted to disk, only files with known names are read,
//! and every size is limited by what actually comes out, not by what the zip claims.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zip::ZipArchive;

pub(super) struct Limits {
    /// The zip file itself.
    pub zip: u64,
    pub entries: usize,
    /// One file inside the zip, unpacked. Each is held in memory while it is read.
    pub file: u64,
    /// Everything read from the zip, unpacked.
    pub total: u64,
}

pub(super) const LIMITS: Limits = Limits {
    zip: 512 << 20,
    entries: 20_000,
    file: 64 << 20,
    total: 2 << 30,
};

const MAX_WORD: usize = 200;
const MAX_GLOSSARY: usize = 1 << 20;

#[derive(Debug, Default)]
pub struct Summary {
    pub title: String,
    pub terms: usize,
    pub frequencies: usize,
    /// Rows left out: malformed, oversized, or of a kind that is not supported.
    pub skipped: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    title: String,
    #[serde(default)]
    revision: String,
    #[serde(alias = "version")]
    format: u32,
    #[serde(default)]
    frequency_mode: String,
}

struct Archive<R> {
    zip: ZipArchive<R>,
    limits: &'static Limits,
    read: u64,
}

impl<R: Read + Seek> Archive<R> {
    fn json<T: DeserializeOwned>(&mut self, name: &str) -> Result<T> {
        let entry = self
            .zip
            .by_name(name)
            .with_context(|| format!("no {name}"))?;
        let left = self.limits.total - self.read;
        let allowed = self.limits.file.min(left);
        let mut bytes = Vec::new();
        entry
            .take(allowed + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("cannot unpack {name}"))?;
        ensure!(bytes.len() as u64 <= allowed, "{name} unpacks to too much");
        self.read += bytes.len() as u64;
        serde_json::from_slice(&bytes).with_context(|| format!("{name} is not valid"))
    }

    /// `<kind>_1.json`, `<kind>_2.json` and so on, in number order.
    fn banks(&self, kind: &str) -> Vec<String> {
        let mut banks = BTreeMap::new();
        for name in self.zip.file_names().filter_map(Result::ok) {
            let number = name
                .strip_prefix(kind)
                .and_then(|n| n.strip_prefix('_'))
                .and_then(|n| n.strip_suffix(".json"))
                .and_then(|n| n.parse::<u32>().ok());
            if let Some(number) = number {
                banks.insert(number, name.into_owned());
            }
        }
        banks.into_values().collect()
    }
}

/// Imports one zip. A dictionary with the same title is replaced and keeps its place;
/// a new one goes after the others, or before them with `first`.
pub fn import(data: &Path, zip: &Path, first: bool) -> Result<Summary> {
    let mut db = super::create(data)?;
    let file = File::open(zip).with_context(|| format!("cannot open {}", zip.display()))?;
    import_from(&mut db, file, first, &LIMITS)
}

pub(super) fn import_from<R: Read + Seek>(
    db: &mut Connection,
    mut reader: R,
    first: bool,
    limits: &'static Limits,
) -> Result<Summary> {
    let size = reader.seek(std::io::SeekFrom::End(0))?;
    ensure!(size <= limits.zip, "the zip file is too large");
    reader.rewind()?;
    let zip = ZipArchive::new(reader).context("not a zip file")?;
    ensure!(zip.len() <= limits.entries, "the zip has too many files");
    let mut archive = Archive {
        zip,
        limits,
        read: 0,
    };

    let index: Index = archive.json("index.json")?;
    ensure!(
        index.format == 3,
        "only format 3 dictionaries are supported, this is format {}",
        index.format
    );
    let title = index.title.trim();
    ensure!(
        !title.is_empty() && title.len() <= MAX_WORD,
        "the dictionary title is empty or too long"
    );

    // All or nothing: a bad file leaves the old version in place.
    let tx = db.transaction()?;
    let id = place(&tx, title, &index, first)?;
    let mut summary = Summary {
        title: title.to_owned(),
        ..Summary::default()
    };

    for name in archive.banks("tag_bank") {
        let rows: Vec<Value> = archive.json(&name)?;
        let mut insert = tx.prepare("INSERT OR REPLACE INTO tags VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for row in rows {
            let Some(tag) = row[0].as_str().filter(|t| t.len() <= MAX_WORD) else {
                summary.skipped += 1;
                continue;
            };
            insert.execute(params![
                id,
                tag,
                row[1].as_str().unwrap_or(""),
                row[2].as_f64().unwrap_or(0.0),
                row[3].as_str().unwrap_or(""),
            ])?;
        }
    }

    for name in archive.banks("term_bank") {
        let rows: Vec<Value> = archive.json(&name)?;
        for row in rows {
            if add_term(&tx, id, row)? {
                summary.terms += 1;
            } else {
                summary.skipped += 1;
            }
        }
    }

    for name in archive.banks("term_meta_bank") {
        let rows: Vec<Value> = archive.json(&name)?;
        for row in rows {
            if add_frequency(&tx, id, &row)? {
                summary.frequencies += 1;
            } else {
                summary.skipped += 1;
            }
        }
    }

    if summary.terms == 0 && summary.frequencies == 0 {
        bail!("{title} has no terms or frequencies (kanji dictionaries are not supported)");
    }
    tx.commit()?;
    Ok(summary)
}

/// The row for this dictionary, emptied if it was there already.
fn place(tx: &Transaction, title: &str, index: &Index, first: bool) -> Result<i64> {
    let old: Option<(i64, i64)> = tx
        .query_row(
            "SELECT id, priority FROM dictionaries WHERE title = ?1",
            [title],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((id, _)) = old {
        for table in ["terms", "frequencies", "tags"] {
            tx.execute(&format!("DELETE FROM {table} WHERE dictionary = ?1"), [id])?;
        }
        tx.execute("DELETE FROM dictionaries WHERE id = ?1", [id])?;
    }
    let priority = match old {
        Some((_, priority)) if !first => priority,
        _ => {
            let end = if first {
                "MIN(priority) - 1"
            } else {
                "MAX(priority) + 1"
            };
            tx.query_row(
                &format!("SELECT COALESCE({end}, 0) FROM dictionaries"),
                [],
                |r| r.get(0),
            )?
        }
    };
    tx.execute(
        "INSERT INTO dictionaries (id, title, revision, priority, occurrence) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            old.map(|(id, _)| id),
            title,
            index.revision,
            priority,
            index.frequency_mode == "occurrence-based",
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

fn word(value: &Value) -> Option<&str> {
    value.as_str().filter(|w| w.len() <= MAX_WORD)
}

/// One glossary item in the form clients read: text, or `{content: ...}` markup.
fn definition(item: Value) -> Option<Value> {
    match item {
        Value::String(_) => Some(item),
        Value::Object(ref map) => match map.get("type").and_then(Value::as_str) {
            Some("text") => map.get("text").filter(|t| t.is_string()).cloned(),
            Some("structured-content") => Some(item),
            // Pictures are not imported.
            _ => None,
        },
        // `[base form, [rules]]` entries point at another word and define nothing.
        _ => None,
    }
}

/// `[term, reading, definition tags, rules, score, glossary, sequence, term tags]`
fn add_term(tx: &Transaction, dictionary: i64, row: Value) -> Result<bool> {
    let Value::Array(mut row) = row else {
        return Ok(false);
    };
    if row.len() < 8 {
        return Ok(false);
    }
    let Value::Array(items) = row[5].take() else {
        return Ok(false);
    };
    let glossary: Vec<Value> = items.into_iter().filter_map(definition).collect();
    let (Some(term), Some(reading)) = (word(&row[0]), word(&row[1])) else {
        return Ok(false);
    };
    let glossary = json!(glossary).to_string();
    if term.is_empty() || glossary == "[]" || glossary.len() > MAX_GLOSSARY {
        return Ok(false);
    }
    let reading = if reading == term { "" } else { reading };
    tx.prepare_cached(
        "INSERT INTO terms (dictionary, term, reading, definition_tags, rules, score, glossary, term_tags)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        dictionary,
        term,
        reading,
        word(&row[2]).unwrap_or(""),
        word(&row[3]).unwrap_or(""),
        row[4].as_f64().unwrap_or(0.0),
        glossary,
        word(&row[7]).unwrap_or(""),
    ])?;
    Ok(true)
}

/// A number to sort by and the text to show, from any of the shapes Yomitan allows.
fn frequency(data: &Value) -> Option<(Option<f64>, String)> {
    match data {
        Value::Number(n) => Some((n.as_f64(), n.to_string())),
        Value::String(s) if s.len() <= MAX_WORD => {
            let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
            Some((digits.parse().ok(), s.clone()))
        }
        Value::Object(map) => {
            let value = map.get("value")?.as_f64()?;
            let display = map
                .get("displayValue")
                .and_then(word)
                .map_or_else(|| map["value"].to_string(), str::to_owned);
            Some((Some(value), display))
        }
        _ => None,
    }
}

/// `[term, "freq", data]`, where data may be limited to one reading. Pitch and IPA are skipped.
fn add_frequency(tx: &Transaction, dictionary: i64, row: &Value) -> Result<bool> {
    let (Some(term), Some("freq")) = (word(&row[0]), row[1].as_str()) else {
        return Ok(false);
    };
    let data = &row[2];
    let (reading, data) = match data.get("frequency") {
        Some(inner) => (data.get("reading").and_then(word).unwrap_or(""), inner),
        None => ("", data),
    };
    let Some((value, display)) = frequency(data) else {
        return Ok(false);
    };
    tx.prepare_cached("INSERT INTO frequencies VALUES (?1, ?2, ?3, ?4, ?5)")?
        .execute(params![dictionary, term, reading, value, display])?;
    Ok(true)
}
