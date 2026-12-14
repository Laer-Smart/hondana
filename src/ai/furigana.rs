//! Lines a printed text up with its hiragana reading, so readings can sit above the kanji.
//!
//! Kana in the text must appear in the reading as they are; whatever is left over belongs to
//! the kanji runs between them. Both are first cut at spaces and punctuation, so two runs
//! with only a space between them are not confused.

use regex::Regex;

/// A piece of text and, over a kanji run, its reading.
pub type Chunk = (String, Option<String>);

pub fn is_kanji(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '々' | '〆' | 'ヶ')
}

/// Characters whose reading cannot be seen from the text itself.
fn wild(c: char) -> bool {
    is_kanji(c) || c.is_ascii_alphanumeric() || matches!(c, '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ')
}

pub fn is_kana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー')
}

fn hira(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

fn segments(s: &str) -> Vec<Vec<char>> {
    s.split(|c| !wild(c) && !is_kana(c))
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().collect())
        .collect()
}

fn runs(seg: &[char]) -> usize {
    (0..seg.len())
        .filter(|&i| wild(seg[i]) && (i == 0 || !wild(seg[i - 1])))
        .count()
}

/// A reading per kanji run of one segment, or `None` when the two do not line up.
fn align(seg: &[char], reading: &[char]) -> Option<Vec<String>> {
    let mut pattern = String::from("^");
    let mut in_run = false;
    for &c in seg {
        if wild(c) {
            if !in_run {
                pattern.push_str("(.+?)");
                in_run = true;
            }
            continue;
        }
        in_run = false;
        if c == 'ー' {
            pattern.push('.');
        } else {
            pattern.push_str(&regex::escape(&hira(c).to_string()));
        }
    }
    pattern.push('$');
    let reading: String = reading.iter().map(|&c| hira(c)).collect();
    let found = Regex::new(&pattern).ok()?.captures(&reading)?;
    Some(
        found
            .iter()
            .skip(1)
            .map(|m| m.map_or(String::new(), |m| m.as_str().to_owned()))
            .collect(),
    )
}

/// One entry per kanji run of the text, `None` where no reading could be placed.
fn readings(text: &str, reading: &str) -> Vec<Option<String>> {
    let (texts, reads) = (segments(text), segments(reading));
    let unknown = |n| vec![None; n];
    let place = |seg: &[char], read: &[char]| match align(seg, read) {
        Some(found) => found.into_iter().map(Some).collect(),
        None => unknown(runs(seg)),
    };
    if texts.len() == reads.len() {
        return texts
            .iter()
            .zip(&reads)
            .filter(|(t, _)| runs(t) > 0)
            .flat_map(|(t, r)| place(t, r))
            .collect();
    }
    // The pieces do not pair up. Lining up the whole text is only safe if joining them merges no runs.
    let total = texts.iter().map(|s| runs(s)).sum();
    let whole = texts.concat();
    if total > 0 && runs(&whole) == total {
        place(&whole, &reads.concat())
    } else {
        unknown(total)
    }
}

/// The text cut into chunks, with whitespace removed and a reading on each kanji run that has one.
pub fn chunks(text: &str, reading: &str) -> Vec<Chunk> {
    let mut readings = readings(text, reading).into_iter();
    let mut out: Vec<Chunk> = Vec::new();
    let mut previous = None;
    for c in text.chars() {
        let is_wild = wild(c);
        if !c.is_whitespace() {
            match out.last_mut() {
                Some(last) if previous == Some(is_wild) => last.0.push(c),
                _ => {
                    let read = if is_wild {
                        readings.next().flatten()
                    } else {
                        None
                    };
                    out.push((c.to_string(), read));
                }
            }
        }
        previous = (!c.is_whitespace()).then_some(is_wild);
    }
    out
}

/// The bracket form cards use: `思[おも]いをする`, with a space before a later kanji group.
pub fn brackets(text: &str, reading: &str) -> String {
    let mut out = String::new();
    for (base, read) in chunks(text, reading) {
        match read {
            Some(read) => {
                if !out.is_empty() {
                    out.push(' ');
                }
                out += &format!("{base}[{read}]");
            }
            None => out += &base,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_go_over_the_kanji() {
        assert_eq!(brackets("思い出す", "おもいだす"), "思[おも]い 出[だ]す");
        assert_eq!(brackets("お金", "おかね"), "お 金[かね]");
        assert_eq!(
            brackets("猫が 寝ている。", "ねこが ねている。"),
            "猫[ねこ]が 寝[ね]ている。"
        );
        assert_eq!(brackets("ねこ", "ねこ"), "ねこ");
        assert_eq!(chunks("本", ""), vec![("本".to_owned(), None)]);
    }
}
