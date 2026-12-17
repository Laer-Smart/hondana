//! The parts of Suwayomi-Server's GraphQL API (`/api/graphql`) that the library uses, and its
//! two picture routes under `/api/v1`. Addresses are built here from numbers; none that
//! Suwayomi or a browser hands over is followed.

mod extensions;

use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{Chapter, Entry, Error, Manga, Result};

const MAX_PAGE: u64 = 40 * 1024 * 1024;
const MAX_ANSWER: u64 = 20 * 1024 * 1024;

pub(crate) struct Suwayomi {
    base: String,
    /// The `Authorization` header, for a server with basic authentication turned on.
    auth: Option<String>,
    agent: ureq::Agent,
}

fn failed(what: impl std::fmt::Display) -> Error {
    Error(StatusCode::BAD_GATEWAY, format!("Suwayomi: {what}"))
}

fn unreachable(e: ureq::Error) -> Error {
    eprintln!("Suwayomi: {e}");
    match e {
        ureq::Error::StatusCode(code @ (401 | 403 | 404)) => failed(format!(
            "answered {code}; check the address, user name and password"
        )),
        ureq::Error::StatusCode(code) => failed(format!("answered {code}")),
        _ => failed("did not answer"),
    }
}

/// Suwayomi's error message without the Java around it.
fn readable(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default();
    if line.contains("FieldUndefined") {
        return "this version is too old; update Suwayomi".into();
    }
    let line = match line.split_once(") : ") {
        Some((what, rest)) if what.starts_with("Exception while fetching data") => rest,
        _ => line,
    };
    if line.is_empty() || line == "null" {
        return "nothing came back".into();
    }
    line.chars().take(300).collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    id: i64,
    title: String,
    #[serde(default)]
    in_library: bool,
    #[serde(default)]
    unread_count: Option<i64>,
}

impl Found {
    fn entry(self) -> Entry {
        Entry {
            key: format!("s:{}", self.id),
            title: self.title,
            unread: self.unread_count,
            in_library: self.in_library,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    source_order: i64,
    name: String,
    is_read: bool,
    last_page_read: i64,
}

const MANGA: &str = "query($id:Int!){manga(id:$id){title author description inLibrary
    chapters{nodes{sourceOrder name isRead lastPageRead}}}}";

