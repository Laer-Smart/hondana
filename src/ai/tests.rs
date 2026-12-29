//! The whole path with a made-up page, a fake agent and a fake speech engine.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::store::Store;

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "hondana-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn settings() -> Settings {
    Settings {
        command: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake-agent.sh").into(),
        model: None,
        timeout: Duration::from_secs(20),
        voicevox: None,
        speaker: 2,
        suwayomi: None,
        miwayomi: None,
        shorts: None,
    }
}

const PICTURE: &[u8] = b"\xff\xd8\xffmade up";

fn process(data: &Path, settings: &Settings, picture: &[u8], context: &str) -> Result<pages::Page> {
    let id = pages::add(data, picture)?;
    let options = Options {
        make_cards: true,
        context: context.into(),
    };
    pages::process(data, settings, &id, &options, &AtomicBool::new(false))
}

/// Answers like a VOICEVOX engine.
fn engine() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let (mut first, mut line, mut length) = (String::new(), String::new(), 0);
            reader.read_line(&mut first).unwrap();
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                line.clear();
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let body = if first.contains("/audio_query") {
                r#"{"accent_phrases":[{"moras":[{"text":"ネ"},{"text":"コ"}]}]}"#
            } else {
                "RIFF made up sound"
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    address
}

#[test]
fn a_photo_becomes_an_explanation_and_cards() {
    let dir = Folder::new();
    let settings = Settings {
        voicevox: Some(engine()),
        ..settings()
    };
    let page = process(&dir.0, &settings, PICTURE, "").unwrap();
    assert_eq!(page.stage, "done");
    assert_eq!(
        page.added,
        ["猫", "寝る"],
        "kana words and markup are left out"
    );
    assert!(
        page.audio[0]
            .as_ref()
            .is_some_and(|a| dir.0.join("media").join(a).exists())
    );

    let store = Store::open(&dir.0).unwrap();
    let deck = &store.decks(chrono::Utc::now()).unwrap()[0];
    assert_eq!((deck.name.as_str(), deck.total), ("Paperback", 2));
    let card = store.card(1).unwrap();
    let (front, back) = crate::render::sides(&card.fields, &card.tags);
    assert!(front.contains('猫'));
    assert!(
        back.contains("<b><ruby>") || back.contains("<ruby><b>猫</b>"),
        "{back}"
    );
    assert!(
        back.contains("<audio") && back.contains("<img src=\"media/paperback-"),
        "{back}"
    );
    assert!(!back.contains("<script>"), "{back}");

    // The same picture is not explained again, and another with the same words adds nothing.
    let gone = Settings {
        command: "/nowhere".into(),
        ..settings.clone()
    };
    assert_eq!(process(&dir.0, &gone, PICTURE, "").unwrap().added.len(), 2);
    let other = process(&dir.0, &settings, b"\xff\xd8\xffanother", "").unwrap();
    assert_eq!((other.added.len(), other.skipped), (0, 2));
    assert_eq!(pages::list(&dir.0).len(), 2);
}

#[test]
fn a_slow_or_broken_agent_is_an_error_on_the_page() {
    let dir = Folder::new();
    let impatient = Settings {
        timeout: Duration::from_millis(300),
        ..settings()
    };
    let started = Instant::now();
    assert!(process(&dir.0, &impatient, PICTURE, "SLEEP").is_err());
    assert!(started.elapsed() < Duration::from_secs(10));
    let page = &pages::list(&dir.0)[0];
    assert_eq!(page.stage, "error");
    assert!(page.error.as_ref().unwrap().contains("longer than"));

    for context in ["FAIL", "GARBAGE"] {
        assert!(
            process(&dir.0, &settings(), PICTURE, context).is_err(),
            "{context}"
        );
    }
}

#[test]
fn a_background_job_runs_to_the_end_and_a_dead_one_shows_as_stopped() {
    let dir = Folder::new();
    let id = pages::add(&dir.0, PICTURE).unwrap();
    assert_eq!(pages::load(&dir.0, &id).unwrap().stage, "stopped");
    pages::start(&dir.0, settings(), &id, Options::default()).unwrap();
    for _ in 0..600 {
        if pages::load(&dir.0, &id).unwrap().stage == "done" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let page = pages::load(&dir.0, &id).unwrap();
    assert_eq!(page.stage, "done");
    assert!(page.added.is_empty(), "no cards unless asked");
    let shown = view(&page);
    assert_eq!(
        shown["bubbles"][0]["chunks"][0],
        serde_json::json!(["猫", "ねこ"])
    );
}

#[test]
fn only_pictures_and_real_ids_are_accepted() {
    let dir = Folder::new();
    assert!(pages::add(&dir.0, b"<svg>").is_err());
    assert!(pages::load(&dir.0, "../../etc/passwd").is_none());
    assert!(pages::image(&dir.0, "..").is_none());
    let mut headers = HeaderMap::new();
    assert!(!sent_as(&headers, "image/"));
    headers.insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
    assert!(!sent_as(&headers, "image/"));
}
