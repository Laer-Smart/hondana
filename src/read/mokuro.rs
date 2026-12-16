//! Text already recognised by Mokuro (<https://github.com/kha-white/mokuro>), from the
//! `.mokuro` file beside a local volume. Nothing leaves the machine.
//!
//! The file is untrusted: it is turned into the shape `ocr::parse` checks.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use super::ocr;
use crate::library;

const MAX_FILE: u64 = 32 * 1024 * 1024;

/// The page from the volume's Mokuro file, if it has one that covers it.
pub fn page(data: &Path, m: &str, c: &str, p: usize) -> Option<ocr::Page> {
    let (file, picture) = library::beside(data, m, c, p, "mokuro")?;
    let mut text = Vec::new();
    File::open(file)
        .ok()?
        .take(MAX_FILE)
        .read_to_end(&mut text)
        .ok()?;
    let volume: Value = serde_json::from_slice(&text)
        .inspect_err(|e| eprintln!("mokuro: {e}"))
        .ok()?;
    read(&volume, &picture)
}

/// The entry for a picture: by its path, or else by a file name only one page has.
fn entry<'a>(volume: &'a Value, picture: &str) -> Option<&'a Value> {
    let pages = volume.get("pages")?.as_array()?;
    let path = |p: &'a Value| p.get("img_path")?.as_str();
    let name = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_owned();
    pages.iter().find(|p| path(p) == Some(picture)).or_else(|| {
        let wanted = name(picture);
        let mut same = pages
            .iter()
            .filter(|p| path(p).is_some_and(|p| name(p) == wanted));
        same.next().filter(|_| same.next().is_none())
    })
}

fn read(volume: &Value, picture: &str) -> Option<ocr::Page> {
    let page = entry(volume, picture)?;
    let size = |key| page.get(key)?.as_f64().filter(|&n| n >= 1.0);
    let (width, height) = (size("img_width")?, size("img_height")?);
    let rect = |left: f64, top: f64, right: f64, bottom: f64| {
        json!({ "x": left / width, "y": top / height,
                "width": (right - left) / width, "height": (bottom - top) / height })
    };
    let blocks: Vec<Value> = page
        .get("blocks")?
        .as_array()?
        .iter()
        .filter_map(|block| {
            let corners = block.get("box")?.as_array()?;
            let at = |i: usize| corners.get(i)?.as_f64();
            let lines: Vec<&str> = block
                .get("lines")?
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            // Four corners per line.
            let boxes: Vec<Value> = block
                .get("lines_coords")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|quad| {
                    let points = quad.as_array()?;
                    let edge = |i: usize, pick: fn(f64, f64) -> f64| {
                        points
                            .iter()
                            .filter_map(|p| p.get(i)?.as_f64())
                            .reduce(pick)
                    };
                    Some(rect(
                        edge(0, f64::min)?,
                        edge(1, f64::min)?,
                        edge(0, f64::max)?,
                        edge(1, f64::max)?,
                    ))
                })
                .collect();
            // Words find their place by line, so a box must belong to each line or to none.
            let boxes = if boxes.len() == lines.len() {
                boxes
            } else {
                Vec::new()
            };
            let vertical = block.get("vertical").and_then(Value::as_bool) == Some(true);
            Some(json!({
                "text": lines.join("\n"),
                "tightBoundingBox": rect(at(0)?, at(1)?, at(2)?, at(3)?),
                "forcedOrientation": if vertical { "vertical" } else { "horizontal" },
                "lineGeometries": boxes,
            }))
        })
        .collect();
    ocr::parse(&Value::Array(blocks), width / height).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_is_read_from_beside_it() {
        let data = std::env::temp_dir().join(format!("hondana-mokuro-{}", std::process::id()));
        let volume = data.join("manga/Made Up/Vol. 1");
        std::fs::create_dir_all(&volume).unwrap();
        std::fs::write(volume.join("001.png"), "made up").unwrap();
        std::fs::write(volume.join("002.png"), "made up").unwrap();
        let pages = json!({ "version": "0.2.1", "pages": [{
            "img_width": 1000, "img_height": 2000, "img_path": "001.png",
            "blocks": [{ "box": [100, 200, 300, 600], "vertical": true, "font_size": 40,
                "lines_coords": [[[250, 200], [300, 200], [300, 600], [250, 600]],
                                 [[100, 200], [150, 200], [150, 400], [100, 400]]],
                "lines": ["懐かしい", "本"] }]
        }] });
        std::fs::write(data.join("manga/Made Up/Vol. 1.mokuro"), pages.to_string()).unwrap();

        let found = page(&data, "l:Made Up", "Vol. 1", 0).unwrap();
        assert_eq!(found.aspect, 0.5);
        let block = &found.blocks[0];
        assert_eq!(block.text, "懐かしい\n本");
        assert!(block.vertical);
        for (got, want) in block.rect.iter().zip([0.1, 0.1, 0.2, 0.2]) {
            assert!((got - want).abs() < 1e-9);
        }
        assert_eq!(block.lines.len(), 2);
        // A page the file does not cover, and a manga that is not local.
        assert!(page(&data, "l:Made Up", "Vol. 1", 1).is_none());
        assert!(page(&data, "s:1", "1", 0).is_none());
        std::fs::remove_dir_all(data).unwrap();
    }
}
