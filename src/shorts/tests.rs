//! Shorts against a made-up helper.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::helper::{Candidate, candidate, has_japanese, keep, valid_id};
use super::sources::{channel_address, search_term};
use super::{fake, router};
use crate::ai::tests::Folder;

fn made(title: &str, channel: &str, duration: Option<f64>) -> Candidate {
    Candidate {
        id: "aaaaaaaaaa1".into(),
        title: title.into(),
        channel: channel.into(),
        duration,
        ..Candidate::default()
    }
}

#[test]
fn video_ids_are_eleven_safe_characters() {
    for good in ["aaaaaaaaaa1", "A_b-C_d-E_f", "-----------"] {
        assert!(valid_id(good), "{good}");
    }
    for bad in [
        "",
        "short",
        "aaaaaaaaaa12",
        "aaaaaaaaaa\"",
        "aaaa aaaaaa",
        "aaaaaaaaaa/",
        "ああああああああああああ",
        "a?autoplay=1",
        "../../x.html",
    ] {
        assert!(!valid_id(bad), "{bad}");
    }
}

#[test]
fn japanese_letters_are_found() {
    for yes in ["こんにちは", "カタカナ", "漢字", "Cooking 料理", "ﾊﾝｶｸ"] {
        assert!(has_japanese(yes), "{yes}");
    }
    for no in ["", "Hello", "Привет", "한국어", "1234 !?"] {
        assert!(!has_japanese(no), "{no}");
    }
}

#[test]
fn japanese_short_videos_are_kept() {
    // Japanese by its letters, in the title or in the channel's name.
    assert!(keep(&made("今日のごはん", "Made-up", Some(45.0))));
    assert!(keep(&made("Lunch", "つくりもの", Some(45.0))));
    // Japanese by what YouTube says.
    let mut said = made("Lunch", "Made-up", Some(45.0));
    said.language = Some("ja".into());
    assert!(keep(&said));
    said.language = Some("ja-JP".into());
    assert!(keep(&said));
    said.language = Some("en".into());
    assert!(!keep(&said));
    // Short: about three minutes at most, or listed as a Short.
    assert!(keep(&made("今日のごはん", "", Some(180.0))));
    assert!(!keep(&made("今日のごはん", "", Some(240.0))));
    assert!(!keep(&made("今日のごはん", "", Some(0.0))));
    assert!(!keep(&made("今日のごはん", "", None)));
    let mut listed = made("今日のごはん", "", None);
    listed.url = Some("https://www.youtube.com/shorts/aaaaaaaaaa1".into());
    assert!(keep(&listed));
    listed.url = Some("https://www.youtube.com/watch?v=aaaaaaaaaa1".into());
    assert!(!keep(&listed));
    // Not Japanese, or not an id.
    assert!(!keep(&made("Cooking lunch", "Made-up", Some(30.0))));
    let mut bad = made("今日のごはん", "", Some(30.0));
    bad.id = "no good".into();
    assert!(!keep(&bad));
}

#[test]
fn a_helper_answer_is_cleaned() {
    let c = candidate(
        &json!({ "id": "aaaaaaaaaa1", "title": "a\nb\u{0}c", "channel": 5,
                               "duration": "long", "language": 7, "url": null }),
    )
    .unwrap();
    assert_eq!(c.title, "a b c");
    assert_eq!(c.channel, "");
    assert_eq!(c.duration, None);
    assert!(candidate(&json!({ "id": "x\" onload=\"y", "title": "t" })).is_none());
    assert!(candidate(&json!({ "title": "t" })).is_none());
}

