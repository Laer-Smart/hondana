//! Moves the manga followed in Manatan, with read marks and places, into Suwayomi-Server.
//!
//! Both run Tachiyomi-style extensions, so a manga is the same one when its source id and its
//! address within that source are equal, and so is a chapter. Titles are only used to ask a
//! source for a manga Suwayomi has not seen. Manatan is only read, and nothing in Suwayomi is
//! ever lowered: chapters are marked read, never unread, and a place only moves forward.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Result, anyhow};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::manatan::Manatan;
use super::suwayomi::Suwayomi;

/// How many pages of a source's search results are looked through for one manga.
const SEARCH_PAGES: u32 = 5;

/// Manatan's own Komga source. Suwayomi reads Komga through an extension, under another id.
const MANATAN_KOMGA: &str = "90000001";

/// What a chapter is matched by. Manatan names a Komga chapter by the book's id alone, the
/// extension by the book's whole address.
fn chapter_key(url: &str, komga: bool) -> &str {
    match url.rsplit_once("/books/") {
        Some((_, book)) if komga => book,
        _ => url,
    }
}

/// A manga or chapter list entry that was not fully moved, and why.
pub(crate) type Problem = (String, String);

#[derive(Default)]
pub(crate) struct Report {
    /// Manga followed in Manatan.
    pub followed: usize,
    /// Of those, how many were found in Suwayomi.
    pub found: usize,
    pub added: usize,
    pub marked: usize,
    pub placed: usize,
    /// One line for each manga that changes.
    pub changes: Vec<(String, String)>,
    pub problems: Vec<Problem>,
}

#[derive(Deserialize)]
struct Category {
    id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Followed {
    id: i64,
    title: String,
    /// A number in Suwayomi's own API, sent as a string.
    #[serde(default)]
    source_id: Value,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Theirs {
    #[serde(default)]
    url: Option<String>,
    name: String,
    #[serde(default)]
    read: bool,
    #[serde(default)]
    last_page_read: Option<i64>,
}

impl Theirs {
    fn page(&self) -> i64 {
        self.last_page_read.unwrap_or(0).max(0)
    }

    fn started(&self) -> bool {
        self.read || self.page() > 0
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ours {
    id: i64,
    url: String,
    is_read: bool,
    last_page_read: i64,
    /// Below zero until the chapter's pages have been asked for.
    page_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Match {
    id: i64,
    url: String,
    in_library: bool,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

/// Text from a source or a server, made safe to print.
fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// The first line of what went wrong. Suwayomi's answers can carry a whole stack trace.
fn why(e: super::Error) -> String {
    printable(e.1.lines().next().unwrap_or_default())
}

fn read<T: DeserializeOwned>(manatan: &Manatan, path: &str) -> Result<T> {
    manatan.get(path).map_err(|e| anyhow!("{}", why(e)))
}

/// Every followed manga. Manatan, like Suwayomi, can keep the uncategorised ones apart from
/// the rest, so every category is asked.
fn followed(manatan: &Manatan) -> Result<Vec<Followed>> {
    let categories: Vec<Category> = read(manatan, "/category")?;
    let ids: BTreeSet<i64> = categories.iter().map(|c| c.id).chain([0]).collect();
    let mut found = BTreeMap::new();
    for id in ids {
        let manga: Vec<Followed> = read(manatan, &format!("/category/{id}"))?;
        found.extend(manga.into_iter().map(|m| (m.id, m)));
    }
    let mut found: Vec<Followed> = found.into_values().collect();
    found.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(found)
}

/// Suwayomi's manga with this source and address, asking the source if Suwayomi has not seen it.
fn find(suwayomi: &Suwayomi, source: &str, url: &str, title: &str) -> super::Result<Option<Match>> {
    let known: Nodes<Match> = suwayomi.ask(
        "mangas",
        "query($source:LongString!,$url:String!){
            mangas(condition:{sourceId:$source,url:$url}){nodes{id url inLibrary}}}",
        json!({ "source": source, "url": url }),
    )?;
    if let Some(manga) = known.nodes.into_iter().next() {
        return Ok(Some(manga));
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Page {
        has_next_page: bool,
        mangas: Vec<Match>,
    }
    for page in 1..=SEARCH_PAGES {
        let answer: Page = suwayomi.ask(
            "fetchSourceManga",
            "mutation($source:LongString!,$page:Int!,$query:String){
                fetchSourceManga(input:{source:$source,type:SEARCH,page:$page,query:$query}){
                    hasNextPage mangas{id url inLibrary}}}",
            json!({ "source": source, "page": page, "query": title }),
        )?;
        if let Some(manga) = answer.mangas.into_iter().find(|m| m.url == url) {
            return Ok(Some(manga));
        }
        if !answer.has_next_page {
            break;
        }
    }
    Ok(None)
}

fn stored(suwayomi: &Suwayomi, manga: i64) -> super::Result<Vec<Ours>> {
    let found: Nodes<Ours> = suwayomi.ask(
        "chapters",
        "query($manga:Int!){chapters(condition:{mangaId:$manga}){
            nodes{id url isRead lastPageRead pageCount}}}",
        json!({ "manga": manga }),
    )?;
    Ok(found.nodes)
}

/// Suwayomi's chapters of a manga, asking the source when a wanted one is not among them.
fn chapters(
    suwayomi: &Suwayomi,
    manga: i64,
    wanted: &[Theirs],
    komga: bool,
) -> super::Result<Vec<Ours>> {
    let known = stored(suwayomi, manga)?;
    let urls: BTreeSet<&str> = known.iter().map(|c| chapter_key(&c.url, komga)).collect();
    let missing = wanted.iter().any(|c| {
        c.started()
            && c.url
                .as_deref()
                .is_none_or(|u| !urls.contains(chapter_key(u, komga)))
    });
    if !known.is_empty() && !missing {
        return Ok(known);
    }
    let fetched: super::Result<Value> = suwayomi.ask(
        "fetchMangaAndChapters",
        "mutation($id:Int!){fetchMangaAndChapters(
            input:{id:$id,fetchManga:true,fetchChapters:true}){manga{id}}}",
        json!({ "id": manga }),
    );
    match fetched {
        Ok(_) => stored(suwayomi, manga),
        // What is already there can still be marked.
        Err(_) if !known.is_empty() => Ok(known),
        Err(e) => Err(e),
    }
}

/// Where to put the place in a chapter, if that moves it forward.
fn forward(theirs: i64, ours: &Ours, pages: i64) -> Option<i64> {
    // Suwayomi counts pages from zero. Until it knows how many there are, nothing is trimmed.
    let page = if pages < 0 {
        theirs
    } else {
        theirs.min(pages - 1)
    };
    (page > ours.last_page_read).then_some(page)
}

/// Keeps the place in an unread chapter. Says whether it moved.
fn place(suwayomi: &Suwayomi, chapter: &Ours, page: i64) -> super::Result<bool> {
    // Suwayomi stores page 0 for a chapter whose pages it has not listed.
    let mut pages = chapter.page_count;
    if pages < 0 {
        let answer: Value = suwayomi.ask(
            "fetchChapterPages",
            "mutation($id:Int!){fetchChapterPages(input:{chapterId:$id}){chapter{pageCount}}}",
            json!({ "id": chapter.id }),
        )?;
        pages = answer["chapter"]["pageCount"].as_i64().unwrap_or(0);
    }
    let Some(page) = forward(page, chapter, pages.max(0)) else {
        return Ok(false);
    };
    let _: Value = suwayomi.ask(
        "updateChapter",
        "mutation($id:Int!,$page:Int!){
            updateChapter(input:{id:$id,patch:{lastPageRead:$page}}){chapter{id}}}",
        json!({ "id": chapter.id, "page": page }),
    )?;
    Ok(true)
}

