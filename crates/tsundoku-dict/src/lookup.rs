//! Finding the word at a place in a text, and putting entries in a form to show.

use crate::japanese::{self, deinflect, jmdict};
use crate::store::{Dictionary, Entry, Example, Form};
use crate::{DictError, Language};
use serde::Serialize;
use std::collections::HashMap;

/// The longest word looked for, in characters.
const MAX_WORD: usize = 20;
/// The most entries in a result.
const MAX_FOUND: usize = 12;

/// The words found at a place in a text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Lookup {
    /// Where the word starts, in UTF-16 units: at or just before the place asked about.
    pub start: usize,
    /// How long the best match is, in UTF-16 units.
    pub length: usize,
    /// The entries, best first: the longest match, then the most likely.
    pub found: Vec<Found>,
}

/// An entry matching some or all of the word.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// The word as it is in the dictionary.
    pub headword: String,
    /// The same, in pieces, with how to read those that don't say.
    pub ruby: Vec<Ruby>,
    /// The spelling it can also have, for a word shown by its reading.
    pub also: Option<String>,
    /// Among the common words of the language.
    pub common: bool,
    /// Among this many of the most frequent words, where counted.
    pub rank: Option<u32>,
    /// How the text inflects it: "negative · past".
    pub inflection: Option<String>,
    /// Its meanings.
    pub meanings: Vec<Meaning>,
}

/// A piece of a word.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ruby {
    /// The piece.
    pub text: String,
    /// How it is read, unless the text says so itself.
    pub reading: Option<String>,
}

/// One meaning of an entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Meaning {
    /// Parts of speech; empty if the same as the meaning before.
    pub parts_of_speech: Vec<String>,
    /// Notes on usage, field and dialect.
    pub notes: Vec<String>,
    /// What it means, in English.
    pub glosses: Vec<String>,
    /// A sentence using it.
    pub example: Option<Example>,
}

/// How an entry matched; the best one is kept.
struct Match {
    chars: usize,
    /// Read the same, but seldom or never written so; probably not what is meant,
    /// even if it is longer than the others.
    doubtful: bool,
    score: f64,
    /// The normalised form that matched.
    key: String,
    inflection: Option<String>,
}

impl Dictionary {
    /// Finds the word at `offset` (in UTF-16 units, as Qt and Android count) in `text`.
    /// Returns None if there is no word of this dictionary's language there.
    pub fn lookup(&self, text: &str, offset: usize) -> Result<Option<Lookup>, DictError> {
        let chars: Vec<char> = text.chars().collect();
        let mut units = 0;
        let Some(mut first) = chars.iter().position(|c| {
            units += c.len_utf16();
            units > offset
        }) else {
            return Ok(None);
        };
        let is_ours = |c: char| Language::of(c) == Some(self.language);
        // No word starts with the small ょ of きょう; the one before is meant.
        while first > 0 && japanese::continues_syllable(chars[first]) && is_ours(chars[first - 1]) {
            first -= 1;
        }
        let word: Vec<char> = chars[first..]
            .iter()
            .copied()
            .take(MAX_WORD)
            .take_while(|c| is_ours(*c))
            .collect();

        let mut matches: HashMap<i64, Match> = HashMap::new();
        let mut entries: HashMap<i64, Entry> = HashMap::new();
        for length in (1..=word.len()).rev() {
            let surface: String = word[..length].iter().collect();
            self.find(&surface, length, &mut matches, &mut entries)?;
            // Shorter matches are only of interest until there are plenty.
            if matches.len() >= MAX_FOUND {
                break;
            }
        }
        let mut matches: Vec<(i64, Match)> = matches.into_iter().collect();
        matches.sort_by(|(a_id, a), (b_id, b)| {
            (a.doubtful.cmp(&b.doubtful))
                .then(b.chars.cmp(&a.chars))
                .then(b.score.total_cmp(&a.score))
                .then(a_id.cmp(b_id))
        });
        let Some((_, best)) = matches.first() else {
            return Ok(None);
        };
        let length = best.chars;
        let utf16 = |chars: &[char]| chars.iter().map(|c| c.len_utf16()).sum();
        Ok(Some(Lookup {
            start: utf16(&chars[..first]),
            length: utf16(&word[..length]),
            found: matches
                .into_iter()
                .take(MAX_FOUND)
                .filter_map(|(id, found)| Some(show(entries.remove(&id)?, found)))
                .collect(),
        }))
    }

