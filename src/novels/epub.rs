//! An EPUB as plain text with furigana and pictures. The file is untrusted: nothing is unpacked
//! to disk, every part is read under a size limit, and chapters are sanitised and then turned
//! into text runs, so no markup from a book ever reaches the browser.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use regex::{Captures, Regex};
use roxmltree::{Document, Node, ParsingOptions};
use serde::Serialize;
use zip::ZipArchive;

pub const MAX_FILE: u64 = 100 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
const MAX_XML: u64 = 3 * 1024 * 1024;
const MAX_PICTURE: u64 = 20 * 1024 * 1024;
const MAX_SPINE: usize = 2_000;
const MAX_NAME: usize = 300;
/// A longer paragraph is cut after a sentence, so that no lookup gets a whole chapter.
const MAX_BLOCK: usize = 1_200;

/// Text, and the furigana over it.
pub type Run = (String, Option<String>);

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    Text {
        heading: bool,
        runs: Vec<Run>,
    },
    /// The number of a picture in this chapter.
    Image(usize),
}

impl Block {
    /// Without furigana.
    pub fn text(&self) -> String {
        match self {
            Self::Text { runs, .. } => runs.iter().map(|r| r.0.as_str()).collect(),
            Self::Image(_) => String::new(),
        }
    }
}

pub struct Chapter {
    pub blocks: Vec<Block>,
    /// Where the pictures are inside the book.
    pictures: Vec<String>,
}

pub struct Book {
    zip: ZipArchive<File>,
    pub title: Option<String>,
    pub author: Option<String>,
    /// Set from right to left, as Japanese novels printed in columns are.
    pub vertical: bool,
    /// The chapter files in reading order, with the names the contents give them.
    pub chapters: Vec<(String, String)>,
    cover: Option<String>,
}

/// `href` as a name inside the archive, seen from the folder `base`. `None` if it leads out of
/// the book or to another place altogether.
fn resolve(base: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next()?;
    if href.is_empty() || href.contains([':', '\\']) || href.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    let href = unescape(href);
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// `%E3%81%82` back into letters.
fn unescape(href: &str) -> String {
    let bytes = href.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|&b| char::from(b).to_digit(16));
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn entry(zip: &mut ZipArchive<File>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let file = zip.by_name(name).context("a part of the book is missing")?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("a part of the book is damaged"))?;
    if bytes.len() as u64 > limit {
        bail!("a part of the book is too large");
    }
    Ok(bytes)
}

fn text_entry(zip: &mut ZipArchive<File>, name: &str) -> Result<String> {
    let bytes = entry(zip, name, MAX_XML)?;
    Ok(String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .to_owned())
}

/// Old contents files carry a DOCTYPE. The parser limits what entities may expand to.
fn xml(text: &str) -> Result<Document<'_>> {
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: 200_000,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options).context("the book has broken XML")
}

fn elements<'a, 'i: 'a>(from: Node<'a, 'i>, name: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    from.descendants()
        .filter(move |n| n.is_element() && n.tag_name().name() == name)
}

fn words(node: Node) -> String {
    let text: String = node
        .descendants()
        .filter(|n| {
            n.is_text()
                && n.parent_element()
                    .is_none_or(|p| p.tag_name().name() != "rt")
        })
        .filter_map(|n| n.text())
        .collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.chars().take(MAX_NAME).collect()
}

struct Item {
    path: String,
    kind: String,
    properties: String,
}

impl Book {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        if file.metadata()?.len() > MAX_FILE {
            bail!("the book is too large");
        }
        let mut zip = ZipArchive::new(file).context("not an EPUB file")?;
        if zip.len() > MAX_ENTRIES {
            bail!("the book has too many parts");
        }
        let container = text_entry(&mut zip, "META-INF/container.xml")?;
        let package = elements(xml(&container)?.root(), "rootfile")
            .find_map(|n| resolve("", n.attribute("full-path")?))
            .context("the book does not say where it starts")?;
        let opf = text_entry(&mut zip, &package)?;
        let opf = xml(&opf)?;
        let root = opf.root();
        let base = folder(&package);