/// Moves one manga that Suwayomi has, and adds up what changed.
fn carry(
    manatan: &Manatan,
    suwayomi: &Suwayomi,
    manga: &Followed,
    found: &Match,
    apply: bool,
    report: &mut Report,
) {
    let title = printable(&manga.title);
    let mut problem = |why: String| report.problems.push((title.clone(), why));
    let mut did = Vec::new();

    // Followed first, so that it is in the library even if its chapters cannot be had.
    if !found.in_library {
        let added = if apply {
            suwayomi.set_in_library(found.id, true)
        } else {
            Ok(())
        };
        match added {
            Ok(()) => {
                report.added += 1;
                did.push("add to the library".to_owned());
            }
            Err(e) => return problem(why(e)),
        }
    }

    let theirs: Vec<Theirs> = match manatan.get(&format!("/manga/{}/chapters", manga.id)) {
        Ok(theirs) => theirs,
        Err(e) => return problem(format!("progress not moved: {}", why(e))),
    };
    let komga = manga.source_id.as_str() == Some(MANATAN_KOMGA);
    let ours = match chapters(suwayomi, found.id, &theirs, komga) {
        Ok(ours) => ours,
        Err(e) => return problem(format!("progress not moved: {}", why(e))),
    };
    let ours: HashMap<&str, &Ours> = ours
        .iter()
        .map(|c| (chapter_key(&c.url, komga), c))
        .collect();

    let mut mark = Vec::new();
    let mut places = Vec::new();
    let mut lost = Vec::new();
    for chapter in theirs.iter().filter(|c| c.started()) {
        let url = chapter.url.as_deref().map(|u| chapter_key(u, komga));
        match url.and_then(|url| ours.get(url)) {
            // Read in Suwayomi is as far as it goes.
            Some(ours) if ours.is_read => {}
            Some(ours) if chapter.read => mark.push(ours.id),
            Some(ours) => {
                if forward(chapter.page(), ours, ours.page_count).is_some() {
                    places.push((*ours, chapter));
                }
            }
            None => lost.push(printable(&chapter.name)),
        }
    }

    if !mark.is_empty() {
        let marked: super::Result<Value> = if apply {
            suwayomi.ask(
                "updateChapters",
                "mutation($ids:[Int!]!){
                    updateChapters(input:{ids:$ids,patch:{isRead:true}}){chapters{id}}}",
                json!({ "ids": mark }),
            )
        } else {
            Ok(Value::Null)
        };
        match marked {
            Ok(_) => {
                report.marked += mark.len();
                did.push(format!("mark {} read", count(mark.len(), "chapter")));
            }
            Err(e) => problem(format!("read marks not moved: {}", why(e))),
        }
    }

    let mut placed = 0;
    for (ours, chapter) in places {
        let moved = if apply {
            place(suwayomi, ours, chapter.page())
        } else {
            Ok(true)
        };
        match moved {
            Ok(moved) => placed += usize::from(moved),
            Err(e) => problem(format!(
                "place in {} not moved: {}",
                printable(&chapter.name),
                why(e)
            )),
        }
    }
    if placed > 0 {
        report.placed += placed;
        did.push(format!("keep the place in {}", count(placed, "chapter")));
    }

    if !lost.is_empty() {
        let more = lost.len().saturating_sub(3);
        let mut names = lost[..lost.len() - more].join(", ");
        if more > 0 {
            names.push_str(&format!(" and {more} more"));
        }
        problem(format!(
            "progress not moved for {}, which Suwayomi does not list: {names}",
            count(lost.len(), "chapter")
        ));
    }
    if !did.is_empty() {
        report.changes.push((title, did.join(", ")));
    }
}

