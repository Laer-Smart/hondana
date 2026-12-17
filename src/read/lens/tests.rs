use super::wire::{Line, Rect, bytes, lines, request};
use super::{CHUNK, OVERLAP, merge, pieces, shape};

fn geometry(cx: f32, cy: f32, w: f32, h: f32, turn: f32) -> Vec<u8> {
    let mut out = Vec::new();
    for (tag, n) in [cx, cy, w, h, turn].into_iter().enumerate() {
        out.push(((tag as u8 + 1) << 3) | 5);
        out.extend_from_slice(&n.to_le_bytes());
    }
    bytes(1, &out)
}

#[test]
fn an_answer_is_read_and_a_broken_one_is_not_trusted() {
    let word = [
        bytes(2, "本".as_bytes()),
        bytes(4, &geometry(0.5, 0.5, 0.1, 0.1, 0.0)),
    ]
    .concat();
    // Turned a quarter: 0.4 long and 0.1 thick is an upright column.
    let quarter = std::f32::consts::FRAC_PI_2;
    let line = [
        bytes(1, &word),
        bytes(2, &geometry(0.5, 0.5, 0.4, 0.1, quarter)),
    ]
    .concat();
    let answer = bytes(2, &bytes(3, &bytes(1, &bytes(1, &bytes(2, &line)))));
    let found = lines(&answer, 1000.0, 1000.0).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].text, "本");
    assert!(found[0].vertical);
    assert!((found[0].rect.w - 100.0).abs() < 0.1 && (found[0].rect.h - 400.0).abs() < 0.1);
    assert_eq!(found[0].words.len(), 1);

    assert!(lines(&bytes(2, b""), 1.0, 1.0).unwrap().is_empty());
    assert!(lines(b"<html>", 1.0, 1.0).is_err());
    for end in 0..answer.len() {
        let _ = lines(&answer[..end], 1000.0, 1000.0);
    }
    assert!(
        request(b"png", 3, 4)
            .unwrap()
            .ends_with(&[0x1a, 4, 8, 3, 16, 4])
    );
}

fn column(text: &str, x: f64, w: f64) -> Line {
    let rect = Rect {
        x,
        y: 100.0,
        w,
        h: 300.0,
    };
    Line {
        text: text.into(),
        rect,
        vertical: true,
        words: vec![(text.into(), rect)],
    }
}

#[test]
fn columns_make_bubbles_without_their_furigana() {
    let found = vec![
        column("だね", 400.0, 40.0),
        column("懐かしい", 450.0, 40.0),
        column("なつ", 492.0, 15.0),
        column("遠くの話", 100.0, 40.0),
    ];
    let bubbles = merge::bubbles(found, 1_000_000.0);
    let mut texts: Vec<String> = bubbles
        .iter()
        .map(|b| {
            shape(b, 0.0, 1000.0, 1000.0)["text"]
                .as_str()
                .unwrap()
                .into()
        })
        .collect();
    texts.sort();
    assert_eq!(texts, ["懐かしい\nだね", "遠くの話"]);
}

#[test]
fn lens_is_off_unless_asked_for() {
    assert!(super::turns_on("ON"));
    assert!(!super::turns_on(""));
    assert!(!super::turns_on("off"));
}

#[test]
fn a_tall_page_is_cut_so_that_no_bubble_is_lost_or_read_twice() {
    for height in [1, 1420, CHUNK, CHUNK + 1, 5200, 30_000] {
        let found = pieces(height);
        for middle in (0..height).step_by(10) {
            // A bubble shorter than the overlap.
            let half = (OVERLAP / 2 - 1).min(middle).min(height - middle);
            let owners: Vec<_> = found
                .iter()
                .filter(|p| p.2.contains(&f64::from(middle)))
                .collect();
            assert_eq!(owners.len(), 1, "{height} {middle}");
            let (top, tall, _) = owners[0];
            assert!(
                middle - half >= *top && middle + half <= top + tall,
                "{height} {middle}"
            );
        }
    }
    assert_eq!(pieces(CHUNK).len(), 1);
}
