//! A made-up Shorts helper for the tests: a few videos, good and bad, and a note of what was
//! asked for.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Kept {
    /// "search: words", "channel: address" and "captions: id", in the order asked.
    pub(crate) asked: Vec<String>,
}

pub(crate) type Shared = Arc<Mutex<Kept>>;

fn video(id: &str, title: &str, channel: &str, duration: Option<u32>) -> Value {
    json!({ "id": id, "title": title, "channel": channel, "duration": duration,
            "language": null, "url": format!("https://www.youtube.com/watch?v={id}") })
}

fn found(what: &str) -> Vec<Value> {
    let mut all = vec![
        video("aaaaaaaaaa1", "日本語のショート", "Made-up", Some(30)),
        video("bbbbbbbbbb2", "English only", "Made-up Channel", Some(20)),
        video(
            "cccccccccc3",
            "<img src=x onerror=alert(1)> こんにちは",
            "Made-up",
            Some(15),
        ),
        video("dddddddddd4", "長い動画", "Made-up", Some(900)),
        video("bad id!", "不正なID", "Made-up", Some(10)),
        video("eeeeeeeeee5", "english title", "Made-up", Some(40)),
        video("ffffffffff6", "ひらがな", "Made-up", None),
    ];
    all[5]["language"] = "ja".into();
    all[6]["url"] = "https://www.youtube.com/shorts/ffffffffff6".into();
    if what == "search" {
        // Another source offers one of the same videos first.
        all.rotate_left(5);
    }
    all
}

async fn answer(
    State(kept): State<Shared>,
    what: &'static str,
    asked: HashMap<String, String>,
) -> Json<Value> {
    let said = asked.values().next().cloned().unwrap_or_default();
    kept.lock().unwrap().asked.push(format!("{what}: {said}"));
    if said.contains("broken") {
        return Json(json!({ "unexpected": true }));
    }
    Json(json!({ "videos": found(what) }))
}

/// Made-up captions: a few words in the dictionary the tests make, none, or a failure.
async fn captions(
    State(kept): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let id = q.get("id").cloned().unwrap_or_default();
    kept.lock().unwrap().asked.push(format!("captions: {id}"));
    let (status, body) = match id.as_str() {
        "aaaaaaaaaa1" => (
            200,
            json!({ "text": "猫が好きです。\n水を飲みます。\n犬が走る。猫、猫。" }),
        ),
        // Hard words only: nothing here is known.
        "cccccccccc3" => (
            200,
            json!({ "text": "難しい話。\n複雑な問題。\n深い意味。" }),
        ),
        "ffffffffff6" => (502, json!({ "error": "could not get captions" })),
        s if valid(s) => (200, json!({ "text": "" })),
        _ => (400, json!({ "error": "not a video id" })),
    };
    (StatusCode::from_u16(status).unwrap(), Json(body))
}

fn valid(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Starts it on a free port and returns its address.
pub(crate) fn start() -> (std::net::SocketAddr, Shared) {
    let kept = Shared::default();
    let app = Router::new()
        .route(
            "/search",
            get(|s, Query(q): Query<HashMap<String, String>>| answer(s, "search", q)),
        )
        .route(
            "/channel",
            get(|s, Query(q): Query<HashMap<String, String>>| answer(s, "channel", q)),
        )
        .route("/captions", get(captions))
        .with_state(kept.clone());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, app).await.unwrap();
        });
    });
    (address, kept)
}
