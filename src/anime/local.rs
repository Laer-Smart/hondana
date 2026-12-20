//! Series folders under `anime/` in the data folder, with subtitle files beside the episodes,
//! and where each episode was left.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, params};

const VIDEO: &[&str] = &["mp4", "m4v", "webm", "mov", "mkv", "avi", "ts", "ogv"];
const SUBTITLES: &[&str] = &["srt", "vtt", "ass", "ssa"];

pub(crate) fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
}

fn split(name: &str) -> (&str, String) {
    name.rsplit_once('.')
        .map_or((name, String::new()), |(stem, ext)| {
            (stem, ext.to_ascii_lowercase())
        })
}

/// The type a browser is told, or why it will not play the file.
pub(crate) fn kind(name: &str) -> Result<&'static str, String> {
    match split(name).1.as_str() {
        "mp4" | "m4v" | "mov" => Ok("video/mp4"),
        "webm" => Ok("video/webm"),
        "ogv" => Ok("video/ogg"),
        other => Err(format!(
            "A browser cannot play {} files, and hondana does not convert video. If the video \
             inside is H.264 with AAC sound, this makes an MP4 without re-encoding: \
             ffmpeg -i episode.{other} -c copy episode.mp4",
            other.to_ascii_uppercase()
        )),
    }
}

/// Text and numbers in turn, so that episode 2 comes before episode 10.
fn order_key(name: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut digits = String::new();
    let mut text = String::new();
    for c in name.chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            let number = digits.parse().unwrap_or(u64::MAX);
            out.push((std::mem::take(&mut text), number));
            digits.clear();
        }
        text.extend(c.to_lowercase());
    }
    out.push((text, 0));
    out
}

fn names(dir: &Path, keep: impl Fn(&Path, &str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name().into_string().ok()?;
            (is_name(&name) && keep(&e.path(), &name)).then_some(name)
        })
        .collect();
    out.sort_by_cached_key(|name| order_key(name));
    out
}

pub(crate) fn series(data: &Path) -> Vec<String> {
    names(&data.join("anime"), |path, _| path.is_dir())
}

fn folder(data: &Path, series: &str) -> Option<PathBuf> {
    let path = data.join("anime").join(series);
    (is_name(series) && path.is_dir()).then_some(path)
}

pub(crate) fn episodes(data: &Path, series: &str) -> Option<Vec<String>> {
    Some(names(&folder(data, series)?, |path, name| {
        VIDEO.contains(&split(name).1.as_str()) && path.is_file()
    }))
}

pub(crate) fn video(data: &Path, series: &str, episode: &str) -> Option<PathBuf> {
    let path = folder(data, series)?.join(episode);
    (is_name(episode) && VIDEO.contains(&split(episode).1.as_str()) && path.is_file())
        .then_some(path)
}

/// `episode.srt` and `episode.ja.srt` belong to `episode.mp4`. Japanese-looking names first.
pub(crate) fn subtitles(data: &Path, series: &str, episode: &str) -> Vec<String> {
    let Some(folder) = folder(data, series) else {
        return Vec::new();
    };
    let stem = split(episode).0;
    let mut found = names(&folder, |path, name| {
        let (rest, ext) = split(name);
        SUBTITLES.contains(&ext.as_str())
            && (rest == stem
                || rest
                    .strip_prefix(stem)
                    .is_some_and(|tag| tag.starts_with('.')))
            && path.is_file()
    });
    found.sort_by_key(|name| {
        let tag = split(name)
            .0
            .strip_prefix(stem)
            .unwrap_or("")
            .to_ascii_lowercase();
        !tag.split('.')
            .any(|t| ["ja", "jp", "jpn", "japanese"].contains(&t))
    });
    found
}

pub(crate) fn subtitle(data: &Path, series: &str, name: &str) -> Option<PathBuf> {
    is_name(name).then_some(folder(data, series)?.join(name))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Place {
    pub position: f64,
    pub watched: bool,
}

pub(super) fn database(data: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data)?;
    let db = Connection::open(data.join("anime.db"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS progress (series TEXT, episode TEXT, position REAL,
         watched INTEGER, PRIMARY KEY (series, episode))",
    )?;
    Ok(db)
}

/// Where the episodes of a series, named by its key, were left.
pub(crate) fn places(data: &Path, series: &str) -> Result<HashMap<String, Place>> {
    let db = database(data)?;
    let mut query =
        db.prepare("SELECT episode, position, watched FROM progress WHERE series = ?1")?;
    let found = query
        .query_map([series], |r| {
            let place = Place {
                position: r.get(1)?,
                watched: r.get(2)?,
            };
            Ok((r.get::<_, String>(0)?, place))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// An episode once watched stays watched.
pub(crate) fn save(data: &Path, series: &str, episode: &str, place: Place) -> Result<()> {
    database(data)?.execute(
        "INSERT INTO progress VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (series, episode) DO UPDATE SET position = ?3, watched = watched OR ?4",
        params![series, episode, place.position, place.watched],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episodes_in_order_and_their_subtitles() {
        let data = std::env::temp_dir().join(format!("hondana-anime-{}", std::process::id()));
        let folder = data.join("anime/つくりもの");
        std::fs::create_dir_all(&folder).unwrap();
        for name in [
            "ep 10.mp4",
            "ep 2.mkv",
            "ep 2.en.srt",
            "ep 2.ja.ass",
            "ep 20.srt",
            ".x.mp4",
        ] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        assert_eq!(
            episodes(&data, "つくりもの").unwrap(),
            ["ep 2.mkv", "ep 10.mp4"]
        );
        assert_eq!(
            subtitles(&data, "つくりもの", "ep 2.mkv"),
            ["ep 2.ja.ass", "ep 2.en.srt"]
        );
        assert!(video(&data, "..", "ep 10.mp4").is_none());
        assert!(video(&data, "つくりもの", "../x.mp4").is_none());
        assert!(video(&data, "つくりもの", "ep 20.srt").is_none());
        assert!(kind("a.MKV").is_err());
        std::fs::remove_dir_all(data).unwrap();
    }
}
