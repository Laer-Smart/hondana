//! A small, read-only client for a running Manatan, kept for `hondana import library`, which
//! moves followed manga to Suwayomi for people leaving Manatan. Nothing else in the running app
//! talks to Manatan. Addresses are built from numbers; none that Manatan hands over is followed.

use std::time::Duration;

use axum::http::StatusCode;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{Error, Result};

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
struct Source {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    lang: String,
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

    pub(super) fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let mut response = self
            .agent
            .get(format!("{}{path}", self.base))
            .call()
            .map_err(unreachable)?;
        if !response.status().is_success() {
            return Err(failed(format!("answered {}", response.status())));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER)
            .read_to_vec()
            .map_err(unreachable)?;
        serde_json::from_slice(&bytes).map_err(|e| failed(format!("unexpected answer ({e})")))
    }

    /// The installed sources as (id, name and language), to name one that Suwayomi lacks.
    pub(super) fn sources(&self) -> Result<Vec<(String, String)>> {
        let listed: Vec<Source> = self.get("/source/list")?;
        Ok(listed
            .into_iter()
            .map(|s| {
                let name = s.display_name.unwrap_or(s.name);
                let lang = match s.lang.as_str() {
                    "localsourcelang" => "local",
                    lang => lang,
                };
                (s.id, format!("{name} ({lang})"))
            })
            .collect())
    }
}