    /// Adds the entries `surface` can be a form of.
    fn find(
        &self,
        surface: &str,
        chars: usize,
        matches: &mut HashMap<i64, Match>,
        entries: &mut HashMap<i64, Entry>,
    ) -> Result<(), DictError> {
        let key = japanese::fold_kana(surface);
        let in_kana = surface.chars().all(japanese::is_kana);
        let in_hiragana = in_kana && surface == key;
        let mut add = |id: i64, key: &str, priority: f64, steps: Option<&[&str]>, types: u16| {
            if matches.get(&id).is_some_and(|found| found.chars > chars) {
                return Ok(());
            }
            let entry = match entries.entry(id) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(slot) => slot.insert(self.entry(id)?),
            };
            let fits = |code: &String| deinflect::pos_type(code) & types != 0;
            if steps.is_some() && !entry.senses.iter().flat_map(|sense| &sense.pos).any(fits) {
                return Ok(());
            }
            let mut score = priority * 40.0;
            match steps {
                Some(steps) => score -= steps.len() as f64,
                None => score += 5.0,
            }
            // 人 by itself is the person, not the ending of "American".
            if is_affix(entry) {
                score -= 10.0;
            }
            let mut doubtful = false;
            if in_kana {
                // は is far more likely the particle than 葉, which would be written so.
                let natural = shown_by_reading(entry) || is_grammar(entry);
                let in_katakana = in_hiragana
                    && (entry.readings.iter())
                        .all(|form| japanese::fold_kana(&form.text) != form.text);
                if natural {
                    score += 30.0;
                }
                doubtful = priority == 0.0 && (!natural || in_katakana);
            }
            if matches
                .get(&id)
                .is_some_and(|found| found.chars == chars && found.score >= score)
            {
                return Ok(());
            }
            matches.insert(
                id,
                Match {
                    chars,
                    doubtful,
                    score,
                    key: key.to_string(),
                    // Innermost first, the order the endings come in.
                    inflection: steps
                        .filter(|steps| !steps.is_empty())
                        .map(|steps| steps.iter().rev().copied().collect::<Vec<_>>().join(" · ")),
                },
            );
            Ok::<_, DictError>(())
        };
        for (id, priority) in self.with_form(&key)? {
            add(id, &key, priority, None, 0)?;
        }
        for base in deinflect::deinflect(&key) {
            for (id, priority) in self.with_form(&base.word)? {
                add(id, &base.word, priority, Some(&base.reasons), base.types)?;
            }
        }
        Ok(())
    }
}

/// Whether the entry is normally written by its reading.
fn shown_by_reading(entry: &Entry) -> bool {
    entry.spellings.is_empty() || entry.senses.first().is_some_and(|sense| sense.by_reading)
}

/// Whether the entry is a particle or the like, which are written in kana.
fn is_grammar(entry: &Entry) -> bool {
    (entry.senses.iter().flat_map(|sense| &sense.pos))
        .any(|code| matches!(code.as_str(), "prt" | "aux" | "aux-v" | "aux-adj" | "cop"))
}

/// Whether the entry is mainly something attached to other words.
fn is_affix(entry: &Entry) -> bool {
    entry.senses.first().is_some_and(|sense| {
        (sense.pos.iter()).any(|code| matches!(code.as_str(), "suf" | "pref" | "n-suf" | "n-pref"))
    })
}