        let items: HashMap<&str, Item> = elements(root, "item")
            .filter_map(|n| {
                let item = Item {
                    path: resolve(base, n.attribute("href")?)?,
                    kind: n.attribute("media-type").unwrap_or("").to_owned(),
                    properties: n.attribute("properties").unwrap_or("").to_owned(),
                };
                Some((n.attribute("id")?, item))
            })
            .collect();
        let spine = elements(root, "spine")
            .next()
            .context("the book has no reading order")?;
        let order: Vec<&Item> = elements(spine, "itemref")
            .filter(|n| n.attribute("linear") != Some("no"))
            .filter_map(|n| items.get(n.attribute("idref")?))
            .filter(|i| i.kind.contains("html"))
            .take(MAX_SPINE)
            .collect();
        if order.is_empty() {
            bail!("the book has no chapters");
        }

        let has = |i: &Item, what| i.properties.split_whitespace().any(|p| p == what);
        let nav = items.values().find(|i| has(i, "nav"));
        let ncx = items
            .values()
            .find(|i| i.kind == "application/x-dtbncx+xml");
        let names = contents(&mut zip, nav.map(|i| &i.path), ncx.map(|i| &i.path));
        // A file the contents do not name belongs to the one before it.
        let mut last = String::new();
        let chapters = order
            .iter()
            .enumerate()
            .map(|(n, item)| {
                let name = match names.get(&item.path) {
                    Some(name) => {
                        last.clone_from(name);
                        name.clone()
                    }
                    None if last.is_empty() => format!("Part {}", n + 1),
                    None => format!("{last} (continued)"),
                };
                (item.path.clone(), name)
            })
            .collect();

        let first = |name| elements(root, name).map(words).find(|t| !t.is_empty());
        let marked = elements(root, "meta")
            .find(|n| n.attribute("name") == Some("cover"))
            .and_then(|n| items.get(n.attribute("content")?));
        let cover = items
            .values()
            .find(|i| has(i, "cover-image"))
            .or(marked)
            .map(|i| i.path.clone());
        Ok(Self {
            title: first("title"),
            author: first("creator"),
            vertical: spine.attribute("page-progression-direction") == Some("rtl"),
            chapters,
            cover,
            zip,
        })
    }

    pub fn cover(&mut self) -> Result<Vec<u8>> {
        let name = self.cover.clone().context("no cover")?;
        entry(&mut self.zip, &name, MAX_PICTURE)
    }

    pub fn chapter(&mut self, number: usize) -> Result<Chapter> {
        let (path, _) = self.chapters.get(number).context("no such chapter")?;
        let path = path.clone();
        let html = text_entry(&mut self.zip, &path)?;
        let names: HashSet<String> = self
            .zip
            .file_names()
            .filter_map(std::result::Result::ok)
            .map(Cow::into_owned)
            .collect();
        let mut pictures = Vec::new();
        let blocks = blocks(&clean(&html), |src| {
            let found = resolve(folder(&path), src).filter(|p| names.contains(p))?;
            pictures.push(found);
            Some(pictures.len() - 1)
        });
        Ok(Chapter { blocks, pictures })
    }

    pub fn picture(&mut self, chapter: usize, number: usize) -> Result<Vec<u8>> {
        let name = self.chapter(chapter)?.pictures.get(number).cloned();
        entry(
            &mut self.zip,
            &name.context("no such picture")?,
            MAX_PICTURE,
        )
    }
}

