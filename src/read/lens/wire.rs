//! The few protobuf messages Lens takes and gives, written out by hand.

use anyhow::{Result, bail};

const MAX_LINES: usize = 600;

/// Pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub struct Line {
    pub text: String,
    pub rect: Rect,
    pub vertical: bool,
    pub words: Vec<(String, Rect)>,
}

fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn number(tag: u64, n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    varint(&mut out, tag << 3);
    varint(&mut out, n);
    out
}

pub(super) fn bytes(tag: u64, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    varint(&mut out, tag << 3 | 2);
    varint(&mut out, body.len() as u64);
    out.extend_from_slice(body);
    out
}

/// `LensOverlayServerRequest` for one PNG.
pub fn request(png: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut id = [0; 8];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut id)
        .map_err(|_| anyhow::anyhow!("no random numbers"))?;
    let request_id = [
        number(1, u64::from_be_bytes(id)),
        number(2, 1),
        number(3, 1),
    ]
    .concat();
    let locale = [
        bytes(1, b"ja"),
        bytes(2, b"US"),
        bytes(3, b"America/New_York"),
    ]
    .concat();
    // Platform: web. Surface: Chromium.
    let client = [number(1, 3), number(2, 4), bytes(4, &locale)].concat();
    let context = [bytes(3, &request_id), bytes(4, &client)].concat();
    let size = [number(1, width.into()), number(2, height.into())].concat();
    let image = [bytes(1, &bytes(1, png)), bytes(3, &size)].concat();
    Ok(bytes(1, &[bytes(1, &context), bytes(3, &image)].concat()))
}

enum Field<'a> {
    Bytes(&'a [u8]),
    Float(f32),
    Other,
}

fn read_varint(from: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = from.split_first()?;
        *from = rest;
        n |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(n);
        }
    }
    None
}

/// The fields of one message, up to the first that makes no sense.
fn fields(mut from: &[u8]) -> impl Iterator<Item = (u64, Field<'_>)> {
    std::iter::from_fn(move || {
        let key = read_varint(&mut from)?;
        let mut take = |n: usize| {
            let (head, rest) = from.split_at_checked(n)?;
            from = rest;
            Some(head)
        };
        let field = match key & 7 {
            0 => {
                read_varint(&mut from)?;
                Field::Other
            }
            1 => {
                take(8)?;
                Field::Other
            }
            2 => {
                let n = usize::try_from(read_varint(&mut from)?).ok()?;
                let (head, rest) = from.split_at_checked(n)?;
                from = rest;
                Field::Bytes(head)
            }
            5 => Field::Float(f32::from_le_bytes(take(4)?.try_into().ok()?)),
            _ => return None,
        };
        Some((key >> 3, field))
    })
}

fn children(from: &[u8], tag: u64) -> impl Iterator<Item = &[u8]> {
    fields(from).filter_map(move |f| match f {
        (t, Field::Bytes(body)) if t == tag => Some(body),
        _ => None,
    })
}

fn child(from: &[u8], tag: u64) -> Option<&[u8]> {
    children(from, tag).next()
}

fn text(from: &[u8], tag: u64) -> String {
    child(from, tag).map_or_else(String::new, |b| {
        String::from_utf8_lossy(b)
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_control())
            .collect()
    })
}

/// The upright box around a `Geometry`, and its rotation. Lens gives a centre, a size and a
/// turn, as fractions of the picture.
fn geometry(from: Option<&[u8]>, width: f64, height: f64) -> Option<(Rect, f64)> {
    let mut v = [0.0_f64; 5];
    for (tag, field) in fields(child(from?, 1)?) {
        if let (1..=5, Field::Float(n)) = (tag, field) {
            v[tag as usize - 1] = f64::from(n);
        }
    }
    if v.iter().any(|n| !n.is_finite()) {
        return None;
    }
    let [cx, cy, w, h, turn] = v;
    let (sin, cos) = turn.sin_cos();
    let (w, h) = (w.abs() * width, h.abs() * height);
    let across = w * cos.abs() + h * sin.abs();
    let down = w * sin.abs() + h * cos.abs();
    let rect = Rect {
        x: cx * width - across / 2.0,
        y: cy * height - down / 2.0,
        w: across,
        h: down,
    };
    Some((rect, turn))
}

/// Every line of a `LensOverlayServerResponse`, in pixels of a `width` by `height` picture.
pub fn lines(answer: &[u8], width: f64, height: f64) -> Result<Vec<Line>> {
    // objects_response. An answer without it is an error page or a changed format.
    let Some(objects) = child(answer, 2) else {
        bail!("Google Lens gave no result");
    };
    // text.text_layout.paragraphs[].lines[]. A page without text has none of these.
    let found = children(objects, 3)
        .flat_map(|t| children(t, 1))
        .flat_map(|layout| children(layout, 1))
        .flat_map(|paragraph| children(paragraph, 2));
    let mut lines = Vec::new();
    for line in found {
        let Some((rect, turn)) = geometry(child(line, 2), width, height) else {
            continue;
        };
        let mut all = String::new();
        let mut words = Vec::new();
        for word in children(line, 1) {
            let (plain, separator) = (text(word, 2), text(word, 3));
            all.push_str(&plain);
            all.push_str(&separator);
            if let Some((rect, _)) = geometry(child(word, 4), width, height) {
                words.push((plain + &separator, rect));
            }
        }
        if all.is_empty() {
            continue;
        }
        // A line turned a quarter is upright text; an unturned one is judged by its shape.
        let vertical = if turn.abs() > 0.1 {
            (turn.abs() - std::f64::consts::FRAC_PI_2).abs() < 0.5
        } else {
            rect.w <= rect.h
        };
        lines.push(Line {
            text: all,
            rect,
            vertical,
            words,
        });
        if lines.len() == MAX_LINES {
            break;
        }
    }
    Ok(lines)
}
