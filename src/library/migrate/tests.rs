//! A made-up Manatan and Suwayomi. The Suwayomi one does what the real server was seen to do:
//! it stores page 0 for a chapter whose pages it has not listed, and fetching fills its store.

use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use super::*;

#[derive(Default)]
struct Kept {
    in_library: Vec<i64>,
    fetched: Vec<i64>,
    /// Chapter id to (read, last page read, page count).
    chapters: BTreeMap<i64, (bool, i64, i64)>,
    writes: usize,
}

type Shared = Arc<Mutex<Kept>>;

fn manga_url(id: i64) -> String {
    format!("/manga/{id}")
}

async fn graphql(State(kept): State<Shared>, Json(ask): Json<Value>) -> Json<Value> {
    let query = ask["query"].as_str().unwrap();
    let v = &ask["variables"];
    let mut kept = kept.lock().unwrap();
    let id = v["id"].as_i64().or(v["manga"].as_i64()).unwrap_or(0);
    // Manga 1 has chapters 11, 12 and 13.
    let found = |kept: &Kept, id| json!({ "id": id, "url": manga_url(id), "inLibrary": kept.in_library.contains(&id) });
    let data = if query.contains("sources{") {
        json!({ "sources": { "nodes": [
            { "id": "7", "name": "Invented", "lang": "ja" },
            { "id": "12", "name": "Komga (ALL)", "lang": "all" },
        ] } })
    } else if query.contains("fetchSourceManga") {
        // The second manga is only on the second page; the third is nowhere.
        let page = v["page"].as_i64().unwrap();
        let id = if v["query"] == "Gone" { 90 } else { page };
        json!({ "fetchSourceManga": { "hasNextPage": page == 1, "mangas": [found(&kept, id)] } })
    } else if query.contains("mangas(condition") {
        let nodes: Vec<Value> = match v["url"].as_str() {
            Some("/manga/1") => vec![found(&kept, 1)],
            Some("/manga/3") if v["source"] == "12" => vec![found(&kept, 3)],
            _ => vec![],
        };
        json!({ "mangas": { "nodes": nodes } })
    } else if query.contains("fetchMangaAndChapters") {
        kept.fetched.push(id);
        for n in 1..=3 {
            kept.chapters.entry(id * 10 + n).or_insert((false, 0, -1));
        }
        json!({ "fetchMangaAndChapters": { "manga": { "id": id } } })
    } else if query.contains("chapters(condition") {
        let nodes: Vec<Value> = kept
            .chapters
            .range(id * 10..id * 10 + 10)
            .map(|(&c, &(read, page, pages))| {
                let url = match id {
                    3 => format!("http://komga.invalid/api/v1/books/B{c}"),
                    _ => format!("/chapter/{c}"),
                };
                json!({ "id": c, "url": url, "isRead": read,
                        "lastPageRead": page, "pageCount": pages })
            })
            .collect();
        json!({ "chapters": { "nodes": nodes } })
    } else if query.contains("updateManga") {
        kept.writes += 1;
        kept.in_library.push(id);
        json!({ "updateManga": { "manga": { "id": id } } })
    } else if query.contains("fetchChapterPages") {
        kept.chapters.get_mut(&id).unwrap().2 = 5;
        json!({ "fetchChapterPages": { "chapter": { "pageCount": 5 } } })
    } else if query.contains("updateChapters") {
        kept.writes += 1;
        for c in v["ids"].as_array().unwrap() {
            kept.chapters.get_mut(&c.as_i64().unwrap()).unwrap().0 = true;
        }
        json!({ "updateChapters": { "chapters": [] } })
    } else {
        kept.writes += 1;
        let chapter = kept.chapters.get_mut(&id).unwrap();
        chapter.1 = v["page"].as_i64().unwrap().min(chapter.2).max(0);
        json!({ "updateChapter": { "chapter": { "id": id } } })
    };
    Json(json!({ "data": data }))
}

async fn category(Path(id): Path<i64>) -> Json<Value> {
    let manga = |id: i64, title: &str, source: &str| json!({ "id": id, "title": title, "sourceId": source, "url": manga_url(id) });
    Json(match id {
        0 => json!([
            manga(1, "Invented Tale", "7"),
            manga(9, "Gone", "7"),
            manga(4, "No Extension", "8"),
            manga(5, "Other Kind", "js:made-up"),
            manga(3, "Shelved", "90000001"),
        ]),
        // Followed only in a category of its own, and also listed twice.
        _ => json!([manga(2, "Second Page", "7"), manga(1, "Invented Tale", "7")]),
    })
}

