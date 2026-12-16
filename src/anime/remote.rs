//! Anime kept in a running Manatan, asked for with GET requests only. Its answers come from
//! third-party sources, so no address in them is followed unless it is a path back into
//! Manatan's own API.

use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;

const MAX_ANSWER: u64 = 8 * 1024 * 1024;
/// The most of a video passed on for one request; the browser asks again for the rest.
pub(crate) const CHUNK: u64 = 4 * 1024 * 1024;

pub(crate) struct Manatan {
    base: String,
    agent: ureq::Agent,
}

pub(crate) struct Episode {
    pub index: i64,
    pub name: String,
    pub watched: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Track {
    pub name: String,
    pub path: String,
}

pub(crate) struct Video {
    pub path: String,
    pub tracks: Vec<Track>,
}

pub(crate) struct Part {
    pub kind: &'static str,
    pub range: String,
    pub bytes: Vec<u8>,
}

fn short(value: &Value) -> Option<String> {
    let text: String = value
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// A path into Manatan's API, and nothing that could lead elsewhere.
fn own_path(value: &Value) -> Option<String> {
    let url = value.as_str()?;
    let rest = url.strip_prefix("/api/v1/")?;
    let plain = url.len() <= 4000
        && url
            .chars()
            .all(|c| c.is_ascii_graphic() && c != '\\' && c != '#')
        && !rest
            .split('?')
            .next()?
            .to_ascii_lowercase()
            .split('/')
            .any(|s| s == ".." || s == "%2e%2e");
    plain.then(|| url.to_owned())
}

/// The first video a browser can be given as a file: no playlists, nothing outside Manatan.
/// `Err` says why there is none.
fn playable(answer: &Value) -> Result<Video, &'static str> {
    let videos = answer
        .as_array()
        .or_else(|| answer["videos"].as_array())
        .filter(|v| !v.is_empty())
        .ok_or("Manatan's source gave no video for this episode.")?;
    for video in videos {
        let hint = video["containerHint"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        let Some(path) = own_path(&video["proxyUrl"]).or_else(|| own_path(&video["videoUrl"]))
        else {
            continue;
        };
        let lower = path.to_ascii_lowercase();
        if ["m3u8", "hls", "mpd", "dash", "mkv"].contains(&hint.as_str())
            || ["m3u8", ".mpd", "/playlist"]
                .iter()
                .any(|s| lower.contains(s))
        {
            continue;
        }
        let tracks = video["subtitleTracks"]
            .as_array()
            .or_else(|| video["subtitles"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some(Track {
                    name: short(&t["lang"]).or_else(|| short(&t["label"]))?,
                    path: own_path(&t["url"])?,
                })
            });
        let mut tracks: Vec<Track> = tracks.take(50).collect();
        tracks.sort_by_key(|t| {
            let name = t.name.to_lowercase();
            !(name.starts_with("ja") || name.starts_with("jpn") || name.contains("日本"))
        });
        return Ok(Video { path, tracks });
    }
    Err(
        "The source only offers a stream that hondana cannot pass on (such as HLS or DASH). \
         Watch this episode in Manatan.",
    )
}

impl Manatan {
    /// Takes `http://host:port`.
    pub(crate) fn new(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let host = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))?;
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(90)))
            .max_redirects(0)
            .proxy(None)
            .build();
        (!host.is_empty()).then(|| Self {
            base: url.to_owned(),
            agent: config.into(),
        })
    }

    fn bytes(&self, path: &str, limit: u64) -> Result<Vec<u8>> {
        let mut response = self.agent.get(format!("{}{path}", self.base)).call()?;
        if !response.status().is_success() {
            bail!("answered {}", response.status());
        }
        Ok(response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()?)
    }

    fn get(&self, path: &str) -> Result<Value> {
        Ok(serde_json::from_slice(
            &self.bytes(&format!("/api/v1{path}"), MAX_ANSWER)?,
        )?)
    }

    pub(crate) fn series(&self) -> Result<Vec<(i64, String)>> {
        let found = self.get("/anime/library")?;
        let found = found.as_array().context("unexpected answer")?;
        Ok(found
            .iter()
            .filter_map(|a| {
                let title = short(&a["title"]).or_else(|| short(&a["metadata"]["title"]))?;
                Some((a["id"].as_i64().filter(|&n| n >= 0)?, title))
            })
            .collect())
    }

    pub(crate) fn title(&self, id: i64) -> Result<String> {
        let found = self.get(&format!("/anime/{id}"))?;
        short(&found["title"]).context("no title")
    }

    pub(crate) fn episodes(&self, id: i64) -> Result<Vec<Episode>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Listed {
            #[serde(alias = "sourceOrder")]
            index: i64,
            #[serde(default)]
            name: String,
            #[serde(default)]
            is_read: bool,
        }
        // Manatan has both `index` and `sourceOrder`; the address takes the former.
        let mut found = self.get(&format!("/anime/{id}/episodes"))?;
        for episode in found.as_array_mut().context("unexpected answer")? {
            if let Some(map) = episode.as_object_mut()
                && map.contains_key("index")
            {
                map.remove("sourceOrder");
            }
        }
        let mut listed: Vec<Listed> = serde_json::from_value(found)?;
        listed.sort_by_key(|e| e.index);
        Ok(listed
            .into_iter()
            .filter(|e| e.index >= 0)
            .map(|e| Episode {
                index: e.index,
                name: short(&e.name.into()).unwrap_or_else(|| format!("Episode {}", e.index)),
                watched: e.is_read,
            })
            .collect())
    }

    /// Asks the source for the episode's videos, which can take a while.
    pub(crate) fn video(&self, id: i64, index: i64) -> Result<Result<Video, &'static str>> {
        Ok(playable(
            &self.get(&format!("/anime/{id}/episode/{index}/videos"))?,
        ))
    }

    pub(crate) fn subtitle(&self, path: &str) -> Result<Vec<u8>> {
        self.bytes(path, super::subtitles::MAX_FILE)
    }

    /// Up to `CHUNK` bytes of a video, from `start`.
    pub(crate) fn part(&self, path: &str, start: u64, end: Option<u64>) -> Result<Part> {
        let last = start.saturating_add(CHUNK - 1);
        let end = end.map_or(last, |e| e.min(last));
        let response = self
            .agent
            .get(format!("{}{path}", self.base))
            .header("range", format!("bytes={start}-{end}"))
            .call()?;
        if response.status().as_u16() != 206 {
            bail!("the source cannot send a video in parts");
        }
        let header = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
        let kind = match header("content-type").and_then(|t| t.split(';').next()) {
            Some("video/mp4" | "application/mp4" | "application/octet-stream") | None => {
                "video/mp4"
            }
            Some("video/webm") => "video/webm",
            _ => bail!("not a video a browser can play"),
        };
        let range = header("content-range")
            .filter(|r| r.starts_with("bytes "))
            .context("no content range")?
            .to_owned();
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(CHUNK)
            .read_to_end(&mut bytes)?;
        Ok(Part { kind, range, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_manatans_own_files_are_followed() {
        for bad in [
            "http://evil/x",
            "//evil/api/v1/x",
            "/api/v1/../../etc",
            "/api/v1/%2E%2E/x",
            "/api/v1/a b",
            "/other",
        ] {
            assert_eq!(own_path(&json!(bad)), None, "{bad}");
        }
        assert!(playable(&json!([{ "videoUrl": "https://cdn/x.mp4" }])).is_err());
        assert!(playable(&json!([{ "proxyUrl": "/api/v1/p?url=a.m3u8" }])).is_err());
        let video = playable(&json!({ "videos": [{
            "proxyUrl": "/api/v1/p/1",
            "subtitleTracks": [{ "lang": "en", "url": "/api/v1/s/en" },
                               { "lang": "ja", "url": "/api/v1/s/ja" },
                               { "lang": "de", "url": "http://elsewhere/" }] }] }))
        .unwrap();
        assert_eq!(video.path, "/api/v1/p/1");
        let names: Vec<&str> = video.tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["ja", "en"]);
    }
}