#[test]
fn channels_and_search_terms_are_checked() {
    let want = Some("https://www.youtube.com/@made-up".to_owned());
    for text in [
        "@made-up",
        " https://www.youtube.com/@made-up ",
        "https://youtube.com/@made-up/shorts?x=1",
        "m.youtube.com/@made-up",
        "https://www.youtube.com/@made%2Dup",
    ] {
        assert_eq!(channel_address(text), want, "{text}");
    }
    assert_eq!(
        channel_address("https://www.youtube.com/channel/UCmadeUpMadeUp_made-up"),
        Some("https://www.youtube.com/channel/UCmadeUpMadeUp_made-up".into())
    );
    assert_eq!(
        channel_address("@つくりもの").as_deref(),
        Some("https://www.youtube.com/@つくりもの")
    );
    assert_eq!(
        channel_address("https://www.youtube.com/@%E3%81%82").as_deref(),
        Some("https://www.youtube.com/@あ")
    );
    for text in [
        "",
        "@",
        "made-up",
        "https://example.com/@made-up",
        "https://www.youtube.com.example.com/@a",
        "https://127.0.0.1:4567/@a",
        "https://www.youtube.com/watch?v=aaaaaaaaaa1",
        "https://www.youtube.com/@a b",
        "@a;rm",
        "--exec=x",
        "https://www.youtube.com/@%zz",
        "file:///etc/passwd",
    ] {
        assert_eq!(channel_address(text), None, "{text}");
    }
    assert_eq!(
        search_term("  日本語   ショート ").as_deref(),
        Some("日本語 ショート")
    );
    assert_eq!(search_term(""), None);
    assert_eq!(search_term(&"a".repeat(101)), None);
    assert_eq!(search_term("a\u{0}b"), None);
}

struct World {
    app: Router,
    kept: fake::Shared,
    _dir: Folder,
}

fn world(configured: bool) -> World {
    let (address, kept) = fake::start();
    let dir = Folder::new();
    let helper = format!("http://{address}");
    let app = router(configured.then_some(helper.as_str()))
        .with_state(crate::web::open(&dir.0, None).unwrap());
    World {
        app,
        kept,
        _dir: dir,
    }
}

async fn send(
    world: &World,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    for &(name, value) in headers {
        request = request.header(name, value);
    }
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    };
    let response = world.app.clone().oneshot(request.unwrap()).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(world: &World, path: &str) -> (StatusCode, Value) {
    send(world, Method::GET, path, &[], None).await
}

async fn post(world: &World, path: &str, body: Value) -> (StatusCode, Value) {
    send(world, Method::POST, path, &[], Some(body)).await
}

#[tokio::test]
async fn without_a_helper_it_says_so() {
    let world = world(false);
    let (status, found) = get(&world, "/api/shorts").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found["configured"], false);
    assert_eq!(found["videos"], json!([]));
    // Sources can be kept before it is set up.
    let (status, _) = post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "日本語" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, found) = get(&world, "/api/shorts").await;
    assert_eq!(found["sources"].as_array().unwrap().len(), 1);
    assert!(
        world.kept.lock().unwrap().asked.is_empty(),
        "nothing is asked"
    );
}