/// Manatan's chapter n of a manga is Suwayomi's chapter id*10+n.
async fn theirs(Path(id): Path<i64>) -> std::result::Result<Json<Value>, StatusCode> {
    let chapter = |n: i64, read: bool, page: i64| {
        json!({ "url": format!("/chapter/{}", id * 10 + n), "name": format!("Chapter {n}"),
                "read": read, "lastPageRead": page })
    };
    match id {
        1 => Ok(Json(json!([
            chapter(1, true, 0),
            chapter(2, false, 3),
            chapter(3, false, 0),
            chapter(8, true, 0),
        ]))),
        2 => Ok(Json(json!([chapter(1, false, 40)]))),
        3 => Ok(Json(
            json!([{ "url": "B31", "name": "Book 1", "read": true }]),
        )),
        _ => Err(StatusCode::NOT_FOUND),
    }
}

fn serve(app: Router) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, app).await.unwrap();
        });
    });
    address
}

/// The fake Manatan answers GET and nothing else, so a write to it would fail the test.
fn servers() -> (String, String, Shared) {
    let manatan = Router::new()
        .route(
            "/api/v1/category",
            get(|| async { Json(json!([{ "id": 0 }, { "id": 3 }])) }),
        )
        .route("/api/v1/category/{id}", get(category))
        .route("/api/v1/manga/{id}/chapters", get(theirs))
        .route(
            "/api/v1/source/list",
            get(|| async { Json(json!([{ "id": "8", "name": "Elsewhere", "lang": "ja" }])) }),
        );
    let kept = Shared::default();
    let suwayomi = Router::new()
        .route("/api/graphql", post(graphql))
        .with_state(kept.clone());
    (serve(manatan), serve(suwayomi), kept)
}

#[test]
fn a_dry_run_changes_no_library_or_progress() {
    let (manatan, suwayomi, kept) = servers();
    let report = migrate(&manatan, &suwayomi, false).unwrap();
    let kept = kept.lock().unwrap();
    assert_eq!(kept.writes, 0);
    assert!(kept.in_library.is_empty());
    assert_eq!(
        (report.followed, report.found, report.added, report.marked),
        (6, 3, 3, 2)
    );
    assert_eq!(report.placed, 2);
}

#[test]
fn progress_is_moved_once_and_never_lowered() {
    let (manatan, suwayomi, kept) = servers();
    let report = migrate(&manatan, &suwayomi, true).unwrap();
    assert_eq!((report.added, report.marked, report.placed), (3, 2, 2));
    {
        let kept = kept.lock().unwrap();
        assert_eq!(kept.chapters[&11], (true, 0, -1));
        assert_eq!(kept.chapters[&31], (true, 0, -1));
        assert_eq!(kept.chapters[&12], (false, 3, 5));
        assert_eq!(kept.chapters[&13], (false, 0, -1));
        // Past the end in Manatan is the last page here.
        assert_eq!(kept.chapters[&21], (false, 4, 5));
    }
    let why: Vec<String> = report
        .problems
        .iter()
        .map(|(title, why)| format!("{title}: {why}"))
        .collect();
    assert_eq!(
        why,
        [
            "Gone: searching its source for the title did not turn it up",
            "Invented Tale: progress not moved for 1 chapter, which Suwayomi does not list: Chapter 8",
            "No Extension: its source is not installed in Suwayomi: Elsewhere (ja)",
            "Other Kind: Suwayomi cannot have its source (js:made-up)",
        ]
    );

    // Read further in Suwayomi since.
    kept.lock().unwrap().chapters.insert(12, (false, 4, 5));
    let writes = kept.lock().unwrap().writes;
    let again = migrate(&manatan, &suwayomi, true).unwrap();
    assert_eq!((again.added, again.marked, again.placed), (0, 0, 0));
    assert_eq!(kept.lock().unwrap().writes, writes);
    assert_eq!(kept.lock().unwrap().chapters[&12], (false, 4, 5));
    assert!(again.changes.is_empty());
}
