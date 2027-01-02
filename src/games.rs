//! Game Boy Advance games: the user's own ROM files under `games/` in the data folder, played
//! in the browser by mGBA (`web/mgba/`, see NOTICE). Saved games are kept in `game-saves/`, so
//! a game goes on from any device. A game is named by its file name, checked before use.
//!
//! - `GET /api/games` lists them: `{games: [{key, title, size, saved, play}]}`
//! - `POST /api/games/upload?name=` adds a ROM sent as `application/octet-stream`
//! - `GET /api/games/rom?g=` is the ROM
//! - `GET /api/games/save?g=` is its saved game (204 when there is none); `POST` keeps a new one

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::novels::{Error, Result, blocking, is_name, keep, part, title_of};
use crate::web::Shared;

/// The largest cartridge a Game Boy Advance can address.
const MAX_ROM: u64 = 32 * 1024 * 1024;
/// The largest saved game is 128 KB, and the emulator adds a few bytes for the clock.
const MAX_SAVE: usize = 256 * 1024;
const HEADER: usize = 192;

#[derive(Serialize, Debug, PartialEq)]
pub(crate) struct Listed {
    key: String,
    title: String,
    size: u64,
    saved: bool,
    play: String,
}

fn is_game(name: &str) -> bool {
    is_name(name)
        && name
            .rsplit_once('.')
            .is_some_and(|(_, e)| e.eq_ignore_ascii_case("gba"))
}

fn folder(data: &Path) -> PathBuf {
    data.join("games")
}

/// Where the ROM called `key` is, if there is one.
fn rom_path(data: &Path, key: &str) -> Result<PathBuf> {
    let path = folder(data).join(key);
    if !is_game(key) || !path.is_file() {
        return Err(Error::not_found());
    }
    Ok(path)
}

fn save_path(data: &Path, key: &str) -> PathBuf {
    data.join("game-saves").join(format!("{key}.sav"))
}

pub(crate) fn shelf(data: &Path) -> Result<Vec<Listed>> {
    let root = folder(data);
    std::fs::create_dir_all(&root)?;
    let mut games: Vec<Listed> = std::fs::read_dir(&root)?
        .flatten()
        .filter_map(|e| {
            let key = e.file_name().into_string().ok().filter(|n| is_game(n))?;
            let about = std::fs::metadata(e.path()).ok().filter(|m| m.is_file())?;
            Some(Listed {
                title: title_of(&key).to_owned(),
                size: about.len(),
                saved: save_path(data, &key).is_file(),
                play: format!("/play?g={}", encoded(&key)),
                key,
            })
        })
        .collect();
    games.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(games)
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Every cartridge has a fixed byte and a checksum in its header.
fn check(path: &Path) -> Result<()> {
    let refuse = |why: &str| Err(Error(StatusCode::UNPROCESSABLE_ENTITY, why.into()));
    let mut head = [0; HEADER];
    let mut file = File::open(path)?;
    if file.metadata()?.len() < HEADER as u64 {
        return refuse("this is not a Game Boy Advance ROM");
    }
    file.read_exact(&mut head)?;
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"7z\xBC\xAF") {
        return refuse("this is an archive: unpack it and add the .gba file inside");
    }
    let sum = head[0xA0..0xBD]
        .iter()
        .fold(0x19_u8, |sum, b| sum.wrapping_add(*b));
    if head[0xB2] != 0x96 || sum.wrapping_add(head[0xBD]) != 0 {
        return refuse("this is not a Game Boy Advance ROM");
    }
    Ok(())
}

fn add(data: &Path, name: &str, bytes: impl Read) -> Result<String> {
    keep(&folder(data), name, "gba", bytes, check)
}

/// Keeps a saved game. The one before it stays beside it as `.bak`.
fn store(data: &Path, key: &str, save: &[u8]) -> Result<()> {
    rom_path(data, key)?;
    if save.is_empty() {
        return Err(Error(StatusCode::BAD_REQUEST, "the save is empty".into()));
    }
    let path = save_path(data, key);
    let root = path.parent().expect("a folder");
    std::fs::create_dir_all(root)?;
    if std::fs::read(&path).is_ok_and(|kept| kept == save) {
        return Ok(());
    }
    let part = part(root);
    let mut file = File::create_new(&part)?;
    file.write_all(save)?;
    file.sync_all()?;
    if path.is_file() {
        std::fs::copy(&path, path.with_extension("bak"))?;
    }
    std::fs::rename(&part, &path)?;
    Ok(())
}

