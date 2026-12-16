//! Works out which dictionary forms a piece of Japanese text could be an inflection of.
//!
//! A rule replaces an ending and records what kind of word the result must be, so that a
//! candidate only matches a dictionary entry of that kind.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub const V1: u8 = 1;
pub const V5: u8 = 2;
pub const VS: u8 = 4;
pub const VK: u8 = 8;
pub const ADJ: u8 = 16;
/// A て form that an auxiliary was taken off. No dictionary entry has this kind.
const TE: u8 = 32;

const MAX_STEPS: u8 = 10;
const MAX_FORMS: usize = 400;

pub struct Form {
    pub word: String,
    /// The kinds of word this has to be. 0 means the text as written.
    pub kinds: u8,
    pub steps: u8,
}

/// The kinds named in a term's `rules` column.
pub fn kinds(rules: &str) -> u8 {
    rules.split_whitespace().fold(0, |all, rule| {
        all | match rule {
            r if r.starts_with("v1") => V1,
            r if r.starts_with("v5") => V5,
            r if r.starts_with("vs") => VS,
            "vk" => VK,
            "adj-i" => ADJ,
            _ => 0,
        }
    })
}

struct Rule {
    from: String,
    to: String,
    /// The kinds of word the inflected form can itself be. 0: only the end of the text.
    takes: u8,
    gives: u8,
}

/// The stems of one verb ending. Endings are attached to these.
struct Verb {
    base: &'static str,
    kind: u8,
    /// Before ない.
    a: &'static str,
    /// Before ます.
    i: &'static str,
    /// Before た.
    ta: &'static str,
    /// The て form.
    te: &'static str,
    /// Before ば.
    e: &'static str,
    /// Volitional.
    o: &'static str,
}

macro_rules! verb {
    ($base:literal, $kind:ident, $a:literal, $i:literal, $ta:literal, $te:literal, $e:literal, $o:literal) => {
        Verb {
            base: $base,
            kind: $kind,
            a: $a,
            i: $i,
            ta: $ta,
            te: $te,
            e: $e,
            o: $o,
        }
    };
}

const VERBS: &[Verb] = &[
    verb!("る", V1, "", "", "た", "て", "れ", "よう"),
    verb!("う", V5, "わ", "い", "った", "って", "え", "おう"),
    verb!("く", V5, "か", "き", "いた", "いて", "け", "こう"),
    verb!("ぐ", V5, "が", "ぎ", "いだ", "いで", "げ", "ごう"),
    verb!("す", V5, "さ", "し", "した", "して", "せ", "そう"),
    verb!("つ", V5, "た", "ち", "った", "って", "て", "とう"),
    verb!("ぬ", V5, "な", "に", "んだ", "んで", "ね", "のう"),
    verb!("ぶ", V5, "ば", "び", "んだ", "んで", "べ", "ぼう"),
    verb!("む", V5, "ま", "み", "んだ", "んで", "め", "もう"),
    verb!("る", V5, "ら", "り", "った", "って", "れ", "ろう"),
    verb!(
        "行く",
        V5,
        "行か",
        "行き",
        "行った",
        "行って",
        "行け",
        "行こう"
    ),
    verb!(
        "いく",
        V5,
        "いか",
        "いき",
        "いった",
        "いって",
        "いけ",
        "いこう"
    ),
    verb!("する", VS, "し", "し", "した", "して", "すれ", "しよう"),
    verb!("くる", VK, "こ", "き", "きた", "きて", "くれ", "こよう"),
    verb!("来る", VK, "来", "来", "来た", "来て", "来れ", "来よう"),
];

/// Endings after the ない stem, with the kind of word they make.
const AFTER_A: &[(&str, u8)] = &[
    ("ない", ADJ),
    ("ず", 0),
    ("ずに", 0),
    ("ないで", TE),
    ("ぬ", 0),
    ("ん", 0),
    ("なきゃ", 0),
    ("なくちゃ", 0),
    ("ねえ", 0),
    ("ねー", 0),
];

/// Endings after the ます stem.
const AFTER_I: &[(&str, u8)] = &[
    ("ます", 0),
    ("ました", 0),
    ("まして", 0),
    ("ません", 0),
    ("ませんでした", 0),
    ("ましょう", 0),
    ("たい", ADJ),
    ("たがる", V5),
    ("ながら", 0),
    ("なさい", 0),
    ("な", 0),
    ("そう", 0),
    ("すぎる", V1),
    ("過ぎる", V1),
    ("やすい", ADJ),
    ("にくい", ADJ),
    ("づらい", ADJ),
    ("方", 0),
    ("かた", 0),
    ("はじめる", V1),
    ("始める", V1),
    ("続ける", V1),
    ("出す", V5),
    ("終わる", V5),
    ("やがる", V5),
];

