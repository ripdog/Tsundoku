//! Rule-based deinflection: 食べられなかった → 食べられない → 食べられる → 食べる.
//!
//! Each rule rewrites a suffix and records what kind of word the result is,
//! so chains only continue where the grammar allows (you can negate a
//! potential form, but you cannot make a past tense potential). Candidates are
//! only shown when the dictionary has an entry with a matching part of speech.

use std::collections::HashSet;
use std::sync::LazyLock;

/// The word as typed: any rule may apply, but rules marked `TERM` only here.
pub(crate) const TERM: u16 = 1 << 0;
pub(crate) const V1: u16 = 1 << 1;
pub(crate) const V5: u16 = 1 << 2;
pub(crate) const VK: u16 = 1 << 3;
/// する itself.
pub(crate) const VS: u16 = 1 << 4;
/// Nouns that take する (勉強, 運動…).
pub(crate) const VSN: u16 = 1 << 5;
pub(crate) const ADJ_I: u16 = 1 << 6;
/// A te-form, which auxiliaries like いる and しまう attach to.
pub(crate) const TE: u16 = 1 << 7;
const ALL: u16 = u16::MAX;

/// Map a JMdict part-of-speech code to the word types above.
pub(crate) fn pos_type(code: &str) -> u16 {
    match code {
        "v1" | "v1-s" => V1,
        "vk" => VK,
        "vs-i" | "vs-s" => VS,
        "vs" => VSN,
        "adj-i" | "adj-ix" => ADJ_I,
        _ if code.starts_with("v5") => V5,
        _ => 0,
    }
}

struct Rule {
    from: String,
    to: String,
    /// The current word must be one of these types.
    ins: u16,
    /// The rewritten word is this type.
    out: u16,
    reason: &'static str,
}

#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub word: String,
    pub types: u16,
    /// Outermost first: 食べなかった gives ["past", "negative"].
    pub reasons: Vec<&'static str>,
}

const MAX_DEPTH: usize = 6;