/// Another website cannot send this type without asking first.
fn sent_as_bytes(headers: &HeaderMap) -> Result<()> {
    let kind = headers.get(header::CONTENT_TYPE).map(|v| v.as_bytes());
    if kind == Some(b"application/octet-stream") {
        return Ok(());
    }
    Err(Error(
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "send the file as application/octet-stream".into(),
    ))
}

#[derive(Deserialize)]
struct Which {
    g: String,
}

#[derive(Deserialize)]
struct Upload {
    name: String,
}

async fn list(State(app): State<Shared>) -> Result<Response> {
    blocking(move || Ok(Json(json!({ "games": shelf(&app.data)? })).into_response())).await
}

async fn upload(
    State(app): State<Shared>,
    Query(query): Query<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response> {
    sent_as_bytes(&headers)?;
    blocking(move || {
        let key = add(&app.data, &query.name, body.as_ref())?;
        Ok((StatusCode::CREATED, Json(json!({ "key": key }))).into_response())
    })
    .await
}

fn bytes(body: Vec<u8>, cache: &'static str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CACHE_CONTROL, cache),
    ];
    (headers, body).into_response()
}

async fn rom(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || {
        let rom = std::fs::read(rom_path(&app.data, &which.g)?)?;
        Ok(bytes(rom, "private, max-age=604800"))
    })
    .await
}

