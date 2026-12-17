//! Manga kept as folders and CBZ files, and how far each chapter has been read.
//!
//! `manga/<series>/<chapter>` where a chapter is a CBZ (or ZIP) file or a folder of pictures.
//! A series can also be a single CBZ, or a folder of pictures with no chapters. Either of those
//! has one chapter, whose name is empty.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use zip::ZipArchive;

use super::{Chapter, Entry, Error, Manga, Result, manga_dir};

const MAX_PAGE: u64 = 40 * 1024 * 1024;

/// Whether this can be the name of one file or folder, and nothing that leads elsewhere.
/// Names starting with a dot are left alone.
pub(super) fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0'])
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map_or_else(String::new, |(_, e)| e.to_ascii_lowercase())
}

fn is_archive(name: &str) -> bool {
    matches!(extension(name).as_str(), "cbz" | "zip")
}

fn is_picture(name: &str) -> bool {
    matches!(
        extension(name).as_str(),
        "avif" | "webp" | "png" | "jpg" | "jpeg" | "gif"
    )
}

fn is_cover(name: &str) -> bool {
    is_picture(name)
        && name
            .rsplit_once('.')
            .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case("cover"))
}

fn title(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if is_archive(name) => stem.to_owned(),
        _ => name.to_owned(),
    }
}

fn digit(c: char) -> Option<u32> {
    match c {
        '０'..='９' => Some(u32::from(c) - u32::from('０')),
        _ => c.to_digit(10),
    }
}

/// The order a person expects: `2` before `10`, with ASCII or full-width digits.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut digits = Vec::new();
        while let Some(d) = chars.peek().copied().and_then(digit) {
            chars.next();
            if d != 0 || !digits.is_empty() {
                digits.push(d);
            }
        }
        (digits.len(), digits)
    };
    loop {
        let (Some(&c), Some(&d)) = (x.peek(), y.peek()) else {
            return x.peek().is_some().cmp(&y.peek().is_some()).then(a.cmp(b));
        };
        let order = if digit(c).is_some() && digit(d).is_some() {
            number(&mut x).cmp(&number(&mut y))
        } else {
            x.next();
            y.next();
            c.cmp(&d)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// The names in a folder with whether each is a folder itself, in natural order.
fn list(dir: &Path) -> Vec<(String, bool)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<(String, bool)> = entries
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().is_dir())))
        .filter(|(name, _)| is_name(name))
        .collect();
    names.sort_by(|a, b| natural(&a.0, &b.0));
    names
}

fn loose_pages(dir: &Path) -> Vec<String> {
    list(dir)
        .into_iter()
        .filter(|(name, is_dir)| !is_dir && is_picture(name) && !is_cover(name))
        .map(|(name, _)| name)
        .collect()
}

fn series_path(data: &Path, series: &str) -> Result<PathBuf> {
    if !is_name(series) {
        return Err(Error::not_found());
    }
    let path = manga_dir(data).join(series);
    if path.is_dir() || (is_archive(series) && path.is_file()) {
        Ok(path)
    } else {
        Err(Error::not_found())
    }
}

fn chapter_names(path: &Path) -> Vec<String> {
    if path.is_file() {
        return vec![String::new()];
    }
    let chapters: Vec<String> = list(path)
        .into_iter()
        .filter(|(name, is_dir)| {
            if *is_dir {
                !loose_pages(&path.join(name)).is_empty()
            } else {
                is_archive(name)
            }
        })
        .map(|(name, _)| name)
        .collect();
    if chapters.is_empty() && !loose_pages(path).is_empty() {
        return vec![String::new()];
    }
    chapters
}

/// The folder or archive holding a chapter's pages. Only names that are really listed pass.
fn chapter_path(data: &Path, series: &str, chapter: &str) -> Result<PathBuf> {
    let path = series_path(data, series)?;
    if !chapter_names(&path).iter().any(|c| c == chapter) {
        return Err(Error::not_found());
    }
    Ok(if chapter.is_empty() {
        path
    } else {
        path.join(chapter)
    })
}

fn archive(path: &Path) -> Result<(ZipArchive<File>, Vec<String>)> {
    let file = File::open(path).map_err(Error::internal)?;
    let zip = ZipArchive::new(file).map_err(Error::internal)?;
    let mut pages: Vec<String> = zip
        .file_names()
        .filter_map(std::result::Result::ok)
        .filter(|name| {
            is_picture(name)
                && !name
                    .split('/')
                    .any(|part| part.starts_with('.') || part == "__MACOSX")
        })
        .map(std::borrow::Cow::into_owned)
        .collect();
    pages.sort_by(|a, b| natural(a, b));
    Ok((zip, pages))
}

