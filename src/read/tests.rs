//! The reader from the outside: a running hondana, a made-up manga page, and made-up
//! a stand-in for text recognition and a server standing in for VOICEVOX.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use axum::Router;
use axum::routing::post;
use serde_json::{Value, json};

use crate::dictionary::Token;

#[derive(Default, Clone)]
struct Fakes {
    ocr: Option<Arc<Ocr>>,
    voicevox: Option<String>,
    agent: Option<String>,
}

static FAKES: LazyLock<Mutex<HashMap<PathBuf, Fakes>>> = LazyLock::new(Mutex::default);

/// Made-up recognition, word cutting and agent for a folder, for tests of other modules that
/// drive the reader. They end with the guard.
pub(crate) struct Fake(PathBuf);

pub(crate) fn fake_reader(data: &Path) -> Fake {
    let fakes = Fakes {
        ocr: Some(Arc::new(Ocr::default())),
        voicevox: None,
        agent: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake-agent.sh").into()),
    };
    FAKES.lock().unwrap().insert(data.to_owned(), fakes);
    Fake(data.to_owned())
}

impl Drop for Fake {
    fn drop(&mut self) {
        FAKES.lock().unwrap().remove(&self.0);
    }
}

pub(super) fn voicevox(data: &Path) -> Option<String> {
    FAKES
        .lock()
        .unwrap()
        .get(data)
        .and_then(|f| f.voicevox.clone())
}

pub(super) fn can_recognise(data: &Path) -> bool {
    FAKES
        .lock()
        .unwrap()
        .get(data)
        .is_some_and(|f| f.ocr.is_some())
}

/// The made-up agent, or a command that does not exist: tests never run a real one.
pub(super) fn agent(data: &Path) -> String {
    let fakes = FAKES.lock().unwrap().get(data).cloned().unwrap_or_default();
    fakes.agent.unwrap_or_else(|| "hondana-no-agent".into())
}

/// Cuts text with a handful of made-up dictionary entries.
pub(super) fn segment(data: &Path, mut text: &str) -> Option<Vec<Token>> {
    const WORDS: [(&str, &str, &str, &str); 3] = [
        ("懐かしい", "懐かしい", "なつかしい", "nostalgic"),
        ("本", "本", "ほん", "book"),
        ("は", "は", "は", "topic"),
    ];
    if !FAKES.lock().unwrap().contains_key(data) {
        return None;
    }
    let mut out = Vec::new();
    while let Some(first) = text.chars().next() {
        let word = WORDS.iter().find(|w| text.starts_with(w.0));
        let length = word.map_or(first.len_utf8(), |w| w.0.len());
        out.push(Token {
            text: text[..length].into(),
            term: word.map(|w| w.1.into()),
            reading: word.map(|w| w.2.into()),
            gloss: word.map(|w| w.3.into()),
        });
        text = &text[length..];
    }
    Some(out)
}

#[derive(Default)]
struct Ocr {
    asked: AtomicUsize,
    broken: AtomicBool,
}

/// What recognition answers in tests, in place of Google Lens, which tests never reach.
pub(super) fn recognise(data: &Path, picture: &[u8]) -> anyhow::Result<Value> {
    let ocr = FAKES.lock().unwrap().get(data).and_then(|f| f.ocr.clone());
    let ocr = ocr.ok_or_else(|| anyhow::anyhow!("no recognition"))?;
    ocr.asked.fetch_add(1, Ordering::SeqCst);
    assert!(picture.starts_with(b"\x89PNG"), "the picture is sent whole");
    if ocr.broken.load(Ordering::SeqCst) {
        anyhow::bail!("recognition is broken");
    }
    // Long enough for a second request for the page to arrive.
    std::thread::sleep(std::time::Duration::from_millis(150));
    let rect = |x: f64, y: f64, w: f64, h: f64| json!({ "x": x, "y": y, "width": w, "height": h });
    let piece = |text: &str, x: f64, y: f64, h: f64| {
        let mut piece = rect(x, y, 0.1, h);
        piece["text"] = text.into();
        piece
    };
    Ok(json!([{
        "text": "懐か\nしい本は。",
        "tightBoundingBox": rect(0.4, 0.1, 0.2, 0.5),
        "lineGeometries": [rect(0.5, 0.1, 0.1, 0.2), rect(0.4, 0.1, 0.1, 0.5)],
        "characterGeometries": [
            piece("懐か", 0.5, 0.1, 0.2), piece("しい", 0.4, 0.1, 0.2),
            piece("本は。", 0.4, 0.3, 0.3),
        ],
    }]))
}

