//! A running Manatan's library, read through its REST API, so that manga already followed there
//! can be read here and new ones added. Chapters and progress stay in Manatan.
//! Addresses are built from numbers; none that Manatan or a browser hands over is followed.

mod extensions;

use std::time::Duration;

use axum::http::StatusCode;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{Chapter, Entry, Error, Manga, Result};

const MAX_PAGE: u64 = 40 * 1024 * 1024;
const MAX_ANSWER: u64 = 40 * 1024 * 1024;

pub(crate) struct Manatan {
    base: String,
    agent: ureq::Agent,
}

fn failed(what: impl std::fmt::Display) -> Error {
    Error(StatusCode::BAD_GATEWAY, format!("Manatan: {what}"))
}

fn unreachable(e: ureq::Error) -> Error {
    eprintln!("Manatan: {e}");
    match e {
        ureq::Error::StatusCode(code) => failed(format!("answered {code}")),
        _ => failed("did not answer"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    id: i64,
    title: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    in_library: bool,
    #[serde(default)]
    unread_count: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    index: i64,
    name: String,
    #[serde(default)]
    read: bool,
    #[serde(default)]
    last_page_read: Option<i64>,
}

fn title_of(item: &Value) -> Option<String> {
    let title = item["title"]
        .as_str()
        .or_else(|| item["metadata"]["title"].as_str())?;
    Some(title.chars().take(300).collect())
}

fn chapters(mut listed: Vec<Listed>) -> Vec<Chapter> {
    listed.sort_by_key(|c| c.index);
    listed
        .into_iter()
        .map(|c| Chapter {
            id: c.index.to_string(),
            name: c.name,
            read: c.read,
            page: c
                .last_page_read
                .and_then(|p| usize::try_from(p).ok())
                .unwrap_or(0),
        })
        .collect()
}

impl Manatan {
    /// Takes `http://host:port`.
    pub(super) fn new(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let host = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))?;
        if host.is_empty() {
            return None;
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(90)))
            .max_redirects(0)
            .proxy(None)
            .build();
        Some(Self {
            base: format!("{url}/api/v1"),
            agent: config.into(),
        })
    }

    fn bytes(&self, path: &str, limit: u64) -> Result<Vec<u8>> {
        let mut response = self
            .agent
            .get(format!("{}{path}", self.base))
            .call()
            .map_err(unreachable)?;
        if !response.status().is_success() {
            return Err(failed(format!("answered {}", response.status())));
        }
        response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(unreachable)
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        serde_json::from_slice(&self.bytes(path, MAX_ANSWER)?)
            .map_err(|e| failed(format!("unexpected answer ({e})")))
    }

    fn patch(&self, path: &str, form: &[(&str, &str)]) -> Result<()> {
        self.agent
            .patch(format!("{}{path}", self.base))
            .send_form(form.iter().copied())
            .map_err(unreachable)?;
        Ok(())
    }

    pub(super) fn library(&self) -> Result<Vec<Entry>> {
        let mut found: Vec<Found> = self.get("/category/0")?;
        found.sort_by(|a, b| a.title.cmp(&b.title));
        Ok(found
            .into_iter()
            .map(|m| Entry {
                key: format!("m:{}", m.id),
                title: m.title,
                unread: m.unread_count,
                in_library: true,
            })
            .collect())
    }

    /// The titles of the light novels or anime kept there, which hondana only lists.
    pub(super) fn others(&self, anime: bool) -> Result<Vec<String>> {
        // The novels live beside /api/v1, not under it.
        let found: Vec<Value> = if anime {
            self.get("/anime/library")?
        } else {
            let base = self.base.trim_end_matches("/v1");
            let mut response = self
                .agent
                .get(format!("{base}/novels"))
                .call()
                .map_err(unreachable)?;
            response
                .body_mut()
                .with_config()
                .limit(MAX_ANSWER)
                .read_json()
                .map_err(unreachable)?
        };
        Ok(found.iter().filter_map(title_of).collect())
    }

    fn about(&self, id: i64, online: bool) -> Result<(Found, Vec<Listed>)> {
        let online = if online { "?onlineFetch=true" } else { "" };
        Ok((
            self.get(&format!("/manga/{id}{online}"))?,
            self.get(&format!("/manga/{id}/chapters{online}"))?,
        ))
    }

    /// What Manatan has stored about a manga, asking its source first if that is wanted or no
    /// chapters are known yet.
    pub(super) fn manga(&self, id: i64, refresh: bool) -> Result<Manga> {
        let (about, listed) = match self.about(id, refresh) {
            Ok((_, listed)) if !refresh && listed.is_empty() => self.about(id, true)?,
            found => found?,
        };
        Ok(Manga {
            title: about.title,
            author: about.author,
            description: about.description,
            in_library: about.in_library,
            chapters: chapters(listed),
        })
    }

    pub(super) fn cover(&self, id: i64) -> Result<Vec<u8>> {
        self.bytes(&format!("/manga/{id}/thumbnail"), MAX_PAGE)
    }

    pub(super) fn page(&self, manga: i64, chapter: i64, page: usize) -> Result<Vec<u8>> {
        let path = format!("/manga/{manga}/chapter/{chapter}");
        let picture = format!("{path}/page/{page}");
        match self.bytes(&picture, MAX_PAGE) {
            Ok(bytes) => Ok(bytes),
            // Listing the chapters since may have broken the detail again; see `unwrap_meta`.
            Err(e) => {
                if !self.unwrap_meta(&path)? {
                    return Err(e);
                }
                let _ = self.bytes(&format!("{path}/pages"), MAX_ANSWER);
                self.bytes(&picture, MAX_PAGE)
            }
        }
    }

    pub(super) fn page_count(&self, manga: i64, chapter: i64) -> Result<usize> {
        let path = format!("/manga/{manga}/chapter/{chapter}");
        let pages = format!("{path}/pages");
        let answer: Value = match self.get(&pages) {
            Ok(answer) => answer,
            // See `unwrap_meta`.
            Err(e) => {
                if !self.unwrap_meta(&path)? {
                    return Err(e);
                }
                self.get(&pages)?
            }
        };
        answer["pages"]
            .as_array()
            .map(Vec::len)
            .ok_or_else(|| failed("no pages"))
    }

    /// Manatan (seen in 6.3.35, KolbyML/Manatan#363) can store a chapter's extension detail as
    /// `{"content": "episode", "isString": true}`, which some extensions cannot read back.
    /// Rewrites it as the plain string. Says whether anything was rewritten.
    fn unwrap_meta(&self, chapter: &str) -> Result<bool> {
        let found: Value = self.get(chapter)?;
        let meta = found
            .get("chapter")
            .unwrap_or(&found)
            .get("meta")
            .and_then(Value::as_object);
        let mut fixed = false;
        for (key, value) in meta.into_iter().flatten() {
            if value["isString"] == true
                && let Some(content) = value["content"].as_str()
            {
                self.patch(
                    &format!("{chapter}/meta"),
                    &[("key", key), ("value", content)],
                )?;
                fixed = true;
            }
        }
        Ok(fixed)
    }

    /// Keeps the place in a chapter. `read` only ever marks it read.
    pub(super) fn save(&self, manga: i64, chapter: i64, page: u32, read: bool) -> Result<()> {
        let page = page.to_string();
        let mut form = vec![("lastPageRead", page.as_str())];
        if read {
            form.push(("read", "true"));
        }
        self.patch(&format!("/manga/{manga}/chapter/{chapter}"), &form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapters_in_reading_order() {
        let listed: Vec<Listed> = serde_json::from_str(
            r#"[{"index":2,"name":"b","read":false,"lastPageRead":3},
                {"index":1,"name":"a","read":true}]"#,
        )
        .unwrap();
        let got: Vec<_> = chapters(listed)
            .into_iter()
            .map(|c| (c.id, c.read, c.page))
            .collect();
        assert_eq!(got, [("1".into(), true, 0), ("2".into(), false, 3)]);
    }
}
