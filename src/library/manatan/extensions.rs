//! Manatan's sources, extensions and extension repositories, browsed and managed with the same
//! calls Manatan's own web app makes. hondana fetches nothing a repository or extension names:
//! addresses are built here from checked ids.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::{Entry, Error, Result};
use super::{MAX_PAGE, Manatan, failed, unreachable};

const REPOS: &str = "extensionRepos";

/// Ids that are safe to put in a path.
fn id(text: &str) -> Result<&str> {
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

fn short(text: &str) -> String {
    text.chars().take(200).collect()
}

/// A repository address as typed. Only Manatan fetches it.
fn repository(url: &str) -> Result<&str> {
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    pkg_name: String,
    name: String,
    #[serde(default)]
    apk_name: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    version_name: Option<String>,
    #[serde(default, alias = "isInstalled")]
    installed: bool,
    #[serde(default)]
    has_update: bool,
    #[serde(default, alias = "isObsolete")]
    obsolete: bool,
    #[serde(default)]
    is_nsfw: bool,
    #[serde(default)]
    repo_name: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Extension {
    id: String,
    name: String,
    lang: String,
    version: String,
    installed: bool,
    update: bool,
    obsolete: bool,
    nsfw: bool,
    repo: String,
    /// What to ask `/api/library/extensions/icon` for.
    icon: Option<String>,
}

/// Updates first, then what is installed, then Japanese, then by name.
fn extensions(listed: Vec<Listed>) -> Vec<Extension> {
    let mut found: Vec<Extension> = listed
        .into_iter()
        .filter(|e| id(&e.pkg_name).is_ok())
        .map(|e| Extension {
            name: short(&e.name),
            lang: short(&e.lang.unwrap_or_default()),
            version: short(&e.version_name.unwrap_or_default()),
            installed: e.installed,
            update: e.installed && e.has_update,
            obsolete: e.obsolete,
            nsfw: e.is_nsfw,
            repo: short(&e.repo_name.unwrap_or_default()),
            icon: e.apk_name.filter(|a| id(a).is_ok()),
            id: e.pkg_name,
        })
        .collect();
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
    #[serde(default)]
    is_nsfw: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    id: i64,
    title: String,
    #[serde(default)]
    in_library: bool,
}

impl Manatan {
    fn send(&self, path: &str, body: &Value) -> Result<()> {
        self.agent
            .post(format!("{}{path}", self.base))
            .send_json(body)
            .map_err(unreachable)?;
        Ok(())
    }

    /// The installed sources as (id, name, language, adult).
    pub(in super::super) fn sources(&self) -> Result<Vec<(String, String, String, bool)>> {
        let listed: Vec<Source> = self.get("/source/list")?;
        Ok(listed
            .into_iter()
            .filter(|s| id(&s.id).is_ok())
            .map(|s| {
                let name = short(&s.display_name.unwrap_or(s.name));
                let lang = match s.lang.as_str() {
                    "localsourcelang" => "local".into(),
                    lang => short(lang),
                };
                (s.id, name, lang, s.is_nsfw)
            })
            .collect())
    }

    /// One page of a source's search results, or of its popular list when nothing is asked for.
    pub(in super::super) fn search(
        &self,
        source: &str,
        query: &str,
        page: u32,
    ) -> Result<(Vec<Entry>, bool)> {
        let source = id(source)?;
        let query = query.trim();
        let mut asked = format!("?page={}", page.max(1));
        let list = if query.is_empty() {
            "popular"
        } else {
            asked.push_str("&query=");
            for byte in query.bytes() {
                asked.push_str(&format!("%{byte:02X}"));
            }
            "search"
        };
        let mut answer: Value = self.get(&format!("/source/{source}/{list}{asked}"))?;
        let found = match answer["mangaList"].take() {
            Value::Null => answer["mangas"].take(),
            list => list,
        };
        let found: Vec<Found> = serde_json::from_value(found)
            .map_err(|e| failed(format!("unexpected answer ({e})")))?;
        let manga = found
            .into_iter()
            .map(|m| Entry {
                key: format!("m:{}", m.id),
                title: m.title.chars().take(300).collect(),
                unread: None,
                in_library: m.in_library,
            })
            .collect();
        Ok((manga, answer["hasNextPage"] == true))
    }

    pub(in super::super) fn set_in_library(&self, manga: i64, add: bool) -> Result<()> {
        self.send(
            "/manga/library/update",
            &json!({ "ids": [manga], "inLibrary": add }),
        )
    }

    pub(in super::super) fn extensions(&self, refresh: bool) -> Result<Vec<Extension>> {
        let refresh = if refresh { "?refresh=true" } else { "" };
        Ok(extensions(self.get(&format!("/extension/list{refresh}"))?))
    }

    /// Manatan changes extensions on GET; `action` is one of the three words it knows.
    pub(in super::super) fn change_extension(
        &self,
        action: &'static str,
        package: &str,
    ) -> Result<()> {
        let package = id(package)?;
        self.bytes(&format!("/extension/{action}/{package}"), MAX_PAGE)?;
        // As Manatan's web app does, so the sources follow. The change itself is already made.
        let _ = self.bytes("/source/list?refresh=true", MAX_PAGE);
        Ok(())
    }

    pub(in super::super) fn icon(&self, apk: &str) -> Result<Vec<u8>> {
        self.bytes(&format!("/extension/icon/{}", id(apk)?), MAX_PAGE)
    }

    pub(in super::super) fn repositories(&self) -> Result<Vec<String>> {
        let answer: Value = self.get("/settings")?;
        serde_json::from_value(answer["settings"][REPOS].clone())
            .map_err(|_| failed("no repository list in its settings"))
    }

    pub(in super::super) fn set_repository(&self, url: &str, add: bool) -> Result<Vec<String>> {
        let url = if add { repository(url)? } else { url };
        let mut repos = self.repositories()?;
        repos.retain(|r| r != url);
        if add {
            repos.push(url.to_owned());
        }
        let mut settings = json!({ REPOS: repos });
        // Adding a repository is asking for third-party ones.
        if add {
            settings["thirdPartyExtensionRepositoriesEnabled"] = true.into();
        }
        self.send("/settings", &json!({ "settings": settings }))?;
        Ok(repos)
    }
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

    #[test]
    fn extensions_in_order() {
        let listed = serde_json::from_str(
            r#"[{"pkgName":"c","name":"C","lang":"en"},
                {"pkgName":"b","name":"B","lang":"ja","apkName":"../x"},
                {"pkgName":"a","name":"A","lang":"en","installed":true,"hasUpdate":true},
                {"pkgName":"../d","name":"D"}]"#,
        )
        .unwrap();
        let got = extensions(listed);
        assert_eq!(
            got.iter().map(|e| &e.id).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(got[1].icon.is_none());
    }
}