/// What the contents call each file: from the EPUB 3 navigation page, or else the NCX.
fn contents(
    zip: &mut ZipArchive<File>,
    nav: Option<&String>,
    ncx: Option<&String>,
) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut add = |base: &str, href: Option<&str>, name: String| {
        if let Some(path) = href.and_then(|h| resolve(folder(base), h))
            && !name.is_empty()
        {
            names.entry(path).or_insert(name);
        }
    };
    if let Some(path) = nav
        && let Ok(text) = text_entry(zip, path)
        && let Ok(doc) = xml(&text)
    {
        let toc = elements(doc.root(), "nav")
            .find(|n| n.attributes().any(|a| a.value() == "toc"))
            .unwrap_or(doc.root());
        for a in elements(toc, "a") {
            add(path, a.attribute("href"), words(a));
        }
    }
    if let Some(path) = ncx
        && let Ok(text) = text_entry(zip, path)
        && let Ok(doc) = xml(&text)
    {
        for point in elements(doc.root(), "navPoint") {
            let href = elements(point, "content").find_map(|n| n.attribute("src"));
            let name = elements(point, "navLabel").next().map(words);
            add(path, href, name.unwrap_or_default());
        }
    }
    names
}

/// `<a/>` is empty in XHTML but opens an element in HTML.
static EMPTY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<(a|div|span|p|script|style|title|ruby|rt|rp|iframe|textarea)\b([^<>]*)/>")
        .unwrap()
});
/// Full-page pictures are often drawn with SVG.
static SVG_IMAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<image\b[^<>]*?\bhref\s*=\s*"([^"<>]*)"[^<>]*>"#).unwrap());

const BLOCKS: [&str; 12] = [
    "p",
    "div",
    "br",
    "hr",
    "li",
    "blockquote",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
];

/// The few elements that say how the text is laid out. Editing the markup happens before this,
/// never after.
fn clean(html: &str) -> String {
    let html = EMPTY.replace_all(html, |c: &Captures| {
        format!("<{}{}></{}>", &c[1], &c[2], &c[1])
    });
    let html = SVG_IMAGE.replace_all(&html, "<img src=\"$1\">");
    let mut tags: HashSet<&str> = BLOCKS.into();
    tags.extend(["ruby", "rt", "rp", "img"]);
    ammonia::Builder::empty()
        .tags(tags)
        .tag_attributes([("img", HashSet::from(["src"]))].into())
        .clean_content_tags(["script", "style", "title"].into())
        .url_relative(ammonia::UrlRelative::PassThrough)
        .clean(&html)
        .to_string()
}

fn decode(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

/// Line breaks in the file are not part of the text. Between Latin words they are one space.
fn squeeze(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        if c.is_ascii_whitespace() {
            gap = true;
            continue;
        }
        if gap && c.is_ascii() && out.chars().last().is_none_or(|l| l.is_ascii()) {
            out.push(' ');
        }
        gap = false;
        out.push(c);
    }
    if gap && out.chars().last().is_some_and(|l| l.is_ascii()) {
        out.push(' ');
    }
    out
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    runs: Vec<Run>,
    length: usize,
    heading: bool,
}

impl Builder {
    fn push(&mut self, text: &str, reading: Option<String>) {
        let mut text = squeeze(text);
        if self.runs.is_empty() {
            text = text.trim_start_matches(' ').to_owned();
        }
        if text.is_empty() {
            return;
        }
        if reading.is_some() {
            self.length += text.chars().count();
            self.runs.push((text, reading));
            return;
        }
        for piece in text.split_inclusive(['。', '！', '？', '.']) {
            self.length += piece.chars().count();
            match self.runs.last_mut() {
                Some((last, None)) => last.push_str(piece),
                _ => self.runs.push((piece.to_owned(), None)),
            }
            let ended = piece.ends_with(['。', '！', '？', '.']);
            // Some books have no full stops at all.
            if self.length > MAX_BLOCK && (ended || self.length > MAX_BLOCK * 2) {
                self.end();
            }
        }
    }

    fn end(&mut self) {
        let runs = std::mem::take(&mut self.runs);
        self.length = 0;
        if runs.iter().any(|r| !r.0.trim().is_empty()) {
            self.blocks.push(Block::Text {
                heading: self.heading,
                runs,
            });
        }
    }
}

