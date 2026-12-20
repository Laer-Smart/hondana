//! The card API that Manatan add-ons use, under /api/v1/srs.
//!
//! Request and response shapes follow what the add-ons read. There is one collection and
//! one note type, and a card's first field is what Manatan calls its sort field.

use std::collections::BTreeMap;
use std::path::Path as FsPath;
use std::sync::MutexGuard;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::render::is_media_name;
use crate::store::{Fields, Listed, Search, Store, WordCards};
use crate::web::{Failure, Shared};

const COLLECTION: i64 = 1;
const NOTE_TYPE: i64 = 1;
const NOTE_TYPE_NAME: &str = "Manatan-NoteType";
/// The order fields are kept in. The first one is the card's front.
const FIELDS: [&str; 22] = [
    "Expression",
    "ExpressionFurigana",
    "ExpressionReading",
    "ExpressionAudio",
    "SelectionText",
    "MainDefinition",
    "Sentence",
    "SentenceFurigana",
    "SentenceTranslation",
    "SentenceAudio",
    "Picture",
    "Glossary",
    "Hint",
    "IsWordAndSentenceCard",
    "IsClickCard",
    "IsSentenceCard",
    "IsAudioCard",
    "PitchPosition",
    "PitchCategories",
    "Frequency",
    "FreqSort",
    "MiscInfo",
];
/// Page pictures and short sound clips are far below this.
const MAX_UPLOAD: usize = 25 * 1024 * 1024;
const MAX_PAGE: i64 = 1_000;
/// Made when there is no deck to put a card in: Manatan always has one.
const DEFAULT_DECK: &str = "Default";
/// The add-ons keep this deck apart, so it never counts as the deck for new cards.
const PAPERBACK_DECK: &str = "paperback";

type Reply = Result<Response, Failure>;

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/api/v1/srs/collections/active", get(active_collection))
        .route(
            "/api/v1/srs/collections/{col}/decks",
            get(decks).post(add_deck),
        )
        .route(
            "/api/v1/srs/collections/{col}/decks/{deck}",
            delete(delete_deck),
        )
        .route("/api/v1/srs/collections/{col}/note-types", get(note_types))
        .route(
            "/api/v1/srs/collections/{col}/media/{name}",
            put(upload)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD))
                .get(download),
        )
        .route("/api/v1/srs/cards", get(search))
        .route("/api/v1/srs/cards/{id}/note", get(note).patch(change_note))
        .route("/api/v1/srs/decks/{deck}/cards/language", post(create))
        .route(
            "/api/v1/srs/word-status/language",
            get(word_status).merge(put(set_word_status)),
        )
        .route_layer(middleware::from_fn(same_site))
}

/// Whether a browser sent this for a page from somewhere else. Add-ons send neither header.
fn from_another_site(headers: &HeaderMap) -> bool {
    let value = |name| headers.get(name).map(|v| v.to_str().unwrap_or("?"));
    // The browser's own verdict, which a page cannot set. Trusted over comparing names: behind a
    // proxy that rewrites Host, the page's address and ours differ.
    if let Some(site) = value("sec-fetch-site") {
        return !matches!(site, "same-origin" | "none");
    }
    value(header::ORIGIN.as_str()).is_some_and(|origin| {
        let from = origin.split_once("://").map(|(_, host)| host);
        from.is_none() || from != value(header::HOST.as_str())
    })
}

/// Writes are already out of reach of a plain cross-site request: they take PUT, PATCH,
/// DELETE or a JSON body, which a browser only sends after asking, and we never say yes.
/// This also turns away anything a browser marks as coming from another site.
pub(crate) async fn same_site(request: Request, next: Next) -> Response {
    if from_another_site(request.headers()) {
        return error(StatusCode::FORBIDDEN, "request from another site");
    }
    next.run(request).await
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "not found")
}

fn bad(message: &str) -> Response {
    error(StatusCode::BAD_REQUEST, message)
}

fn store(app: &Shared) -> MutexGuard<'_, Store> {
    app.store.lock().expect("store lock")
}

async fn active_collection() -> Response {
    Json(json!({ "id": COLLECTION, "name": "Default" })).into_response()
}