pub(crate) fn deinflect(word: &str) -> Vec<Candidate> {
    let mut queue = vec![Candidate {
        word: word.to_string(),
        types: ALL,
        reasons: Vec::new(),
    }];
    let mut seen: HashSet<(String, u16)> = HashSet::new();
    let mut i = 0;
    while i < queue.len() {
        let cur = queue[i].clone();
        i += 1;
        if cur.reasons.len() >= MAX_DEPTH {
            continue;
        }
        for r in RULES.iter() {
            if cur.types & r.ins == 0 {
                continue;
            }
            let Some(stem) = cur.word.strip_suffix(r.from.as_str()) else {
                continue;
            };
            let next = format!("{stem}{}", r.to);
            if next.is_empty() || !seen.insert((next.clone(), r.out)) {
                continue;
            }
            let mut reasons = cur.reasons.clone();
            if !r.reason.is_empty() {
                reasons.push(r.reason);
            }
            queue.push(Candidate {
                word: next,
                types: r.out,
                reasons,
            });
        }
    }
    queue.remove(0);
    queue
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(build);

fn build() -> Vec<Rule> {
    let mut v = Vec::new();
    let mut r = |from: &str, to: &str, ins: u16, out: u16, reason: &'static str| {
        v.push(Rule {
            from: from.into(),
            to: to.into(),
            ins,
            out,
            reason,
        })
    };

    // Endings shared by every verb class, given the class's stems.
    // (a: negative stem, i: masu stem)
    struct Verb<'a> {
        base: &'a str,
        a: &'a str,
        i: &'a str,
        te: &'a str,
        ta: &'a str,
        out: u16,
    }
    let verb = |r: &mut dyn FnMut(&str, &str, u16, u16, &'static str), x: Verb| {
        let Verb {
            base,
            a,
            i,
            te,
            ta,
            out,
        } = x;
        let s = |stem: &str, suf: &str| format!("{stem}{suf}");
        r(&s(a, "ない"), base, ADJ_I, out, "negative");
        r(&s(a, "ず"), base, TERM, out, "negative");
        r(&s(a, "ずに"), base, TERM, out, "without");
        r(&s(i, "ます"), base, TERM, out, "polite");
        r(&s(i, "ました"), base, TERM, out, "polite past");
        r(&s(i, "ません"), base, TERM, out, "polite negative");
        r(
            &s(i, "ませんでした"),
            base,
            TERM,
            out,
            "polite past negative",
        );
        r(&s(i, "ましょう"), base, TERM, out, "polite volitional");
        r(&s(i, "まして"), base, TERM, out, "polite te-form");
        r(&s(i, "たい"), base, ADJ_I, out, "want to");
        r(&s(i, "ながら"), base, TERM, out, "while");
        r(&s(i, "なさい"), base, TERM, out, "command");
        r(&s(i, "すぎる"), base, V1, out, "too much");
        r(&s(i, "やすい"), base, ADJ_I, out, "easy to");
        r(&s(i, "にくい"), base, ADJ_I, out, "hard to");
        r(te, base, TE, out, "te-form");
        r(ta, base, TERM, out, "past");
        r(&s(ta, "ら"), base, TERM, out, "conditional");
        r(&s(ta, "り"), base, TERM, out, "-tari");
    };

    // Godan: one row per dictionary-form ending.
    #[rustfmt::skip]
    let godan = [
        ("う", "わ", "い", "え", "お", "って", "った"),
        ("く", "か", "き", "け", "こ", "いて", "いた"),
        ("ぐ", "が", "ぎ", "げ", "ご", "いで", "いだ"),
        ("す", "さ", "し", "せ", "そ", "して", "した"),
        ("つ", "た", "ち", "て", "と", "って", "った"),
        ("ぬ", "な", "に", "ね", "の", "んで", "んだ"),
        ("ぶ", "ば", "び", "べ", "ぼ", "んで", "んだ"),
        ("む", "ま", "み", "め", "も", "んで", "んだ"),
        ("る", "ら", "り", "れ", "ろ", "って", "った"),
    ];
    for (u, a, i, e, o, te, ta) in godan {
        verb(
            &mut r,
            Verb {
                base: u,
                a,
                i,
                te,
                ta,
                out: V5,
            },
        );
        r(&format!("{e}る"), u, V1, V5, "potential");
        r(&format!("{a}れる"), u, V1, V5, "passive");
        r(&format!("{a}せる"), u, V1, V5, "causative");
        r(&format!("{a}される"), u, V1, V5, "causative passive");
        r(&format!("{a}せられる"), u, V1, V5, "causative passive");
        r(&format!("{o}う"), u, TERM, V5, "volitional");
        r(e, u, TERM, V5, "imperative");
        r(&format!("{e}ば"), u, TERM, V5, "conditional");
    }
    // 行く is irregular in the te/ta forms.
    for stem in ["行", "い", "逝"] {
        r(
            &format!("{stem}って"),
            &format!("{stem}く"),
            TE,
            V5,
            "te-form",
        );
        r(
            &format!("{stem}った"),
            &format!("{stem}く"),
            TERM,
            V5,
            "past",
        );
        r(
            &format!("{stem}ったら"),
            &format!("{stem}く"),
            TERM,
            V5,
            "conditional",
        );
    }

    // Ichidan.
    verb(
        &mut r,
        Verb {
            base: "る",
            a: "",
            i: "",
            te: "て",
            ta: "た",
            out: V1,
        },
    );
    r("られる", "る", V1, V1, "potential / passive");
    r("れる", "る", V1, V1, "potential");
    r("させる", "る", V1, V1, "causative");
    r("させられる", "る", V1, V1, "causative passive");
    r("よう", "る", TERM, V1, "volitional");
    r("ろ", "る", TERM, V1, "imperative");
    r("よ", "る", TERM, V1, "imperative");
    r("れば", "る", TERM, V1, "conditional");

    // Kuru, in kana and with 来.
    for (k, ko, ki, ku) in [("くる", "こ", "き", "く"), ("来る", "来", "来", "来")] {
        verb(
            &mut r,
            Verb {
                base: k,
                a: ko,
                i: ki,
                te: &format!("{ki}て"),
                ta: &format!("{ki}た"),
                out: VK,
            },
        );
        r(&format!("{ko}られる"), k, V1, VK, "potential / passive");
        r(&format!("{ko}させる"), k, V1, VK, "causative");
        r(&format!("{ko}よう"), k, TERM, VK, "volitional");
        r(&format!("{ko}い"), k, TERM, VK, "imperative");
        r(&format!("{ku}れば"), k, TERM, VK, "conditional");
    }

    // Suru, and nouns that take it.
    verb(
        &mut r,
        Verb {
            base: "する",
            a: "し",
            i: "し",
            te: "して",
            ta: "した",
            out: VS,
        },
    );
    r("せず", "する", TERM, VS, "negative");
    r("せずに", "する", TERM, VS, "without");
    r("される", "する", V1, VS, "passive");
    r("させる", "する", V1, VS, "causative");
    r("させられる", "する", V1, VS, "causative passive");
    r("できる", "する", V1, VS, "potential");
    r("しよう", "する", TERM, VS, "volitional");
    r("しろ", "する", TERM, VS, "imperative");
    r("せよ", "する", TERM, VS, "imperative");
    r("すれば", "する", TERM, VS, "conditional");
    r("する", "", VS, VSN, "");

    // Auxiliaries after the te-form.
    for te in ["て", "で"] {
        r(&format!("{te}いる"), te, V1, TE, "-te iru");
        r(&format!("{te}る"), te, V1, TE, "-te iru");
        r(&format!("{te}しまう"), te, V5, TE, "-te shimau");
        r(&format!("{te}おく"), te, V5, TE, "-te oku");
        r(&format!("{te}ある"), te, V5, TE, "-te aru");
        r(&format!("{te}くれる"), te, V1, TE, "-te kureru");
        r(&format!("{te}もらう"), te, V5, TE, "-te morau");
        r(&format!("{te}ください"), te, TERM, TE, "please");
    }
    r("ちゃう", "て", V5, TE, "-te shimau");
    r("じゃう", "で", V5, TE, "-te shimau");
    r("とく", "て", V5, TE, "-te oku");
    r("どく", "で", V5, TE, "-te oku");

    // I-adjectives.
    r("くない", "い", ADJ_I, ADJ_I, "negative");
    r("かった", "い", TERM, ADJ_I, "past");
    r("かったら", "い", TERM, ADJ_I, "conditional");
    r("くて", "い", TERM, ADJ_I, "te-form");
    r("ければ", "い", TERM, ADJ_I, "conditional");
    r("く", "い", TERM, ADJ_I, "adverb");
    r("くなる", "い", V5, ADJ_I, "become");
    r("さ", "い", TERM, ADJ_I, "noun");
    r("そう", "い", TERM, ADJ_I, "seems");
    r("すぎる", "い", V1, ADJ_I, "too");

    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(input: &str, base: &str, ty: u16) -> Option<Vec<&'static str>> {
        deinflect(input)
            .into_iter()
            .find(|c| c.word == base && c.types & ty != 0)
            .map(|c| c.reasons)
    }

    #[test]
    fn ichidan() {
        assert_eq!(
            finds("食べなかった", "食べる", V1),
            Some(vec!["past", "negative"])
        );
        assert!(finds("食べられない", "食べる", V1).is_some());
        assert!(finds("食べている", "食べる", V1).is_some());
        assert!(finds("食べてた", "食べる", V1).is_some());
        assert!(finds("たべたくない", "たべる", V1).is_some());
    }

    #[test]
    fn godan() {
        assert!(finds("読んだ", "読む", V5).is_some());
        assert!(finds("書かれた", "書く", V5).is_some());
        assert!(finds("話せます", "話す", V5).is_some());
        assert!(finds("行った", "行く", V5).is_some());
        assert!(finds("買っちゃった", "買う", V5).is_some());
    }

    #[test]
    fn irregular_and_adjectives() {
        assert!(finds("勉強しました", "勉強", VSN).is_some());
        assert!(finds("来なかった", "来る", VK).is_some());
        assert!(finds("きた", "くる", VK).is_some());
        assert!(finds("高くなかった", "高い", ADJ_I).is_some());
    }

    #[test]
    fn grammar_limits_chains() {
        // A past tense cannot be made potential, so no further deinflection.
        assert!(finds("食べたれる", "食べる", V1).is_none());
    }
}
