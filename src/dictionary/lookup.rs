//! Longest match from a position in a text, answered in the shape of Manatan's popup dictionary.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::deinflect::{deinflect, kinds};

/// The longest word looked for, in characters.
const MAX_LENGTH: usize = 24;
const MAX_TERMS: usize = 64;

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Params {
    pub text: String,
    /// Byte offset of the tapped character in the UTF-8 text.
    pub index: usize,
    pub group: Option<bool>,
    pub terms: Option<bool>,
    pub language: Option<String>,
    pub sort_frequency_dictionary: Option<String>,
    pub sort_frequency_dictionary_order: Option<String>,
}

#[derive(Serialize, Default)]
pub struct Response {
    pub terms: Vec<Term>,
    /// Kanji dictionaries are not supported: always empty.
    pub kanji: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Term {
    pub headword: String,
    pub reading: String,
    pub furigana: Vec<(String, String)>,
    pub glossary: Vec<Definition>,
    pub frequencies: Vec<Frequency>,
    pub pitch_accents: Vec<Value>,
    pub ipa: Vec<Value>,
    pub forms: Vec<Form>,
    pub term_tags: Vec<Tag>,
    pub match_len: usize,
    pub styles: HashMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    pub dictionary_name: String,
    pub tags: Vec<String>,
    pub content: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frequency {
    pub dictionary_name: String,
    pub value: String,
    pub display_value: String,
    pub frequency: Option<f64>,
}

#[derive(Serialize)]
pub struct Form {
    pub headword: String,
    pub reading: String,
}

#[derive(Serialize)]
pub struct Tag {
    pub name: String,
    pub category: String,
    pub description: String,
    pub order: f64,
}

struct Dictionary {
    title: String,
    priority: i64,
    occurrence: bool,
}

struct Hit {
    length: usize,
    /// Matched by its reading, not as written.
    by_reading: bool,
    /// Matched only after changing the kana or writing out ー.
    respelled: bool,
    steps: u8,
    dictionary: i64,
    term: String,
    reading: String,
    definition_tags: String,
    score: f64,
    glossary: String,
    term_tags: String,
}

impl Hit {
    /// Smaller is better.
    fn closeness(&self) -> (std::cmp::Reverse<usize>, bool, bool, u8) {
        (
            std::cmp::Reverse(self.length),
            self.by_reading,
            self.respelled,
            self.steps,
        )
    }
}

pub(super) fn shift(text: &str, from: char, to: char, by: i32) -> String {
    text.chars()
        .map(|c| {
            if (from..=to).contains(&c) {
                char::from_u32((c as i32 + by) as u32).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// ー written out as the vowel it lengthens.
pub(super) fn lengthened(text: &str) -> String {
    const ROWS: [(&str, char); 5] = [
        ("ぁあかがさざただなはばぱまゃやらゎわ", 'あ'),
        ("ぃいきぎしじちぢにひびぴみり", 'い'),
        ("ぅうくぐすずつづぬふぶぷむゅゆる", 'う'),
        ("ぇえけげせぜてでねへべぺめれ", 'え'),
        ("ぉおこごそぞとどのほぼぽもょよろを", 'う'),
    ];
    let mut out = String::new();
    for c in text.chars() {
        let vowel = (c == 'ー')
            .then(|| out.chars().last())
            .flatten()
            .and_then(|last| ROWS.iter().find(|(row, _)| row.contains(last)));
        out.push(vowel.map_or(c, |&(_, v)| v));
    }
    out
}

/// Remembers which beginnings any headword or reading has. A dictionary form keeps the start of
/// the inflected word, so a form whose kept start begins nothing need not be looked for.
#[derive(Default)]
pub(super) struct Prefixes(HashMap<String, bool>);

impl Prefixes {
    pub fn any(&mut self, db: &Connection, start: &str) -> Result<bool> {
        if start.is_empty() {
            return Ok(true);
        }
        if let Some(&known) = self.0.get(start) {
            return Ok(known);
        }
        let found = db
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM terms WHERE term >= ?1 AND term < ?2)
                 OR EXISTS (SELECT 1 FROM terms
                            WHERE reading >= ?1 AND reading < ?2 AND reading <> '')",
            )?
            .query_row(params![start, format!("{start}\u{10ffff}")], |r| r.get(0))?;
        self.0.insert(start.to_owned(), found);
        Ok(found)
    }

    /// Whether `form`, made from `spelling`, could be in a dictionary.
    pub fn possible(&mut self, db: &Connection, form: &str, spelling: &str) -> Result<bool> {
        let kept: usize = form
            .chars()
            .zip(spelling.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        self.any(db, &form[..kept])
    }
}

/// The spellings tried for a piece of text: as written, in the other kana, and without the
/// lengthening that manga adds (すごーい).
pub(super) fn spellings(text: &str) -> Vec<String> {
    let hiragana = shift(text, 'ァ', 'ヶ', -0x60);
    let mut all = vec![
        text.to_owned(),
        lengthened(&hiragana),
        shift(text, 'ぁ', 'ゖ', 0x60),
        hiragana,
    ];
    if text.contains(['ー', '〜', '～']) {
        all.push(text.replace(['ー', '〜', '～'], ""));
    }
    all.retain(|s| !s.is_empty());
    all.sort();
    all.dedup();
    all
}

fn hits(db: &Connection, text: &str) -> Result<Vec<Hit>> {
    let columns =
        "id, dictionary, term, reading, definition_tags, rules, score, glossary, term_tags";
    let mut queries = [
        (
            false,
            db.prepare(&format!(
                "SELECT {columns} FROM terms WHERE term = ?1 LIMIT 200"
            ))?,
        ),
        (
            true,
            db.prepare(&format!(
                "SELECT {columns} FROM terms WHERE reading = ?1 AND reading <> '' LIMIT 200"
            ))?,
        ),
    ];
    let mut found: HashMap<i64, Hit> = HashMap::new();
    let mut prefixes = Prefixes::default();
    let ends: Vec<usize> = text
        .char_indices()
        .take(MAX_LENGTH)
        .map(|(i, c)| i + c.len_utf8())
        .collect();
    for (length, &end) in ends.iter().enumerate().rev() {
        let length = length + 1;
        for spelling in spellings(&text[..end]) {
            for form in deinflect(&spelling) {
                if !prefixes.possible(db, &form.word, &spelling)? {
                    continue;
                }
                for (by_reading, query) in &mut queries {
                    let mut rows = query.query([&form.word])?;
                    while let Some(row) = rows.next()? {
                        let rules: String = row.get(5)?;
                        if form.kinds != 0 && form.kinds & kinds(&rules) == 0 {
                            continue;
                        }
                        let id: i64 = row.get(0)?;
                        let hit = Hit {
                            length,
                            by_reading: *by_reading,
                            respelled: spelling != text[..end],
                            steps: form.steps,
                            dictionary: row.get(1)?,
                            term: row.get(2)?,
                            reading: row.get(3)?,
                            definition_tags: row.get(4)?,
                            score: row.get(6)?,
                            glossary: row.get(7)?,
                            term_tags: row.get(8)?,
                        };
                        if found
                            .get(&id)
                            .is_none_or(|old| hit.closeness() < old.closeness())
                        {
                            found.insert(id, hit);
                        }
                    }
                }
            }
        }
    }
    Ok(found.into_values().collect())
}

static KANA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ぁ-ゖァ-ヺー]+").unwrap());

/// Splits a word so that each part that is not kana carries its own reading.
fn furigana(headword: &str, reading: &str) -> Vec<(String, String)> {
    let plain = || vec![(headword.to_owned(), String::new())];
    if reading.is_empty() || reading == headword {
        return plain();
    }
    let mut parts: Vec<(&str, bool)> = Vec::new();
    let mut last = 0;
    for kana in KANA.find_iter(headword) {
        if kana.start() > last {
            parts.push((&headword[last..kana.start()], false));
        }
        parts.push((kana.as_str(), true));
        last = kana.end();
    }
    if last < headword.len() {
        parts.push((&headword[last..], false));
    }
    let pattern: String = parts
        .iter()
        .map(|&(part, kana)| {
            if kana {
                regex::escape(&shift(part, 'ァ', 'ヶ', -0x60))
            } else {
                "(.+?)".to_owned()
            }
        })
        .collect();
    let hiragana = shift(reading, 'ァ', 'ヶ', -0x60);
    let aligned = Regex::new(&format!("^{pattern}$")).ok();
    let Some(groups) = aligned.as_ref().and_then(|r| r.captures(&hiragana)) else {
        return vec![(headword.to_owned(), reading.to_owned())];
    };
    let mut group = 0;
    parts
        .iter()
        .map(|&(part, kana)| {
            let mut read = String::new();
            if !kana {
                group += 1;
                read = groups[group].to_owned();
            }
            (part.to_owned(), read)
        })
        .collect()
}

fn dictionaries(db: &Connection) -> Result<HashMap<i64, Dictionary>> {
    let mut query = db.prepare("SELECT id, title, priority, occurrence FROM dictionaries")?;
    let rows = query.query_map([], |r| {
        Ok((
            r.get(0)?,
            Dictionary {
                title: r.get(1)?,
                priority: r.get(2)?,
                occurrence: r.get(3)?,
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn frequencies(
    db: &Connection,
    dictionaries: &HashMap<i64, Dictionary>,
    term: &str,
    reading: &str,
) -> Result<Vec<(i64, Frequency)>> {
    // A kana word has no reading of its own, so its reading is the word.
    let reading = if reading.is_empty() { term } else { reading };
    let mut query = db.prepare_cached(
        "SELECT dictionary, value, display FROM frequencies
         WHERE term = ?1 AND (reading = '' OR reading = ?2) LIMIT 100",
    )?;
    let mut rows = query.query(params![term, reading])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let Some(dictionary) = dictionaries.get(&id) else {
            continue;
        };
        let display: String = row.get(2)?;
        all.push((
            id,
            Frequency {
                dictionary_name: dictionary.title.clone(),
                value: display.clone(),
                display_value: display,
                frequency: row.get(1)?,
            },
        ));
    }
    all.sort_by_key(|(id, _)| dictionaries[id].priority);
    Ok(all)
}

/// The dictionary whose numbers order the results, and whether higher comes first.
fn sorting(
    db: &Connection,
    dictionaries: &HashMap<i64, Dictionary>,
    query: &Params,
) -> Result<Option<(i64, bool)>> {
    let named = query.sort_frequency_dictionary.as_deref();
    let asked = dictionaries
        .iter()
        .find(|(_, d)| Some(d.title.as_str()) == named)
        .map(|(&id, _)| id);
    let chosen = match asked {
        Some(id) => Some(id),
        None => {
            let mut has = db.prepare(
                "SELECT EXISTS (SELECT 1 FROM frequencies WHERE dictionary = ?1 LIMIT 1)",
            )?;
            let mut all: Vec<_> = dictionaries.iter().collect();
            all.sort_by_key(|(_, d)| d.priority);
            let mut first = None;
            for (&id, _) in all {
                if has.query_row([id], |r| r.get(0))? {
                    first = Some(id);
                    break;
                }
            }
            first
        }
    };
    Ok(chosen.map(|id| {
        let descending = match query.sort_frequency_dictionary_order.as_deref() {
            Some(order) if asked.is_some() => order == "descending",
            _ => dictionaries[&id].occurrence,
        };
        (id, descending)
    }))
}

/// Tags are separated by plain spaces; a name may hold other ones ("priority form").
fn tag_names(names: &str) -> impl Iterator<Item = &str> {
    names.split(' ').filter(|n| !n.is_empty())
}

fn tags(db: &Connection, dictionary: i64, names: &str) -> Result<Vec<Tag>> {
    let mut query = db.prepare_cached(
        "SELECT category, notes, position FROM tags WHERE dictionary = ?1 AND name = ?2",
    )?;
    tag_names(names)
        .map(|name| {
            let mut rows = query.query(params![dictionary, name])?;
            let (category, description, order) = match rows.next()? {
                Some(r) => (r.get(0)?, r.get(1)?, r.get(2)?),
                None => (String::new(), String::new(), 0.0),
            };
            Ok(Tag {
                name: name.to_owned(),
                category,
                description,
                order,
            })
        })
        .collect()
}

struct Ranked {
    hit: Hit,
    frequencies: Vec<(i64, Frequency)>,
    rank: Option<f64>,
}

pub fn lookup(db: &Connection, query: &Params) -> Result<Response> {
    let japanese = matches!(
        query.language.as_deref(),
        None | Some("" | "japanese" | "ja")
    );
    if !japanese || query.terms == Some(false) || query.index >= query.text.len() {
        return Ok(Response::default());
    }
    let mut start = query.index;
    while !query.text.is_char_boundary(start) {
        start -= 1;
    }

    let dictionaries = dictionaries(db)?;
    let sort = sorting(db, &dictionaries, query)?;
    let mut ranked = Vec::new();
    for hit in hits(db, &query.text[start..])? {
        if !dictionaries.contains_key(&hit.dictionary) {
            continue;
        }
        let frequencies = frequencies(db, &dictionaries, &hit.term, &hit.reading)?;
        let rank = sort.and_then(|(id, descending)| {
            let values = frequencies
                .iter()
                .filter(|(from, _)| *from == id)
                .filter_map(|(_, f)| f.frequency)
                .map(|v| if descending { -v } else { v });
            values.min_by(f64::total_cmp)
        });
        ranked.push(Ranked {
            hit,
            frequencies,
            rank,
        });
    }
    ranked.sort_by(|a, b| {
        let key = |r: &Ranked| {
            (
                std::cmp::Reverse(r.hit.length),
                r.hit.by_reading,
                r.hit.respelled,
                dictionaries[&r.hit.dictionary].priority,
                r.hit.steps,
                r.rank.is_none(),
            )
        };
        key(a)
            .cmp(&key(b))
            .then_with(|| match (a.rank, b.rank) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                _ => Ordering::Equal,
            })
            .then_with(|| b.hit.score.total_cmp(&a.hit.score))
            .then_with(|| (&a.hit.term, &a.hit.reading).cmp(&(&b.hit.term, &b.hit.reading)))
            .then_with(|| a.hit.glossary.cmp(&b.hit.glossary))
    });

    let group = query.group.unwrap_or(true);
    let mut terms: Vec<Term> = Vec::new();
    let mut places: HashMap<(String, String), usize> = HashMap::new();
    for Ranked {
        hit, frequencies, ..
    } in ranked
    {
        let word = (hit.term.clone(), hit.reading.clone());
        let known = group.then(|| places.get(&word)).flatten().copied();
        if known.is_none() && terms.len() == MAX_TERMS {
            continue;
        }
        let definition = Definition {
            dictionary_name: dictionaries[&hit.dictionary].title.clone(),
            tags: tag_names(&hit.definition_tags).map(str::to_owned).collect(),
            content: serde_json::from_str(&hit.glossary)?,
        };
        let term_tags = tags(db, hit.dictionary, &hit.term_tags)?;
        if let Some(at) = known {
            let term: &mut Term = &mut terms[at];
            term.glossary.push(definition);
            for tag in term_tags {
                if !term.term_tags.iter().any(|t| t.name == tag.name) {
                    term.term_tags.push(tag);
                }
            }
            continue;
        }
        places.insert(word, terms.len());
        terms.push(Term {
            furigana: furigana(&hit.term, &hit.reading),
            forms: vec![Form {
                headword: hit.term.clone(),
                reading: hit.reading.clone(),
            }],
            headword: hit.term,
            reading: hit.reading,
            glossary: vec![definition],
            frequencies: frequencies.into_iter().map(|(_, f)| f).collect(),
            pitch_accents: Vec::new(),
            ipa: Vec::new(),
            term_tags,
            match_len: hit.length,
            styles: HashMap::new(),
        });
    }
    Ok(Response {
        terms,
        kanji: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_are_split_over_the_kanji() {
        let pairs = |h, r| {
            furigana(h, r)
                .iter()
                .map(|(a, b)| format!("{a}:{b}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(pairs("思い出す", "おもいだす"), "思:おも い: 出:だ す:");
        assert_eq!(pairs("今日", "きょう"), "今日:きょう");
        assert_eq!(pairs("かな", ""), "かな:");
        assert_eq!(pairs("取り消し", "べつ"), "取り消し:べつ");
    }

    #[test]
    fn long_vowels() {
        assert_eq!(lengthened("そーだろー"), "そうだろう");
        assert_eq!(lengthened("ー"), "ー");
    }
}