#[tokio::test]
async fn the_feed_is_the_japanese_short_videos_of_every_source() {
    let world = world(true);
    let (_, found) = get(&world, "/api/shorts/sources").await;
    assert_eq!(found["sources"], json!([]));
    let (status, found) = post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "channel", "value": "@made-up" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let first = found["source"]["id"].as_i64().unwrap();
    let (_, again) = post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "channel", "value": "https://www.youtube.com/@made-up" }),
    )
    .await;
    assert_eq!(
        again["source"]["id"], first,
        "the same channel is kept once"
    );
    post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "ショート" }),
    )
    .await;

    let (status, found) = get(&world, "/api/shorts").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found["configured"], true);
    let ids: Vec<&str> = found["videos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    // Taken from each source in turn, nothing twice; English, long and badly named ones left out.
    assert_eq!(
        ids,
        ["aaaaaaaaaa1", "eeeeeeeeee5", "cccccccccc3", "ffffffffff6"],
        "{found}"
    );
    assert_eq!(
        found["videos"][2]["title"], "<img src=x onerror=alert(1)> こんにちは",
        "kept as text"
    );
    assert_eq!(found["videos"][0]["duration"], 30);
    assert_eq!(found["error"], Value::Null);
    let asked = world.kept.lock().unwrap().asked.clone();
    assert!(
        asked.contains(&"channel: https://www.youtube.com/@made-up".to_owned()),
        "{asked:?}"
    );
    assert!(asked.contains(&"search: ショート".to_owned()), "{asked:?}");

    // What was listed is reused for a while.
    get(&world, "/api/shorts").await;
    assert_eq!(world.kept.lock().unwrap().asked.len(), 2);

    // Removing a source takes its videos away on the next listing.
    let (status, _) = post(&world, "/api/shorts/sources/remove", json!({ "id": first })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = post(&world, "/api/shorts/sources/remove", json!({ "id": first })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, found) = get(&world, "/api/shorts").await;
    assert_eq!(found["sources"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_broken_helper_is_an_error_not_a_crash() {
    let world = world(true);
    post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "broken" }),
    )
    .await;
    let (status, found) = get(&world, "/api/shorts").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found["videos"], json!([]));
    assert!(
        found["error"].as_str().unwrap().contains("not understood"),
        "{found}"
    );
    // Nothing listening at all.
    let dir = Folder::new();
    let app =
        router(Some("http://127.0.0.1:1")).with_state(crate::web::open(&dir.0, None).unwrap());
    let down = World {
        app,
        kept: Default::default(),
        _dir: dir,
    };
    post(
        &down,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "x" }),
    )
    .await;
    let (_, found) = get(&down, "/api/shorts").await;
    assert_eq!(found["error"], "the Shorts helper did not answer");
}

#[tokio::test]
async fn bad_sources_and_positions_are_refused() {
    let world = world(true);
    for (kind, value) in [
        ("channel", "https://example.com/@a"),
        ("channel", "http://127.0.0.1:4567/"),
        ("search", ""),
        ("video", "x"),
    ] {
        let (status, _) = post(
            &world,
            "/api/shorts/sources",
            json!({ "kind": kind, "value": value }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind} {value}");
    }
    for n in 0..30 {
        let (status, _) = post(
            &world,
            "/api/shorts/sources",
            json!({ "kind": "search", "value": format!("word {n}") }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, said) = post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "one more" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(said["error"].as_str().unwrap().contains("Remove one first"));

    for id in ["", "short", "aaaaaaaaaa1\"><script>", "aaaaaaaaaa12"] {
        let (status, _) = post(&world, "/api/shorts/position", json!({ "id": id })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}");
    }
    let (_, found) = get(&world, "/api/shorts").await;
    assert_eq!(found["position"], Value::Null);
    let (status, _) = post(
        &world,
        "/api/shorts/position",
        json!({ "id": "cccccccccc3" }),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, found) = get(&world, "/api/shorts").await;
    assert_eq!(found["position"], "cccccccccc3");
}

/// Behind a proxy the page's address and ours differ, so only the browser's own word counts.
#[tokio::test]
async fn another_site_cannot_change_the_feed() {
    let world = world(true);
    let body = json!({ "kind": "search", "value": "日本語" });
    for (name, value) in [
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
        ("origin", "https://evil.example"),
    ] {
        let (status, _) = send(
            &world,
            Method::POST,
            "/api/shorts/sources",
            &[(name, value), ("host", "127.0.0.1")],
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}: {value}");
    }
    let (status, _) = send(
        &world,
        Method::POST,
        "/api/shorts/position",
        &[("sec-fetch-site", "cross-site")],
        Some(json!({ "id": "cccccccccc3" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &world,
        Method::POST,
        "/api/shorts/sources",
        &[
            ("sec-fetch-site", "same-origin"),
            ("origin", "https://hondana.example"),
            ("host", "127.0.0.1"),
        ],
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a rewritten Host is not an attack");
    let (_, found) = get(&world, "/api/shorts/sources").await;
    assert_eq!(found["sources"].as_array().unwrap().len(), 1);
}