fn deck_json((id, name): (i64, String)) -> Value {
    json!({ "id": id, "name": name, "fullPath": name, "collectionId": COLLECTION })
}

async fn decks(State(app): State<Shared>, Path(col): Path<i64>) -> Reply {
    if col != COLLECTION {
        return Ok(not_found());
    }
    let store = store(&app);
    let mut decks = store.deck_names()?;
    if decks
        .iter()
        .all(|(_, name)| name.to_lowercase() == PAPERBACK_DECK)
    {
        decks.push(store.add_deck(DEFAULT_DECK)?);
    }
    Ok(Json(decks.into_iter().map(deck_json).collect::<Vec<_>>()).into_response())
}

#[derive(Deserialize)]
struct NewDeck {
    name: String,
}

async fn add_deck(
    State(app): State<Shared>,
    Path(col): Path<i64>,
    Json(deck): Json<NewDeck>,
) -> Reply {
    if col != COLLECTION {
        return Ok(not_found());
    }
    let name = deck.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Ok(bad("a deck name is 1 to 200 characters"));
    }
    let deck = store(&app).add_deck(name)?;
    Ok(Json(deck_json(deck)).into_response())
}

async fn delete_deck(State(app): State<Shared>, Path((col, deck)): Path<(i64, i64)>) -> Reply {
    if col != COLLECTION || !store(&app).delete_deck(deck)? {
        return Ok(not_found());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn note_types(Path(col): Path<i64>) -> Response {
    if col != COLLECTION {
        return not_found();
    }
    let fields = FIELDS.map(|name| json!({ "name": name }));
    Json(json!([{ "id": NOTE_TYPE, "name": NOTE_TYPE_NAME, "fields": fields }])).into_response()
}

/// Write a file under `name`, or under a numbered name if other content has that one.
/// Nothing is ever overwritten, so a new upload cannot change an older card.
pub(crate) fn save_media(
    folder: &FsPath,
    name: &str,
    bytes: &[u8],
) -> std::io::Result<Option<String>> {
    static UPLOADS: AtomicU64 = AtomicU64::new(0);
    let number = UPLOADS.fetch_add(1, Ordering::Relaxed);
    // The leading dot keeps the half-written file from ever being served.
    let part = folder.join(format!(".upload-{}-{number}", std::process::id()));
    std::fs::write(&part, bytes)?;
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) => (stem, format!(".{ext}")),
        None => (name, String::new()),
    };
    let mut result = Ok(None);
    for n in 1..100 {
        let candidate = match n {
            1 => name.to_owned(),
            _ => format!("{stem}-{n}{ext}"),
        };
        if !is_media_name(&candidate) {
            break;
        }
        let target = folder.join(&candidate);
        // A hard link fails if the target exists, unlike a rename.
        match std::fs::hard_link(&part, &target) {
            Ok(()) => result = Ok(Some(candidate)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                match std::fs::read(&target) {
                    Ok(there) if there == bytes => result = Ok(Some(candidate)),
                    Ok(_) => continue,
                    Err(e) => result = Err(e),
                }
            }
            Err(e) => result = Err(e),
        }
        break;
    }
    std::fs::remove_file(part)?;
    result
}

async fn upload(
    State(app): State<Shared>,
    Path((col, name)): Path<(i64, String)>,
    bytes: Bytes,
) -> Reply {
    if col != COLLECTION {
        return Ok(not_found());
    }
    if !is_media_name(&name) {
        return Ok(bad(
            "media names are letters, digits, dot, dash and underscore",
        ));
    }
    if bytes.is_empty() {
        return Ok(bad("empty file"));
    }
    match tokio::task::block_in_place(|| save_media(&app.media, &name, &bytes))? {
        Some(name) => Ok(Json(json!({ "name": name })).into_response()),
        None => Ok(error(StatusCode::CONFLICT, "no free name for this file")),
    }
}

