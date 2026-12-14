//! Card fields into safe HTML. Fields come from imported decks, so nothing is trusted.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::store::Fields;

static SOUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[sound:([^\]]+)\]").unwrap());
static FURIGANA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" ?([^ \[\]<>]+)\[([^\]<>]+)\]").unwrap());

/// Media files are plain names in one folder: no separators, no hidden files.
pub fn is_media_name(name: &str) -> bool {
    !name.starts_with('.')
        && !name.is_empty()
        && name.len() <= 200
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn clean(html: &str) -> String {
    let mut builder = ammonia::Builder::default();
    builder
        .add_tags(["ruby", "rt", "rp"])
        .rm_tag_attributes("img", ["alt"])
        .generic_attributes(["lang"].into())
        .attribute_filter(|element, attribute, value| {
            if element == "img" && attribute == "src" {
                let name = value.strip_prefix("media/").unwrap_or(value);
                return is_media_name(name).then(|| Cow::Owned(format!("media/{name}")));
            }
            Some(Cow::Borrowed(value))
        });
    let safe = builder.clean(html).to_string();
    SOUND
        .replace_all(&safe, |c: &Captures| {
            if is_media_name(&c[1]) {
                format!("<audio controls src=\"media/{}\"></audio>", &c[1])
            } else {
                String::new()
            }
        })
        .into_owned()
}

/// `優[やさ]しい` into ruby markup.
fn ruby(text: &str) -> String {
    FURIGANA
        .replace_all(text, "<ruby>$1<rt>$2</rt></ruby>")
        .into_owned()
}

fn block(class: &str, html: &str) -> String {
    if html.trim().is_empty() {
        String::new()
    } else {
        format!("<div class=\"{class}\">{}</div>", clean(html))
    }
}

/// Front and back of a card. Notes with Yomitan-style field names get a fixed layout;
/// any other note shows its first field on the front and the rest on the back.
pub fn sides(fields: &Fields, tags: &[String]) -> (String, String) {
    let get = |name: &str| {
        fields
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, v)| v.as_str())
    };
    let first = |names: &[&str]| {
        names
            .iter()
            .map(|n| get(n))
            .find(|v| !v.trim().is_empty())
            .unwrap_or("")
    };

    if !fields.iter().any(|(n, _)| n == "Expression") {
        let front = fields.first().map_or("", |(_, v)| v.as_str());
        let back: String = fields
            .iter()
            .skip(1)
            .map(|(_, v)| block("line", v))
            .collect();
        return (block("term", front), back);
    }

    let sentence_card = tags.iter().any(|t| t.ends_with("-sentence"));
    let mut front = block("term", get("Expression"));
    if sentence_card {
        front += &block("picture", get("Picture"));
    }

    let mut back = block("reading", &ruby(get("ExpressionFurigana")));
    back += &block("audio", get("ExpressionAudio"));
    back += &block("definition", first(&["Glossary", "MainDefinition"]));
    back += &block("sentence", first(&["SentenceFurigana", "Sentence"]));
    back += &block("audio", get("SentenceAudio"));
    back += &block("translation", get("SentenceTranslation"));
    if !sentence_card {
        back += &block("picture", get("Picture"));
    }
    (front, back)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_and_outside_pictures_are_dropped() {
        let out = clean(
            "<script>a()</script><img src=\"https://example.com/x.png\"><img src=\"../x\" onerror=\"a()\"><b>ok</b>",
        );
        assert!(!out.contains("script") && !out.contains("example.com"));
        assert!(!out.contains("onerror") && !out.contains(".."));
        assert!(out.contains("<b>ok</b>"));
    }

    #[test]
    fn media_is_served_from_the_media_folder() {
        assert!(clean("<img src=\"a.avif\">").contains("src=\"media/a.avif\""));
        assert!(clean("[sound:b.webm]").contains("<audio controls src=\"media/b.webm\">"));
        assert!(!clean("[sound:\"><script>]").contains("<script>"));
        assert!(!is_media_name("../secret") && !is_media_name(".env"));
    }

    #[test]
    fn furigana_brackets_become_ruby() {
        assert_eq!(ruby("優[やさ]しい"), "<ruby>優<rt>やさ</rt></ruby>しい");
        assert_eq!(ruby("お 金[かね]"), "お<ruby>金<rt>かね</rt></ruby>");
    }
}
