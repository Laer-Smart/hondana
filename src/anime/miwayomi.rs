//! The parts of miwayomi's API (`/api/v1`) that run Aniyomi anime extensions. The server is
//! the user's own; everything it answers comes from extensions and repositories, so it is
//! strangers' text and addresses.

use std::time::Duration;

use serde_json::{Value, json};
use ureq::Agent;
use ureq::http::Response;

const MAX_ANSWER: u64 = 20 * 1024 * 1024;

pub(super) type Result<T> = std::result::Result<T, String>;

/// Text from an extension, made fit to show: one line, not endless.
pub(super) fn line(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// An address or an extension's own name for something, kept exactly or not at all.
pub(super) fn exact(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4000 && !s.contains('\0'))
        .map(str::to_owned)
}

pub(super) fn source_id(id: &str) -> bool {
    (1..=20).contains(&id.len())
        && id
            .strip_prefix('-')
            .unwrap_or(id)
            .bytes()
            .all(|b| b.is_ascii_digit())
}

fn failed(what: &str) -> String {
    let what: String = what
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    format!("miwayomi: {what}")
}

fn silent(e: ureq::Error) -> String {
    eprintln!("miwayomi: {e}");
    failed("did not answer")
}

fn answer(mut response: Response<ureq::Body>) -> Result<Value> {
    let status = response.status();
    let body: std::result::Result<Value, _> = response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER)
        .read_json();
    if status.is_success() {
        return body.map_err(|_| failed("sent an answer that is not understood"));
    }
    let message = body
        .ok()
        .and_then(|b| b["error"].as_str().map(str::to_owned))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("answered {}", status.as_u16()));
    Err(failed(&message))
}

pub(super) struct Miwayomi {
    base: String,
    agent: Agent,
}

impl Miwayomi {
    /// Takes `http://host:port`, possibly with a path.
    pub(super) fn new(url: &str) -> Option<Self> {
        let url = url.trim().trim_end_matches('/');
        let host = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))?;
        let config = Agent::config_builder()
            // Installing converts the extension, and some sources are slow.
            .timeout_global(Some(Duration::from_secs(180)))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build();
        (!host.is_empty()).then(|| Self {
            base: format!("{url}/api/v1"),
            agent: config.into(),
        })
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut request = self.agent.get(format!("{}{path}", self.base));
        for &(name, value) in query {
            request = request.query(name, value);
        }
        answer(request.call().map_err(silent)?)
    }

    fn post(&self, path: &str, body: Value) -> Result<Value> {
        let request = self.agent.post(format!("{}{path}", self.base));
        answer(request.send_json(body).map_err(silent)?)
    }

    /// The list under `name`, whether or not the answer is wrapped in an object.
    fn list(found: Value, name: &str) -> Result<Vec<Value>> {
        let list = match found {
            Value::Array(list) => Some(list),
            Value::Object(mut map) => match map.remove(name) {
                Some(Value::Array(list)) => Some(list),
                _ => None,
            },
            _ => None,
        };
        list.ok_or_else(|| failed("sent an answer that is not understood"))
    }

    pub(super) fn sources(&self) -> Result<Vec<Value>> {
        Self::list(self.get("/sources", &[])?, "anime")
    }

    /// One page of search results, or of the popular list without a query, and whether there
    /// are more.
    pub(super) fn search(
        &self,
        source: &str,
        query: &str,
        page: u32,
    ) -> Result<(Vec<Value>, bool)> {
        let page = page.max(1).to_string();
        let found = if query.is_empty() {
            self.get(&format!("/anime/{source}/popular"), &[("page", &page)])?
        } else {
            let asked = [("query", query), ("page", page.as_str())];
            self.get(&format!("/anime/{source}/search"), &asked)?
        };
        let more = found["hasNextPage"] == true;
        Ok((Self::list(found, "animes")?, more))
    }

    pub(super) fn episodes(&self, source: &str, url: &str) -> Result<Vec<Value>> {
        let found = self.get(&format!("/anime/{source}/episodes"), &[("url", url)])?;
        Self::list(found, "episodes")
    }

    pub(super) fn videos(&self, source: &str, url: &str) -> Result<Vec<Value>> {
        let found = self.get(&format!("/anime/{source}/videos"), &[("url", url)])?;
        Self::list(found, "videos")
    }

    pub(super) fn repositories(&self) -> Result<Vec<String>> {
        let found = Self::list(self.get("/extensions/repos", &[])?, "repos")?;
        Ok(found.iter().filter_map(exact).take(50).collect())
    }

    pub(super) fn set_repositories(&self, repos: &[String]) -> Result<()> {
        self.post("/extensions/repos", json!({ "repos": repos }))
            .map(drop)
    }

    pub(super) fn offered(&self, repo: &str) -> Result<Vec<Value>> {
        Self::list(
            self.get("/extensions/repo", &[("url", repo)])?,
            "extensions",
        )
    }

    pub(super) fn installed(&self) -> Result<Vec<Value>> {
        Self::list(self.get("/extensions/installed", &[])?, "extensions")
    }

    pub(super) fn install(&self, repo: &str, apk: &str) -> Result<()> {
        self.post(
            "/extensions/install",
            json!({ "repoUrl": repo, "apk": apk }),
        )
        .map(drop)
    }

    pub(super) fn uninstall(&self, pkg: &str) -> Result<()> {
        self.post("/extensions/uninstall", json!({ "pkg": pkg }))
            .map(drop)
    }
}
