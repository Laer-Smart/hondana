//! Import and lookup together. All dictionary content here is made up.

use std::io::{Cursor, Write};

use rusqlite::Connection;
use serde_json::{Value, json};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::import::{LIMITS, Limits, import_from};
use super::lookup::{Params, lookup};

fn zip_of(files: &[(&str, String)]) -> Cursor<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap()
}

fn dictionary(title: &str, terms: &[(&str, &str, &str)]) -> Cursor<Vec<u8>> {
    let rows: Vec<Value> = terms
        .iter()
        .map(|(term, reading, rules)| {
            json!([
                term,
                reading,
                "made-up",
                rules,
                0,
                [format!("meaning of {term}")],
                1,
                ""
            ])
        })
        .collect();
    zip_of(&[
        (
            "index.json",
            json!({ "title": title, "format": 3, "revision": "1" }).to_string(),
        ),
        ("term_bank_1.json", json!(rows).to_string()),
    ])
}

fn empty() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(super::SCHEMA).unwrap();
    db
}

fn add(db: &mut Connection, zip: Cursor<Vec<u8>>, first: bool) {
    import_from(db, zip, first, &LIMITS).unwrap();
}

fn find(db: &Connection, text: &str, tapped: &str) -> Value {
    let query = Params {
        text: text.to_owned(),
        index: text.find(tapped).unwrap(),
        ..Params::default()
    };
    json!(lookup(db, &query).unwrap())
}