async fn download(
    State(app): State<Shared>,
    Path((col, name)): Path<(i64, String)>,
    request: Request,
) -> Response {
    if col != COLLECTION {
        return not_found();
    }
    crate::web::media(State(app), Path(name), request).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct CardQuery {
    collection_id: Option<i64>,
    note_type_id: Option<i64>,
    deck_id: Option<i64>,
    query: String,
    include_suspended: bool,
    limit: Option<i64>,
    offset: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CardRow {
    id: i64,
    deck_id: i64,
    deck_path: String,
    deck_missing: bool,
    note_type_id: i64,
    sort_field: String,
    tags: Vec<String>,
    suspended: bool,
    state: u8,
    due_at: Option<i64>,
    interval_days: Option<i64>,
    difficulty: Option<f64>,
    reps: i32,
    lapses: i32,
}

impl From<Listed> for CardRow {
    fn from(card: Listed) -> Self {
        let s = card.schedule;
        let seen = s.state != 0;
        Self {
            id: card.id,
            deck_id: card.deck_id,
            deck_path: card.deck,
            deck_missing: false,
            note_type_id: NOTE_TYPE,
            sort_field: card.front,
            tags: card.tags,
            suspended: card.suspended,
            state: s.state,
            due_at: seen.then_some(s.due),
            interval_days: seen.then_some(s.scheduled_days),
            difficulty: seen.then_some(s.difficulty),
            reps: s.reps,
            lapses: s.lapses,
        }
    }
}

async fn search(State(app): State<Shared>, Query(q): Query<CardQuery>) -> Reply {
    if q.collection_id.is_some_and(|id| id != COLLECTION)
        || q.note_type_id.is_some_and(|id| id != NOTE_TYPE)
    {
        return Ok(Json(json!([])).into_response());
    }
    let cards = store(&app).search(&Search {
        deck: q.deck_id,
        front: &q.query,
        // Imported cards of other note types have no such field.
        with_field: q.note_type_id.map(|_| FIELDS[0]),
        suspended: q.include_suspended,
        limit: q.limit.unwrap_or(200).clamp(1, MAX_PAGE),
        offset: q.offset.max(0),
    })?;
    Ok(Json(cards.into_iter().map(CardRow::from).collect::<Vec<_>>()).into_response())
}

#[derive(Serialize, Deserialize)]
struct Field {
    name: String,
    value: String,
}

fn note_json(id: i64, fields: Fields, tags: Vec<String>) -> Response {
    let fields: Vec<Field> = fields
        .into_iter()
        .map(|(name, value)| Field { name, value })
        .collect();
    Json(json!({ "cardId": id, "noteTypeId": NOTE_TYPE, "fields": fields, "tags": tags }))
        .into_response()
}

async fn note(State(app): State<Shared>, Path(id): Path<i64>) -> Reply {
    Ok(match store(&app).note(id)? {
        Some((fields, tags)) => note_json(id, fields, tags),
        None => not_found(),
    })
}

#[derive(Deserialize)]
struct NoteChange {
    fields: Vec<Field>,
    tags: Option<Vec<String>>,
}

/// Fields that are not named keep their value.
async fn change_note(
    State(app): State<Shared>,
    Path(id): Path<i64>,
    Json(change): Json<NoteChange>,
) -> Reply {
    let store = store(&app);
    let Some((mut fields, tags)) = store.note(id)? else {
        return Ok(not_found());
    };
    for field in change.fields {
        match fields.iter_mut().find(|(name, _)| *name == field.name) {
            Some((_, value)) => *value = field.value,
            None => fields.push((field.name, field.value)),
        }
    }
    let tags = change.tags.unwrap_or(tags);
    store.set_note(id, &fields, &tags)?;
    Ok(note_json(id, fields, tags))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewNote {
    note_type_id: i64,
    fields: BTreeMap<String, String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    suspend_new_cards: bool,
}

/// All of the note type's fields in its order, then any others that were sent.
fn ordered(mut given: BTreeMap<String, String>) -> Fields {
    let mut fields: Fields = FIELDS
        .iter()
        .map(|&name| (name.to_owned(), given.remove(name).unwrap_or_default()))
        .collect();
    fields.extend(given);
    fields
}

async fn create(
    State(app): State<Shared>,
    Path(deck): Path<i64>,
    Json(new): Json<NewNote>,
) -> Reply {
    if new.note_type_id != NOTE_TYPE {
        return Ok(bad("unknown note type"));
    }
    let fields = ordered(new.fields);
    if fields[0].1.trim().is_empty() {
        return Ok(bad("the first field is empty"));
    }
    let added = store(&app).add_card(deck, &fields, &new.tags, new.suspend_new_cards)?;
    Ok(match added {
        Some(id) => Json(json!({ "id": id, "deckId": deck })).into_response(),
        None => not_found(),
    })
}

/// A word as the add-ons write it into a card field (Python's `html.escape`).
pub(crate) fn escaped(word: &str) -> String {
    word.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// A status set by hand wins. Otherwise the cards decide.
pub(crate) fn knowledge(found: &WordCards) -> &str {
    found.set.as_deref().unwrap_or(match found {
        _ if found.mature > 0 => "known",
        _ if found.cards > 0 => "learning",
        _ => "unknown",
    })
}

fn status(store: &Store, language: &str, word: &str, mature_days: f64) -> anyhow::Result<Response> {
    let found = store.word_cards(language, word, &escaped(word), mature_days)?;
    let state = knowledge(&found);
    Ok(Json(json!({
        "word": word,
        "knowledgeState": state,
        "known": state == "known",
        "cardCount": found.cards,
    }))
    .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusQuery {
    language: String,
    collection_id: Option<i64>,
    word: String,
    min_stability_days: Option<f64>,
}

pub(crate) const MATURE_DAYS: f64 = 21.0;

async fn word_status(State(app): State<Shared>, Query(q): Query<StatusQuery>) -> Reply {
    if q.collection_id.is_some_and(|id| id != COLLECTION) {
        return Ok(not_found());
    }
    let days = q.min_stability_days.unwrap_or(MATURE_DAYS);
    Ok(status(&store(&app), &q.language, &q.word, days)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusChange {
    language: String,
    collection_id: Option<i64>,
    word: String,
    #[serde(default)]
    reading: String,
    knowledge_state: String,
    min_stability_days: Option<f64>,
}

async fn set_word_status(State(app): State<Shared>, Json(change): Json<StatusChange>) -> Reply {
    if change.collection_id.is_some_and(|id| id != COLLECTION) {
        return Ok(not_found());
    }
    let short = |s: &str| s.len() <= 600;
    if change.word.is_empty()
        || !short(&change.word)
        || !short(&change.reading)
        || !short(&change.language)
    {
        return Ok(bad("bad word"));
    }
    let state = match change.knowledge_state.as_str() {
        state @ ("known" | "learning" | "blacklisted") => Some(state),
        "unknown" => None,
        _ => return Ok(bad("unknown knowledge state")),
    };
    let store = store(&app);
    store.set_word(&change.language, &change.word, &change.reading, state)?;
    let days = change.min_stability_days.unwrap_or(MATURE_DAYS);
    Ok(status(&store, &change.language, &change.word, days)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running hondana on an empty data folder.
    struct Server {
        url: String,
        dir: std::path::PathBuf,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    type Answer = (u16, Value);

    impl Server {
        fn start(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("hondana-cards-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let listen = std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|l| l.local_addr())
                .unwrap();
            tokio::spawn(crate::web::serve(dir.clone(), listen, None));
            tokio::task::block_in_place(|| {
                for _ in 0..500 {
                    if std::net::TcpStream::connect(listen).is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });
            let url = format!("http://{listen}/api/v1/srs");
            Self { url, dir }
        }

        fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .allow_non_standard_methods(true)
                .build()
                .into();
            let mut request = ureq::http::Request::builder()
                .method(method)
                .uri(format!("{}{path}", self.url));
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            tokio::task::block_in_place(|| {
                let mut response = agent.run(request.body(body.to_vec()).unwrap()).unwrap();
                let status = response.status().as_u16();
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_UPLOAD as u64)
                    .read_to_vec()
                    .unwrap();
                let value = serde_json::from_slice(&bytes)
                    .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned().into());
                (status, value)
            })
        }

        fn get(&self, path: &str) -> Answer {
            self.send("GET", path, &[], b"")
        }

        fn json(&self, method: &str, path: &str, body: Value) -> Answer {
            let headers = [("content-type", "application/json")];
            self.send(method, path, &headers, body.to_string().as_bytes())
        }
    }

    fn new_card(word: &str) -> Value {
        json!({
            "language": "ja", "noteTypeId": 1, "suspendNewCards": false,
            "tags": ["manatan"],
            "fields": { "MiscInfo": "made up", "Expression": word, "Sentence": "これは<b>本</b>だ" },
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn decks_cards_and_notes() {
        let server = Server::start("cards");
        assert_eq!(server.get("/collections/active").1["id"], 1);
        let decks = server.get("/collections/1/decks").1;
        assert_eq!(decks[0]["fullPath"], "Default");
        let paperback = server.json("POST", "/collections/1/decks", json!({"name": "Paperback"}));
        let again = server.json("POST", "/collections/1/decks", json!({"name": "paperback"}));
        assert_eq!(paperback.1["id"], again.1["id"]);
        let types = server.get("/collections/1/note-types").1;
        assert_eq!(types[0]["name"], NOTE_TYPE_NAME);

        let deck = decks[0]["id"].as_i64().unwrap();
        let path = format!("/decks/{deck}/cards/language");
        for word in ["本棚", "本"] {
            assert_eq!(server.json("POST", &path, new_card(word)).0, 200);
        }
        assert_eq!(
            server
                .json("POST", "/decks/99/cards/language", new_card("本"))
                .0,
            404
        );

        let search = format!(
            "/cards?collectionId=1&noteTypeId=1&deckId={deck}&query=%E6%9C%AC&includeSuspended=true&limit=200&sort=id"
        );
        let cards = server.get(&search).1;
        assert_eq!(cards.as_array().unwrap().len(), 2);
        // The exact match comes first, so a short word is not lost behind longer ones.
        assert_eq!(cards[0]["sortField"], "本");
        assert_eq!(cards[0]["deckMissing"], false);
        assert_eq!(cards[0]["intervalDays"], Value::Null);
        let other = server.get(&format!("/cards?deckId={}", paperback.1["id"]));
        assert_eq!(other.1, json!([]));

        let note_path = format!("/cards/{}/note", cards[0]["id"]);
        let change = json!({"fields": [{"name": "Hint", "value": "h"}], "tags": ["a"]});
        assert_eq!(server.json("PATCH", &note_path, change).0, 200);
        let note = server.get(&note_path).1;
        assert_eq!(
            note["fields"][0],
            json!({"name": "Expression", "value": "本"})
        );
        assert!(
            note["fields"]
                .as_array()
                .unwrap()
                .contains(&json!({"name": "Hint", "value": "h"}))
        );
        assert_eq!(note["tags"], json!(["a"]));
        assert_eq!(server.get("/cards/99/note").0, 404);

        let path = format!("/collections/1/decks/{deck}");
        assert_eq!(server.send("DELETE", &path, &[], b"").0, 204);
        assert_eq!(server.send("DELETE", &path, &[], b"").0, 404);
        assert_eq!(server.get("/cards?includeSuspended=true").1, json!([]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn media_is_stored_and_never_overwritten() {
        let server = Server::start("media");
        let put = |name: &str, bytes: &[u8]| {
            server.send("PUT", &format!("/collections/1/media/{name}"), &[], bytes)
        };
        assert_eq!(put("a.jpg", b"one").1["name"], "a.jpg");
        assert_eq!(put("a.jpg", b"one").1["name"], "a.jpg");
        assert_eq!(put("a.jpg", b"two").1["name"], "a-2.jpg");
        assert_eq!(server.get("/collections/1/media/a.jpg").1, "one");
        assert_eq!(server.get("/collections/1/media/a-2.jpg").1, "two");
        for name in [".env", "..%2Fx", "a%20b", "%E6%9C%AC.jpg"] {
            assert_eq!(put(name, b"x").0, 400, "{name}");
        }
        assert_eq!(put("big.jpg", &vec![0; 3 * 1024 * 1024]).0, 200);
        let folder = server.dir.join("media");
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn too_large_an_upload_is_refused() {
        let server = Server::start("large");
        use std::io::{Read, Write};
        let address = server.url.split('/').nth(2).unwrap();
        let start = tokio::task::block_in_place(|| {
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            let wait = Some(std::time::Duration::from_secs(30));
            stream.set_read_timeout(wait).unwrap();
            stream.set_write_timeout(wait).unwrap();
            let length = MAX_UPLOAD + 1;
            write!(
                stream,
                "PUT /api/v1/srs/collections/1/media/big.jpg HTTP/1.1\r\nHost: localhost\r\nContent-Length: {length}\r\n\r\n"
            )
            .unwrap();
            // The server may stop reading once it has seen too much.
            let _ = stream.write_all(&vec![0; length]);
            let mut start = [0; 12];
            stream.read_exact(&mut start).unwrap();
            start
        });
        assert_eq!(&start, b"HTTP/1.1 413");
        assert!(!server.dir.join("media/big.jpg").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn word_status_follows_cards_and_what_is_set_by_hand() {
        let server = Server::start("words");
        let status = |word: &str| {
            server
                .get(&format!(
                    "/word-status/language?language=ja&collectionId=1&word={word}&minStabilityDays=21"
                ))
                .1
        };
        assert_eq!(status("neko")["knowledgeState"], "unknown");
        let deck = server.get("/collections/1/decks").1[0]["id"].clone();
        server.json(
            "POST",
            &format!("/decks/{deck}/cards/language"),
            new_card("neko"),
        );
        assert_eq!(status("neko")["knowledgeState"], "learning");
        assert_eq!(status("neko")["cardCount"], 1);

        let set = |state: &str| {
            let body = json!({"language": "ja", "collectionId": 1, "deckId": deck, "word": "neko",
                              "knowledgeState": state, "tracked": false, "minStabilityDays": 21});
            server.json("PUT", "/word-status/language", body)
        };
        assert_eq!(set("known").1["knowledgeState"], "known");
        assert_eq!(status("neko")["known"], true);
        assert_eq!(set("blacklisted").1["knowledgeState"], "blacklisted");
        assert_eq!(set("unknown").1["knowledgeState"], "learning");
        assert_eq!(set("nonsense").0, 400);
    }

    #[test]
    fn a_proxy_that_renames_the_host_does_not_lock_the_page_out() {
        let sent = |pairs: &[(&str, &str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.insert(
                    header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    value.parse().unwrap(),
                );
            }
            from_another_site(&headers)
        };
        let proxied = [("host", "127.0.0.1"), ("origin", "https://reader.example")];
        assert!(sent(&proxied), "with no verdict, the names must match");
        for (site, refused) in [
            ("same-origin", false),
            ("same-site", true),
            ("cross-site", true),
        ] {
            let headers = [proxied[0], proxied[1], ("sec-fetch-site", site)];
            assert_eq!(sent(&headers), refused, "{site}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn other_sites_cannot_write() {
        let server = Server::start("sites");
        let body = br#"{"name":"x"}"#;
        let path = "/collections/1/decks";
        // What a page on another site can send without asking first.
        for kind in [
            "text/plain",
            "application/x-www-form-urlencoded",
            "multipart/form-data",
        ] {
            let (status, _) = server.send("POST", path, &[("content-type", kind)], body);
            assert_eq!(status, 415, "{kind}");
        }
        assert_eq!(server.send("POST", path, &[], body).0, 415);
        for headers in [
            ("origin", "https://example.com"),
            ("origin", "null"),
            ("sec-fetch-site", "cross-site"),
        ] {
            let json = [("content-type", "application/json"), headers];
            assert_eq!(server.send("POST", path, &json, body).0, 403, "{headers:?}");
            let upload = server.send("PUT", "/collections/1/media/a.jpg", &[headers], b"x");
            assert_eq!(upload.0, 403, "{headers:?}");
        }
        // A preflight gets no permission.
        assert_ne!(server.send("OPTIONS", path, &[], b"").0 / 100, 2);
        assert_eq!(server.get(path).1.as_array().unwrap().len(), 1);
        assert!(!server.dir.join("media/a.jpg").exists());
    }
}