fn show(entry: Entry, found: Match) -> Found {
    let matched = |form: &&Form| japanese::fold_kana(&form.text) == found.key;
    let usual = |forms: &[Form]| {
        (forms.iter().find(|form| !form.irregular))
            .or(forms.first())
            .cloned()
    };
    let spelling = entry.spellings.iter().find(matched).cloned();
    let by_reading = spelling.is_none() && (shown_by_reading(&entry) || is_grammar(&entry));
    let spelling = spelling.or_else(|| usual(&entry.spellings));
    let applies = |reading: &&Form| match &spelling {
        Some(spelling) => reading.only.is_empty() || reading.only.contains(&spelling.text),
        None => true,
    };
    let reading = (entry.readings.iter().find(matched))
        .or_else(|| (entry.readings.iter().filter(applies)).find(|reading| !reading.irregular))
        .or_else(|| entry.readings.iter().find(applies))
        .cloned();

    let (headword, ruby, also) = match (spelling, reading) {
        (Some(spelling), Some(reading)) if !by_reading => {
            let ruby = align(&spelling.text, &reading.text);
            (spelling.text, ruby, None)
        }
        (spelling, Some(reading)) => {
            let ruby = vec![Ruby {
                text: reading.text.clone(),
                reading: None,
            }];
            (reading.text, ruby, spelling.map(|spelling| spelling.text))
        }
        (spelling, None) => {
            let text = spelling.map(|spelling| spelling.text).unwrap_or_default();
            let ruby = vec![Ruby {
                text: text.clone(),
                reading: None,
            }];
            (text, ruby, None)
        }
    };

    let forms = || entry.spellings.iter().chain(&entry.readings);
    let common = forms().any(|form| form.common);
    let rank = forms().filter_map(|form| form.rank).min();
    let mut last_pos: Vec<String> = Vec::new();
    let meanings = entry
        .senses
        .into_iter()
        .map(|sense| {
            let mut pos: Vec<String> = Vec::new();
            for code in &sense.pos {
                let name = jmdict::part_of_speech(code).to_string();
                if !pos.contains(&name) {
                    pos.push(name);
                }
            }
            let same = pos == last_pos;
            last_pos.clone_from(&pos);
            Meaning {
                parts_of_speech: if same { Vec::new() } else { pos },
                notes: sense.notes,
                glosses: sense.glosses,
                example: sense.example,
            }
        })
        .collect();
    Found {
        headword,
        ruby,
        also,
        common,
        rank,
        inflection: found.inflection,
        meanings,
    }
}

/// Splits a spelling into pieces and gives those in kanji their part of the reading:
/// 食べ物 with たべもの is 食(た) べ 物(もの).
fn align(spelling: &str, reading: &str) -> Vec<Ruby> {
    let mut pieces: Vec<(String, bool)> = Vec::new();
    for c in spelling.chars() {
        let kana = japanese::is_kana(c);
        match pieces.last_mut() {
            Some((piece, last)) if *last == kana => piece.push(c),
            _ => pieces.push((c.to_string(), kana)),
        }
    }
    let chars: Vec<char> = reading.chars().collect();
    let mut readings = Vec::new();
    if !fit(&pieces, &chars, &mut readings) {
        return vec![Ruby {
            text: spelling.to_string(),
            reading: Some(reading.to_string()),
        }];
    }
    pieces
        .into_iter()
        .zip(readings)
        .map(|((text, _), reading)| Ruby { text, reading })
        .collect()
}

/// Divides `reading` among `pieces`, kana pieces taking exactly themselves.
fn fit(pieces: &[(String, bool)], reading: &[char], out: &mut Vec<Option<String>>) -> bool {
    let Some(((piece, kana), rest)) = pieces.split_first() else {
        return reading.is_empty();
    };
    let length = piece.chars().count();
    if *kana {
        let same = reading.len() >= length
            && japanese::fold_kana(piece)
                == japanese::fold_kana(&reading[..length].iter().collect::<String>());
        if !same {
            return false;
        }
        out.push(None);
        if fit(rest, &reading[length..], out) {
            return true;
        }
        out.pop();
        return false;
    }
    // A kanji is nearly always read as one kana or more.
    for taken in length..=reading.len() {
        out.push(Some(reading[..taken].iter().collect()));
        if fit(rest, &reading[taken..], out) {
            return true;
        }
        out.pop();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aligned(spelling: &str, reading: &str) -> String {
        align(spelling, reading)
            .into_iter()
            .map(|piece| match piece.reading {
                Some(reading) => format!("{}({reading})", piece.text),
                None => piece.text,
            })
            .collect()
    }

    #[test]
    fn puts_readings_over_the_kanji_they_are_for() {
        assert_eq!(aligned("大地", "だいち"), "大地(だいち)");
        assert_eq!(aligned("食べ物", "たべもの"), "食(た)べ物(もの)");
        assert_eq!(aligned("お母さん", "おかあさん"), "お母(かあ)さん");
        assert_eq!(aligned("消しゴム", "けしゴム"), "消(け)しゴム");
        // Too few kana to go round.
        assert_eq!(aligned("百足", "む"), "百足(む)");
    }
}