/// Auxiliaries that follow the て form (or で).
const AFTER_TE: &[(&str, u8)] = &[
    ("いる", V1),
    ("る", V1),
    ("おる", V5),
    ("ある", V5),
    ("おく", V5),
    ("しまう", V5),
    ("いく", V5),
    ("く", V5),
    ("くる", VK),
    ("みる", V1),
    ("あげる", V1),
    ("くれる", V1),
    ("もらう", V5),
    ("やる", V5),
    ("ほしい", ADJ),
    ("ください", 0),
    ("くれ", 0),
    ("も", 0),
    ("は", 0),
    ("から", 0),
];

/// Endings on the stem of an い adjective.
const ADJECTIVE: &[(&str, u8)] = &[
    ("く", 0),
    ("くて", 0),
    ("くない", ADJ),
    ("くありません", 0),
    ("かった", 0),
    ("かったら", 0),
    ("かったり", 0),
    ("ければ", 0),
    ("きゃ", 0),
    ("くちゃ", 0),
    ("かろう", 0),
    ("さ", 0),
    ("そう", 0),
    ("すぎる", V1),
    ("過ぎる", V1),
];

fn build() -> Vec<Rule> {
    let mut rules = Vec::new();
    let mut add = |from: String, to: &str, takes: u8, gives: u8| {
        rules.push(Rule {
            from,
            to: to.to_owned(),
            takes,
            gives,
        });
    };

    for v in VERBS {
        let (base, kind) = (v.base, v.kind);
        let join = |stem: &str, ending: &str| format!("{stem}{ending}");
        for &(ending, takes) in AFTER_A {
            add(join(v.a, ending), base, takes, kind);
        }
        for &(ending, takes) in AFTER_I {
            add(join(v.i, ending), base, takes, kind);
        }
        for (ending, takes) in [("", 0), ("ら", 0), ("り", 0)] {
            add(join(v.ta, ending), base, takes, kind);
        }
        add(v.te.to_owned(), base, TE, kind);
        add(join(v.e, "ば"), base, 0, kind);

        // ちゃう and じゃう are てしまう, とく and どく are ておく.
        let voiced = v.te.ends_with('で');
        let stem = &v.te[..v.te.len() - "て".len()];
        let (chau, cha, toku) = if voiced {
            ("じゃう", "じゃ", "どく")
        } else {
            ("ちゃう", "ちゃ", "とく")
        };
        add(join(stem, chau), base, V5, kind);
        add(join(stem, cha), base, 0, kind);
        add(join(stem, toku), base, V5, kind);
        // ちまう is てしまう too, and とる is ておる.
        let (chimau, toru) = if voiced {
            ("じまう", "どる")
        } else {
            ("ちまう", "とる")
        };
        add(join(stem, chimau), base, V5, kind);
        add(join(stem, toru), base, V5, kind);
        // 分かんない is 分からない.
        if kind == V5 && v.a == "ら" {
            add("んない".to_owned(), base, ADJ, kind);
        }

        match kind {
            V5 => {
                add(v.o.to_owned(), base, 0, kind);
                add(v.e.to_owned(), base, 0, kind); // imperative
                add(v.i.to_owned(), base, 0, kind); // the stem on its own
                add(join(v.e, "る"), base, V1, kind); // potential
                add(join(v.a, "れる"), base, V1, kind); // passive
                add(join(v.a, "せる"), base, V1, kind); // causative
                add(join(v.a, "す"), base, V5, kind);
            }
            V1 => {
                add(v.o.to_owned(), base, 0, kind);
                for imperative in ["ろ", "よ"] {
                    add(imperative.to_owned(), base, 0, kind);
                }
                for ending in ["られる", "れる", "させる"] {
                    add(ending.to_owned(), base, V1, kind);
                }
                add("さす".to_owned(), base, V5, kind);
            }
            VS => {
                add(v.o.to_owned(), base, 0, kind);
                for imperative in ["しろ", "せよ"] {
                    add(imperative.to_owned(), base, 0, kind);
                }
                for ending in ["される", "させる", "できる"] {
                    add(ending.to_owned(), base, V1, kind);
                }
            }
            _ => {
                add(v.o.to_owned(), base, 0, kind);
                add(join(v.a, "い"), base, 0, kind);
                add(join(v.a, "られる"), base, V1, kind);
                add(join(v.a, "させる"), base, V1, kind);
            }
        }
    }

    // The stem of a る verb on its own: it ends in an い or え row kana.
    for kana in "いきぎしじちぢにひびぴみりえけげせぜてでねへべぺめれ".chars()
    {
        add(kana.to_string(), &format!("{kana}る"), 0, V1);
    }

    for &(ending, takes) in AFTER_TE {
        for te in ["て", "で"] {
            add(format!("{te}{ending}"), te, takes, TE);
        }
    }
    for &(ending, takes) in ADJECTIVE {
        add(ending.to_owned(), "い", takes, ADJ);
    }

    // Nouns that take する are listed without it.
    add("する".to_owned(), "", VS, VS);
    rules
}

