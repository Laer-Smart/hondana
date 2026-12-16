//! A made-up book, and tricks a bad one might try.

use std::fs::File;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hondana-novels-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn zip(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

const CONTAINER: &str =
    r#"<container><rootfiles><rootfile full-path="O/p.opf"/></rootfiles></container>"#;

fn made_up() -> Vec<u8> {
    zip(&[
        ("META-INF/container.xml", CONTAINER),
        (
            "O/p.opf",
            r#"<package xmlns:dc="d"><metadata><dc:title>つくりもの</dc:title><dc:creator>だれか</dc:creator></metadata>
            <manifest><item id="n" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
            <item id="a" href="t/a.xhtml" media-type="application/xhtml+xml"/>
            <item id="b" href="t/b.xhtml" media-type="application/xhtml+xml"/>
            <item id="x" href="../../secret.xhtml" media-type="application/xhtml+xml"/></manifest>
            <spine page-progression-direction="rtl"><itemref idref="a"/><itemref idref="b"/><itemref idref="x"/></spine></package>"#,
        ),
        (
            "O/nav.xhtml",
            r#"<html><body><nav type="toc"><ol><li><a href="t/a.xhtml#top">一章</a></li></ol></nav></body></html>"#,
        ),
        (
            "O/t/a.xhtml",
            "<html><body><h1>一章</h1><p><ruby>猫<rt>ねこ</rt></ruby>がいる。犬もいる。</p><img src=\"../i.png\"/><img src=\"../../../out.png\"/></body></html>",
        ),
        ("O/t/b.xhtml", "<html><body><p>おわり。</p></body></html>"),
        ("O/i.png", "\u{89}PNG"),
    ])
}

#[test]
fn a_book_is_listed_and_read() {
    let data = temp("read");
    let name = add(&data, "../../My Book.epub", made_up().as_slice());
    assert_eq!(name.ok().unwrap(), "My Book.epub");
    let again = add(&data, "My Book.epub", made_up().as_slice());
    assert_eq!(again.ok().unwrap(), "My Book-2.epub");
    let found = local(&data).ok().unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].title, "つくりもの");
    let key = "l:My Book.epub";
    let about = about(&data, key).ok().unwrap();
    assert_eq!(about["chapters"], json!(["一章", "一章 (continued)"]));
    assert_eq!(about["vertical"], true);
    assert_eq!(
        text(&data, key, 0).ok().unwrap(),
        "一章\n猫がいる。犬もいる。"
    );
    assert!(text(&data, key, 2).is_err());
    let mut book = open(&data, key).ok().unwrap();
    let chapter = book.chapter(0).unwrap();
    let pictures = chapter
        .blocks
        .iter()
        .filter(|b| matches!(b, Block::Image(_)));
    assert_eq!(pictures.count(), 1);
    assert_eq!(book.picture(0, 0).unwrap(), "\u{89}PNG".as_bytes());
    assert!(book.picture(0, 1).is_err());
    std::fs::remove_dir_all(data).unwrap();
}

#[test]
fn bad_books_and_names_are_refused() {
    let data = temp("bad");
    assert!(add(&data, "a.epub", &b"not a zip"[..]).is_err());
    assert!(add(&data, "a.epub", zip(&[("x", "y")]).as_slice()).is_err());
    let huge = " ".repeat(4 * 1024 * 1024);
    let bomb = zip(&[("META-INF/container.xml", &huge)]);
    assert!(add(&data, "a.epub", bomb.as_slice()).is_err());
    // Nothing half-written stays behind.
    assert_eq!(std::fs::read_dir(folder(&data)).unwrap().count(), 0);
    File::create(data.join("secret.epub")).unwrap();
    for key in [
        "l:../secret.epub",
        "l:.x.epub",
        "l:secret",
        "x:1",
        "m:../1",
        "",
    ] {
        assert!(open(&data, key).is_err(), "{key}");
    }
    std::fs::remove_dir_all(data).unwrap();
}

#[test]
fn the_sentence_around_a_word() {
    let words = ["犬", "。", "「", "猫", "だ", "。", "」", "鳥"];
    assert_eq!(sentence(&words, 3), ("「猫だ。」".into(), 1));
    assert_eq!(sentence(&words, 7), ("鳥".into(), 0));
}

#[test]
fn what_manatan_lists() {
    let item = json!({ "id": "abc 1", "title": "本", "author": "だれか" });
    assert_eq!(listed(&item).unwrap().key, "m:abc 1");
    let item = json!({ "metadata": { "id": "a", "title": "本" } });
    assert_eq!(listed(&item).unwrap().title, "本");
    assert_eq!(listed(&json!({ "id": "../x" })), None);
}