async fn listen(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("http://{address}")
}

struct Server {
    url: String,
    dir: PathBuf,
    ocr: Arc<Ocr>,
}

impl Drop for Server {
    fn drop(&mut self) {
        FAKES.lock().unwrap().remove(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Answer {
    status: u16,
    kind: String,
    bytes: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
}

const PAGE: &str = "/api/read/page?m=l:Made%20up&c=1&p=0";

impl Server {
    async fn start(name: &str, with_fakes: bool) -> Self {
        let dir = std::env::temp_dir().join(format!("hondana-read-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let chapter = dir.join("manga/Made up/1");
        std::fs::create_dir_all(&chapter).unwrap();
        let mut png = Vec::new();
        image::RgbImage::new(700, 1000)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(chapter.join("001.png"), png).unwrap();

        let ocr_state = Arc::new(Ocr::default());
        let mut fakes = Fakes::default();
        if with_fakes {
            fakes.ocr = Some(ocr_state.clone());
            let voicevox = Router::new()
                .route(
                    "/audio_query",
                    post(|| async { axum::Json(json!({ "accent_phrases": [] })) }),
                )
                .route("/synthesis", post(|| async { "RIFF made up sound" }));
            fakes.voicevox = Some(listen(voicevox).await);
        }
        if with_fakes {
            fakes.agent = Some(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake-agent.sh").into());
        }
        FAKES.lock().unwrap().insert(dir.clone(), fakes);

        let address = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap();
        tokio::spawn(crate::web::serve(dir.clone(), address, None));
        for _ in 0..500 {
            if tokio::net::TcpStream::connect(address).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Self {
            url: format!("http://{address}"),
            dir,
            ocr: ocr_state,
        }
    }

    fn send(&self, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Answer {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut request = ureq::http::Request::builder()
            .method(if body.is_some() { "POST" } else { "GET" })
            .uri(format!("{}{path}", self.url));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        tokio::task::block_in_place(|| {
            let request = request.body(body.unwrap_or("").as_bytes().to_vec());
            let mut response = agent.run(request.unwrap()).unwrap();
            let kind = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            Answer {
                status: response.status().as_u16(),
                kind,
                bytes: response.body_mut().read_to_vec().unwrap(),
            }
        })
    }

    fn get(&self, path: &str) -> Answer {
        self.send(path, &[], None)
    }

    fn post(&self, path: &str, body: Value) -> Answer {
        let headers = [("content-type", "application/json")];
        self.send(path, &headers, Some(&body.to_string()))
    }

    fn status_of(&self, token: usize) -> Value {
        self.get(PAGE).json()["bubbles"][0]["tokens"][token]["status"].clone()
    }
}

fn close(value: &Value, wanted: &[[f64; 4]]) -> bool {
    let found: Vec<[f64; 4]> = serde_json::from_value(value.clone()).unwrap();
    found.len() == wanted.len()
        && found
            .iter()
            .flatten()
            .zip(wanted.iter().flatten())
            .all(|(a, b)| (a - b).abs() < 1e-9)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reading_a_page() {
    let server = Server::start("page", true).await;

    // Two requests at once ask the OCR server once.
    let (first, second) = std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            let agent = ureq::agent();
            let url = format!("{}{PAGE}", server.url);
            agent.get(url).call().unwrap().into_body().read_to_vec()
        });
        let first = server.get(PAGE);
        (first, other.join().unwrap().unwrap())
    });
    assert_eq!(first.status, 200);
    assert_eq!(first.bytes, second);
    assert_eq!(server.ocr.asked.load(Ordering::SeqCst), 1);

    let page = first.json();
    assert_eq!(page["state"], "ready");
    assert_eq!(
        page["words"],
        json!({ "total": 2, "known": 0, "learning": 0, "new": 2 })
    );
    let bubble = &page["bubbles"][0];
    assert_eq!(bubble["text"], "懐かしい本は。");
    assert_eq!(bubble["vertical"], true);
    let tokens = bubble["tokens"].as_array().unwrap();
    let texts: Vec<&str> = tokens.iter().map(|t| t["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["懐かしい", "本", "は", "。"]);
    assert_eq!(tokens[0]["status"], "new");
    assert_eq!(tokens[0]["reading"], "なつかしい");
    assert_eq!(tokens[2]["status"], Value::Null);
    assert_eq!(tokens[3]["term"], Value::Null);
    // Over two columns, so two boxes.
    assert!(close(
        &tokens[0]["boxes"],
        &[[0.5, 0.1, 0.1, 0.2], [0.4, 0.1, 0.1, 0.2]]
    ));
    assert!(close(&tokens[1]["boxes"], &[[0.4, 0.3, 0.1, 0.1]]));

    let seen = json!({ "m": "l:Made up", "c": "1", "p": 0, "title": "Made up", "chapter": "1" });
    assert_eq!(server.post("/api/read/seen", seen.clone()).status, 204);
    assert_eq!(server.post("/api/read/seen", seen).status, 204);

    // Collecting makes a card, once.
    let collect = json!({ "m": "l:Made up", "c": "1", "p": 0, "bubble": 0, "token": 0 });
    let made = server.post("/api/read/collect", collect.clone()).json();
    assert_eq!(made, json!({ "status": "learning", "existed": false }));
    let again = server.post("/api/read/collect", collect.clone()).json();
    assert_eq!(again, json!({ "status": "learning", "existed": true }));
    assert_eq!(server.status_of(0), "learning");

    let cards = server.get("/api/v1/srs/cards").json();
    assert_eq!(cards.as_array().unwrap().len(), 1);
    assert_eq!(cards[0]["deckPath"], "Manga");
    let note = server
        .get(&format!("/api/v1/srs/cards/{}/note", cards[0]["id"]))
        .json();
    let field = |name: &str| {
        let fields = note["fields"].as_array().unwrap();
        let found = fields.iter().find(|f| f["name"] == name).unwrap();
        found["value"].as_str().unwrap().to_owned()
    };
    assert_eq!(field("Expression"), "懐かしい");
    assert_eq!(field("ExpressionFurigana"), "懐[なつ]かしい");
    assert_eq!(field("Sentence"), "<b>懐かしい</b>本は。");
    assert!(field("SentenceFurigana").starts_with("<b><ruby>懐<rt>なつ</rt></ruby>かしい</b>"));
    assert_eq!(field("MainDefinition"), "nostalgic");
    assert!(field("SentenceAudio").starts_with("[sound:speech-"));
    let picture = field("Picture");
    let name = picture.split('"').nth(1).unwrap();
    assert!(
        server
            .get(&format!("/media/{name}"))
            .bytes
            .starts_with(b"\xff\xd8\xff")
    );
    let bad = json!({ "m": "l:Made up", "c": "1", "p": 0, "bubble": 0, "token": 2 });
    assert_eq!(server.post("/api/read/collect", bad).status, 400);
    let gone = json!({ "m": "l:Made up", "c": "1", "p": 0, "bubble": 9, "token": 0 });
    assert_eq!(server.post("/api/read/collect", gone).status, 404);

    // Sound, whole or a part of it.
    let path = "/api/read/audio?m=l:Made%20up&c=1&p=0&bubble=0&token=1";
    let sound = server.get(path);
    assert_eq!((sound.status, sound.kind.as_str()), (200, "audio/wav"));
    let part = server.send(path, &[("range", "bytes=0-3")], None);
    assert_eq!((part.status, part.bytes.as_slice()), (206, &b"RIFF"[..]));

    // Words set by hand.
    let set = |status: &str| {
        let body = json!({ "term": "本", "reading": "ほん", "status": status });
        server.post("/api/read/word", body).json()["status"].clone()
    };
    assert_eq!(set("ignored"), "ignored");
    assert_eq!(server.status_of(1), "ignored");
    assert_eq!(server.get(PAGE).json()["words"]["total"], 1);
    assert_eq!(set("new"), "new");
    assert_eq!(set("known"), "known");

    let recap = server.get("/api/read/recap?m=l:Made%20up&c=1").json();
    assert_eq!(recap["pages"], 1);
    assert_eq!(recap["understood"], 50);
    assert_eq!(recap["marked_known"], 1);
    assert_eq!(recap["collected"].as_array().unwrap().len(), 1);
    assert_eq!(recap["collected"][0]["status"], "learning");

    let stats = server.get("/api/read/stats").json();
    assert_eq!(
        stats["today"],
        json!({ "pages": 1, "collected": 1, "known": 1 })
    );
    assert_eq!(stats["streak"], 1);
    assert_eq!(stats["days"].as_array().unwrap().len(), 14);
    assert_eq!(stats["days"][13]["pages"], 1);
    assert_eq!(stats["totals"], json!({ "known": 1, "learning": 1 }));
    assert_eq!(stats["recent"][0]["title"], "Made up");
    assert_eq!(server.ocr.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_ocr_or_when_it_fails() {
    let without = Server::start("without", false).await;
    assert_eq!(without.get(PAGE).json()["state"], "unavailable");
    let path = "/api/read/audio?m=l:Made%20up&c=1&p=0&bubble=0";
    assert_eq!(without.get(path).status, 404);
    assert_eq!(without.get("/api/read/page?m=x&c=1&p=0").status, 404);

    let server = Server::start("broken", true).await;
    server.ocr.broken.store(true, Ordering::SeqCst);
    assert_eq!(server.get(PAGE).json()["state"], "unavailable");
    server.ocr.broken.store(false, Ordering::SeqCst);
    assert_eq!(server.get(PAGE).json()["state"], "ready");
    assert_eq!(server.ocr.asked.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn other_sites_cannot_change_anything() {
    let server = Server::start("sites", false).await;
    for path in [
        "/api/read/word",
        "/api/read/collect",
        "/api/read/seen",
        "/api/read/sentence",
        "/api/read/explain",
    ] {
        let plain = server.send(path, &[("content-type", "text/plain")], Some("{}"));
        assert_eq!(plain.status, 415, "{path}");
        for header in [
            ("sec-fetch-site", "cross-site"),
            ("origin", "https://example.com"),
        ] {
            let headers = [("content-type", "application/json"), header];
            assert_eq!(server.send(path, &headers, Some("{}")).status, 403);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explaining_a_page() {
    let server = Server::start("explain", true).await;
    let state = "/api/read/explain?m=l:Made%20up&c=1&p=0";
    assert_eq!(server.get(state).json()["state"], "none");
    assert_eq!(server.get(PAGE).json()["summary"], Value::Null);

    let settled = |path: &str| {
        for _ in 0..500 {
            let answer = server.get(path).json();
            if answer["state"] != "working" {
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("still working");
    };
    let ask = |p: usize, title: &str| {
        let body = json!({ "m": "l:Made up", "c": "1", "p": p, "title": title });
        server.post("/api/read/explain", body).json()["state"].clone()
    };
    // There is no second page, so this one fails and says why.
    assert_eq!(ask(1, "READER"), "working");
    let failed = settled("/api/read/explain?m=l:Made%20up&c=1&p=1");
    assert_eq!(failed["state"], "error");
    assert!(failed["error"].is_string());

    assert_eq!(ask(0, "READER"), "working");
    assert_eq!(settled(state)["state"], "done");
    assert_eq!(ask(0, "READER"), "done");

    let page = server.get(PAGE).json();
    assert_eq!(page["summary"], "Someone remembers a book.");
    let bubble = &page["bubbles"][0];
    // The agent read one character differently from the scan.
    assert_eq!(bubble["text"], "懐かしい本だ。");
    assert_eq!(bubble["explained"]["corrected"], true);
    assert_eq!(bubble["explained"]["meaning"], "That book takes me back.");
    assert_eq!(bubble["explained"]["grammar"][0]["pattern"], "だ");
    assert_eq!(bubble["tokens"][1]["here"], "this volume");
    assert_eq!(bubble["tokens"][1]["ruby"], json!([["本", "ほん"]]));
    assert_eq!(bubble["saved"], false);

    let stale =
        json!({ "m": "l:Made up", "c": "1", "p": 0, "bubble": 0, "token": 1, "text": "は" });
    assert_eq!(server.post("/api/read/collect", stale).status, 409);
    let word = json!({ "m": "l:Made up", "c": "1", "p": 0, "bubble": 0, "token": 1, "text": "本" });
    assert_eq!(server.post("/api/read/collect", word).status, 200);
    let sentence = json!({ "m": "l:Made up", "c": "1", "p": 0, "bubble": 0 });
    let made = server.post("/api/read/sentence", sentence.clone()).json();
    assert_eq!(made, json!({ "existed": false }));
    let again = server.post("/api/read/sentence", sentence).json();
    assert_eq!(again, json!({ "existed": true }));
    assert_eq!(server.get(PAGE).json()["bubbles"][0]["saved"], true);

    let cards = server.get("/api/v1/srs/cards").json();
    let fields: Vec<String> = cards
        .as_array()
        .unwrap()
        .iter()
        .map(|card| {
            server
                .get(&format!("/api/v1/srs/cards/{}/note", card["id"]))
                .json()["fields"]
                .to_string()
        })
        .collect();
    assert_eq!(fields.len(), 2);
    let all = fields.join("\n");
    assert!(all.contains("this volume<br>book"));
    assert!(all.contains("That book takes me back."));
    assert!(all.contains("<b>だ</b> states it"));
    assert!(!all.contains("<script>"));
}
