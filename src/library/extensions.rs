//! What both servers' extension lists have in common. Names, ids and links come from
//! strangers: hondana fetches nothing they name, and checks ids before putting them in a path.

use serde::Serialize;

use super::{Error, Result};

/// Ids that are safe to put in a path.
pub(super) fn id(text: &str) -> Result<&str> {
    let fine = (1..=200).contains(&text.len())
        && !text.starts_with('.')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if fine {
        Ok(text)
    } else {
        Err(Error::not_found())
    }
}

pub(super) fn short(text: &str) -> String {
    text.chars().take(200).collect()
}

/// A repository address as typed. Only the server that manages extensions fetches it.
pub(super) fn repository(url: &str) -> Result<&str> {
    let url = url.trim();
    let web = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .is_some_and(|rest| !rest.is_empty());
    if web && url.len() <= 500 && !url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Ok(url)
    } else {
        Err(Error(
            axum::http::StatusCode::BAD_REQUEST,
            "a repository link starts with http:// or https://".into(),
        ))
    }
}

#[derive(Serialize)]
pub(crate) struct Extension {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) lang: String,
    pub(super) version: String,
    pub(super) installed: bool,
    pub(super) update: bool,
    pub(super) obsolete: bool,
    pub(super) nsfw: bool,
    pub(super) repo: String,
    /// What to ask `/api/library/extensions/icon` for.
    pub(super) icon: Option<String>,
}

/// Updates first, then what is installed, then Japanese, then by name.
pub(super) fn ordered(mut found: Vec<Extension>) -> Vec<Extension> {
    found.sort_by_cached_key(|e| {
        (
            !e.update,
            !e.installed,
            e.lang != "ja",
            e.name.to_lowercase(),
        )
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_stay_in_their_path() {
        assert!(id("a.b_c-1").is_ok());
        for bad in ["", "..", ".a", "a/b", "a?b", "a%2f", "a b", "a#"] {
            assert!(id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn repository_links() {
        assert!(repository(" https://repo.example/index.json ").is_ok());
        for bad in ["", "https://", "file:///x", "javascript:x", "https://a b"] {
            assert!(repository(bad).is_err(), "{bad}");
        }
    }
}