fn words(found: &Value) -> Vec<String> {
    found["terms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| format!("{} {}", t["headword"].as_str().unwrap(), t["matchLen"]))
        .collect()
}

fn general() -> Connection {
    let mut db = empty();
    add(
        &mut db,
        dictionary(
            "General",
            &[
                ("だ", "", ""),
                ("だよな", "", ""),
                ("認める", "みとめる", "v1"),
                ("認め", "みとめ", ""),
                ("勝つ", "かつ", "v5"),
                ("勝手", "かって", ""),
                ("高い", "たかい", "adj-i"),
                ("勉強", "べんきょう", "vs"),
                ("香車", "きょうしゃ", ""),
                ("そうだろう", "", ""),
                ("ノート", "", ""),
                ("手", "て", ""),
                ("手る", "", ""),
            ],
        ),
        false,
    );
    db
}

#[test]
fn longest_match_from_the_tapped_character() {
    let db = general();
    assert_eq!(
        words(&find(&db, "君が好きだよな", "だ")),
        ["だよな 3", "だ 1"]
    );
    assert_eq!(
        words(&find(&db, "認めないつもり", "認")),
        ["認める 4", "認め 2"]
    );
    assert_eq!(words(&find(&db, "勝たせてもらう", "勝"))[0], "勝つ 7");
    assert_eq!(words(&find(&db, "高くなかったよ", "高")), ["高い 6"]);
    assert_eq!(words(&find(&db, "勉強しなかった", "勉"))[0], "勉強 7");
    assert_eq!(words(&find(&db, "そーだろー", "そ")), ["そうだろう 5"]);
    assert_eq!(words(&find(&db, "のーと", "の")), ["ノート 3"]);
    assert_eq!(words(&find(&db, "きょうしゃ", "き")), ["香車 5"]);
    // A noun is never reached by deinflection.
    assert_eq!(words(&find(&db, "手た", "手")), ["手 1"]);
}

#[test]
fn the_spelling_on_the_page_comes_first() {
    let mut db = empty();
    add(
        &mut db,
        dictionary("Kana", &[("ねこ", "", ""), ("ネコ", "", "")]),
        false,
    );
    assert_eq!(words(&find(&db, "ネコ", "ネ")), ["ネコ 2", "ねこ 2"]);
    assert_eq!(words(&find(&db, "ねこ", "ね")), ["ねこ 2", "ネコ 2"]);
}

#[test]
fn response_has_the_fields_clients_read() {
    let db = general();
    let found = find(&db, "認めた", "認");
    let term = &found["terms"][0];
    assert_eq!(term["reading"], "みとめる");
    assert_eq!(term["furigana"], json!([["認", "みと"], ["める", ""]]));
    assert_eq!(term["glossary"][0]["dictionaryName"], "General");
    assert_eq!(term["glossary"][0]["tags"], json!(["made-up"]));
    assert_eq!(term["glossary"][0]["content"], json!(["meaning of 認める"]));
    assert_eq!(term["frequencies"], json!([]));
    assert_eq!(found["kanji"], json!([]));
}

#[test]
fn index_is_in_bytes_and_may_be_off() {
    let db = general();
    let mut query = Params {
        text: "あだ".to_owned(),
        index: 4,
        ..Params::default()
    };
    assert_eq!(lookup(&db, &query).unwrap().terms[0].headword, "だ");
    query.index = 6;
    assert!(lookup(&db, &query).unwrap().terms.is_empty());
}

#[test]
fn dictionary_order_and_replacing() {
    let mut db = general();
    add(
        &mut db,
        dictionary("Names", &[("勝手", "かって", "")]),
        false,
    );
    let names = |db: &Connection| {
        find(db, "勝手", "勝")["terms"][0]["glossary"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["dictionaryName"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&db), ["General", "Names"]);
    add(
        &mut db,
        dictionary("Names", &[("勝手", "かって", "")]),
        true,
    );
    assert_eq!(names(&db), ["Names", "General"]);
    // Imported again without --first: same place, no duplicates.
    add(
        &mut db,
        dictionary("Names", &[("勝手", "かって", "")]),
        false,
    );
    assert_eq!(names(&db), ["Names", "General"]);
}

#[test]
fn frequencies_and_tags() {
    let mut db = empty();
    add(
        &mut db,
        dictionary("Words", &[("橋", "はし", ""), ("箸", "はし", "")]),
        false,
    );
    let meta = json!([
        ["橋", "freq", { "reading": "はし", "frequency": { "value": 500, "displayValue": "500th" } }],
        ["箸", "freq", 90],
        ["箸", "freq", { "reading": "ちょ", "frequency": 1 }],
        ["箸", "pitch", { "reading": "はし", "pitches": [] }],
    ]);
    add(
        &mut db,
        zip_of(&[
            (
                "index.json",
                json!({ "title": "Counts", "format": 3 }).to_string(),
            ),
            ("term_meta_bank_1.json", meta.to_string()),
        ]),
        false,
    );
    let found = find(&db, "はし", "は");
    assert_eq!(words(&found), ["箸 2", "橋 2"]);
    assert_eq!(
        found["terms"][0]["frequencies"].as_array().unwrap().len(),
        1
    );
    assert_eq!(found["terms"][1]["frequencies"][0]["value"], "500th");
    assert_eq!(found["terms"][1]["frequencies"][0]["frequency"], 500.0);

    add(
        &mut db,
        zip_of(&[
            (
                "index.json",
                json!({ "title": "Tagged", "format": 3 }).to_string(),
            ),
            (
                "tag_bank_1.json",
                json!([["com", "popular", 2, "common word", 0]]).to_string(),
            ),
            (
                "term_bank_1.json",
                json!([["端", "はし", "", "", 0, [{ "type": "text", "text": "edge" }, { "type": "image", "path": "a.png" }], 1, "com"]])
                    .to_string(),
            ),
        ]),
        true,
    );
    let found = find(&db, "端", "端");
    assert_eq!(found["terms"][0]["glossary"][0]["content"], json!(["edge"]));
    assert_eq!(
        found["terms"][0]["termTags"][0]["description"],
        "common word"
    );
}

#[test]
fn bad_input_is_refused_and_changes_nothing() {
    static SMALL: Limits = Limits {
        zip: 1 << 20,
        entries: 3,
        file: 10_000,
        total: 15_000,
    };
    let mut db = empty();
    add(&mut db, dictionary("Kept", &[("手", "て", "")]), false);
    let index = json!({ "title": "Kept", "format": 3 }).to_string();
    let row = json!([["手", "て", "", "", 0, ["x"], 1, ""]]).to_string();
    let padded = format!("{row}{}", " ".repeat(9_000));
    let cases = [
        // Small zip, large contents.
        zip_of(&[
            ("index.json", index.clone()),
            ("term_bank_1.json", " ".repeat(1_000_000)),
        ]),
        // Each file is within its limit, together they are not.
        zip_of(&[
            ("index.json", index.clone()),
            ("term_bank_1.json", padded.clone()),
            ("term_bank_2.json", padded),
        ]),
        zip_of(&[
            ("index.json", index.clone()),
            ("term_bank_1.json", row.clone()),
            ("a", String::new()),
            ("b", String::new()),
        ]),
        zip_of(&[
            ("index.json", index.clone()),
            ("term_bank_1.json", "[".repeat(5_000)),
        ]),
        zip_of(&[("index.json", index.clone())]),
        zip_of(&[("term_bank_1.json", row)]),
        zip_of(&[(
            "index.json",
            json!({ "title": "Kept", "format": 1 }).to_string(),
        )]),
        Cursor::new(b"not a zip".to_vec()),
    ];
    for (i, case) in cases.into_iter().enumerate() {
        assert!(
            import_from(&mut db, case, false, &SMALL).is_err(),
            "case {i}"
        );
    }
    assert_eq!(words(&find(&db, "手", "手")), ["手 1"]);

    let odd = json!([
        ["短い"],
        7,
        ["", "", "", "", 0, ["x"], 1, ""],
        ["ok", "", "", "", 0, ["x"], 1, ""]
    ]);
    let summary = import_from(
        &mut db,
        zip_of(&[
            (
                "index.json",
                json!({ "title": "Odd", "format": 3 }).to_string(),
            ),
            ("term_bank_1.json", odd.to_string()),
        ]),
        false,
        &LIMITS,
    )
    .unwrap();
    assert_eq!((summary.terms, summary.skipped), (1, 3));
}

/// Runs real lookup cases against real dictionaries kept outside this repository.
/// `HONDANA_TEST_DICTS` is a folder of zips, `HONDANA_TEST_CASES` a file of
/// `text <TAB> tapped <TAB> part of the wanted dictionary name`.
#[test]
#[ignore = "needs HONDANA_TEST_DICTS and HONDANA_TEST_CASES"]
fn cases_from_outside() {
    let dicts = std::env::var("HONDANA_TEST_DICTS").unwrap();
    let cases = std::env::var("HONDANA_TEST_CASES").unwrap();
    let mut db = empty();
    let mut zips: Vec<_> = std::fs::read_dir(dicts)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "zip"))
        .collect();
    zips.sort();
    for zip in zips {
        let file = std::fs::File::open(zip).unwrap();
        let summary = import_from(&mut db, file, false, &LIMITS).unwrap();
        println!("{summary:?}");
    }
    let mut failed = 0;
    for line in std::fs::read_to_string(cases).unwrap().lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [text, tapped, wanted] = fields[..] else {
            continue;
        };
        let found = find(&db, text, tapped);
        let first = &found["terms"][0];
        let ok = first["glossary"][0]["dictionaryName"]
            .as_str()
            .is_some_and(|name| name.contains(wanted));
        failed += usize::from(!ok);
        println!(
            "{} {tapped}: {} {} {}",
            if ok { "ok  " } else { "FAIL" },
            first["headword"],
            first["matchLen"],
            first["glossary"][0]["dictionaryName"],
        );
    }
    assert_eq!(failed, 0);
}
