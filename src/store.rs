//! Cards, decks and review history in one SQLite file, scheduled with FSRS.

use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Local, TimeZone, Utc};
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