fn read_limited(from: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(MAX_PAGE + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::internal)?;
    if bytes.len() as u64 > MAX_PAGE {
        return Err(Error::internal("page larger than 40 MB"));
    }
    Ok(bytes)
}

fn count(path: &Path) -> Result<usize> {
    Ok(if path.is_dir() {
        loose_pages(path).len()
    } else {
        archive(path)?.1.len()
    })
}

fn read_page(path: &Path, page: usize) -> Result<Vec<u8>> {
    if path.is_dir() {
        let name = loose_pages(path)
            .into_iter()
            .nth(page)
            .ok_or_else(Error::not_found)?;
        return read_limited(File::open(path.join(name)).map_err(Error::internal)?);
    }
    let (mut zip, pages) = archive(path)?;
    let name = pages.get(page).ok_or_else(Error::not_found)?;
    read_limited(zip.by_name(name).map_err(Error::internal)?)
}

pub(super) fn page_count(data: &Path, series: &str, chapter: &str) -> Result<usize> {
    count(&chapter_path(data, series, chapter)?)
}

pub(super) fn page(data: &Path, series: &str, chapter: &str, page: usize) -> Result<Vec<u8>> {
    read_page(&chapter_path(data, series, chapter)?, page)
}

/// `<volume>.<extension>` next to a chapter's folder or archive, if it is there, and the
/// page's name inside the volume.
pub(super) fn beside(
    data: &Path,
    series: &str,
    chapter: &str,
    page: usize,
    extension: &str,
) -> Option<(PathBuf, String)> {
    let path = chapter_path(data, series, chapter).ok()?;
    let name = path.file_name()?.to_str()?;
    // `Vol. 1` is a folder's whole name; `Vol. 1.cbz` loses the `.cbz`.
    let stem = if path.is_file() {
        title(name)
    } else {
        name.to_owned()
    };
    let file = path.with_file_name(format!("{stem}.{extension}"));
    if !file.is_file() {
        return None;
    }
    let pages = if path.is_dir() {
        loose_pages(&path)
    } else {
        archive(&path).ok()?.1
    };
    Some((file, pages.into_iter().nth(page)?))
}

/// `cover.*` in the series folder, or else the first page.
pub(super) fn cover(data: &Path, series: &str) -> Result<Vec<u8>> {
    let path = series_path(data, series)?;
    let own = list(&path)
        .into_iter()
        .find(|(name, is_dir)| !is_dir && is_cover(name));
    if let Some((name, _)) = own {
        return read_limited(File::open(path.join(name)).map_err(Error::internal)?);
    }
    let first = chapter_names(&path)
        .into_iter()
        .next()
        .ok_or_else(Error::not_found)?;
    page(data, series, &first, 0)
}

fn database(data: &Path) -> Result<Connection> {
    let db = Connection::open(data.join("library.sqlite")).map_err(Error::internal)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS progress (
            series TEXT NOT NULL,
            chapter TEXT NOT NULL,
            page INTEGER NOT NULL,
            read INTEGER NOT NULL,
            PRIMARY KEY (series, chapter)
        )",
    )
    .map_err(Error::internal)?;
    Ok(db)
}

/// Page and read mark of every chapter of a series that has been opened.
fn progress(db: &Connection, series: &str) -> Result<HashMap<String, (usize, bool)>> {
    let mut query = db
        .prepare("SELECT chapter, page, read FROM progress WHERE series = ?1")
        .map_err(Error::internal)?;
    query
        .query_map([series], |row| {
            Ok((row.get(0)?, (row.get::<_, u32>(1)? as usize, row.get(2)?)))
        })
        .and_then(Iterator::collect)
        .map_err(Error::internal)
}

/// Keeps the place in a chapter. A chapter once read stays read.
pub(super) fn save(data: &Path, series: &str, chapter: &str, page: u32, read: bool) -> Result<()> {
    chapter_path(data, series, chapter)?;
    database(data)?
        .execute(
            "INSERT INTO progress (series, chapter, page, read) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (series, chapter) DO UPDATE SET page = ?3, read = read OR ?4",
            params![series, chapter, page, read],
        )
        .map_err(Error::internal)?;
    Ok(())
}