impl Suwayomi {
    /// Takes `http://host:port`, possibly with `user:password@` and a path.
    pub(super) fn new(url: &str) -> Option<Self> {
        let (scheme, rest) = url.trim().split_once("://")?;
        if !matches!(scheme, "http" | "https") {
            return None;
        }
        let rest = rest.trim_end_matches('/');
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (auth, host) = match host.rsplit_once('@') {
            Some((pair, host)) => (
                Some(format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(pair)
                )),
                host,
            ),
            None => (None, host),
        };
        if host.is_empty() {
            return None;
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(90)))
            .max_redirects(0)
            .proxy(None)
            .build();
        Some(Self {
            base: format!("{scheme}://{host}{path}"),
            auth,
            agent: config.into(),
        })
    }

    /// Runs a query and returns what its one top field answered.
    pub(super) fn ask<T: DeserializeOwned>(
        &self,
        field: &str,
        query: &str,
        variables: Value,
    ) -> Result<T> {
        let mut request = self.agent.post(format!("{}/api/graphql", self.base));
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        let mut answer: Value = request
            .send_json(json!({ "query": query, "variables": variables }))
            .map_err(unreachable)?
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER)
            .read_json()
            .map_err(unreachable)?;
        let data = answer["data"][field].take();
        if data.is_null() {
            let message = answer["errors"][0]["message"]
                .as_str()
                .unwrap_or("nothing came back");
            return Err(failed(readable(message)));
        }
        serde_json::from_value(data).map_err(|e| failed(format!("unexpected answer ({e})")))
    }

    fn picture(&self, path: String) -> Result<Vec<u8>> {
        let mut request = self.agent.get(format!("{}{path}", self.base));
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        let mut response = request.call().map_err(unreachable)?;
        if !response.status().is_success() {
            return Err(failed(format!("answered {}", response.status())));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_PAGE)
            .read_to_vec()
            .map_err(unreachable)
    }

    pub(super) fn cover(&self, manga: i64) -> Result<Vec<u8>> {
        self.picture(format!("/api/v1/manga/{manga}/thumbnail"))
    }

    pub(super) fn page(&self, manga: i64, chapter: i64, page: usize) -> Result<Vec<u8>> {
        self.picture(format!(
            "/api/v1/manga/{manga}/chapter/{chapter}/page/{page}"
        ))
    }

    pub(super) fn library(&self) -> Result<Vec<Entry>> {
        #[derive(Deserialize)]
        struct Nodes {
            nodes: Vec<Found>,
        }
        let found: Nodes = self.ask(
            "mangas",
            "{mangas(condition:{inLibrary:true},order:[{by:TITLE}]){
                nodes{id title inLibrary unreadCount}}}",
            json!({}),
        )?;
        Ok(found.nodes.into_iter().map(Found::entry).collect())
    }

    pub(super) fn sources(&self) -> Result<Value> {
        let mut sources: Value = self.ask(
            "sources",
            "{sources{nodes{id name:displayName lang nsfw:isNsfw}}}",
            json!({}),
        )?;
        Ok(sources["nodes"].take())
    }

    /// One page of a source's search results, or of its popular list when nothing is asked for.
    pub(super) fn search(
        &self,
        source: &str,
        query: &str,
        page: u32,
    ) -> Result<(Vec<Entry>, bool)> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            has_next_page: bool,
            mangas: Vec<Found>,
        }
        let query = query.trim();
        let answer: Answer = self.ask(
            "fetchSourceManga",
            "mutation($source:LongString!,$type:FetchSourceMangaType!,$page:Int!,$query:String){
                fetchSourceManga(input:{source:$source,type:$type,page:$page,query:$query}){
                    hasNextPage mangas{id title inLibrary}}}",
            json!({
                "source": source,
                "type": if query.is_empty() { "POPULAR" } else { "SEARCH" },
                "page": page.max(1),
                "query": (!query.is_empty()).then_some(query),
            }),
        )?;
        let manga = answer.mangas.into_iter().map(Found::entry).collect();
        Ok((manga, answer.has_next_page))
    }

    fn stored(&self, id: i64) -> Result<Manga> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            title: String,
            author: Option<String>,
            description: Option<String>,
            in_library: bool,
            chapters: Chapters,
        }
        #[derive(Deserialize)]
        struct Chapters {
            nodes: Vec<Listed>,
        }
        let answer: Answer = self.ask("manga", MANGA, json!({ "id": id }))?;
        let mut listed = answer.chapters.nodes;
        listed.sort_by_key(|c| c.source_order);
        Ok(Manga {
            title: answer.title,
            author: answer.author,
            description: answer.description,
            in_library: answer.in_library,
            chapters: listed
                .into_iter()
                .map(|c| Chapter {
                    id: c.source_order.to_string(),
                    name: c.name,
                    read: c.is_read,
                    page: usize::try_from(c.last_page_read).unwrap_or(0),
                })
                .collect(),
        })
    }

    /// What Suwayomi has stored about a manga, asking its source first if that is wanted or
    /// no chapters are known yet.
    pub(super) fn manga(&self, id: i64, refresh: bool) -> Result<Manga> {
        let stored = self.stored(id)?;
        if !refresh && !stored.chapters.is_empty() {
            return Ok(stored);
        }
        let _: Value = self.ask(
            "fetchMangaAndChapters",
            "mutation($id:Int!){fetchMangaAndChapters(
                input:{id:$id,fetchManga:true,fetchChapters:true}){manga{id}}}",
            json!({ "id": id }),
        )?;
        self.stored(id)
    }

    pub(super) fn set_in_library(&self, id: i64, add: bool) -> Result<()> {
        let _: Value = self.ask(
            "updateManga",
            "mutation($id:Int!,$add:Boolean!){
                updateManga(input:{id:$id,patch:{inLibrary:$add}}){manga{id}}}",
            json!({ "id": id, "add": add }),
        )?;
        Ok(())
    }

    /// Suwayomi's own number for a chapter.
    fn chapter_id(&self, manga: i64, order: i64) -> Result<i64> {
        let found: Value = self.ask(
            "chapters",
            "query($manga:Int!,$order:Int!){
                chapters(condition:{mangaId:$manga,sourceOrder:$order}){nodes{id}}}",
            json!({ "manga": manga, "order": order }),
        )?;
        found["nodes"][0]["id"]
            .as_i64()
            .ok_or_else(Error::not_found)
    }

    pub(super) fn page_count(&self, manga: i64, chapter: i64) -> Result<usize> {
        let id = self.chapter_id(manga, chapter)?;
        let answer: Value = self.ask(
            "fetchChapterPages",
            "mutation($id:Int!){fetchChapterPages(input:{chapterId:$id}){pages}}",
            json!({ "id": id }),
        )?;
        answer["pages"]
            .as_array()
            .map(Vec::len)
            .ok_or_else(|| failed("no pages"))
    }

    /// Keeps the place in a chapter. `read` only ever marks it read.
    pub(super) fn save(&self, manga: i64, chapter: i64, page: u32, read: bool) -> Result<()> {
        let id = self.chapter_id(manga, chapter)?;
        let _: Value = self.ask(
            "updateChapter",
            "mutation($id:Int!,$page:Int!,$read:Boolean){
                updateChapter(input:{id:$id,patch:{lastPageRead:$page,isRead:$read}}){
                    chapter{id}}}",
            json!({ "id": id, "page": page, "read": read.then_some(true) }),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_in_words() {
        assert_eq!(
            readable("Exception while fetching data (/addExtensionStore) : No route\r\n\tat a.b"),
            "No route"
        );
        assert_eq!(readable("plain : words"), "plain : words");
        assert_eq!(readable("null"), "nothing came back");
    }

    #[test]
    fn addresses() {
        let plain = Suwayomi::new("http://127.0.0.1:4570/").unwrap();
        assert_eq!(
            (plain.base.as_str(), plain.auth),
            ("http://127.0.0.1:4570", None)
        );
        let signed = Suwayomi::new("https://me:p@ss@host/sub/").unwrap();
        assert_eq!(signed.base, "https://host/sub");
        assert_eq!(signed.auth.as_deref(), Some("Basic bWU6cEBzcw=="));
        for bad in ["127.0.0.1:4570", "file:///etc", "http://", ""] {
            assert!(Suwayomi::new(bad).is_none(), "{bad}");
        }
    }
}
