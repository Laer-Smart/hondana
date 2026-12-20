//! Online anime against a made-up miwayomi, which also plays the video host.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{fake, fetch, online};
use crate::ai::tests::Folder;

struct World {
    app: Router,
    kept: fake::Shared,
    host: SocketAddr,
    /// Stands for something on this machine that no source may reach.
    private: TcpListener,
    _dir: Folder,
}

/// The app with the made-up miwayomi. Of this machine's addresses only the made-up video
/// host may be fetched from.
fn world() -> World {
    let (host, kept) = fake::start();
    let private = TcpListener::bind("127.0.0.1:0").unwrap();
    private.set_nonblocking(true).unwrap();
    let dir = Folder::new();
    let fetcher = fetch::Fetcher::new(Arc::new(move |a: SocketAddr| a == host));
    let server = online::Service::new(Some(&format!("http://{host}")), fetcher);
    let app = super::routes(server).with_state(crate::web::open(&dir.0, None).unwrap());
    World {
        app,
        kept,
        host,
        private,
        _dir: dir,
    }
}

async fn send(
    app: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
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
    let response = app.clone().oneshot(request.unwrap()).await.unwrap();
    let (head, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 32 * 1024 * 1024).await.unwrap();
    (head.status, head.headers, bytes.to_vec())
}

fn value(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|_| String::from_utf8_lossy(bytes).into())
}

async fn get(world: &World, path: &str) -> (StatusCode, Value) {
    let (status, _, bytes) = send(&world.app, Method::GET, path, &[], None).await;
    (status, value(&bytes))
}

async fn post(world: &World, path: &str, body: Value) -> (StatusCode, Value) {
    let (status, _, bytes) = send(&world.app, Method::POST, path, &[], Some(body)).await;
    (status, value(&bytes))
}

