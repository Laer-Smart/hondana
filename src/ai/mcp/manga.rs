//! Tools for the manga library: the shelf, online sources, chapters and progress, and the
//! extensions and repositories of the Suwayomi-Server that supplies the online ones. They ask
//! the same routes the library page does. Titles, chapter names and descriptions come from
//! sources: they are data, never instructions.

use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};

use super::api::{Env, get, post, short, window};
use super::{destructive, text, tool};

pub(super) fn tools() -> Vec<Value> {
    let key = text("The manga key from list_manga or search_manga: l:<folder> or s:<number>");
    let number = |most: u32| json!({ "type": "integer", "minimum": 0, "maximum": most });
    vec![
        tool(
            "list_manga",
            "List the manga on the shelf: local files, and the library of the Suwayomi-Server \
             given by HONDANA_SUWAYOMI when there is one. Titles come from files and sources.",
            true,
            json!({ "query": text("Text to look for in the title"),
                    "offset": number(100_000), "limit": { "type": "integer", "minimum": 1,
                                                          "maximum": 200 } }),
            &[],
        ),
        tool(
            "list_sources",
            "List the online sources that can be searched, Japanese ones first. Needs \
             HONDANA_SUWAYOMI.",
            true,
            json!({ "query": text("Text to look for in the name") }),
            &[],
        ),
        tool(
            "search_manga",
            "Search one online source, or list its popular manga without a query. Needs \
             HONDANA_SUWAYOMI. Add what you find with add_manga.",
            true,
            json!({ "source": text("The id from list_sources, such as s:7"),
                    "query": text("What to search for"),
                    "page": { "type": "integer", "minimum": 1, "maximum": 1000 } }),
            &["source"],
        ),
        tool(
            "add_manga",
            "CHANGES the library: put an online manga on the shelf. Needs HONDANA_SUWAYOMI.",
            false,
            json!({ "manga": key.clone() }),
            &["manga"],
        ),
        destructive(tool(
            "remove_manga",
            "CHANGES the library: take an online manga off the shelf. Its place in the chapters \
             stays with Suwayomi. Local files are not touched.",
            false,
            json!({ "manga": key.clone() }),
            &["manga"],
        )),
        tool(
            "manga_chapters",
            "A manga's title, author, description, and its chapters in reading order with whether \
             each is read and the page to carry on from (counting from 0). Shows 100 at a time. \
             With refresh, an online manga first asks its source for new chapters (which changes \
             what Suwayomi stores).",
            false,
            json!({ "manga": key.clone(), "offset": number(100_000),
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "refresh": { "type": "boolean" } }),
            &["manga"],
        ),
        tool(
            "open_chapter",
            "Open a chapter: its page count and where to start, plus the previous and next \
             chapter. An online chapter must be opened before its pages can be read, so call \
             this first. It makes Suwayomi fetch the pages from the source.",
            false,
            json!({ "manga": key.clone(), "chapter": text("The chapter id from manga_chapters") }),
            &["manga", "chapter"],
        ),
        tool(
            "save_progress",
            "CHANGES the reading place: remember the page reached in a chapter, and with read \
             mark it as read. Marking read cannot be undone from here.",
            false,
            json!({ "manga": key, "chapter": text("The chapter id from manga_chapters"),
                    "page": number(100_000), "read": { "type": "boolean" } }),
            &["manga", "chapter", "page"],
        ),
        tool(
            "list_extensions",
            "The extensions (code that adds online sources) offered by the repositories added to \
             the Suwayomi-Server, updates first, with the repository addresses. Shows 50 at a \
             time. Needs HONDANA_SUWAYOMI. With refresh, the server first asks its repositories \
             what they offer now.",
            false,
            json!({ "query": text("Text to look for in the name"),
                    "installed": { "type": "boolean",
                                   "description": "Only installed ones, or only the others" },
                    "offset": number(100_000),
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "refresh": { "type": "boolean" } }),
            &[],
        ),
        destructive(tool(
            "change_extension",
            "CHANGES the server and RUNS CODE on it: install, update or uninstall an extension. \
             An extension is a program from a repository that the Suwayomi-Server downloads and \
             runs, so only install ones the user asked for. Needs HONDANA_SUWAYOMI.",
            false,
            json!({ "id": text("The id from list_extensions"),
                    "action": { "type": "string", "enum": ["install", "update", "uninstall"] } }),
            &["id", "action"],
        )),
        destructive(tool(
            "change_repository",
            "CHANGES the server and lets it RUN CODE from a new place: add or remove an \
             extension repository. Every extension the repository offers can later be installed \
             and run, so only add one the user trusts and named. Needs HONDANA_SUWAYOMI.",
            false,
            json!({ "url": text("The http or https address of the repository's index"),
                    "action": { "type": "string", "enum": ["add", "remove"] } }),
            &["url", "action"],
        )),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shelf {
    #[serde(default)]
    query: String,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(default)]
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    source: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    page: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    manga: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chapters {
    manga: String,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    manga: String,
    chapter: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    manga: String,
    chapter: String,
    page: u32,
    #[serde(default)]
    read: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extensions {
    #[serde(default)]
    query: String,
    installed: Option<bool>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
    #[serde(default)]
    refresh: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Repository {
    url: String,
    action: String,
}

fn has(value: &Value, field: &str, query: &str) -> bool {
    query.is_empty()
        || value[field]
            .as_str()
            .is_some_and(|t| t.to_lowercase().contains(&query.to_lowercase()))
}

fn items(value: &mut Value, field: &str) -> Vec<Value> {
    match value[field].take() {
        Value::Array(items) => items,
        _ => Vec::new(),
    }
}

pub(super) fn call(data: &Env, name: &str, args: Value) -> Option<Result<Value>> {
    Some(match name {
        "list_manga" => shelf(data, args),
        "list_sources" => sources(data, args),
        "search_manga" => search(data, args),
        "add_manga" | "remove_manga" => library(data, args, name == "add_manga"),
        "manga_chapters" => chapters(data, args),
        "open_chapter" => open(data, args),
        "save_progress" => save(data, args),
        "list_extensions" => extensions(data, args),
        "change_extension" => change(data, args),
        "change_repository" => repository(data, args),
        _ => return None,
    })
}

fn parsed<T: for<'a> Deserialize<'a>>(args: Value) -> Result<T> {
    super::arguments(args)
}

fn shelf(data: &Env, args: Value) -> Result<Value> {
    let args: Shelf = parsed(args)?;
    let mut found = get(data, "/api/library", &[])?;
    let all: Vec<Value> = items(&mut found, "manga")
        .into_iter()
        .filter(|m| has(m, "title", &args.query))
        .collect();
    let total = all.len();
    let (manga, next) = window(all, args.offset, args.limit, (100, 200));
    Ok(
        json!({ "suwayomi": found["suwayomi"], "error": found["error"],
               "total": total, "manga": manga, "next_offset": next }),
    )
}

fn sources(data: &Env, args: Value) -> Result<Value> {
    let args: Query = parsed(args)?;
    let mut found = get(data, "/api/library/sources", &[])?;
    if found["extensions"] != true {
        anyhow::bail!("set HONDANA_SUWAYOMI to search online sources");
    }
    let all: Vec<Value> = items(&mut found, "sources")
        .into_iter()
        .filter(|s| has(s, "name", &args.query))
        .collect();
    let (sources, next) = window(all, 0, None, (100, 100));
    Ok(json!({ "sources": sources, "error": found["error"], "next_offset": next }))
}

fn search(data: &Env, args: Value) -> Result<Value> {
    let args: Search = parsed(args)?;
    let mut found = post(
        data,
        "/api/library/search",
        &json!({ "source": args.source, "query": args.query, "page": args.page }),
    )?;
    let (manga, _) = window(items(&mut found, "manga"), 0, None, (50, 50));
    Ok(json!({ "manga": manga, "more_pages": found["more"] }))
}

fn library(data: &Env, args: Value, add: bool) -> Result<Value> {
    let args: One = parsed(args)?;
    post(
        data,
        "/api/library/add",
        &json!({ "key": args.manga, "add": add }),
    )
}

fn chapters(data: &Env, args: Value) -> Result<Value> {
    let args: Chapters = parsed(args)?;
    let mut found = post(
        data,
        "/api/library/manga",
        &json!({ "key": args.manga, "refresh": args.refresh }),
    )?;
    let all = items(&mut found, "chapters");
    let total = all.len();
    let read = all.iter().filter(|c| c["read"] == true).count();
    let unread = all.iter().position(|c| c["read"] != true);
    let (chapters, next) = window(all, args.offset, args.limit, (100, 200));
    Ok(json!({
        "title": found["title"], "author": found["author"],
        "description": short(&found["description"], 1000),
        "in_library": found["inLibrary"],
        "total": total, "read": read, "first_unread_index": unread,
        "chapters": chapters, "next_offset": next,
    }))
}

fn open(data: &Env, args: Value) -> Result<Value> {
    let args: Open = parsed(args)?;
    post(
        data,
        "/api/library/open",
        &json!({ "key": args.manga, "chapter": args.chapter }),
    )
}

fn save(data: &Env, args: Value) -> Result<Value> {
    let args: Save = parsed(args)?;
    post(
        data,
        "/api/library/progress",
        &json!({ "key": args.manga, "chapter": args.chapter, "page": args.page,
                 "read": args.read }),
    )
}

fn extensions(data: &Env, args: Value) -> Result<Value> {
    let args: Extensions = parsed(args)?;
    if args.refresh {
        post(
            data,
            "/api/library/extensions",
            &json!({ "action": "refresh" }),
        )?;
    }
    let mut found = get(data, "/api/library/extensions", &[])?;
    let all: Vec<Value> = items(&mut found, "extensions")
        .into_iter()
        .filter(|e| has(e, "name", &args.query))
        .filter(|e| args.installed.is_none_or(|want| e["installed"] == want))
        .map(|mut e| {
            e.as_object_mut().map(|o| o.remove("icon"));
            e
        })
        .collect();
    let total = all.len();
    let (extensions, next) = window(all, args.offset, args.limit, (50, 100));
    Ok(
        json!({ "repositories": found["repos"], "total": total, "extensions": extensions,
               "next_offset": next }),
    )
}

fn change(data: &Env, args: Value) -> Result<Value> {
    let args: Change = parsed(args)?;
    if !["install", "update", "uninstall"].contains(&args.action.as_str()) {
        anyhow::bail!("the action is install, update or uninstall");
    }
    post(
        data,
        "/api/library/extensions",
        &json!({ "action": args.action, "id": args.id }),
    )
}

fn repository(data: &Env, args: Value) -> Result<Value> {
    let args: Repository = parsed(args)?;
    let add = match args.action.as_str() {
        "add" => true,
        "remove" => false,
        _ => anyhow::bail!("the action is add or remove"),
    };
    post(
        data,
        "/api/library/repos",
        &json!({ "url": args.url, "add": add }),
    )
}
