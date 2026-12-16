//! Cuts Japanese text into words.
//!
//! Every stretch of text that a dictionary knows, as written or inflected, is a possible word.
//! The cut with the lowest total cost wins: few and common words are cheap, and particles are
//! cheap where particles go, after another word.

use std::collections::HashMap;
use std::rc::Rc;

use anyhow::Result;
use rusqlite::{Connection, params};

use super::Token;
use super::deinflect::{deinflect, kinds};
use super::gloss::{Meaning, meaning};
use super::lookup::{Prefixes, lengthened, shift, spellings};

/// The longest word looked for, in characters.
const MAX_LENGTH: usize = 16;
/// The most characters an inflection adds after the part it keeps.
const MAX_ENDING: usize = 14;

/// Particles and the copula.
const FUNCTION: &[&str] = &[
    "は",
    "が",
    "を",
    "に",
    "で",
    "の",
    "ね",
    "よ",
    "だ",
    "と",
    "も",
    "へ",
    "や",
    "か",
    "な",
    "わ",
    "ぞ",
    "ぜ",
    "て",
    "です",
    "から",
    "まで",
    "より",
    "って",
    "けど",
    "でも",
    "ので",
    "のに",
    "では",
    "には",
    "にも",
    "とは",
    "のは",
    "のが",
    "のを",
    "なら",
    "じゃ",
    "じゃん",
    "かな",
    "かも",
    "だけ",
    "しか",
    "ほど",
    "など",
    "なんて",
    "けれど",
    "けれども",
    "だって",
    "だった",
    "だろう",
    "だろ",
    "でしょう",
    "でしょ",
    "でした",
    "じゃない",
    "ない",
    "ん",
    "んだ",
];
/// Runs of particles that are read one at a time, whatever a dictionary lists.
const APART: &[&str] = &[
    "だよ",
    "だね",
    "だな",
    "だぞ",
    "だぜ",
    "だわ",
    "だよね",
    "だよな",
    "ですよ",
    "ですね",
    "ですか",
    "ですな",
    "よね",
    "よな",
    "のよ",
    "のね",
    "かよ",
    "わよ",
    "わね",
    "何を",
    "わけない",
    "ところが",
];
/// Very common words written in kana, where a dictionary without frequencies would pick a rarer
/// word that sounds the same.
const USUALLY: &[(&str, &str)] = &[
    ("こと", "事"),
    ("もの", "物"),
    ("とき", "時"),
    ("ひと", "人"),
    ("わけ", "訳"),
    ("すき", "好き"),
];
/// Particles that close a sentence: they pile up freely (はね, のよ).
const CLOSING: &[&str] = &["ね", "よ", "な", "ぞ", "ぜ", "わ"];
/// Forms of the copula that no rule leads back from.
const COPULA: &[(&str, &str)] = &[
    ("だった", "だ"),
    ("だったら", "だ"),
    ("でした", "です"),
    ("だろ", "だろう"),
    ("でしょ", "でしょう"),
];

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Hiragana,
    Katakana,
    Kanji,
    Latin,
    Space,
    Other,
}

fn class(c: char) -> Class {
    match c {
        'ぁ'..='ゖ' | 'ゝ' | 'ゞ' => Class::Hiragana,
        'ァ'..='ヺ' | 'ヽ' | 'ヾ' | 'ｦ'..='ﾟ' => Class::Katakana,
        '々' | '〆' | '㐀'..='䶿' | '一'..='鿿' | '豈'..='﫿' | '𠀀'..='𿿿' => {
            Class::Kanji
        }
        '0'..='9' | 'a'..='z' | 'A'..='Z' | '０'..='９' | 'ａ'..='ｚ' | 'Ａ'..='Ｚ' => {
            Class::Latin
        }
        c if c.is_whitespace() => Class::Space,
        _ => Class::Other,
    }
}

/// Drawn-out sounds: they take the class of what they draw out.
fn drawn_out(c: char) -> bool {
    matches!(c, 'ー' | '〜' | '～')
}

/// What may trail after a word at the end of a line: ぞっ, よぉ, ねー.
fn trailing(c: char) -> bool {
    drawn_out(c) || "っッぁぃぅぇぉァィゥェォ".contains(c)
}

fn cannot_start(c: char) -> bool {
    drawn_out(c) || "ぁぃぅぇぉゃゅょゎァィゥェォャュョヮ".contains(c)
}

#[derive(Clone)]
struct Row {
    id: i64,
    dictionary: i64,
    term: String,
    reading: String,
    kinds: u8,
    score: f64,
}

struct Rows {
    written: Vec<Row>,
    read: Vec<Row>,
}

