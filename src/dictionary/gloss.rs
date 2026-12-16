//! A few English words out of a dictionary entry, for the reader's peek card and word lists.

use serde_json::Value;

/// The longest gloss, in characters.
const MAX: usize = 60;
const MAX_PARTS: usize = 3;

/// Parts of structured content that are about the word rather than its meaning.
const ASIDES: &[&str] = &[
    "part-of-speech-info",
    "misc-info",
    "field-info",
    "dialect-info",
    "example-sentence",
    "extra-info",
    "xref",
    "antonym",
    "sense-note",
    "lang-source",
    "info-gloss",
    "forms",
    "attribution",
    "graphic",
];

#[derive(Debug, PartialEq)]
pub enum Meaning {
    Gloss(String),
    /// The entry only points at another word.
    See {
        term: String,
        reading: String,
    },
}

fn marker(node: &Value) -> &str {
    node["data"]["content"].as_str().unwrap_or("")
}

fn find<'a>(node: &'a Value, wanted: &str) -> Option<&'a Value> {
    match node {
        Value::Array(items) => items.iter().find_map(|item| find(item, wanted)),
        Value::Object(_) if marker(node) == wanted => Some(node),
        Value::Object(map) => find(map.get("content")?, wanted),
        _ => None,
    }
}

fn first_tag<'a>(node: &'a Value, tag: &str) -> Option<&'a Value> {
    match node {
        Value::Array(items) => items.iter().find_map(|item| first_tag(item, tag)),
        Value::Object(_) if ASIDES.contains(&marker(node)) => None,
        Value::Object(_) if node["tag"] == tag => Some(node),
        Value::Object(map) => first_tag(map.get("content")?, tag),
        _ => None,
    }
}

/// The text of a node without asides. With `ruby`, readings replace what they are written over.
fn text(node: &Value, ruby: bool, out: &mut String) {
    match node {
        Value::String(s) => out.push_str(s),
        Value::Array(items) => items.iter().for_each(|item| text(item, ruby, out)),
        Value::Object(map) => {
            let tag = node["tag"].as_str().unwrap_or("");
            if ["rt", "rp", "table", "img"].contains(&tag) || ASIDES.contains(&marker(node)) {
                return;
            }
            if ruby
                && tag == "ruby"
                && let Some(reading) = find_reading(&node["content"])
            {
                text(reading, false, out);
                return;
            }
            if let Some(content) = map.get("content") {
                text(content, ruby, out);
            }
            if ["div", "li", "br"].contains(&tag) {
                out.push('\n');
            }
        }
        _ => {}
    }
}

fn find_reading(node: &Value) -> Option<&Value> {
    match node {
        Value::Array(items) => items.iter().find_map(find_reading),
        Value::Object(map) if node["tag"] == "rt" => map.get("content"),
        _ => None,
    }
}

fn plain(node: &Value) -> String {
    let mut out = String::new();
    text(node, false, &mut out);
    out.trim().to_owned()
}