pub(super) fn manga(data: &Path, series: &str) -> Result<Manga> {
    let path = series_path(data, series)?;
    let at = progress(&database(data)?, series)?;
    let chapters = chapter_names(&path)
        .into_iter()
        .map(|id| {
            let (page, read) = at.get(&id).copied().unwrap_or_default();
            Chapter {
                name: if id.is_empty() {
                    title(series)
                } else {
                    title(&id)
                },
                id,
                read,
                page,
            }
        })
        .collect();
    Ok(Manga {
        title: title(series),
        author: None,
        description: None,
        in_library: true,
        chapters,
    })
}

pub(super) fn library(data: &Path) -> Result<Vec<Entry>> {
    let root = manga_dir(data);
    std::fs::create_dir_all(&root).map_err(Error::internal)?;
    let db = database(data)?;
    let mut entries = Vec::new();
    for (name, is_dir) in list(&root) {
        if !is_dir && !is_archive(&name) {
            continue;
        }
        let chapters = chapter_names(&root.join(&name));
        if chapters.is_empty() {
            continue;
        }
        let at = progress(&db, &name)?;
        let unread = chapters
            .iter()
            .filter(|c| !at.get(*c).is_some_and(|p| p.1))
            .count();
        entries.push(Entry {
            key: format!("l:{name}"),
            title: title(&name),
            unread: i64::try_from(unread).ok(),
            in_library: true,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    const PNG: &[u8] = b"\x89PNG made up";

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hondana-library-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("manga")).unwrap();
        dir
    }

    fn cbz(path: &Path, names: &[&str]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for name in names {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(format!("\u{89}{name}").as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["c10", "c2", "c1", "第１０話", "第２話", "c02b"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["c1", "c2", "c02b", "c10", "第２話", "第１０話"]);
    }

    #[test]
    fn folders_and_archives() {
        let data = folder("local");
        let series = data.join("manga/Made Up");
        std::fs::create_dir_all(series.join("Chapter 2")).unwrap();
        std::fs::write(series.join("Chapter 2/1.png"), PNG).unwrap();
        cbz(
            &series.join("Chapter 10.cbz"),
            &["p/10.png", "p/2.png", "__MACOSX/p/2.png", "notes.txt"],
        );
        cbz(&data.join("manga/One Shot.cbz"), &["1.png"]);

        let keys: Vec<String> = library(&data)
            .ok()
            .unwrap()
            .into_iter()
            .map(|e| e.key)
            .collect();
        assert_eq!(keys, ["l:Made Up", "l:One Shot.cbz"]);
        let names: Vec<String> = manga(&data, "Made Up")
            .ok()
            .unwrap()
            .chapters
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["Chapter 2", "Chapter 10"]);
        assert_eq!(page_count(&data, "Made Up", "Chapter 10.cbz").ok(), Some(2));
        let first = page(&data, "Made Up", "Chapter 10.cbz", 0).ok().unwrap();
        assert!(first.ends_with(b"p/2.png"));
        assert_eq!(
            page(&data, "Made Up", "Chapter 2", 0).ok().as_deref(),
            Some(PNG)
        );
        assert_eq!(page_count(&data, "One Shot.cbz", "").ok(), Some(1));
        assert!(cover(&data, "Made Up").is_ok());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn nothing_outside_the_manga_folder() {
        let data = folder("traversal");
        std::fs::write(data.join("secret.png"), PNG).unwrap();
        std::fs::create_dir_all(data.join("manga/a")).unwrap();
        std::fs::write(data.join("manga/a/1.png"), PNG).unwrap();
        for series in ["..", ".", "", "../manga/a", "/etc", "a/.."] {
            assert!(page(&data, series, "", 0).is_err(), "{series}");
        }
        for chapter in ["..", "../..", "1.png", "/etc"] {
            assert!(page(&data, "a", chapter, 0).is_err(), "{chapter}");
        }
        assert!(page(&data, "a", "", 1).is_err());
        assert!(save(&data, "a", "nope", 0, false).is_err());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn read_stays_read() {
        let data = folder("progress");
        std::fs::create_dir_all(data.join("manga/a")).unwrap();
        std::fs::write(data.join("manga/a/1.png"), PNG).unwrap();
        assert!(save(&data, "a", "", 3, true).is_ok());
        assert!(save(&data, "a", "", 1, false).is_ok());
        let chapter = manga(&data, "a").ok().unwrap().chapters.remove(0);
        assert_eq!((chapter.page, chapter.read), (1, true));
        assert_eq!(library(&data).ok().unwrap()[0].unread, Some(0));
        std::fs::remove_dir_all(data).unwrap();
    }
}
