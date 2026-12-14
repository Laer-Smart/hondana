//! Japanese speech from a VOICEVOX engine, saved in the media folder.

use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::Value;

use super::agent::Settings;
use super::furigana::is_kana;

/// Katakana as it is pronounced, so a dictionary reading can be compared with the engine's.
fn sounds(s: &str) -> String {
    const O: &str = "オコソトノホモヨョロゴゾドボポヲ";
    const E: &str = "エケセテネヘメレゲゼデベペ";
    const VOWELS: [(char, &str); 5] = [
        ('ア', "アァカサタナハマヤャラワガザダバパ"),
        ('イ', "イィキシチニヒミリギジヂビピ"),
        ('ウ', "ウゥクスツヌフムユュルグズヅブプヴ"),
        ('エ', "エェケセテネヘメレゲゼデベペ"),
        ('オ', "オォコソトノホモヨョロゴゾドボポヲ"),
    ];
    let mut out = String::new();
    for c in katakana(s).chars().filter(|&c| is_kana(c)) {
        let previous = out.chars().last();
        let after = |set: &str| previous.is_some_and(|p| set.contains(p));
        out.push(match c {
            'ー' => VOWELS
                .iter()
                .find(|(_, row)| after(row))
                .map_or(c, |(v, _)| *v),
            'ウ' if after(O) => 'オ',
            'イ' if after(E) => 'エ',
            'ヲ' => 'オ',
            'ヂ' => 'ジ',
            'ヅ' => 'ズ',
            c => c,
        });
    }
    out
}

fn katakana(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ぁ'..='ゖ' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// The name of a media file saying `text`. `reading` (kana) is for single words.
///
/// The engine gets the written word, which keeps its pitch accent. When it would read the
/// word differently from the given reading, it is given the reading instead.
pub fn clip(settings: &Settings, media: &Path, text: &str, reading: &str) -> Result<String> {
    let Some(engine) = &settings.voicevox else {
        bail!("no speech engine");
    };
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        bail!("nothing to say");
    }
    let speaker = settings.speaker.to_string();
    let name = format!(
        "speech-{}.wav",
        super::pages::hash(format!("{speaker}|{text}|{reading}").as_bytes())
    );
    if media.join(&name).exists() {
        return Ok(name);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into();
    let query = |text: &str| -> Result<Value> {
        Ok(agent
            .post(format!("{engine}/audio_query"))
            .query("text", text)
            .query("speaker", &speaker)
            .send_empty()?
            .body_mut()
            .read_json()?)
    };
    let mut wanted = query(&text)?;
    if !reading.is_empty() {
        let said: String = wanted["accent_phrases"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|a| a["moras"].as_array().into_iter().flatten())
            .filter_map(|m| m["text"].as_str())
            .collect();
        if sounds(&said) != sounds(reading) {
            wanted = query(&katakana(reading))?;
        }
    }
    let wav = agent
        .post(format!("{engine}/synthesis"))
        .query("speaker", &speaker)
        .send_json(&wanted)?
        .body_mut()
        .with_config()
        .limit(20 * 1024 * 1024)
        .read_to_vec()?;
    if !wav.starts_with(b"RIFF") {
        bail!("the speech engine did not send a sound");
    }
    super::pages::write(&media.join(&name), &wav)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_vowels_compare_equal() {
        assert_eq!(sounds("とうきょう"), sounds("トーキョー"));
        assert_eq!(sounds("せんせい"), sounds("センセー"));
        assert_ne!(sounds("いま"), sounds("こん"));
    }
}
