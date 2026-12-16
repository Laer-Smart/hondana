//! SRT, WebVTT and ASS subtitles, read into timed lines of plain text. The files are untrusted:
//! markup is dropped, never interpreted, and size and number of lines are capped.

use serde::Serialize;

pub(crate) const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_LINES: usize = 20_000;
const MAX_TEXT: usize = 500;

#[derive(Serialize, Debug, PartialEq)]
pub(crate) struct Line {
    /// Seconds from the start of the video.
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// UTF-8, or UTF-16 with a byte order mark. `None` for other encodings, such as Shift_JIS.
fn decode(bytes: &[u8]) -> Option<String> {
    let wide = |pair: fn([u8; 2]) -> u16| {
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|&c| pair(c));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => std::str::from_utf8(bytes)
            .ok()
            .map(|s| s.trim_start_matches('\u{feff}').to_owned()),
    }
}

/// `1:02:03,456`, `02:03.456` and ASS's `1:02:03.45`.
fn time(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    let mut parts = 0;
    for part in text.trim().replace(',', ".").split(':') {
        let n: f64 = part
            .parse()
            .ok()
            .filter(|n: &f64| n.is_finite() && *n >= 0.0)?;
        seconds = seconds * 60.0 + n;
        parts += 1;
    }
    (2..=3).contains(&parts).then_some(seconds)
}

/// Drops `<i>` and `{\an8}` style markup, and resolves the few escapes subtitles use.
fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut inside = None;
    for c in text
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .chars()
    {
        match (inside, c) {
            (None, '<') => inside = Some('>'),
            (None, '{') => inside = Some('}'),
            (Some(close), c) if c == close => inside = None,
            (Some(_), _) => {}
            (None, c) if c == '\n' || !c.is_control() => out.push(c),
            (None, _) => {}
        }
    }
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&lrm;", "")
        .replace("&rlm;", "")
        .replace("&amp;", "&");
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n").chars().take(MAX_TEXT).collect()
}

fn push(out: &mut Vec<Line>, start: f64, end: f64, text: &str) {
    let text = clean(text);
    if end > start && !text.is_empty() && out.len() < MAX_LINES {
        out.push(Line { start, end, text });
    }
}

/// SRT and WebVTT: blocks separated by blank lines, each with a `start --> end` line.
fn blocks(file: &str, out: &mut Vec<Line>) {
    let mut lines = file.lines();
    while let Some(line) = lines.next() {
        let Some((from, rest)) = line.split_once("-->") else {
            continue;
        };
        let to = rest.split_whitespace().next().unwrap_or("");
        let text: Vec<&str> = lines
            .by_ref()
            .take_while(|l| !l.trim().is_empty())
            .collect();
        if let (Some(start), Some(end)) = (time(from), time(to)) {
            push(out, start, end, &text.join("\n"));
        }
    }
}

/// ASS and SSA: `Dialogue:` lines of the events section, whose `Format:` line names the fields.
fn ass(file: &str, out: &mut Vec<Line>) {
    let (mut start, mut end, mut fields) = (1, 2, 10);
    let mut events = false;
    for line in file.lines() {
        if line.starts_with('[') {
            events = line.trim().eq_ignore_ascii_case("[events]");
        }
        if !events {
            continue;
        }
        if let Some(format) = line.strip_prefix("Format:") {
            let names: Vec<&str> = format.split(',').map(str::trim).collect();
            let at = |name| names.iter().position(|n| *n == name);
            (start, end) = (at("Start").unwrap_or(1), at("End").unwrap_or(2));
            fields = names.len().max(1);
        } else if let Some(event) = line.strip_prefix("Dialogue:") {
            let parts: Vec<&str> = event.splitn(fields, ',').collect();
            if parts.len() < fields {
                continue;
            }
            let text = parts[fields - 1];
            // Vector drawings, not words.
            if text.contains("\\p1") || text.contains("\\p2") || text.contains("\\p4") {
                continue;
            }
            let at = |n: usize| parts.get(n).and_then(|t| time(t));
            if let (Some(from), Some(to)) = (at(start), at(end)) {
                push(out, from, to, text);
            }
        }
    }
}

/// The lines in the order they are said. `None` when the text cannot be decoded.
pub(crate) fn parse(bytes: &[u8]) -> Option<Vec<Line>> {
    let file = decode(bytes)?;
    let mut out = Vec::new();
    if file
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("[events]"))
    {
        ass(&file, &mut out);
    } else {
        blocks(&file, &mut out);
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    // ASS often prints a line twice, once for its outline.
    out.dedup();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, end: f64, text: &str) -> Line {
        Line {
            start,
            end,
            text: text.into(),
        }
    }

    #[test]
    fn srt_and_vtt() {
        let srt = "\u{feff}1\r\n00:00:02,500 --> 00:00:04,000\r\n<i>ねこだ</i>\r\n\r\n\
                   2\r\n00:00:01,000 --> 00:00:02,000\r\n{\\an8}いぬ\r\nです\r\n";
        assert_eq!(
            parse(srt.as_bytes()).unwrap(),
            [line(1.0, 2.0, "いぬ\nです"), line(2.5, 4.0, "ねこだ")]
        );
        let vtt = "WEBVTT\n\nNOTE x\n\n00:01.000 --> 00:02.000 line:0\n<v A>a &amp;lt; b</v>\n";
        assert_eq!(parse(vtt.as_bytes()).unwrap(), [line(1.0, 2.0, "a &lt; b")]);
    }

    #[test]
    fn ass_events() {
        let ass = "[Script Info]\nTitle: x\n[Events]\n\
                   Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                   Dialogue: 0,0:00:01.50,0:00:03.00,D,,0,0,0,,{\\i1}そうだ, ね\\Nうん\n\
                   Dialogue: 0,0:00:04.00,0:00:05.00,D,,0,0,0,,{\\p1}m 0 0 l 1 1{\\p0}\n\
                   Comment: 0,0:00:06.00,0:00:07.00,D,,0,0,0,,no\n";
        assert_eq!(
            parse(ass.as_bytes()).unwrap(),
            [line(1.5, 3.0, "そうだ, ね\nうん")]
        );
    }

    #[test]
    fn encodings_and_nonsense() {
        let wide: Vec<u8> = "\u{feff}00:01.0 --> 00:02.0\nあ\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse(&wide).unwrap(), [line(1.0, 2.0, "あ")]);
        assert_eq!(parse(&[0x82, 0xa0]), None);
        assert_eq!(parse(b"-1:00 --> nan\nx\n").unwrap(), []);
    }
}