/// As many of the meanings as fit.
fn shorten(parts: &[String]) -> Option<String> {
    let mut out = String::new();
    let mut length = 0;
    for part in parts.iter().take(MAX_PARTS) {
        let part = part
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let size = part.chars().count();
        if part.is_empty() {
            continue;
        }
        if out.is_empty() {
            out = if size <= MAX {
                part.to_owned()
            } else {
                cut(part)
            };
            length = out.chars().count();
        } else if length + 2 + size <= MAX {
            out.push_str("; ");
            out.push_str(part);
            length += 2 + size;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A long meaning without what is in brackets, or cut at a word.
fn cut(part: &str) -> String {
    let mut depth = 0usize;
    let bare: String = part
        .chars()
        .filter(|&c| {
            let opens = matches!(c, '(' | '（');
            let closes = matches!(c, ')' | '）');
            depth += usize::from(opens);
            let keep = depth == 0;
            depth = depth.saturating_sub(usize::from(closes));
            keep
        })
        .collect();
    let bare = bare.split_whitespace().collect::<Vec<_>>().join(" ");
    let part = if bare.is_empty() { part } else { &bare };
    if part.chars().count() <= MAX {
        return part.to_owned();
    }
    let head: String = part.chars().take(MAX - 1).collect();
    let end = head.rfind(' ').filter(|&at| at > MAX / 2);
    format!(
        "{}…",
        head[..end.unwrap_or(head.len())].trim_end_matches([' ', ',', ';'])
    )
}

fn structured(content: &Value) -> Option<Meaning> {
    if let Some(node) = find(content, "redirect-glossary") {
        let link = first_tag(node, "a")?;
        let mut reading = String::new();
        text(&link["content"], true, &mut reading);
        return Some(Meaning::See {
            term: plain(&link["content"]),
            reading,
        });
    }
    // Jitendex marks the meanings of each sense.
    if let Some(list) = find(content, "glossary") {
        let parts: Vec<String> = match &list["content"] {
            Value::Array(items) => items.iter().map(plain).collect(),
            one => vec![plain(one)],
        };
        return shorten(&parts).map(Meaning::Gloss);
    }
    let first = first_tag(content, "li").unwrap_or(content);
    shorten(&[plain(first)]).map(Meaning::Gloss)
}

/// What one entry's glossary says, if it says it in English.
pub fn meaning(glossary: &str) -> Option<Meaning> {
    let items: Vec<Value> = serde_json::from_str(glossary).ok()?;
    let strings: Vec<String> = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let found = match shorten(&strings) {
        Some(gloss) => Meaning::Gloss(gloss),
        None => items.iter().find_map(|item| structured(&item["content"]))?,
    };
    match found {
        Meaning::Gloss(g) if !g.chars().any(|c| c.is_ascii_alphabetic()) => None,
        found => Some(found),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn gloss(content: Value) -> Option<Meaning> {
        meaning(&json!([{ "type": "structured-content", "content": content }]).to_string())
    }

    fn says(text: &str) -> Option<Meaning> {
        Some(Meaning::Gloss(text.to_owned()))
    }

    #[test]
    fn plain_strings() {
        assert_eq!(
            meaning(r#"["to eat", "to live on"]"#),
            says("to eat; to live on")
        );
        assert_eq!(meaning(r#"["たべること"]"#), None);
        let long = "word ".repeat(30);
        let Some(Meaning::Gloss(short)) = meaning(&json!([long]).to_string()) else {
            panic!("no gloss");
        };
        assert!(short.chars().count() <= MAX && short.ends_with('…'));
    }

    #[test]
    fn marked_structured_content() {
        let content = json!([
            { "tag": "span", "data": { "content": "part-of-speech-info" }, "content": "noun" },
            { "tag": "ul", "data": { "content": "glossary" }, "content": [
                { "tag": "li", "content": "made-up thing (of a very particular and unusual kind, long)" },
                { "tag": "li", "content": "gadget" },
            ] },
            { "tag": "div", "data": { "content": "example-sentence" }, "content": "No." },
        ]);
        assert_eq!(
            gloss(content),
            says("made-up thing (of a very particular and unusual kind, long)")
        );
    }

    #[test]
    fn unmarked_structured_content() {
        let content = json!({ "tag": "div", "content": [
            { "tag": "span", "data": { "content": "part-of-speech-info" }, "content": "noun" },
            { "tag": "ul", "content": [
                { "tag": "li", "content": ["a ", { "tag": "span", "content": "widget" }] },
                { "tag": "li", "content": "second" },
            ] },
        ] });
        assert_eq!(gloss(content), says("a widget"));
    }

    #[test]
    fn redirects() {
        let ruby =
            |base, rt| json!({ "tag": "ruby", "content": [base, { "tag": "rt", "content": rt }] });
        let content = json!({ "tag": "div", "data": { "content": "redirect-glossary" }, "content": [
            "⟶",
            { "tag": "a", "href": "?query=x", "content": [ruby("架", "か"), "の", ruby("空", "くう")] },
        ] });
        assert_eq!(
            gloss(content),
            Some(Meaning::See {
                term: "架の空".to_owned(),
                reading: "かのくう".to_owned()
            })
        );
    }
}
