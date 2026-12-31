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
    /// How long a captions request takes, in milliseconds.
    pub(crate) delay_ms: u64,
    /// Captions requests being answered now, and the most there were at once.
    pub(crate) in_flight: usize,
    pub(crate) most_at_once: usize,
    /// Every captions request fails.
    pub(crate) fail: bool,
    /// A search for "many" lists one more video than before.
    pub(crate) more: bool,
}

pub(crate) type Shared = Arc<Mutex<Kept>>;

fn video(id: &str, title: &str, channel: &str, duration: Option<u32>) -> Value {
    json!({ "id": id, "title": title, "channel": channel, "duration": duration,
            "language": null, "url": format!("https://www.youtube.com/watch?v={id}") })
}

fn found(what: &str, searched: &str, more: bool) -> Vec<Value> {
    let mut all = vec![
        video("aaaaaaaaaa1", "日本語のショート", "Made-up", Some(30)),
        video("bbbbbbbbbb2", "English only", "Made-up Channel", Some(20)),
        video(
            "cccccccccc3",
            "<img src=x onerror=alert(1)> こんにちは、今日はいい天気ですね、ありがとう",
            "Made-up",
            Some(15),
        ),
        video("dddddddddd4", "長い動画", "Made-up", Some(900)),
        video("bad id!", "不正なID", "Made-up", Some(10)),
        video("eeeeeeeeee5", "ひらがなのタイトル", "Made-up", Some(40)),
        video("ffffffffff6", "ひらがな", "Made-up", None),
    ];
    all[5]["language"] = "ja".into();
    all[6]["url"] = "https://www.youtube.com/shorts/ffffffffff6".into();
    if what == "search" && searched.contains("many") {
        // Thirty videos, longest first; the even ones are easy and the odd ones are hard.
        let mut all: Vec<Value> = (0..30u32)
            .map(|n| {
                video(
                    &format!("many{n:07}"),
                    "日本語の動画",
                    "Made-up",
                    Some(300 - n * 5),
                )
            })
            .collect();
        if more {
            all.push(video(
                "many9999999",
                "日本語の新しい動画",
                "Made-up",
                Some(10),
            ));
        }
        return all;
    }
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
    let more = {
        let mut k = kept.lock().unwrap();
        k.asked.push(format!("{what}: {said}"));
        k.more
    };
    if said.contains("broken") {
        return Json(json!({ "unexpected": true }));
    }
    Json(json!({ "videos": found(what, &said, more) }))
}

/// Made-up captions: a few words in the dictionary the tests make, none, or a failure.
async fn captions(
    State(kept): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    let id = q.get("id").cloned().unwrap_or_default();
    let (delay, fail) = {
        let mut k = kept.lock().unwrap();
        k.asked.push(format!("captions: {id}"));
        k.in_flight += 1;
        k.most_at_once = k.most_at_once.max(k.in_flight);
        (k.delay_ms, k.fail)
    };
    if delay > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
    kept.lock().unwrap().in_flight -= 1;
    if fail {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": "made-up failure" })),
        );
    }
    let (status, body) = match id.as_str() {
        s if s.starts_with("many") && valid(s) => (
            200,
            if s.as_bytes()[10] % 2 == 0 {
                json!({ "text": "猫が好きです。\n水を飲みます。\n犬が走る。猫、猫。" })
            } else {
                json!({ "text": "難しい話。\n複雑な問題。\n深い意味。" })
            },
        ),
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