pub(crate) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Without `apply`, only says what would change. Sources are still asked, and Suwayomi
/// remembers their answers, but its library and progress stay as they are.
pub(crate) fn migrate(manatan_url: &str, suwayomi_url: &str, apply: bool) -> Result<Report> {
    let manatan = Manatan::new(manatan_url)
        .ok_or_else(|| anyhow!("the Manatan address must start with http:// or https://"))?;
    let suwayomi = Suwayomi::new(suwayomi_url)
        .ok_or_else(|| anyhow!("the Suwayomi address must start with http:// or https://"))?;

    let manga = followed(&manatan)?;
    let installed = suwayomi.sources().map_err(|e| anyhow!("{}", why(e)))?;
    let listed = installed.as_array().map(Vec::as_slice).unwrap_or_default();
    // The extension can be set up more than once, for several Komga servers.
    let komgas: Vec<&str> = listed
        .iter()
        .filter(|s| s["name"].as_str().is_some_and(|n| n.starts_with("Komga")))
        .filter_map(|s| s["id"].as_str())
        .collect();
    let installed: BTreeSet<&str> = listed.iter().filter_map(|s| s["id"].as_str()).collect();
    // Only for naming a missing source.
    let names: HashMap<String, String> = manatan
        .sources()
        .unwrap_or_default()
        .into_iter()
        .map(|(id, name, lang, _)| (id, printable(&format!("{name} ({lang})"))))
        .collect();

    let mut report = Report {
        followed: manga.len(),
        ..Report::default()
    };
    for manga in &manga {
        let source = match &manga.source_id {
            Value::String(id) => id.clone(),
            Value::Number(id) => id.to_string(),
            _ => String::new(),
        };
        let missing = |why: String| (printable(&manga.title), why);
        let Some(url) = manga.url.as_deref().filter(|u| !u.is_empty()) else {
            report.problems.push(missing(
                "Manatan does not say where its source has it".into(),
            ));
            continue;
        };
        if source.parse::<i64>().is_err() {
            report.problems.push(missing(format!(
                "Suwayomi cannot have its source ({})",
                names.get(&source).cloned().unwrap_or(printable(&source))
            )));
            continue;
        }
        let candidates = if source == MANATAN_KOMGA {
            komgas.clone()
        } else {
            installed
                .get(source.as_str())
                .copied()
                .into_iter()
                .collect()
        };
        if candidates.is_empty() {
            let name = names.get(&source).cloned().unwrap_or(source);
            report.problems.push(missing(format!(
                "its source is not installed in Suwayomi: {name}"
            )));
            continue;
        }
        // A Komga that was never set up answers with an error, so the next is still asked.
        let mut found = Ok(None);
        for source in candidates {
            match find(&suwayomi, source, url, &manga.title) {
                Ok(None) => {}
                Err(e) => found = Err(e),
                some => {
                    found = some;
                    break;
                }
            }
        }
        match found {
            Ok(Some(found)) => {
                report.found += 1;
                carry(&manatan, &suwayomi, manga, &found, apply, &mut report);
            }
            Ok(None) => report.problems.push(missing(
                "searching its source for the title did not turn it up".into(),
            )),
            Err(e) => report.problems.push(missing(why(e))),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
