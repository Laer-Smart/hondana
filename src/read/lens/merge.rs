//! Lens reads a page line by line. This drops noise and furigana and joins the lines that
//! belong to one speech bubble. Adapted from Manatan (MIT, see `NOTICE`).

use super::wire::{Line, Rect};
use crate::ai::furigana::{is_kana, is_kanji};

pub struct Bubble {
    /// In reading order.
    pub lines: Vec<Line>,
    pub rect: Rect,
    pub vertical: bool,
}

fn japanese(text: &str) -> bool {
    text.chars().any(|c| is_kana(c) || is_kanji(c))
}

fn overlap(a: (f64, f64), b: (f64, f64)) -> f64 {
    a.1.min(b.1) - a.0.max(b.0)
}

fn across(r: &Rect) -> (f64, f64) {
    (r.x, r.x + r.w)
}

fn down(r: &Rect) -> (f64, f64) {
    (r.y, r.y + r.h)
}

fn noise(line: &Line, page: f64) -> bool {
    let mut chars = line.text.chars();
    let (first, second) = (chars.next(), chars.next());
    let area = line.rect.w * line.rect.h;
    let lone_mark = second.is_none()
        && first.is_some_and(|c| {
            c.is_ascii_punctuation() || c.is_ascii_digit() || "—ノヘく".contains(c)
        });
    lone_mark
        || (area < page * 0.0005 && !japanese(&line.text))
        || (area > page * 0.30 && line.text.chars().count() < 6)
}

/// Small kana close beside or above a line with kanji.
fn furigana(small: &Line, main: &Line) -> bool {
    let thickness = |r: &Rect| r.w.min(r.h);
    let (s, m) = (&small.rect, &main.rect);
    let size = thickness(m);
    if !main.text.chars().any(is_kanji)
        || small.text.chars().any(is_kanji)
        || small.text.chars().any(|c| matches!(c, 'ァ'..='ヺ'))
        || thickness(s) > size * 0.8
    {
        return false;
    }
    let near = |gap: f64| gap > -size * 0.5 && gap < size * 0.5;
    (near(s.x - (m.x + m.w)) && overlap(down(s), down(m)) > 0.0)
        || (near(m.y - (s.y + s.h)) && overlap(across(s), across(m)) > 0.0)
}

fn belong_together(a: &Line, b: &Line) -> bool {
    if a.vertical != b.vertical {
        return false;
    }
    // Along the direction of writing, and from line to line.
    let spans = |l: &Line| {
        if l.vertical {
            (down(&l.rect), across(&l.rect))
        } else {
            (across(&l.rect), down(&l.rect))
        }
    };
    let ((a_main, a_cross), (b_main, b_cross)) = (spans(a), spans(b));
    let size = |s: (f64, f64)| s.1 - s.0;
    let (small, large) = (
        size(a_cross).min(size(b_cross)),
        size(a_cross).max(size(b_cross)),
    );
    let ratio = large / small;
    let shared = overlap(a_main, b_main);
    if ratio > 3.0 || shared < -small * 0.5 {
        return false;
    }
    let gap = -overlap(a_cross, b_cross);
    if gap < small * 0.2 {
        return true;
    }
    let (longest, shortest) = (
        size(a_main).max(size(b_main)),
        size(a_main).min(size(b_main)),
    );
    let part = shared.max(0.0) / longest;
    let mut allowed = match (ratio < 1.25, part) {
        (true, p) if p > 0.8 => 2.0,
        (true, p) if p > 0.4 => 0.9,
        (true, _) => 1.3,
        (false, p) if p > 0.5 => 0.8,
        (false, _) => 0.0,
    };
    // A tall column beside a short one is often a note of its own.
    if longest / shortest > 2.5 {
        allowed = f64::min(allowed, 0.8);
    }
    gap <= small * allowed && !(gap > small * 1.2 && ratio > 1.15)
}

fn group(of: &mut [usize], mut i: usize) -> usize {
    while of[i] != i {
        of[i] = of[of[i]];
        i = of[i];
    }
    i
}

fn around(lines: &[Line]) -> Rect {
    let edge = |f: fn(&Rect) -> f64, pick: fn(f64, f64) -> f64| {
        lines.iter().map(|l| f(&l.rect)).reduce(pick).unwrap_or(0.0)
    };
    let (x, y) = (edge(|r| r.x, f64::min), edge(|r| r.y, f64::min));
    Rect {
        x,
        y,
        w: edge(|r| r.x + r.w, f64::max) - x,
        h: edge(|r| r.y + r.h, f64::max) - y,
    }
}

/// `page` is the area of the picture the lines were found in.
pub fn bubbles(mut lines: Vec<Line>, page: f64) -> Vec<Bubble> {
    lines.retain(|l| !noise(l, page));
    let small: Vec<bool> = lines
        .iter()
        .map(|s| lines.iter().any(|m| furigana(s, m)))
        .collect();
    let mut small = small.into_iter();
    lines.retain(|_| !small.next().unwrap_or(false));

    let mut of: Vec<usize> = (0..lines.len()).collect();
    for i in 0..lines.len() {
        for j in i + 1..lines.len() {
            if belong_together(&lines[i], &lines[j]) {
                let (a, b) = (group(&mut of, i), group(&mut of, j));
                of[a] = b;
            }
        }
    }
    let mut grouped: std::collections::BTreeMap<usize, Vec<Line>> = Default::default();
    for (i, line) in lines.into_iter().enumerate() {
        grouped.entry(group(&mut of, i)).or_default().push(line);
    }
    grouped
        .into_values()
        .map(|mut lines| {
            let vertical = lines[0].vertical;
            lines.sort_by(|a, b| {
                let (a, b) = (&a.rect, &b.rect);
                if vertical {
                    (b.x + b.w)
                        .total_cmp(&(a.x + a.w))
                        .then(a.y.total_cmp(&b.y))
                } else {
                    a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x))
                }
            });
            Bubble {
                rect: around(&lines),
                vertical,
                lines,
            }
        })
        .collect()
}