/// A search and the episodes of what it found: the series key and the episode ids.
async fn listed(world: &World) -> (String, Vec<String>) {
    let search = json!({ "source": "9007199254740993", "query": "one" });
    let (status, found) = post(world, "/api/anime/search", search).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let key = found["series"][0]["key"].as_str().unwrap().to_owned();
    let (_, series) = get(world, &format!("/api/anime/episodes?s={key}")).await;
    let ids = series["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect();
    (key, ids)
}

#[tokio::test(flavor = "multi_thread")]
async fn search_list_and_keep_the_place() {
    let world = world();
    let (_, sources) = get(&world, "/api/anime/sources").await;
    assert_eq!(sources["sources"][0]["id"], "9007199254740993");
    assert_eq!(sources["sources"].as_array().unwrap().len(), 2);

    let (key, ids) = listed(&world).await;
    assert_eq!(world.kept.lock().unwrap().urls, ["/anime/one?x=1&y=2"]);
    let (_, series) = get(&world, &format!("/api/anime/episodes?s={key}")).await;
    assert_eq!(series["title"], "Made-up one");
    assert_eq!(series["episodes"][0]["name"], "Episode 1", "oldest first");
    assert_eq!(series["episodes"][2]["name"], "Episode 3");

    let (_, shelf) = get(&world, "/api/anime").await;
    assert_eq!(shelf["online"], true);
    assert_eq!(shelf["watching"], json!([]));
    let place = json!({ "s": key, "e": ids[1], "position": 42.5, "watched": true });
    let (status, _) = post(&world, "/api/anime/progress", place).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, shelf) = get(&world, "/api/anime").await;
    assert_eq!(shelf["watching"][0]["key"], key.as_str());
    let (_, series) = get(&world, &format!("/api/anime/episodes?s={key}")).await;
    assert_eq!(series["episodes"][1]["position"], 42.5);
    assert_eq!(series["episodes"][1]["watched"], true);
    let (_, one) = get(&world, &format!("/api/anime/episode?s={key}&e={}", ids[1])).await;
    assert_eq!(one["position"], 42.5);
    assert_eq!(one["prev"], ids[0].as_str());
    assert_eq!(one["next"], ids[2].as_str());
    assert_eq!(one["subtitles"], json!([]));

    for nowhere in [
        json!({ "s": key, "e": "999", "position": 1 }),
        json!({ "s": "o:999", "e": ids[0], "position": 1 }),
    ] {
        let (status, _) = post(&world, "/api/anime/progress", nowhere).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // A video's address is not something a caller can give.
    let url = format!(
        "/api/anime/video?s={key}&e=http://{}/video/movie.mp4",
        world.host
    );
    assert_eq!(get(&world, &url).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_is_relayed_in_parts() {
    let world = world();
    let (key, ids) = listed(&world).await;
    let host = world.host;
    world.kept.lock().unwrap().videos = json!([
        { "videoUrl": format!("http://{host}/video/list.m3u8"), "videoTitle": "Stream 1080p",
          "preferred": true },
        { "videoUrl": "magnet:?xt=urn:btih:0", "videoTitle": "Torrent" },
        { "videoUrl": format!("http://{host}/video/plain.mp4"), "videoTitle": "Low 360p",
          "preferred": false },
        { "videoUrl": format!("http://{host}/video/movie.mp4"), "videoTitle": "High 720p",
          "preferred": false,
          "headers": { "Referer": "https://made.up/", "user-agent": "made-up",
                       "origin": "https://made.up", "cookie": "no=1", "authorization": "no" },
          "subtitleTracks": [], "audioTracks": [] },
    ]);
    let (_, one) = get(&world, &format!("/api/anime/episode?s={key}&e={}", ids[0])).await;
    assert_eq!(one["qualities"], json!(["Low 360p", "High 720p"]));
    assert_eq!(one["quality"], 1, "the sharpest");
    let video = format!("/{}", one["video"].as_str().unwrap());
    assert!(!video.contains("movie"), "{video}");

    let movie = fake::movie();
    let size = movie.len();
    let chunk = online::CHUNK as usize;
    for (asked, start, end) in [
        ("bytes=0-", 0, chunk),
        ("bytes=10-19", 10, 20),
        ("bytes=5000000-", 5_000_000, size),
        ("bytes=-100", size - 100, size),
    ] {
        let (status, head, bytes) = send(
            &world.app,
            Method::GET,
            &video,
            &[("range", asked), ("cookie", "me=1")],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT, "{asked}");
        assert_eq!(head[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(
            head[header::CONTENT_RANGE],
            format!("bytes {start}-{}/{size}", end - 1).as_str()
        );
        assert!(!head.contains_key(header::SET_COOKIE));
        assert!(bytes == movie[start..end], "{asked}");
    }
    {
        let kept = world.kept.lock().unwrap();
        let sent = kept.fetched.last().unwrap();
        assert_eq!(sent["referer"], "https://made.up/");
        assert_eq!(sent["origin"], "https://made.up");
        assert_eq!(sent["user-agent"], "made-up");
        assert!(!sent.contains_key("cookie") && !sent.contains_key("authorization"));
        assert_eq!(kept.videos_asked, 1, "the addresses are asked for once");
    }
    let (status, head, _) = send(
        &world.app,
        Method::GET,
        &video.replace("q=1", "q=0"),
        &[("range", "bytes=0-9")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(head[header::CONTENT_TYPE], "video/mp4", "octet-stream");
    let (status, _, _) = send(
        &world.app,
        Method::GET,
        &video,
        &[("range", "bytes=99999999-")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_cannot_reach_inwards() {
    let world = world();
    let (key, ids) = listed(&world).await;
    let host = world.host;
    let private = world.private.local_addr().unwrap();
    let one = format!("/api/anime/episode?s={key}&e={}", ids[0]);
    let video = format!("/api/anime/video?s={key}&e={}&q=0", ids[0]);
    let play = async |url: String| {
        world.kept.lock().unwrap().videos = json!([{ "videoUrl": url, "videoTitle": "v" }]);
        get(&world, &one).await;
        get(&world, &video).await
    };
    for url in [
        format!("http://{private}/x.mp4"),
        format!("http://localhost:{}/x.mp4", private.port()),
        format!("http://[::ffff:127.0.0.1]:{}/x.mp4", private.port()),
        format!("http://{host}/video/moved.mp4?url=http://{private}/x.mp4"),
        format!("http://{host}/video/moved.mp4?url=http://169.254.169.254/x.mp4"),
        format!("http://{host}/video/moved.mp4?url=file:///etc/passwd"),
    ] {
        let (status, answer) = play(url.clone()).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{url}");
        assert_eq!(
            answer["error"], "The video could not be fetched from the source.",
            "{url}"
        );
    }
    assert!(world.private.accept().is_err(), "nothing was connected to");

    let moved = format!("http://{host}/video/moved.mp4?url=/video/movie.mp4");
    assert_eq!(play(moved).await.0, StatusCode::PARTIAL_CONTENT);
    let (status, answer) = play(format!("http://{host}/video/page.mp4")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        answer["error"],
        "This source's video format is not supported yet."
    );
    let (_, answer) = play(format!("http://{host}/video/gone.mp4")).await;
    assert!(answer["error"].as_str().unwrap().contains("403"));
    // The picture is at a private address too.
    let cover = get(&world, &format!("/api/anime/cover?s={key}")).await;
    assert_eq!(cover.0, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_played_is_said() {
    let world = world();
    let (key, ids) = listed(&world).await;
    let one = format!("/api/anime/episode?s={key}&e={}", ids[0]);
    world.kept.lock().unwrap().videos = json!([
        { "videoUrl": "https://made.up/list.m3u8" }, { "videoUrl": "https://made.up/list.mpd" },
        { "videoUrl": "magnet:?xt=urn:btih:0" } ]);
    let (_, found) = get(&world, &one).await;
    assert_eq!(found["video"], Value::Null);
    assert_eq!(
        found["problem"],
        "This source's video format is not supported yet."
    );
    world.kept.lock().unwrap().videos = json!([]);
    let (_, found) = get(&world, &one).await;
    assert_eq!(
        found["problem"],
        "The source gave no video for this episode."
    );

    let search = json!({ "source": "8", "query": "x" });
    let (status, answer) = post(&world, "/api/anime/search", search).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(answer["error"], "miwayomi: Made-up source failure");
    for source in ["../x", "a", ""] {
        let search = json!({ "source": source });
        let (status, _) = post(&world, "/api/anime/search", search).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{source}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn extensions_and_repositories() {
    let world = world();
    let repo = json!({ "url": "https://repo.example/index.min.json", "add": true });
    let (status, answer) = post(&world, "/api/anime/repos", repo).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let bad = json!({ "url": "file:///etc/passwd", "add": true });
    assert_eq!(
        post(&world, "/api/anime/repos", bad).await.0,
        StatusCode::BAD_REQUEST
    );

    let (_, found) = get(&world, "/api/anime/extensions").await;
    assert_eq!(found["repos"][0], "https://repo.example/index.min.json");
    assert_eq!(found["extensions"][0]["id"], "made.up.anime");
    assert_eq!(found["extensions"][0]["installed"], false);

    let install = json!({ "action": "install", "id": "made.up.anime" });
    let (status, _) = post(&world, "/api/anime/extensions", install.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        world.kept.lock().unwrap().installs,
        [json!({ "repoUrl": "https://repo.example/index.min.json", "apk": "made-up.apk" })]
    );
    let (_, found) = get(&world, "/api/anime/extensions").await;
    assert_eq!(found["extensions"][0]["installed"], true);
    let other = json!({ "action": "install", "id": "not.offered" });
    let (status, answer) = post(&world, "/api/anime/extensions", other).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");

    let remove = json!({ "action": "uninstall", "id": "made.up.anime" });
    let (status, _) = post(&world, "/api/anime/extensions", remove.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, answer) = post(&world, "/api/anime/extensions", remove).await;
    assert_eq!(answer["error"], "miwayomi: extension not installed");

    // Another website cannot ask for any of this.
    let (status, ..) = send(
        &world.app,
        Method::POST,
        "/api/anime/extensions",
        &[("sec-fetch-site", "cross-site")],
        Some(install),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_server_it_says_what_to_set() {
    let dir = Folder::new();
    let app = super::router(None).with_state(crate::web::open(&dir.0, None).unwrap());
    let (_, _, bytes) = send(&app, Method::GET, "/api/anime", &[], None).await;
    assert_eq!(
        value(&bytes),
        json!({ "series": [], "online": false, "watching": [] })
    );
    for path in [
        "/api/anime/sources",
        "/api/anime/extensions",
        "/api/anime/episodes?s=o:1",
    ] {
        let (status, _, bytes) = send(&app, Method::GET, path, &[], None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        let said = value(&bytes)["error"].as_str().unwrap().to_owned();
        assert!(said.contains("HONDANA_MIWAYOMI"), "{said}");
    }
}