async fn saved(State(app): State<Shared>, Query(which): Query<Which>) -> Result<Response> {
    blocking(move || {
        rom_path(&app.data, &which.g)?;
        match std::fs::read(save_path(&app.data, &which.g)) {
            Ok(save) => Ok(bytes(save, "no-store")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((
                StatusCode::NO_CONTENT,
                [(header::CACHE_CONTROL, "no-store")],
            )
                .into_response()),
            Err(e) => Err(e.into()),
        }
    })
    .await
}

async fn save(
    State(app): State<Shared>,
    Query(which): Query<Which>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response> {
    sent_as_bytes(&headers)?;
    blocking(move || {
        store(&app.data, &which.g, &body)?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// The page and files that need the emulator's own browser rules (see the guard in `web.rs`).
pub(crate) fn runs_emulator(path: &str) -> bool {
    path == "/play" || path.starts_with("/mgba/")
}

fn file(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

/// A file of the emulator. Its address has the version in it, so it never changes.
fn emulator(kind: &'static str, body: &'static [u8]) -> Response {
    let headers = [
        (header::CONTENT_TYPE, kind),
        (
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        ),
    ];
    (headers, body).into_response()
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/api/games", get(list))
        .route(
            "/api/games/upload",
            post(upload).layer(DefaultBodyLimit::max(MAX_ROM as usize)),
        )
        .route("/api/games/rom", get(rom))
        .route(
            "/api/games/save",
            get(saved).post(save).layer(DefaultBodyLimit::max(MAX_SAVE)),
        )
        .route_layer(middleware::from_fn(crate::cards_api::same_site))
        .route(
            "/play",
            get(|| async { file("text/html; charset=utf-8", include_str!("web/play.html")) }),
        )
        .route(
            "/play.js",
            get(|| async { file("text/javascript", include_str!("web/play.js")) }),
        )
        .route(
            "/play.css",
            get(|| async { file("text/css", include_str!("web/play.css")) }),
        )
        .route(
            "/game-shelf.js",
            get(|| async { file("text/javascript", include_str!("web/game-shelf.js")) }),
        )
        .route(
            "/game-shelf.css",
            get(|| async { file("text/css", include_str!("web/game-shelf.css")) }),
        )
        .route(
            "/mgba/2.7.1/mgba.wrapper.js",
            get(|| async {
                emulator(
                    "text/javascript",
                    include_bytes!("web/mgba/mgba.wrapper.js"),
                )
            }),
        )
        .route(
            "/mgba/2.7.1/mgba.js",
            get(|| async { emulator("text/javascript", include_bytes!("web/mgba/mgba.js")) }),
        )
        .route(
            "/mgba/2.7.1/mgba.wasm",
            get(|| async { emulator("application/wasm", include_bytes!("web/mgba/mgba.wasm")) }),
        )
        .route(
            "/mgba/2.7.1/mgba.data",
            get(|| async {
                emulator(
                    "application/octet-stream",
                    include_bytes!("web/mgba/mgba.data"),
                )
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hondana-games-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A header with nothing behind it.
    fn made_up() -> Vec<u8> {
        let mut rom = vec![0; 1024];
        rom[0xA0..0xA7].copy_from_slice(b"MADE UP");
        rom[0xB2] = 0x96;
        let sum = rom[0xA0..0xBD]
            .iter()
            .fold(0x19_u8, |sum, b| sum.wrapping_add(*b));
        rom[0xBD] = sum.wrapping_neg();
        rom
    }

    #[test]
    fn a_rom_is_kept_and_listed() {
        let data = temp("list");
        let add = |name: &str| add(&data, name, made_up().as_slice()).ok().unwrap();
        assert_eq!(add("../../My Game.GBA"), "My Game.gba");
        assert_eq!(add("My Game.gba"), "My Game-2.gba");
        store(&data, "My Game.gba", b"one").ok().unwrap();
        let games = shelf(&data).ok().unwrap();
        assert_eq!(games.len(), 2);
        let first = games.iter().find(|g| g.key == "My Game.gba").unwrap();
        assert_eq!((first.title.as_str(), first.saved), ("My Game", true));
        assert_eq!(first.play, "/play?g=My%20Game.gba");
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn other_files_are_refused() {
        let data = temp("bad");
        let mut wrong = made_up();
        wrong[0xA1] ^= 1;
        for bad in [&b"short"[..], &[0; 4096], &wrong] {
            assert!(add(&data, "a.gba", bad).is_err());
        }
        let mut archive = b"PK\x03\x04".to_vec();
        archive.resize(400, 0);
        let said = add(&data, "a.gba", archive.as_slice()).err().unwrap();
        assert!(said.to_string().contains("unpack"), "{said}");
        assert_eq!(std::fs::read_dir(folder(&data)).unwrap().count(), 0);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn the_save_before_is_kept_and_names_lead_nowhere() {
        let data = temp("save");
        let key = add(&data, "a.gba", made_up().as_slice()).ok().unwrap();
        store(&data, &key, b"one").ok().unwrap();
        store(&data, &key, b"two").ok().unwrap();
        // Sent again, it does not push the older one out.
        store(&data, &key, b"two").ok().unwrap();
        let path = save_path(&data, &key);
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read(path.with_extension("bak")).unwrap(), b"one");
        assert!(store(&data, &key, b"").is_err());
        for bad in ["../a.gba", "b.gba", ".a.gba", "a.sav", ""] {
            assert!(store(&data, bad, b"x").is_err(), "{bad}");
        }
        std::fs::remove_dir_all(data).unwrap();
    }

    #[tokio::test]
    async fn the_emulator_page_is_cut_off_from_other_sites() {
        use tower::ServiceExt;
        let data = temp("http");
        let router = crate::web::local(&data, None, None, None).unwrap();
        let send = |kind: &'static str, site: &'static str| {
            let request = axum::http::Request::post("/api/games/upload?name=a.gba")
                .header(header::CONTENT_TYPE, kind)
                .header("sec-fetch-site", site)
                .body(axum::body::Body::from(made_up()))
                .unwrap();
            let router = router.clone();
            async move { router.oneshot(request).await.unwrap().status() }
        };
        let octets = "application/octet-stream";
        assert_eq!(send(octets, "cross-site").await, StatusCode::FORBIDDEN);
        assert_eq!(
            send("text/plain", "same-origin").await,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(send(octets, "same-origin").await, StatusCode::CREATED);
        std::fs::remove_dir_all(data).unwrap();
    }
}