/// Reads what `clean` wrote: a handful of tags, and text with `<`, `>` and `&` escaped.
fn blocks(html: &str, mut picture: impl FnMut(&str) -> Option<usize>) -> Vec<Block> {
    let mut out = Builder::default();
    let (mut base, mut reading) = (String::new(), String::new());
    let (mut ruby, mut rt, mut rp) = (false, false, false);
    let mut rest = html;
    while !rest.is_empty() {
        let Some(tag) = rest.strip_prefix('<') else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = decode(&rest[..end]);
            rest = &rest[end..];
            if rp {
            } else if rt {
                reading.push_str(&text);
            } else if ruby {
                base.push_str(&text);
            } else {
                out.push(&text, None);
            }
            continue;
        };
        let closing = tag.starts_with('/');
        let tag = tag.trim_start_matches('/');
        let name_end = tag.find([' ', '>']).unwrap_or(tag.len());
        let name = &tag[..name_end];
        let mut after = &tag[name_end..];
        if let Some(src) = after.strip_prefix(" src=\"") {
            let end = src.find('"').unwrap_or(src.len());
            if let Some(n) = picture(&decode(&src[..end])) {
                out.end();
                out.blocks.push(Block::Image(n));
            }
            after = &src[end..];
        }
        rest = after.find('>').map_or("", |i| &after[i + 1..]);
        match (name, closing) {
            ("ruby", false) => ruby = true,
            ("ruby", true) => {
                out.push(&std::mem::take(&mut base), None);
                ruby = false;
            }
            ("rt", false) => rt = true,
            ("rt", true) => {
                let over = squeeze(std::mem::take(&mut reading).trim());
                out.push(
                    &std::mem::take(&mut base),
                    Some(over).filter(|r| !r.is_empty()),
                );
                rt = false;
            }
            ("rp", _) => rp = !closing,
            ("img", _) => {}
            _ => {
                out.end();
                out.heading = !closing && name.starts_with('h') && name != "hr";
            }
        }
    }
    out.push(&base, None);
    out.end();
    out.blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(runs: &[(&str, Option<&str>)]) -> Block {
        Block::Text {
            heading: false,
            runs: runs
                .iter()
                .map(|(t, r)| ((*t).to_owned(), r.map(str::to_owned)))
                .collect(),
        }
    }

    #[test]
    fn furigana_is_kept_and_everything_else_is_text() {
        let html = "<html><head><title>no</title><style>p{}</style></head><body>\n\
            <p onclick=\"a()\"><a id=\"x\"/>　<ruby>猫<rp>(</rp><rt>ねこ</rt><rp>)</rp></ruby>が\n\
            いる。&lt;b&gt;<script>a()</script></p>\n<div><img src=\"../i/a.png\" onerror=\"a()\"/></div>\n\
            <svg><image xlink:href=\"b.png\"/></svg><iframe src=\"https://example.com\"></iframe></body></html>";
        let mut asked = Vec::new();
        let found = blocks(&clean(html), |src| {
            asked.push(src.to_owned());
            Some(asked.len() - 1)
        });
        assert_eq!(
            found,
            [
                text(&[("　", None), ("猫", Some("ねこ")), ("がいる。<b>", None)]),
                Block::Image(0),
                Block::Image(1),
            ]
        );
        assert_eq!(asked, ["../i/a.png", "b.png"]);
    }

    #[test]
    fn long_paragraphs_are_cut_after_a_sentence() {
        let html = format!("<p>{}</p>", "ねこがいる。".repeat(500));
        let found = blocks(&html, |_| None);
        assert!(found.len() > 1);
        for block in &found {
            assert!(block.text().ends_with('。') && block.text().chars().count() < 1_300);
        }
    }

    #[test]
    fn nothing_leads_out_of_the_book() {
        assert_eq!(resolve("a/b", "../c.png#x").as_deref(), Some("a/c.png"));
        assert_eq!(resolve("", "%E3%81%82.html").as_deref(), Some("あ.html"));
        for bad in [
            "../../x",
            "%2e%2e/%2e%2e/x",
            "/etc/passwd",
            "https://example.com/x",
            "a\\..\\x",
            "data:x",
            "",
        ] {
            assert_eq!(resolve("a", bad), None, "{bad}");
        }
    }
}