/// The rules by the last character of the ending they replace, so that only a few are tried.
static RULES: LazyLock<HashMap<char, Vec<Rule>>> = LazyLock::new(|| {
    let mut by_last: HashMap<char, Vec<Rule>> = HashMap::new();
    for rule in build() {
        if let Some(last) = rule.from.chars().next_back() {
            by_last.entry(last).or_default().push(rule);
        }
    }
    by_last
});

/// The text itself, then every dictionary form it could come from.
pub fn deinflect(text: &str) -> Vec<Form> {
    let mut forms = vec![Form {
        word: text.to_owned(),
        kinds: 0,
        steps: 0,
    }];
    let mut seen = HashSet::new();
    let mut next = 0;
    while next < forms.len() && forms.len() < MAX_FORMS {
        let (word, kinds, steps) = (
            forms[next].word.clone(),
            forms[next].kinds,
            forms[next].steps,
        );
        next += 1;
        if steps >= MAX_STEPS {
            continue;
        }
        let rules = word.chars().next_back().and_then(|c| RULES.get(&c));
        for rule in rules.into_iter().flatten() {
            if kinds != 0 && kinds & rule.takes == 0 {
                continue;
            }
            let Some(stem) = word.strip_suffix(rule.from.as_str()) else {
                continue;
            };
            let base = format!("{stem}{}", rule.to);
            if !base.is_empty() && seen.insert((base.clone(), rule.gives)) {
                forms.push(Form {
                    word: base,
                    kinds: rule.gives,
                    steps: steps + 1,
                });
            }
        }
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comes_from(text: &str, base: &str, kind: u8) -> bool {
        deinflect(text)
            .iter()
            .any(|f| f.word == base && f.kinds & kind != 0)
    }

    #[test]
    fn verbs_and_adjectives() {
        for (text, base, kind) in [
            ("食べた", "食べる", V1),
            ("食べ", "食べる", V1),
            ("食べさせられたくなかった", "食べる", V1),
            ("見ている", "見る", V1),
            ("見てた", "見る", V1),
            ("行きました", "行く", V5),
            ("行った", "行く", V5),
            ("行っちゃった", "行く", V5),
            ("書いて", "書く", V5),
            ("泳いだ", "泳ぐ", V5),
            ("読んでる", "読む", V5),
            ("読んじゃう", "読む", V5),
            ("死なないで", "死ぬ", V5),
            ("遊べば", "遊ぶ", V5),
            ("待とう", "待つ", V5),
            ("買わされた", "買う", V5),
            ("話せる", "話す", V5),
            ("帰れ", "帰る", V5),
            ("勝たせてもらいます", "勝つ", V5),
            ("認めてしまった", "認める", V1),
            ("分からん", "分かる", V5),
            ("やっといて", "やる", V5),
            ("してやっても", "する", VS),
            ("勉強しなかった", "勉強", VS),
            ("できなかった", "できる", V1),
            ("来なかった", "来る", VK),
            ("こられる", "くる", VK),
            ("高くなかった", "高い", ADJ),
            ("よければ", "よい", ADJ),
            ("やりたくて", "やる", V5),
            ("食べないで", "食べる", V1),
            ("行かないでください", "行く", V5),
            ("食べていました", "食べる", V1),
            ("高くありません", "高い", ADJ),
            ("勉強させられていた", "勉強", VS),
            ("来ちゃった", "来る", VK),
            ("やらなきゃ", "やる", V5),
            ("やってみた", "やる", V5),
            ("食べちまった", "食べる", V1),
            ("しやがった", "する", VS),
            ("分かんない", "分かる", V5),
            ("見とる", "見る", V1),
        ] {
            assert!(comes_from(text, base, kind), "{text} from {base}");
        }
    }

    #[test]
    fn kinds_keep_wrong_forms_out() {
        // 高かった is an adjective, so it is not a form of a る verb.
        assert!(!comes_from("高かった", "高る", V1));
        // ます ends a sentence: nothing further can have been added to it.
        assert!(!comes_from("行きますた", "行く", V5));
    }

    #[test]
    fn names_from_rules_column() {
        assert_eq!(kinds("v5k vt"), V5);
        assert_eq!(kinds("vs-i"), VS);
        assert_eq!(kinds("n"), 0);
    }

    #[test]
    fn long_input_stays_bounded() {
        assert!(deinflect(&"させられ".repeat(20)).len() <= MAX_FORMS * 2);
    }
}
