//! Cards, decks and review history in one SQLite file, scheduled with FSRS.

use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Days, Local, NaiveDate, TimeZone, Utc};
use rs_fsrs::{Card, FSRS, Rating, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// Learning cards this close to being due are shown when nothing else is waiting.
const LEARN_AHEAD_SECS: i64 = 20 * 60;

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS decks (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    new_per_day INTEGER NOT NULL DEFAULT 20
);
CREATE TABLE IF NOT EXISTS cards (
    id INTEGER PRIMARY KEY,
    deck_id INTEGER NOT NULL REFERENCES decks(id),
    source TEXT UNIQUE,
    fields TEXT NOT NULL,
    tags TEXT NOT NULL,
    suspended INTEGER NOT NULL DEFAULT 0,
    state INTEGER NOT NULL DEFAULT 0,
    due INTEGER NOT NULL DEFAULT 0,
    stability REAL NOT NULL DEFAULT 0,
    difficulty REAL NOT NULL DEFAULT 0,
    elapsed_days INTEGER NOT NULL DEFAULT 0,
    scheduled_days INTEGER NOT NULL DEFAULT 0,
    reps INTEGER NOT NULL DEFAULT 0,
    lapses INTEGER NOT NULL DEFAULT 0,
    last_review INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS reviews (
    id INTEGER PRIMARY KEY,
    card_id INTEGER NOT NULL REFERENCES cards(id),
    rating INTEGER NOT NULL,
    state_before INTEGER NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS cards_front ON cards (json_extract(fields, '$[0][1]'));
CREATE TABLE IF NOT EXISTS word_status (
    language TEXT NOT NULL,
    word TEXT NOT NULL,
    reading TEXT NOT NULL,
    state TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (language, word)
);
-- Where a status came from when it was not set by hand: 'manatan' for an imported one, and
-- 'cleared' for a word whose status was taken back here, so that an import leaves it alone.
CREATE TABLE IF NOT EXISTS word_origin (
    language TEXT NOT NULL,
    word TEXT NOT NULL,
    origin TEXT NOT NULL,
    PRIMARY KEY (language, word)
);
CREATE TABLE IF NOT EXISTS ocr_pages (
    manga TEXT NOT NULL,
    chapter TEXT NOT NULL,
    page INTEGER NOT NULL,
    ocr TEXT NOT NULL,
    words TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (manga, chapter, page)
);
CREATE TABLE IF NOT EXISTS pages_read (
    day TEXT NOT NULL,
    manga TEXT NOT NULL,
    chapter TEXT NOT NULL,
    page INTEGER NOT NULL,
    title TEXT NOT NULL,
    chapter_name TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (day, manga, chapter, page)
);
CREATE TABLE IF NOT EXISTS words_collected (
    manga TEXT NOT NULL,
    chapter TEXT NOT NULL,
    term TEXT NOT NULL,
    reading TEXT NOT NULL,
    gloss TEXT NOT NULL,
    day TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (manga, chapter, term)
);
";

pub type Fields = Vec<(String, String)>;

#[derive(Debug, Clone, Default)]
pub struct Schedule {
    pub state: u8,
    pub due: i64,
    pub stability: f64,
    pub difficulty: f64,
    pub elapsed_days: i64,
    pub scheduled_days: i64,
    pub reps: i32,
    pub lapses: i32,
    pub last_review: i64,
}

pub struct NewCard {
    pub deck: String,
    pub source: String,
    pub fields: Fields,
    pub tags: Vec<String>,
    pub suspended: bool,
    pub schedule: Schedule,
}

#[derive(Serialize)]
pub struct Deck {
    pub id: i64,
    pub name: String,
    pub new: i64,
    pub learning: i64,
    pub due: i64,
    pub total: i64,
}

pub struct Stored {
    pub id: i64,
    pub fields: Fields,
    pub tags: Vec<String>,
    pub schedule: Schedule,
}

/// A card as the card API lists it. `front` is the value of its first field.
pub struct Listed {
    pub id: i64,
    pub deck_id: i64,
    pub deck: String,
    pub front: String,
    pub tags: Vec<String>,
    pub suspended: bool,
    pub schedule: Schedule,
}

#[derive(Default)]
pub struct Search<'a> {
    pub deck: Option<i64>,
    /// Part of the front. Cards whose front is exactly this come first.
    pub front: &'a str,
    /// Only cards that have a field with this name.
    pub with_field: Option<&'a str>,
    pub suspended: bool,
    pub limit: i64,
    pub offset: i64,
}

/// What is known about one word: the status set by hand, and the cards that have it in front.
pub struct WordCards {
    pub set: Option<String>,
    pub cards: i64,
    pub mature: i64,
}

pub struct Store(Connection);

fn time(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(secs, 0).single().unwrap_or_default()
}

fn start_of_today(now: DateTime<Utc>) -> i64 {
    let midnight = now.with_timezone(&Local).date_naive().and_hms_opt(0, 0, 0);
    midnight
        .and_then(|t| t.and_local_timezone(Local).earliest())
        .map_or_else(|| now.timestamp() - 86_400, |t| t.timestamp())
}

fn fsrs_card(s: &Schedule) -> Card {
    let mut card = Card::new();
    card.due = time(s.due);
    card.stability = s.stability;
    card.difficulty = s.difficulty;
    card.elapsed_days = s.elapsed_days;
    card.scheduled_days = s.scheduled_days;
    card.reps = s.reps;
    card.lapses = s.lapses;
    card.state = match s.state {
        1 => State::Learning,
        2 => State::Review,
        3 => State::Relearning,
        _ => State::New,
    };
    card.last_review = time(s.last_review);
    card
}

/// The schedule a card would get if it were answered with `rating` now.
pub fn answered(s: &Schedule, rating: Rating, now: DateTime<Utc>) -> Schedule {
    let card = FSRS::default().next(fsrs_card(s), now, rating).card;
    Schedule {
        state: card.state as u8,
        due: card.due.timestamp(),
        stability: card.stability,
        difficulty: card.difficulty,
        elapsed_days: card.elapsed_days,
        scheduled_days: card.scheduled_days,
        reps: card.reps,
        lapses: card.lapses,
        last_review: card.last_review.timestamp(),
    }
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir.join("media"))?;
        let db = Connection::open(dir.join("hondana.sqlite"))?;
        Self::init(db)
    }

    fn init(db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(SCHEMA)?;
        // The reader once kept its word statuses under another name for the language, apart
        // from the words page and the imports. One name now; a status already kept under it wins.
        db.execute_batch(
            "INSERT OR IGNORE INTO word_status (language, word, reading, state, at)
                 SELECT 'ja', word, reading, state, at FROM word_status WHERE language = 'japanese';
             DELETE FROM word_status WHERE language = 'japanese';
             INSERT OR IGNORE INTO word_origin (language, word, origin)
                 SELECT 'ja', word, origin FROM word_origin WHERE language = 'japanese';
             DELETE FROM word_origin WHERE language = 'japanese';",
        )?;
        Ok(Self(db))
    }

    /// For modules that need their own queries.
    pub(crate) fn db(&self) -> &Connection {
        &self.0
    }

    /// Add a card, or update the one from the same source. A card already reviewed here
    /// keeps its own schedule.
    pub fn upsert(&self, card: &NewCard) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO decks (name) VALUES (?1)",
            [&card.deck],
        )?;
        let deck: i64 =
            self.0
                .query_row("SELECT id FROM decks WHERE name = ?1", [&card.deck], |r| {
                    r.get(0)
                })?;
        let fields = serde_json::to_string(&card.fields)?;
        let tags = serde_json::to_string(&card.tags)?;
        self.0.execute(
            "INSERT INTO cards (deck_id, source, fields, tags, suspended) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(source) DO UPDATE SET deck_id = ?1, fields = ?3, tags = ?4, suspended = ?5",
            params![deck, card.source, fields, tags, card.suspended],
        )?;
        let (id, reviews): (i64, i64) = self.0.query_row(
            "SELECT id, (SELECT COUNT(*) FROM reviews WHERE card_id = cards.id) FROM cards WHERE source = ?1",
            [&card.source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if reviews == 0 {
            self.save_schedule(id, &card.schedule)?;
        }
        Ok(())
    }

    fn save_schedule(&self, id: i64, s: &Schedule) -> Result<()> {
        self.0.execute(
            "UPDATE cards SET state = ?2, due = ?3, stability = ?4, difficulty = ?5, elapsed_days = ?6,
             scheduled_days = ?7, reps = ?8, lapses = ?9, last_review = ?10 WHERE id = ?1",
            params![
                id, s.state, s.due, s.stability, s.difficulty, s.elapsed_days, s.scheduled_days,
                s.reps, s.lapses, s.last_review
            ],
        )?;
        Ok(())
    }

    fn new_left_today(&self, deck: i64, now: DateTime<Utc>) -> Result<i64> {
        let left: i64 = self.0.query_row(
            "SELECT new_per_day - (SELECT COUNT(*) FROM reviews r JOIN cards c ON c.id = r.card_id
                 WHERE c.deck_id = ?1 AND r.state_before = 0 AND r.at >= ?2)
             FROM decks WHERE id = ?1",
            params![deck, start_of_today(now)],
            |r| r.get(0),
        )?;
        Ok(left.max(0))
    }

    pub fn decks(&self, now: DateTime<Utc>) -> Result<Vec<Deck>> {
        let mut query = self.0.prepare(
            "SELECT d.id, d.name,
                 COALESCE(SUM(c.suspended = 0 AND c.state = 0), 0),
                 COALESCE(SUM(c.suspended = 0 AND c.state IN (1, 3)), 0),
                 COALESCE(SUM(c.suspended = 0 AND c.state = 2 AND c.due <= ?1), 0),
                 COUNT(c.id)
             FROM decks d LEFT JOIN cards c ON c.deck_id = d.id GROUP BY d.id ORDER BY d.name",
        )?;
        let mut decks = query
            .query_map([now.timestamp()], |r| {
                Ok(Deck {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    new: r.get(2)?,
                    learning: r.get(3)?,
                    due: r.get(4)?,
                    total: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for deck in &mut decks {
            deck.new = deck.new.min(self.new_left_today(deck.id, now)?);
        }
        Ok(decks)
    }

    fn pick(&self, filter: &str, deck: i64, limit: i64) -> Result<Option<i64>> {
        let sql = format!(
            "SELECT id FROM cards WHERE deck_id = ?1 AND suspended = 0 AND {filter} LIMIT 1"
        );
        Ok(self
            .0
            .query_row(&sql, params![deck, limit], |r| r.get(0))
            .optional()?)
    }

    /// The card to show next: learning cards that are due, then reviews, then new cards.
    pub fn next(&self, deck: i64, now: DateTime<Utc>) -> Result<Option<Stored>> {
        let secs = now.timestamp();
        let learning = "state IN (1, 3) AND due <= ?2 ORDER BY due";
        let mut id = self.pick(learning, deck, secs)?;
        if id.is_none() {
            id = self.pick("state = 2 AND due <= ?2 ORDER BY due", deck, secs)?;
        }
        if id.is_none() && self.new_left_today(deck, now)? > 0 {
            id = self.pick("state = 0 AND ?2 > 0 ORDER BY id", deck, secs)?;
        }
        if id.is_none() {
            id = self.pick(learning, deck, secs + LEARN_AHEAD_SECS)?;
        }
        id.map(|id| self.card(id)).transpose()
    }

    pub fn card(&self, id: i64) -> Result<Stored> {
        let row = self.0.query_row(
            "SELECT fields, tags, state, due, stability, difficulty, elapsed_days, scheduled_days,
                    reps, lapses, last_review FROM cards WHERE id = ?1",
            [id],
            |r| {
                let fields: String = r.get(0)?;
                let tags: String = r.get(1)?;
                let schedule = Schedule {
                    state: r.get(2)?,
                    due: r.get(3)?,
                    stability: r.get(4)?,
                    difficulty: r.get(5)?,
                    elapsed_days: r.get(6)?,
                    scheduled_days: r.get(7)?,
                    reps: r.get(8)?,
                    lapses: r.get(9)?,
                    last_review: r.get(10)?,
                };
                Ok((fields, tags, schedule))
            },
        );
        let (fields, tags, schedule) = row.with_context(|| format!("no card {id}"))?;
        Ok(Stored {
            id,
            fields: serde_json::from_str(&fields)?,
            tags: serde_json::from_str(&tags)?,
            schedule,
        })
    }

    pub fn review(&mut self, id: i64, rating: Rating, now: DateTime<Utc>) -> Result<()> {
        let before = self.card(id)?.schedule;
        let after = answered(&before, rating, now);
        let tx = self.0.unchecked_transaction()?;
        self.save_schedule(id, &after)?;
        tx.execute(
            "INSERT INTO reviews (card_id, rating, state_before, at) VALUES (?1, ?2, ?3, ?4)",
            params![id, rating as u8, before.state, now.timestamp()],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// What the card API needs.
impl Store {
    pub fn deck_names(&self) -> Result<Vec<(i64, String)>> {
        let mut query = self.0.prepare("SELECT id, name FROM decks ORDER BY id")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The deck with this name, whatever its letter case, made if there is none.
    pub fn add_deck(&self, name: &str) -> Result<(i64, String)> {
        let lower = name.to_lowercase();
        if let Some(deck) = self
            .deck_names()?
            .into_iter()
            .find(|(_, n)| n.to_lowercase() == lower)
        {
            return Ok(deck);
        }
        self.0
            .execute("INSERT INTO decks (name) VALUES (?1)", [name])?;
        Ok((self.0.last_insert_rowid(), name.to_owned()))
    }

    /// Delete a deck with its cards and their review history. False if there is no such deck.
    pub fn delete_deck(&mut self, id: i64) -> Result<bool> {
        let tx = self.0.transaction()?;
        tx.execute(
            "DELETE FROM reviews WHERE card_id IN (SELECT id FROM cards WHERE deck_id = ?1)",
            [id],
        )?;
        tx.execute("DELETE FROM cards WHERE deck_id = ?1", [id])?;
        let found = tx.execute("DELETE FROM decks WHERE id = ?1", [id])? > 0;
        tx.commit()?;
        Ok(found)
    }

    /// A new card made here. None if there is no such deck.
    pub fn add_card(
        &self,
        deck: i64,
        fields: &Fields,
        tags: &[String],
        suspended: bool,
    ) -> Result<Option<i64>> {
        let added = self.0.execute(
            "INSERT INTO cards (deck_id, fields, tags, suspended)
             SELECT id, ?2, ?3, ?4 FROM decks WHERE id = ?1",
            params![
                deck,
                serde_json::to_string(fields)?,
                serde_json::to_string(tags)?,
                suspended
            ],
        )?;
        Ok((added > 0).then(|| self.0.last_insert_rowid()))
    }

    pub fn search(&self, search: &Search) -> Result<Vec<Listed>> {
        let mut query = self.0.prepare(
            "SELECT c.id, c.deck_id, d.name,
                    COALESCE(json_extract(c.fields, '$[0][1]'), ''), c.tags, c.suspended,
                    c.state, c.due, c.stability, c.difficulty, c.elapsed_days, c.scheduled_days,
                    c.reps, c.lapses, c.last_review
             FROM cards c JOIN decks d ON d.id = c.deck_id
             WHERE (?1 IS NULL OR c.deck_id = ?1)
               AND (?2 = '' OR instr(json_extract(c.fields, '$[0][1]'), ?2) > 0)
               AND (?3 IS NULL OR EXISTS
                    (SELECT 1 FROM json_each(c.fields) f WHERE json_extract(f.value, '$[0]') = ?3))
               AND (?4 OR c.suspended = 0)
             ORDER BY json_extract(c.fields, '$[0][1]') IS NOT ?2, c.id
             LIMIT ?5 OFFSET ?6",
        )?;
        let rows = query.query_map(
            params![
                search.deck,
                search.front,
                search.with_field,
                search.suspended,
                search.limit,
                search.offset
            ],
            |r| {
                let tags: String = r.get(4)?;
                Ok(Listed {
                    id: r.get(0)?,
                    deck_id: r.get(1)?,
                    deck: r.get(2)?,
                    front: r.get(3)?,
                    tags: serde_json::from_str(&tags).unwrap_or_default(),
                    suspended: r.get(5)?,
                    schedule: Schedule {
                        state: r.get(6)?,
                        due: r.get(7)?,
                        stability: r.get(8)?,
                        difficulty: r.get(9)?,
                        elapsed_days: r.get(10)?,
                        scheduled_days: r.get(11)?,
                        reps: r.get(12)?,
                        lapses: r.get(13)?,
                        last_review: r.get(14)?,
                    },
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn note(&self, id: i64) -> Result<Option<(Fields, Vec<String>)>> {
        let row: Option<(String, String)> = self
            .0
            .query_row("SELECT fields, tags FROM cards WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        row.map(|(fields, tags)| Ok((serde_json::from_str(&fields)?, serde_json::from_str(&tags)?)))
            .transpose()
    }

    /// Change a card's text. Its schedule stays.
    pub fn set_note(&self, id: i64, fields: &Fields, tags: &[String]) -> Result<()> {
        self.0.execute(
            "UPDATE cards SET fields = ?2, tags = ?3 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(fields)?,
                serde_json::to_string(tags)?
            ],
        )?;
        Ok(())
    }

    /// `front` is the word as a card field holds it. A card is mature when it is in review
    /// with a stability of at least `mature_days`.
    pub fn word_cards(
        &self,
        language: &str,
        word: &str,
        front: &str,
        mature_days: f64,
    ) -> Result<WordCards> {
        let set = self
            .0
            .prepare_cached("SELECT state FROM word_status WHERE language = ?1 AND word = ?2")?
            .query_row([language, word], |r| r.get(0))
            .optional()?;
        let (cards, mature) = self
            .0
            .prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM(state = 2 AND stability >= ?2), 0)
                 FROM cards WHERE json_extract(fields, '$[0][1]') = ?1",
            )?
            .query_row(params![front, mature_days], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(WordCards { set, cards, mature })
    }

    /// Set a word's status by hand, or with None take it back.
    pub fn set_word(
        &self,
        language: &str,
        word: &str,
        reading: &str,
        state: Option<&str>,
    ) -> Result<()> {
        match state {
            Some(state) => {
                self.0.execute(
                    "INSERT INTO word_status (language, word, reading, state, at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (language, word) DO UPDATE SET reading = ?3, state = ?4, at = ?5",
                    params![language, word, reading, state, Utc::now().timestamp()],
                )?;
                self.0.execute(
                    "DELETE FROM word_origin WHERE language = ?1 AND word = ?2",
                    [language, word],
                )?;
            }
            None => {
                self.0.execute(
                    "DELETE FROM word_status WHERE language = ?1 AND word = ?2",
                    [language, word],
                )?;
                self.0.execute(
                    "INSERT OR REPLACE INTO word_origin VALUES (?1, ?2, 'cleared')",
                    [language, word],
                )?;
            }
        }
        Ok(())
    }

    /// Set or take back many words at once, all or none.
    pub fn set_all(
        &self,
        language: &str,
        words: &[(&str, &str)],
        state: Option<&str>,
    ) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        for (word, reading) in words {
            // A reading already there stays when the list gives none.
            let kept: Option<String> = tx
                .prepare_cached(
                    "SELECT reading FROM word_status WHERE language = ?1 AND word = ?2",
                )?
                .query_row([language, word], |r| r.get(0))
                .optional()?;
            let kept = kept.unwrap_or_default();
            let reading = if reading.is_empty() { &kept } else { *reading };
            self.set_word(language, word, reading, state)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Replace what an earlier import brought with `words`, given as word, reading and state.
    /// What was set or taken back by hand stays, and so does what the cards already say.
    /// Returns how many words got a status.
    pub fn import_words(
        &self,
        language: &str,
        words: &[(String, String, &str)],
        front: impl Fn(&str) -> String,
        mature_days: f64,
    ) -> Result<usize> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM word_status WHERE language = ?1 AND word IN
                 (SELECT word FROM word_origin WHERE language = ?1 AND origin = 'manatan')",
            [language],
        )?;
        tx.execute(
            "DELETE FROM word_origin WHERE language = ?1 AND origin = 'manatan'",
            [language],
        )?;
        let mut imported = 0;
        for (word, reading, state) in words {
            let by_hand: bool = tx
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM word_status WHERE language = ?1 AND word = ?2)
                         OR EXISTS (SELECT 1 FROM word_origin WHERE language = ?1 AND word = ?2)",
                )?
                .query_row([language, word], |r| r.get(0))?;
            if by_hand {
                continue;
            }
            let found = self.word_cards(language, word, &front(word), mature_days)?;
            let said = match found {
                _ if found.mature > 0 => Some("known"),
                _ if found.cards > 0 => Some("learning"),
                _ => None,
            };
            if said == Some(*state) {
                continue;
            }
            // Dated 1970: an imported word was not learned today.
            tx.execute(
                "INSERT INTO word_status (language, word, reading, state, at)
                 VALUES (?1, ?2, ?3, ?4, 0)",
                params![language, word, reading, state],
            )?;
            tx.execute(
                "INSERT INTO word_origin VALUES (?1, ?2, 'manatan')",
                [language, word],
            )?;
            imported += 1;
        }
        tx.commit()?;
        Ok(imported)
    }

    /// Statuses that were set, as word, reading, state and whether an import set it.
    pub fn set_words(&self, language: &str) -> Result<Vec<(String, String, String, bool)>> {
        let mut query = self.0.prepare(
            "SELECT s.word, s.reading, s.state, o.origin IS NOT NULL FROM word_status s
             LEFT JOIN word_origin o ON o.language = s.language AND o.word = s.word
             WHERE s.language = ?1",
        )?;
        let rows = query
            .query_map([language], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Words with a card, as the card field holds them, with a reading and whether one is mature.
    pub fn card_words(&self, mature_days: f64) -> Result<Vec<(String, String, bool)>> {
        let mut query = self.0.prepare(
            "SELECT json_extract(fields, '$[0][1]'),
                    COALESCE(MAX((SELECT json_extract(f.value, '$[1]') FROM json_each(cards.fields) f
                                  WHERE json_extract(f.value, '$[0]') = 'ExpressionReading')), ''),
                    MAX(state = 2 AND stability >= ?1)
             FROM cards WHERE json_extract(fields, '$[0][0]') = 'Expression'
             GROUP BY 1",
        )?;
        let rows = query
            .query_map([mature_days], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Sentence cards (those with a tag ending in "-sentence"), newest first, as the first
    /// field holds the sentence and whether the card is mature.
    pub fn sentence_cards(&self, mature_days: f64) -> Result<Vec<(String, bool)>> {
        let mut query = self.0.prepare(
            "SELECT COALESCE(json_extract(fields, '$[0][1]'), ''), state = 2 AND stability >= ?1
             FROM cards
             WHERE EXISTS (SELECT 1 FROM json_each(cards.tags) WHERE value LIKE '%-sentence')
             ORDER BY id DESC",
        )?;
        let rows = query
            .query_map([mature_days], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

/// A page of a manga, as the reader names it.
#[derive(Clone, Copy)]
pub struct PageKey<'a> {
    pub manga: &'a str,
    pub chapter: &'a str,
    pub page: usize,
}

#[derive(Serialize)]
pub struct Collected {
    pub term: String,
    pub reading: String,
    pub gloss: String,
}

#[derive(Serialize)]
pub struct Day {
    pub date: String,
    pub pages: i64,
    pub collected: i64,
}

#[derive(Serialize)]
pub struct Recent {
    pub m: String,
    pub c: String,
    pub p: i64,
    pub title: String,
    pub chapter: String,
    /// Unix seconds.
    pub at: i64,
}

fn day(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&Local).date_naive()
}

/// What the word-tapping reader keeps: recognised pages, pages read and words collected.
impl Store {
    pub fn ocr(&self, at: PageKey) -> Result<Option<String>> {
        Ok(self
            .0
            .prepare_cached(
                "SELECT ocr FROM ocr_pages WHERE manga = ?1 AND chapter = ?2 AND page = ?3",
            )?
            .query_row(params![at.manga, at.chapter, at.page as i64], |r| r.get(0))
            .optional()?)
    }

    pub fn save_ocr(&self, at: PageKey, ocr: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO ocr_pages (manga, chapter, page, ocr) VALUES (?1, ?2, ?3, ?4)",
            params![at.manga, at.chapter, at.page as i64, ocr],
        )?;
        Ok(())
    }

    /// The words to learn found on a recognised page, once per place they are printed.
    pub fn save_page_words(&self, at: PageKey, words: &[&str]) -> Result<()> {
        self.0.execute(
            "UPDATE ocr_pages SET words = ?4
             WHERE manga = ?1 AND chapter = ?2 AND page = ?3 AND words <> ?4",
            params![
                at.manga,
                at.chapter,
                at.page as i64,
                serde_json::to_string(words)?
            ],
        )?;
        Ok(())
    }

    /// Reading a page again the same day does not count again.
    pub fn record_read(
        &self,
        at: PageKey,
        title: &str,
        chapter_name: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO pages_read (day, manga, chapter, page, title, chapter_name, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (day, manga, chapter, page)
             DO UPDATE SET title = ?5, chapter_name = ?6, at = ?7",
            params![
                day(today(now)),
                at.manga,
                at.chapter,
                at.page as i64,
                title,
                chapter_name,
                now.timestamp_millis()
            ],
        )?;
        Ok(())
    }

    pub fn record_collected(
        &self,
        at: PageKey,
        word: &Collected,
        now: DateTime<Utc>,
    ) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO words_collected
             (manga, chapter, term, reading, gloss, day, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                at.manga,
                at.chapter,
                word.term,
                word.reading,
                word.gloss,
                day(today(now)),
                now.timestamp_millis()
            ],
        )?;
        Ok(())
    }

    /// How many pages of a chapter have been read, and the words on those of them that were
    /// recognised.
    pub fn chapter_read(&self, manga: &str, chapter: &str) -> Result<(i64, Vec<String>)> {
        let pages = self.0.query_row(
            "SELECT COUNT(DISTINCT page) FROM pages_read WHERE manga = ?1 AND chapter = ?2",
            [manga, chapter],
            |r| r.get(0),
        )?;
        let mut query = self.0.prepare(
            "SELECT w.value FROM ocr_pages o, json_each(o.words) w
             WHERE o.manga = ?1 AND o.chapter = ?2 AND o.page IN
                 (SELECT page FROM pages_read WHERE manga = ?1 AND chapter = ?2)",
        )?;
        let words = query
            .query_map([manga, chapter], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok((pages, words))
    }

    /// Words set as known by hand since this chapter was first read.
    pub fn marked_known(&self, language: &str, manga: &str, chapter: &str) -> Result<Vec<String>> {
        let mut query = self.0.prepare(
            "SELECT word FROM word_status WHERE language = ?1 AND state = 'known' AND at >=
                 (SELECT MIN(at) / 1000 FROM pages_read WHERE manga = ?2 AND chapter = ?3)",
        )?;
        let words = query
            .query_map([language, manga, chapter], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(words)
    }

    pub fn collected(&self, manga: &str, chapter: &str) -> Result<Vec<Collected>> {
        let mut query = self.0.prepare(
            "SELECT term, reading, gloss FROM words_collected
             WHERE manga = ?1 AND chapter = ?2 ORDER BY at, rowid",
        )?;
        let words = query
            .query_map([manga, chapter], |r| {
                Ok(Collected {
                    term: r.get(0)?,
                    reading: r.get(1)?,
                    gloss: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(words)
    }

    /// The last `count` days, oldest first.
    pub fn days(&self, count: u64, now: DateTime<Utc>) -> Result<Vec<Day>> {
        let mut query = self.0.prepare(
            "SELECT (SELECT COUNT(*) FROM (SELECT DISTINCT manga, chapter, page FROM pages_read
                         WHERE day = ?1)),
                    (SELECT COUNT(*) FROM words_collected WHERE day = ?1)",
        )?;
        (0..count)
            .rev()
            .map(|ago| {
                let date = day(today(now) - Days::new(ago));
                let (pages, collected) =
                    query.query_row([&date], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(Day {
                    date,
                    pages,
                    collected,
                })
            })
            .collect()
    }

    /// Days in a row with a page read, ending today or yesterday.
    pub fn streak(&self, now: DateTime<Utc>) -> Result<i64> {
        let mut query = self
            .0
            .prepare("SELECT DISTINCT day FROM pages_read WHERE day <= ?1 ORDER BY day DESC")?;
        let mut rows = query.query([day(today(now))])?;
        let mut expected = today(now);
        let mut streak = 0;
        while let Some(row) = rows.next()? {
            let read: String = row.get(0)?;
            if streak == 0 && read != day(expected) {
                expected = expected - Days::new(1);
            }
            if read != day(expected) {
                break;
            }
            streak += 1;
            expected = expected - Days::new(1);
        }
        Ok(streak)
    }

    /// Where each manga was last read, newest first. Manga named `m:` came from Manatan, which
    /// is gone: their pages cannot be opened, so they are left out here (their reading still
    /// counts in the days and the streak).
    pub fn recent(&self, limit: i64) -> Result<Vec<Recent>> {
        // SQLite takes the other columns from the row that has the MAX.
        let mut query = self.0.prepare(
            "SELECT manga, chapter, page, title, chapter_name, MAX(at) AS last FROM pages_read
             WHERE manga NOT LIKE 'm:%' GROUP BY manga ORDER BY last DESC LIMIT ?1",
        )?;
        let rows = query
            .query_map([limit], |r| {
                Ok(Recent {
                    m: r.get(0)?,
                    c: r.get(1)?,
                    p: r.get(2)?,
                    title: r.get(3)?,
                    chapter: r.get(4)?,
                    at: r.get::<_, i64>(5)? / 1000,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Words marked known by hand today.
    pub fn known_today(&self, language: &str, now: DateTime<Utc>) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT COUNT(*) FROM word_status WHERE language = ?1 AND state = 'known' AND at >= ?2",
            params![language, start_of_today(now)],
            |r| r.get(0),
        )?)
    }

    /// How many words are known and being learned. A status set by hand wins over the cards.
    pub fn word_totals(&self, language: &str, mature_days: f64) -> Result<(i64, i64)> {
        Ok(self.0.query_row(
            "SELECT COALESCE(SUM(s = 'known'), 0), COALESCE(SUM(s = 'learning'), 0) FROM (
                 SELECT state AS s FROM word_status WHERE language = ?1
                 UNION ALL
                 SELECT IIF(MAX(state = 2 AND stability >= ?2), 'known', 'learning') FROM cards
                 WHERE json_extract(fields, '$[0][0]') = 'Expression'
                   AND json_extract(fields, '$[0][1]') NOT IN
                       (SELECT word FROM word_status WHERE language = ?1)
                 GROUP BY json_extract(fields, '$[0][1]'))",
            params![language, mature_days],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn card(source: &str, schedule: Schedule) -> NewCard {
        NewCard {
            deck: "Test".into(),
            source: source.into(),
            fields: vec![("Expression".into(), "本".into())],
            tags: vec![],
            suspended: false,
            schedule,
        }
    }

    #[test]
    fn continue_reading_skips_manga_from_manatan() {
        let store = store();
        let now = Utc::now();
        let at = |manga: &'static str| PageKey {
            manga,
            chapter: "1",
            page: 0,
        };
        store
            .record_read(at("s:5"), "New", "Ch 1", now - chrono::Duration::hours(2))
            .unwrap();
        store.record_read(at("m:123"), "Old", "Ch 9", now).unwrap();
        let recent = store.recent(5).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].m, "s:5");
        assert_eq!(store.streak(now).unwrap(), 1);
        assert_eq!(store.days(1, now).unwrap()[0].pages, 2);
    }

    #[test]
    fn words_kept_under_the_old_language_name_are_moved() {
        let dir = std::env::temp_dir().join(format!("hondana-lang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let store = Store::open(&dir).unwrap();
            let put = |language: &str, word: &str, state: &str| {
                store
                    .db()
                    .execute(
                        "INSERT INTO word_status (language, word, reading, state, at)
                         VALUES (?1, ?2, '', ?3, 1)",
                        [language, word, state],
                    )
                    .unwrap();
            };
            put("japanese", "猫", "known");
            put("japanese", "犬", "learning");
            put("ja", "犬", "known");
        }
        // Opening again does the move, and doing it twice changes nothing more.
        for _ in 0..2 {
            let store = Store::open(&dir).unwrap();
            let mut found: Vec<(String, String)> = store
                .set_words("ja")
                .unwrap()
                .into_iter()
                .map(|(word, _, state, _)| (word, state))
                .collect();
            found.sort();
            assert_eq!(
                found,
                [
                    ("犬".to_owned(), "known".to_owned()),
                    ("猫".to_owned(), "known".to_owned())
                ]
            );
            let left: i64 = store
                .db()
                .query_row(
                    "SELECT COUNT(*) FROM word_status WHERE language = 'japanese'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left, 0);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn answering_moves_the_card_into_the_future() {
        let mut store = store();
        store.upsert(&card("a", Schedule::default())).unwrap();
        let now = Utc::now();
        let id = store.next(1, now).unwrap().unwrap().id;
        store.review(id, Rating::Easy, now).unwrap();
        assert!(store.card(id).unwrap().schedule.due > now.timestamp());
        assert!(store.next(1, now).unwrap().is_none());
    }

    #[test]
    fn new_cards_stop_at_the_daily_limit() {
        let mut store = store();
        for n in 0..25 {
            store
                .upsert(&card(&n.to_string(), Schedule::default()))
                .unwrap();
        }
        let now = Utc::now();
        assert_eq!(store.decks(now).unwrap()[0].new, 20);
        for _ in 0..20 {
            let id = store.next(1, now).unwrap().unwrap().id;
            store.review(id, Rating::Easy, now).unwrap();
        }
        assert!(store.next(1, now).unwrap().is_none());
    }

    #[test]
    fn importing_again_keeps_reviews_done_here() {
        let mut store = store();
        store.upsert(&card("a", Schedule::default())).unwrap();
        store.review(1, Rating::Good, Utc::now()).unwrap();
        let due = store.card(1).unwrap().schedule.due;
        store.upsert(&card("a", Schedule::default())).unwrap();
        assert_eq!(store.card(1).unwrap().schedule.due, due);
    }
}