#[derive(Clone)]
struct Word {
    term: String,
    /// As stored: empty when the same as the term.
    reading: String,
    cost: f64,
    /// Smaller is better, among words of the same cost.
    order: (i64, i64, i64),
}

/// The cheapest known way to a position: its cost, where its last word starts, what came before
/// that word, and which edge it is.
type Step = Option<(f64, usize, usize, usize)>;

#[derive(Clone)]
struct Edge {
    end: usize,
    /// A particle or the copula.
    function: bool,
    word: Option<Word>,
    cost: f64,
}

struct Finder<'a> {
    db: &'a Connection,
    priorities: HashMap<i64, i64>,
    prefixes: Prefixes,
    rows: HashMap<String, Rc<Rows>>,
}

impl Finder<'_> {
    fn select(&self, column: &str, word: &str) -> Result<Vec<Row>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT id, dictionary, term, reading, rules, score FROM terms
             WHERE {column} = ?1 AND {column} <> '' ORDER BY score DESC LIMIT 48"
        ))?;
        let rows = query.query_map(params![word], |r| {
            Ok(Row {
                id: r.get(0)?,
                dictionary: r.get(1)?,
                term: r.get(2)?,
                reading: r.get(3)?,
                kinds: kinds(&r.get::<_, String>(4)?),
                score: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn rows(&mut self, word: &str) -> Result<Rc<Rows>> {
        if let Some(rows) = self.rows.get(word) {
            return Ok(rows.clone());
        }
        let rows = Rc::new(Rows {
            written: self.select("term", word)?,
            read: self.select("reading", word)?,
        });
        self.rows.insert(word.to_owned(), rows.clone());
        Ok(rows)
    }

    /// The best content word and the best particle that `written` can be.
    fn words(&mut self, written: &str) -> Result<(Option<Word>, Option<Word>)> {
        let mut content: Option<Word> = None;
        let mut function: Option<Word> = None;
        if APART.contains(&written) {
            return Ok((content, function));
        }
        let length = written.chars().count();
        let single_kana = length == 1 && written.chars().all(|c| class(c) == Class::Hiragana);
        let hiragana = shift(written, 'ァ', 'ヶ', -0x60);
        let mut spellings = spellings(written);
        // すごい written すごっ or すごいぃ is left to the trailing marks; すっごーい is not.
        spellings.sort_by_key(|s| s != written);
        for spelling in &spellings {
            let same = spelling == written;
            let respelling = if same {
                0.0
            } else if written.chars().any(|c| class(c) == Class::Katakana)
                || *spelling == lengthened(&hiragana)
                || spelling.chars().count() < length
            {
                1.0
            } else {
                // Hiragana read as a katakana word is a last resort.
                5.0
            };
            let copula = COPULA
                .iter()
                .find(|(from, _)| from == spelling)
                .map(|&(_, to)| (to.to_owned(), 0, 1));
            let forms = deinflect(spelling)
                .into_iter()
                .map(|f| (f.word, f.kinds, f.steps))
                .chain(copula);
            for (form, wanted, steps) in forms {
                if !self.prefixes.possible(self.db, &form, spelling)? {
                    continue;
                }
                let rows = self.rows(&form)?;
                for (by_reading, row) in rows
                    .written
                    .iter()
                    .map(|r| (false, r))
                    .chain(rows.read.iter().map(|r| (true, r)))
                {
                    if wanted != 0 && wanted & row.kinds == 0 {
                        continue;
                    }
                    // に終わる is not a form of にる: the first kanji is part of the word.
                    let kanji = written.chars().find(|&c| class(c) == Class::Kanji);
                    if steps > 0 && kanji.is_some_and(|k| !row.term.contains(k)) {
                        continue;
                    }
                    let Some(&priority) = self.priorities.get(&row.dictionary) else {
                        continue;
                    };
                    let particle = !by_reading
                        && same
                        && FUNCTION.contains(&written)
                        && (steps == 0 || COPULA.iter().any(|(from, _)| *from == written));
                    let mut cost = 10.0 + respelling + 0.3 * f64::from(steps);
                    if by_reading {
                        cost += if row.score > 0.0 { 1.5 } else { 4.0 };
                    }
                    if row.score < -100.0 {
                        cost += 1.0;
                    } else if row.score < 0.0 {
                        cost += 3.0;
                    } else if row.score >= 100.0 {
                        cost -= 0.5;
                    } else {
                        cost += 1.0;
                    }
                    // よ and な at the end are nearly always the particle, not a command.
                    if steps > 0 && written.ends_with(['よ', 'な']) {
                        cost += 5.0;
                    }
                    // できた is 出来る more often than a form of する.
                    if row.term == "する" && written.starts_with('で') {
                        cost += 3.0;
                    }
                    if single_kana && !FUNCTION.contains(&written) {
                        cost += 8.0;
                    }
                    cost -= 0.05 * (length * length) as f64;
                    if by_reading && USUALLY.contains(&(form.as_str(), row.term.as_str())) {
                        cost -= 1.0;
                    }
                    let word = Word {
                        term: row.term.clone(),
                        reading: row.reading.clone(),
                        cost,
                        order: (priority, -(row.score as i64), row.id),
                    };
                    let best = if particle {
                        &mut function
                    } else {
                        &mut content
                    };
                    if best.as_ref().is_none_or(|old| {
                        word.cost
                            .total_cmp(&old.cost)
                            .then(word.order.cmp(&old.order))
                            .is_lt()
                    }) {
                        *best = Some(word);
                    }
                }
            }
        }
        Ok((content, function))
    }

    /// Cuts a stretch with no spaces or punctuation in it.
    fn cut(&mut self, run: &str) -> Result<Vec<(String, Option<Word>)>> {
        let chars: Vec<(usize, char)> = run.char_indices().collect();
        let n = chars.len();
        let byte = |i: usize| chars.get(i).map_or(run.len(), |c| c.0);
        let mut classes: Vec<Class> = Vec::with_capacity(n);
        for &(_, c) in &chars {
            let before = classes.last().copied();
            classes.push(match before {
                Some(before) if drawn_out(c) => before,
                _ => class(c),
            });
        }
        let core = n - chars.iter().rev().take_while(|c| trailing(c.1)).count();
        // Katakana and Latin words are never cut in two.
        let breaks = |i: usize| {
            i == 0
                || i == n
                || i == core
                || classes[i - 1] != classes[i]
                || !matches!(classes[i], Class::Katakana | Class::Latin)
        };

        let mut edges: Vec<Vec<Edge>> = vec![Vec::new(); n];
        for start in 0..n {
            if !breaks(start) {
                continue;
            }
            // Something that is in no dictionary, so that there is always a way through.
            let next = (start + 1..=n).find(|&i| breaks(i)).unwrap_or(n);
            let unknown = match classes[start] {
                Class::Katakana | Class::Latin => 14.0,
                Class::Kanji => 20.0 * (next - start) as f64,
                _ => 22.0 * (next - start) as f64,
            };
            edges[start].push(Edge {
                end: next,
                function: false,
                word: None,
                cost: unknown,
            });
            if cannot_start(chars[start].1) {
                continue;
            }
            let rest = &run[byte(start)..];
            let all = spellings(rest);
            for end in start + 1..=n.min(start + MAX_LENGTH) {
                // Stop once no dictionary form can still begin like this.
                if let Some(kept) = (end - start).checked_sub(MAX_ENDING).filter(|&k| k > 0) {
                    let mut alive = false;
                    for spelling in &all {
                        let head: String = spelling.chars().take(kept).collect();
                        alive |= self.prefixes.any(self.db, &head)?;
                    }
                    if !alive {
                        break;
                    }
                }
                if !breaks(end) {
                    continue;
                }
                let (content, function) = self.words(&run[byte(start)..byte(end)])?;
                for (function, word) in [(false, content), (true, function)] {
                    let Some(word) = word else { continue };
                    let edge = Edge {
                        end,
                        function,
                        cost: word.cost,
                        word: Some(word),
                    };
                    // ぞっ: the mark at the end goes with the word before it.
                    if end == core && end < n {
                        edges[start].push(Edge {
                            end: n,
                            ..edge.clone()
                        });
                    }
                    edges[start].push(edge);
                }
            }
        }

        // The cheapest way to each position, apart for what came last: nothing, a word, or a
        // particle. That decides what the next particle costs.
        let mut best: Vec<[Step; 3]> = vec![[None; 3]; n + 1];
        best[0][0] = Some((0.0, 0, 0, 0));
        for start in 0..n {
            for last in 0..3 {
                let Some((so_far, ..)) = best[start][last] else {
                    continue;
                };
                for (at, edge) in edges[start].iter().enumerate() {
                    let cost = match (edge.function, last) {
                        (false, _) => edge.cost,
                        (true, 0) => 10.0,
                        (true, 1) => 4.5,
                        (true, _) if CLOSING.contains(&&run[byte(start)..byte(edge.end)]) => 4.5,
                        (true, _) => 6.0,
                    };
                    let total = so_far + cost;
                    let kind = if edge.function { 2 } else { 1 };
                    if best[edge.end][kind].is_none_or(|old| total < old.0) {
                        best[edge.end][kind] = Some((total, start, last, at));
                    }
                }
            }
        }

        let mut path = Vec::new();
        let mut end = n;
        let mut last = (0..3)
            .filter_map(|k| best[n][k].map(|b| (k, b.0)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0, |b| b.0);
        while end > 0 {
            let Some((_, start, before, at)) = best[end][last] else {
                break;
            };
            path.push((start, end, edges[start][at].word.clone()));
            end = start;
            last = before;
        }
        path.reverse();

        let mut words: Vec<(String, Option<Word>)> = Vec::new();
        let mut unknown: Option<Class> = None;
        for (start, end, word) in path {
            let text = &run[byte(start)..byte(end)];
            let kind = word.is_none().then(|| classes[start]);
            match words.last_mut() {
                Some(before) if kind.is_some() && kind == unknown => before.0.push_str(text),
                _ => words.push((text.to_owned(), word)),
            }
            unknown = kind;
        }
        Ok(words)
    }

    /// The term, reading and gloss to show for a word, taken from the best of its entries.
    fn describe(&mut self, term: &str, reading: &str, follow: bool) -> Result<Token> {
        let usual = USUALLY
            .iter()
            .find(|(kana, _)| follow && reading.is_empty() && *kana == term);
        if let Some(&(kana, word)) = usual {
            let found = self.describe(word, kana, false)?;
            if found.gloss.is_some() {
                return Ok(found);
            }
        }
        let mut query = self.db.prepare_cached(
            "SELECT dictionary, reading, score, glossary FROM terms WHERE term = ?1 LIMIT 64",
        )?;
        let mut entries: Vec<(i64, i64, String)> = Vec::new();
        let mut rows = query.query(params![term])?;
        while let Some(row) = rows.next()? {
            let Some(&priority) = self.priorities.get(&row.get(0)?) else {
                continue;
            };
            if row.get::<_, String>(1)? == reading {
                let score: f64 = row.get(2)?;
                entries.push((priority, -(score as i64), row.get(3)?));
            }
        }
        // Real entries before those that only point elsewhere, then by dictionary and score.
        entries.sort_by_key(|e| (e.1 > 100, e.0, e.1));
        let mut token = Token {
            text: String::new(),
            term: Some(term.to_owned()),
            reading: Some(if reading.is_empty() { term } else { reading }.to_owned()),
            gloss: None,
        };
        for (_, _, glossary) in entries {
            match meaning(&glossary) {
                Some(Meaning::Gloss(gloss)) => {
                    token.gloss = Some(gloss);
                    break;
                }
                Some(Meaning::See {
                    term: other,
                    reading: read,
                }) if follow && !other.is_empty() => {
                    let read = if read == other { "" } else { read.as_str() };
                    let found = self.describe(&other, read, false)?;
                    if found.gloss.is_some() {
                        return Ok(found);
                    }
                }
                _ => {}
            }
        }
        Ok(token)
    }
}

fn plain(text: &str) -> Token {
    Token {
        text: text.to_owned(),
        term: None,
        reading: None,
        gloss: None,
    }
}

/// `(stretch, is made of words)`: runs of letters, and the spaces and punctuation between them.
fn runs(text: &str) -> Vec<(&str, bool)> {
    let mut runs: Vec<(usize, Class)> = Vec::new();
    for (at, c) in text.char_indices() {
        let kind = match class(c) {
            Class::Space => Class::Space,
            // A drawn-out mark belongs to the word before it.
            Class::Other if drawn_out(c) => match runs.last() {
                Some(&(_, Class::Kanji)) => Class::Kanji,
                _ => Class::Other,
            },
            Class::Other => Class::Other,
            // Stands for any letter.
            _ => Class::Kanji,
        };
        if runs.last().is_none_or(|r| r.1 != kind) {
            runs.push((at, kind));
        }
    }
    let ends = runs.iter().skip(1).map(|r| r.0).chain([text.len()]);
    runs.iter()
        .zip(ends)
        .map(|(&(start, kind), end)| (&text[start..end], kind == Class::Kanji))
        .collect()
}

/// The text cut at spaces and punctuation only, for when there is no dictionary.
pub fn unsegmented(text: &str) -> Vec<Token> {
    runs(text).into_iter().map(|(run, _)| plain(run)).collect()
}

pub fn segment(db: &Connection, text: &str) -> Result<Vec<Token>> {
    let mut query = db.prepare("SELECT id, priority FROM dictionaries")?;
    let priorities = query
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut finder = Finder {
        db,
        priorities,
        prefixes: Prefixes::default(),
        rows: HashMap::new(),
    };
    let mut tokens = Vec::new();
    for (run, is_word) in runs(text) {
        if !is_word {
            tokens.push(plain(run));
            continue;
        }
        for (written, word) in finder.cut(run)? {
            let mut token = match word {
                Some(word) => finder.describe(&word.term, &word.reading, true)?,
                None => plain(""),
            };
            token.text = written;
            tokens.push(token);
        }
    }
    Ok(tokens)
}
