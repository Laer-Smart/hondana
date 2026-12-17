//! Suwayomi's extensions and extension repositories (it calls them extension stores), managed
//! through its GraphQL API.

use serde::Deserialize;
use serde_json::{Value, json};

use super::super::extensions::{Extension, id, ordered, repository, short};
use super::super::{Error, Result};
use super::Suwayomi;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    pkg_name: String,
    name: String,
    lang: String,
    version_name: String,
    is_installed: bool,
    has_update: bool,
    is_obsolete: bool,
    content_warning: String,
    extension_store: Option<Store>,
}

#[derive(Deserialize)]
struct Store {
    name: String,
}

fn extensions(listed: Vec<Listed>) -> Vec<Extension> {
    ordered(
        listed
            .into_iter()
            .filter(|e| id(&e.pkg_name).is_ok())
            .map(|e| Extension {
                name: short(&e.name),
                lang: short(&e.lang),
                version: short(&e.version_name),
                installed: e.is_installed,
                update: e.is_installed && e.has_update,
                obsolete: e.is_obsolete,
                nsfw: e.content_warning != "SAFE",
                repo: e
                    .extension_store
                    .map(|s| short(&s.name))
                    .unwrap_or_default(),
                icon: Some(e.pkg_name.clone()),
                id: e.pkg_name,
            })
            .collect(),
    )
}

impl Suwayomi {
    /// What Suwayomi has stored. `refresh` asks the repositories first.
    pub(in super::super) fn extensions(&self, refresh: bool) -> Result<Vec<Extension>> {
        if refresh {
            let _: Value = self.ask(
                "fetchExtensions",
                "mutation{fetchExtensions(input:{}){clientMutationId extensions{pkgName}}}",
                json!({}),
            )?;
        }
        #[derive(Deserialize)]
        struct Nodes {
            nodes: Vec<Listed>,
        }
        let found: Nodes = self.ask(
            "extensions",
            "{extensions{nodes{pkgName name lang versionName isInstalled hasUpdate isObsolete
                contentWarning extensionStore{name}}}}",
            json!({}),
        )?;
        Ok(extensions(found.nodes))
    }

    /// `action` is `install`, `update` or `uninstall`.
    pub(in super::super) fn change_extension(
        &self,
        action: &'static str,
        package: &str,
    ) -> Result<()> {
        let package = id(package)?;
        // Suwayomi forgets where an update comes from when it restarts, until it has looked again.
        if action == "update" {
            self.extensions(true)?;
        }
        let answer: Value = self.ask(
            "updateExtension",
            "mutation($id:String!,$patch:UpdateExtensionPatchInput!){
                updateExtension(input:{id:$id,patch:$patch}){extension{pkgName}}}",
            json!({ "id": package, "patch": { action: true } }),
        )?;
        // It answers without an extension for one it has never heard of. Uninstalling one
        // that came from no repository also leaves nothing behind.
        if answer["extension"].is_null() && action != "uninstall" {
            return Err(Error::not_found());
        }
        Ok(())
    }

    pub(in super::super) fn icon(&self, package: &str) -> Result<Vec<u8>> {
        self.picture(format!("/api/v1/extension/icon/{}", id(package)?))
    }

    pub(in super::super) fn repositories(&self) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Nodes {
            nodes: Vec<Added>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Added {
            index_url: String,
        }
        let found: Nodes = self.ask(
            "extensionStores",
            "{extensionStores{nodes{indexUrl}}}",
            json!({}),
        )?;
        Ok(found.nodes.into_iter().map(|s| s.index_url).collect())
    }

    /// Suwayomi reads a repository before it keeps it, and may keep it under another address
    /// than the one typed, so the list is asked for afterwards.
    pub(in super::super) fn set_repository(&self, url: &str, add: bool) -> Result<Vec<String>> {
        let (field, query, url) = if add {
            (
                "addExtensionStore",
                "mutation($url:String!){
                    addExtensionStore(input:{indexUrl:$url}){extensionStore{indexUrl}}}",
                repository(url)?,
            )
        } else {
            (
                "removeExtensionStore",
                "mutation($url:String!){
                    removeExtensionStore(input:{indexUrl:$url}){extensionStore{indexUrl}}}",
                url,
            )
        };
        let _: Value = self.ask(field, query, json!({ "url": url }))?;
        self.repositories()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_in_order() {
        let one = |pkg, lang, installed, warning| {
            json!({
                "pkgName": pkg, "name": pkg, "lang": lang, "versionName": "1.4.1",
                "isInstalled": installed, "hasUpdate": installed, "isObsolete": false,
                "contentWarning": warning, "extensionStore": null
            })
        };
        let listed = serde_json::from_value(json!([
            one("c", "en", false, "SAFE"),
            one("b", "ja", false, "MIXED"),
            one("a", "en", true, "SAFE"),
            one("../d", "en", true, "SAFE"),
        ]))
        .unwrap();
        let got = extensions(listed);
        assert_eq!(
            got.iter().map(|e| &e.id).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(got[0].update && got[1].nsfw && !got[2].nsfw);
        assert_eq!(got[1].icon.as_deref(), Some("b"));
    }
}
