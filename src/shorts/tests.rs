//! Shorts against a made-up helper.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::helper::{Candidate, candidate, has_japanese, keep, valid_id};
use super::sources::{channel_address, search_term};
use super::{fake, router, score};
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
    // An English title is left out even from a Japanese channel.
    assert!(!keep(&made("Lunch", "つくりもの", Some(45.0))));
    // Japanese by what YouTube says.
    let mut said = made("Lunch ごはんの時間です", "Made-up", Some(45.0));
    said.language = Some("en".into());
    assert!(keep(&said), "Japanese letters in the title are enough");
    let mut said = made("Quick lunch tips today", "Made-up", Some(45.0));
    said.language = Some("ja".into());
    assert!(
        !keep(&said),
        "an English title is left out whatever it says"
    );
    // Any video up to twenty minutes, or listed as a Short.
    assert!(keep(&made("今日のごはん", "", Some(180.0))));
    assert!(keep(&made("今日のごはん", "", Some(240.0))));
    assert!(!keep(&made("今日のごはん", "", Some(1300.0))));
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
    shared: crate::web::Shared,
    dir: Folder,
}

fn world(configured: bool) -> World {
    let (address, kept) = fake::start();
    let dir = Folder::new();
    let helper = format!("http://{address}");
    let shared = crate::web::open(&dir.0, None).unwrap();
    let app = router(configured.then_some(helper.as_str())).with_state(shared.clone());
    World {
        app,
        kept,
        shared,
        dir,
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
    let (status, found) = get(&world, "/api/shorts?order=listed").await;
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
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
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

    let (status, found) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found["configured"], true);
    let ids: Vec<&str> = found["videos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    // Captions are asked for in the background, not by the listing.
    let listed = |w: &World| -> Vec<String> {
        w.kept
            .lock()
            .unwrap()
            .asked
            .iter()
            .filter(|a| !a.starts_with("captions"))
            .cloned()
            .collect()
    };
    // Taken from each source in turn, nothing twice; English and badly named ones left out.
    assert_eq!(
        ids,
        [
            "aaaaaaaaaa1",
            "eeeeeeeeee5",
            "cccccccccc3",
            "ffffffffff6",
            "dddddddddd4"
        ],
        "{found}"
    );
    assert_eq!(
        found["videos"][2]["title"],
        "<img src=x onerror=alert(1)> こんにちは、今日はいい天気ですね、ありがとう",
        "kept as text"
    );
    assert_eq!(found["videos"][0]["duration"], 30);
    assert_eq!(found["error"], Value::Null);
    let asked = listed(&world);
    assert!(
        asked.contains(&"channel: https://www.youtube.com/@made-up".to_owned()),
        "{asked:?}"
    );
    assert!(asked.contains(&"search: ショート".to_owned()), "{asked:?}");

    // What was listed is reused for a while.
    get(&world, "/api/shorts?order=listed").await;
    assert_eq!(listed(&world).len(), 2);

    // Removing a source takes its videos away on the next listing.
    let (status, _) = post(&world, "/api/shorts/sources/remove", json!({ "id": first })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = post(&world, "/api/shorts/sources/remove", json!({ "id": first })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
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
    let (status, found) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found["videos"], json!([]));
    assert!(
        found["error"].as_str().unwrap().contains("not understood"),
        "{found}"
    );
    // Nothing listening at all.
    let dir = Folder::new();
    let shared = crate::web::open(&dir.0, None).unwrap();
    let app = router(Some("http://127.0.0.1:1")).with_state(shared.clone());
    let down = World {
        app,
        kept: Default::default(),
        shared,
        dir,
    };
    post(
        &down,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "x" }),
    )
    .await;
    let (_, found) = get(&down, "/api/shorts?order=listed").await;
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
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(found["position"], Value::Null);
    let (status, _) = post(
        &world,
        "/api/shorts/position",
        json!({ "id": "cccccccccc3" }),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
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

// ---- How much of a Short the user understands ----

/// A made-up dictionary: a few words and the particles, and none of the hard ones.
fn make_dictionary(data: &std::path::Path) {
    use std::io::Write;
    let rows: Vec<Value> = [
        ("猫", "ねこ", ""),
        ("犬", "いぬ", ""),
        ("水", "みず", ""),
        ("今日", "きょう", ""),
        ("好き", "すき", ""),
        ("飲む", "のむ", "v5"),
        ("走る", "はしる", "v5"),
        ("難しい", "むずかしい", "adj-i"),
        ("複雑", "ふくざつ", ""),
        ("問題", "もんだい", ""),
        ("話", "はなし", ""),
        ("深い", "ふかい", "adj-i"),
        ("意味", "いみ", ""),
        ("日本語", "にほんご", ""),
        ("は", "は", ""),
        ("が", "が", ""),
        ("を", "を", ""),
        ("です", "です", ""),
        ("な", "な", ""),
    ]
    .iter()
    .map(|(term, reading, rules)| {
        json!([
            term,
            reading,
            "made-up",
            rules,
            0,
            [format!("meaning of {term}")],
            1,
            ""
        ])
    })
    .collect();
    let path = data.join("made-up-dictionary.zip");
    std::fs::create_dir_all(data).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("index.json", options).unwrap();
    zip.write_all(
        json!({ "title": "Made up", "format": 3, "revision": "1" })
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    zip.start_file("term_bank_1.json", options).unwrap();
    zip.write_all(json!(rows).to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    crate::dictionary::import(data, &path, false).unwrap();
    std::fs::remove_file(path).unwrap();
}

fn know(world: &World, words: &[&str]) {
    let store = world.shared.store.lock().unwrap();
    for word in words {
        store.set_word("ja", word, "", Some("known")).unwrap();
    }
}

fn pairs(found: &[(&str, u32)]) -> Vec<(String, u32)> {
    found.iter().map(|&(w, n)| (w.to_owned(), n)).collect()
}

#[test]
fn the_words_to_learn_leave_out_particles_numbers_and_what_the_dictionary_lacks() {
    let dir = Folder::new();
    make_dictionary(&dir.0);
    let tokens = super::score::content_words(
        &crate::dictionary::segment(&dir.0, "猫が水を飲みます。猫は3匹です。ワンワン").unwrap(),
    );
    // 飲みます is 飲む; が, を, は, です and the number are not words to learn; ワンワン is not in the dictionary.
    assert_eq!(tokens, pairs(&[("猫", 2), ("水", 1), ("飲む", 1)]));
}

#[test]
fn the_estimate_is_the_share_of_content_words_that_are_known() {
    let known = score::Known {
        known: ["猫", "水", "飲む"].map(String::from).into(),
        ignored: ["犬"].map(String::from).into(),
        ..Default::default()
    };
    let text = pairs(&[("猫", 3), ("水", 1), ("走る", 1), ("犬", 5)]);
    let said = score::estimate(score::Basis::Captions, &text, &known);
    // 4 of 5: the ignored word is not counted either way.
    assert_eq!((said.percent, said.words), (Some(80), 5));
    assert_eq!(said.basis, score::Basis::Captions);
    // Too few words to say anything: a title of two words, or a caption of four.
    let few = score::estimate(score::Basis::Title, &pairs(&[("猫", 1), ("水", 1)]), &known);
    assert_eq!((few.percent, few.basis), (None, score::Basis::None));
    let few = score::estimate(score::Basis::Captions, &text[..2], &known);
    assert_eq!(few.percent, None);
    // Nothing known and nothing said are not the same as 0 per cent.
    assert_eq!(
        score::estimate(score::Basis::Captions, &[], &known).percent,
        None
    );
    let all = score::estimate(score::Basis::Captions, &pairs(&[("猫", 9)]), &known);
    assert_eq!(all.percent, Some(100));
}

/// The share understood of these words, for a learner who has these level words and a
/// dictionary that reads 貰う as もらう.
fn understood(levels: &[(&str, &str)], reads: &[(&str, &str)], text: &[(&str, u32)]) -> (u8, u32) {
    let mut known = score::Known::default();
    for (word, reading) in levels {
        known.learn((*word).into(), (*reading).into());
    }
    let sounds = reads
        .iter()
        .map(|(w, r)| ((*w).to_owned(), vec![(*r).to_owned()]))
        .collect();
    let said = score::estimate_with(score::Basis::Captions, &pairs(text), &known, &sounds);
    (said.percent.unwrap(), said.words)
}

const LEVELS: &[(&str, &str)] = &[
    ("言う", "いう"),
    ("出来る", "できる"),
    ("もらう", "もらう"),
    ("終る", "おわる"),
    ("今日", "きょう"),
    ("話", "はなし"),
    ("子供", "こども"),
    ("見る", "みる"),
    ("三", "さん"),
];
const READS: &[(&str, &str)] = &[("貰う", "もらう"), ("終わる", "おわる")];

#[test]
fn grammar_the_dictionary_joins_is_understood_from_its_parts() {
    // と言う, ことが出来る, 今日は, お話, 子供たち: each part is known or grammar.
    let text = [
        ("と言う", 2),
        ("ことが出来る", 1),
        ("今日は", 1),
        ("お話", 1),
        ("子供たち", 1),
    ];
    assert_eq!(understood(LEVELS, READS, &text), (100, 6));
    // The same parts with one that is not known are not understood.
    assert_eq!(
        understood(LEVELS, READS, &[("と走る", 1), ("見る", 4)]),
        (80, 5)
    );
}

#[test]
fn a_known_word_in_another_spelling_is_known() {
    assert_eq!(
        understood(LEVELS, READS, &[("貰う", 2), ("終わる", 2), ("できる", 1)]),
        (100, 5)
    );
    // Not a lone kanji, which may be another word that sounds the same, and not without a
    // reading from the dictionary.
    assert_eq!(
        understood(LEVELS, &[("庄", "さん")], &[("庄", 1), ("見る", 4)]),
        (80, 5)
    );
    assert_eq!(
        understood(LEVELS, &[], &[("貰う", 1), ("見る", 4)]),
        (80, 5)
    );
}

#[test]
fn set_phrases_counters_and_honorifics_are_left_out_of_the_count() {
    // Only 見る counts: 4 of 5 with one unknown word, whatever else is said.
    let text = [
        ("見る", 4),
        ("走る", 1),
        ("ではない", 3),
        ("ありがとうございます", 2),
        ("田中さん", 1),
        ("午前中", 1),
        ("三匹", 1),
        ("一敗", 1),
    ];
    // 田中さん is 田中 (not known) with an honorific: it counts as unknown.
    assert_eq!(understood(LEVELS, READS, &text), (67, 6));
    // Said alone, a name tag or counter makes no estimate at all.
    let few = score::estimate(
        score::Basis::Captions,
        &pairs(&[("さん", 9), ("三匹", 9)]),
        &score::Known::default(),
    );
    assert_eq!(few.percent, None);
}

#[test]
fn a_word_made_only_of_counters_that_means_something_else_is_still_a_word() {
    // 日本人 and 人間 are words, not counted numbers.
    assert_eq!(
        understood(LEVELS, READS, &[("日本人", 1), ("人間", 1), ("見る", 3)]),
        (60, 5)
    );
}

fn one(id: &str, percent: Option<u8>, basis: score::Basis) -> score::Scored {
    score::Scored {
        video: super::helper::Video {
            id: id.into(),
            title: String::new(),
            channel: String::new(),
            duration: None,
            wide: false,
        },
        known: score::Estimate {
            percent,
            basis,
            words: 20,
        },
    }
}

#[test]
fn the_best_order_puts_four_in_five_first() {
    use score::Basis::{Captions, None as Nothing, Title};
    let listed = vec![
        one("none", Option::None, Nothing),
        one("p40", Some(40), Captions),
        one("p100", Some(100), Captions),
        one("p60", Some(60), Captions),
        one("t82", Some(82), Title),
        one("p78", Some(78), Captions),
        one("p95", Some(95), Captions),
        one("p80", Some(80), Captions),
    ];
    let ids = |order| -> Vec<String> {
        score::arrange(listed.clone(), order)
            .into_iter()
            .map(|s| s.video.id)
            .collect()
    };
    // Under 80 per cent and unscored videos are hidden; nearest first, a title is doubted.
    assert_eq!(ids(score::Order::Best), ["p80", "t82", "p95", "p100"]);
    assert_eq!(
        ids(score::Order::Listed),
        ["none", "p40", "p100", "p60", "t82", "p78", "p95", "p80"]
    );
    // Equally near keep the order of the sources.
    let tie = vec![
        one("x", Some(85), Captions),
        one("y", Some(75), Captions),
        one("z", Some(85), Captions),
    ];
    let got: Vec<_> = score::arrange(tie, score::Order::Best)
        .into_iter()
        .map(|s| s.video.id)
        .collect();
    assert_eq!(got, ["x", "z"]);
    // When nothing is understood enough, the best order is empty and the listed one is not.
    let bad = vec![
        one("n", Option::None, Nothing),
        one("h", Some(10), Captions),
    ];
    let got: Vec<_> = score::arrange(bad.clone(), score::Order::Best)
        .into_iter()
        .map(|s| s.video.id)
        .collect();
    assert!(got.is_empty());
    assert_eq!(score::arrange(bad, score::Order::Listed).len(), 2);
}

async fn wait_for_scores(world: &World) -> Value {
    for _ in 0..100 {
        let (_, found) = get(world, "/api/shorts/scores").await;
        if found["scoring"] == 0 {
            return found;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("scoring never finished");
}

fn percent(found: &Value, id: &str) -> (Value, Value) {
    let known = &found["scores"][id];
    (known["basis"].clone(), known["percent"].clone())
}

#[tokio::test]
async fn captions_improve_the_next_feed_and_a_missing_one_falls_back_to_the_title() {
    let world = world(true);
    make_dictionary(&world.dir.0);
    know(&world, &["猫", "水", "好き", "飲む", "犬"]);
    post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "channel", "value": "@made-up" }),
    )
    .await;

    // Captions are fetched in the background, whether or not the page asks again.
    get(&world, "/api/shorts?order=listed").await;
    let found = wait_for_scores(&world).await;
    // 猫 好き 水 飲む 犬 known, 走る not, and 猫 twice more: 7 of 8 words.
    assert_eq!(
        percent(&found, "aaaaaaaaaa1"),
        (json!("captions"), json!(88))
    );
    // Hard words only: understood not at all.
    assert_eq!(
        percent(&found, "cccccccccc3"),
        (json!("captions"), json!(0))
    );
    // No captions at all and a helper that failed: the title, or nothing.
    for id in ["eeeeeeeeee5", "ffffffffff6"] {
        assert_ne!(found["scores"][id]["basis"], "captions", "{id}");
    }

    // The next feed is ordered by what is said, and the title-only ones keep their places after it.
    let (_, best) = get(&world, "/api/shorts").await;
    assert_eq!(best["order"], "best");
    assert_eq!(best["videos"][0]["id"], "aaaaaaaaaa1");
    assert_eq!(best["videos"][0]["known"]["percent"], 88);
    // Anything under 80 per cent, and anything not scored, is hidden here.
    for v in best["videos"].as_array().unwrap() {
        assert!(v["known"]["percent"].as_u64().unwrap() >= 80, "{v}");
    }
    let (_, listed) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(listed["order"], "listed");
    let ids = |v: &Value| -> Vec<String> {
        v["videos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        ids(&listed)[0],
        "aaaaaaaaaa1",
        "listed order is the sources' own"
    );
    assert_eq!(ids(&listed).len(), 5);
    let (status, _) = get(&world, "/api/shorts?order=whatever").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A video with no captions is remembered as that; a failed one is tried again after an hour, a good one never.
    wait_for_scores(&world).await;
    let asked = world.kept.lock().unwrap().asked.clone();
    let times = |id: &str| {
        asked
            .iter()
            .filter(|a| **a == format!("captions: {id}"))
            .count()
    };
    assert_eq!(times("aaaaaaaaaa1"), 1, "{asked:?}");
    assert_eq!(times("eeeeeeeeee5"), 1, "{asked:?}");
    assert_eq!(
        times("ffffffffff6"),
        1,
        "tried again only after an hour: {asked:?}"
    );
}

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::scoring::Timing;

fn quick() -> Timing {
    Timing {
        refresh: Duration::from_secs(3600),
        list_retry: Duration::from_millis(300),
        cooldown: Duration::from_secs(3600),
        backoff: Duration::from_millis(400),
        backoff_max: Duration::from_millis(800),
        idle: Duration::from_millis(200),
    }
}

/// A world on the folder given, with the helper at `address` and these waits.
fn world_at(
    dir: Folder,
    address: std::net::SocketAddr,
    kept: fake::Shared,
    timing: Timing,
) -> World {
    let text = format!("http://{address}");
    let shared = crate::web::open(&dir.0, None).unwrap();
    let service = Arc::new(super::helper::Service::with(Some(&text), timing));
    let app = super::router_with(service).with_state(shared.clone());
    World {
        app,
        kept,
        shared,
        dir,
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

fn asked_captions(world: &World) -> usize {
    world
        .kept
        .lock()
        .unwrap()
        .asked
        .iter()
        .filter(|a| a.starts_with("captions"))
        .count()
}

async fn many(world: &World) {
    make_dictionary(&world.dir.0);
    know(world, &["猫", "水", "好き", "飲む", "犬"]);
    post(
        world,
        "/api/shorts/sources",
        json!({ "kind": "search", "value": "many" }),
    )
    .await;
}

#[tokio::test]
async fn videos_are_scored_in_the_background_three_at_a_time_without_a_page() {
    let (address, kept) = fake::start();
    let world = world_at(Folder::new(), address, kept, quick());
    world.kept.lock().unwrap().delay_ms = 150;
    let begun = Instant::now();
    // Adding a source is all that is done: nobody asks for the feed.
    many(&world).await;
    loop {
        let (_, f) = get(&world, "/api/shorts").await;
        if f["progress"]["checked"] == 30 {
            break;
        }
        assert!(begun.elapsed() < Duration::from_secs(10), "too slow: {f}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let took = begun.elapsed();
    let most = world.kept.lock().unwrap().most_at_once;
    assert_eq!(most, 3, "three at once, never more");
    // One at a time it would take 30 x 150 ms = 4.5 s.
    assert!(took < Duration::from_millis(3500), "{took:?}");
    let (_, found) = get(&world, "/api/shorts").await;
    let shown = found["videos"].as_array().unwrap();
    // The 80% filter holds: the fifteen easy ones, none of the hard ones.
    assert_eq!(shown.len(), 15, "{found}");
    for v in shown {
        assert!(v["known"]["percent"].as_u64().unwrap() >= 80, "{v}");
        assert_eq!(v["known"]["basis"], "captions");
    }
    assert_eq!(found["scoring"], 0);
    assert_eq!(found["progress"]["total"], 30);
    assert_eq!(found["progress"]["checked"], 30);
    assert_eq!(found["progress"]["matching"], 15);
}

#[test]
fn what_is_fetched_first_is_short_and_from_sources_that_did_well() {
    let v = |id: &str, seconds: u32| super::helper::Video {
        id: id.into(),
        title: String::new(),
        channel: String::new(),
        duration: Some(seconds),
        wide: false,
    };
    let lists = vec![
        vec![v("a0", 100), v("a1", 20), v("a2", 60), v("shared", 5)],
        vec![v("b0", 10), v("b1", 90), v("shared", 5)],
        vec![v("c0", 30), v("c1", 40), v("c2", 50)],
    ];
    let none = std::collections::HashMap::new();
    // Nothing known: the shortest first.
    let got = super::scoring::order_for_test(&lists, &none);
    assert_eq!(got[..3], ["shared", "b0", "a1"]);
    assert_eq!(got.len(), 9, "a video in two sources once");
    // Source c had good ones, b had bad ones: c first, b last.
    let checked: std::collections::HashMap<String, Option<u8>> = [
        ("c9", Some(90)),
        ("c8", Some(85)),
        ("b9", Some(10)),
        ("b8", None),
        ("b7", Some(5)),
    ]
    .iter()
    .map(|(k, p)| ((*k).to_owned(), *p))
    .collect();
    let mut lists = lists;
    lists[2].extend([v("c9", 1), v("c8", 1)]);
    lists[1].extend([v("b9", 1), v("b8", 1), v("b7", 1)]);
    let got = super::scoring::order_for_test(&lists, &checked);
    assert_eq!(got[..3], ["c0", "c1", "c2"], "{got:?}");
    assert_eq!(got.last().unwrap(), "b1", "{got:?}");
}

#[tokio::test]
async fn after_a_restart_the_feed_is_there_at_once_without_asking_the_helper() {
    let (address, kept) = fake::start();
    let first = world_at(Folder::new(), address, kept, quick());
    many(&first).await;
    until("every video checked", || asked_captions(&first) >= 30).await;
    // wait for the last row to be written
    loop {
        let (_, f) = get(&first, "/api/shorts").await;
        if f["progress"]["checked"] == 30 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Same folder, a new run, and a helper that is not there at all.
    let dir = Folder(first.dir.0.clone());
    let second = world_at(
        dir,
        "127.0.0.1:1".parse().unwrap(),
        Default::default(),
        quick(),
    );
    let begun = Instant::now();
    let (_, found) = get(&second, "/api/shorts").await;
    let took = begun.elapsed();
    assert_eq!(found["videos"].as_array().unwrap().len(), 15, "{found}");
    assert_eq!(found["progress"]["checked"], 30);
    assert!(took < Duration::from_millis(1000), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_helper_is_left_alone_for_a_while_and_then_tried_again() {
    let (address, kept) = fake::start();
    let slow = Timing {
        backoff: Duration::from_millis(2500),
        backoff_max: Duration::from_millis(2500),
        ..quick()
    };
    let world = world_at(Folder::new(), address, kept, slow);
    world.kept.lock().unwrap().fail = true;
    many(&world).await;
    until("five failures", || asked_captions(&world) >= 5).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let tried = asked_captions(&world);
    assert!(
        (5..=8).contains(&tried),
        "gave up after five in a row: {tried}"
    );
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(found["progress"]["resting"], true, "{found}");
    assert!(found["scoring"].as_u64().unwrap() >= 22);
    // The helper comes back: scoring picks up by itself.
    world.kept.lock().unwrap().fail = false;
    until("recovered", || asked_captions(&world) >= 30).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sources_are_listed_again_and_new_videos_get_scored() {
    let (address, kept) = fake::start();
    let timing = Timing {
        refresh: Duration::from_millis(400),
        ..quick()
    };
    let world = world_at(Folder::new(), address, kept, timing);
    many(&world).await;
    until("first round", || asked_captions(&world) >= 30).await;
    world.kept.lock().unwrap().more = true;
    until("the new video is fetched", || {
        world
            .kept
            .lock()
            .unwrap()
            .asked
            .iter()
            .any(|a| a == "captions: many9999999")
    })
    .await;
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(found["progress"]["total"], 31);
}

#[tokio::test]
async fn level_lists_count_as_known_only_when_the_user_has_them() {
    let world = world(true);
    make_dictionary(&world.dir.0);
    let known = || score::Known::load(&world.shared).unwrap();
    assert!(known().known.is_empty(), "no list, nothing invented");
    std::fs::write(
        world.dir.0.join("jlpt.json"),
        json!({ "words": { "N5": [["猫", "ねこ"]], "N4": [["水", "みず"]], "N3": [["犬", "いぬ"]] } }).to_string(),
    )
    .unwrap();
    let mut got: Vec<_> = known().known.into_iter().collect();
    got.sort();
    let mut want = vec!["猫".to_owned(), "水".to_owned()];
    want.sort();
    assert_eq!(got, want, "N5 and N4 only");
}

#[tokio::test]
async fn a_hostile_title_stays_text_in_the_scored_feed() {
    let world = world(true);
    make_dictionary(&world.dir.0);
    post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "channel", "value": "@made-up" }),
    )
    .await;
    let (_, found) = get(&world, "/api/shorts?order=listed").await;
    let hostile = found["videos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "cccccccccc3")
        .unwrap();
    assert_eq!(
        hostile["title"],
        "<img src=x onerror=alert(1)> こんにちは、今日はいい天気ですね、ありがとう"
    );
    assert!(hostile["known"]["percent"].is_null() || hostile["known"]["percent"].is_number());
    wait_for_scores(&world).await;
}

#[test]
fn english_and_machine_made_videos_are_left_out() {
    // Mostly Latin letters, or the words that give them away.
    assert!(!keep(&made(
        "Learn Japanese ひらがな fast",
        "English Corner",
        Some(60.0)
    )));
    assert!(!keep(&made(
        "日本語の挨拶 English subtitles",
        "Made-up",
        Some(60.0)
    )));
    assert!(!keep(&made("AI 音声で読むニュース", "Made-up", Some(60.0))));
    assert!(!keep(&made("ずんだもんの日本語", "Made-up", Some(60.0))));
    assert!(!keep(&made("英語で話す日本語", "Made-up", Some(60.0))));
    assert!(!keep(&made(
        "いらっしゃいませ！One minute Japanese lesson",
        "Made-up",
        Some(60.0)
    )));
    assert!(!keep(&made("やさしい日本語", "みみ English", Some(60.0))));
    // Japanese with a little Latin, and "ai" inside another word, stay.
    assert!(keep(&made(
        "JLPT N5 ゆっくり日本語会話",
        "Made-up",
        Some(60.0)
    )));
    assert!(keep(&made(
        "はたらく日本語 挨拶",
        "Fuji Center ふじ",
        Some(60.0)
    )));
}

#[tokio::test]
async fn a_hidden_video_or_channel_leaves_the_feed_for_good() {
    let world = world(true);
    post(
        &world,
        "/api/shorts/sources",
        json!({ "kind": "channel", "value": "@made-up" }),
    )
    .await;
    let (_, before) = get(&world, "/api/shorts?order=listed").await;
    let count = before["videos"].as_array().unwrap().len();
    assert!(count >= 2, "{before}");
    let id = before["videos"][0]["id"].as_str().unwrap().to_owned();
    let (status, _) = post(&world, "/api/shorts/hide", json!({ "id": id })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, after) = get(&world, "/api/shorts?order=listed").await;
    assert_eq!(after["videos"].as_array().unwrap().len(), count - 1);
    let channel = after["videos"][0]["channel"].as_str().unwrap().to_owned();
    let (status, _) = post(&world, "/api/shorts/hide", json!({ "channel": channel })).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, gone) = get(&world, "/api/shorts?order=listed").await;
    assert!(gone["videos"].as_array().unwrap().is_empty(), "{gone}");
    // Not a video id, nothing, or both: refused.
    for body in [
        json!({ "id": "x" }),
        json!({}),
        json!({ "id": id, "channel": "a" }),
    ] {
        let (status, _) = post(&world, "/api/shorts/hide", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
