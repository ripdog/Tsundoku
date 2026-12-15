//! JMdict XML (`JMdict_e_examp.gz`: English glosses, with example sentences chosen
//! by its editors for some senses).

use crate::DictError;
use crate::japanese::fold_kana;
use crate::store::{Entry, Example, Form, Sense, Writer};
use crate::xml::{self, Element, Prolog};
use std::collections::HashMap;
use std::io::BufRead;

/// Adds every entry to `writer`. Returns the date of the data, if it says.
pub(crate) fn import(
    input: impl BufRead,
    writer: &mut Writer,
) -> Result<Option<String>, DictError> {
    let mut date = None;
    // The codes used for parts of speech, fields and so on, and what they mean.
    let tags = std::cell::RefCell::new(HashMap::new());
    xml::for_each(
        input,
        "entry",
        |prolog| match prolog {
            Prolog::DocType(doctype) => {
                *tags.borrow_mut() = xml::entity_declarations(doctype).into_iter().collect();
            }
            Prolog::Comment(comment) => {
                if let Some(created) = comment.strip_prefix("JMdict created:") {
                    date = Some(created.trim().to_string());
                }
            }
        },
        |element| {
            let id = element
                .child_text("ent_seq")
                .and_then(|id| id.parse().ok())
                .ok_or_else(|| DictError::BadData("an entry has no number".to_string()))?;
            let forms = ["k_ele", "r_ele"].into_iter().flat_map(|kind| {
                element.all(kind).map(|form| {
                    let text = form.child_text(text_tag(form)).unwrap_or_default();
                    (fold_kana(text), priority(&markers(form)))
                })
            });
            writer.add(id, &entry(&element, &tags.borrow()), forms)
        },
    )?;
    Ok(date)
}

fn text_tag(form: &Element) -> &'static str {
    if form.name == "k_ele" { "keb" } else { "reb" }
}

/// A form's frequency markers: `news1`, `ichi1`, `nf12`…
fn markers(form: &Element) -> Vec<String> {
    let mut markers = form.texts("ke_pri");
    markers.extend(form.texts("re_pri"));
    markers
}

fn entry(element: &Element, tags: &HashMap<String, String>) -> Entry {
    let form = |form: &Element| {
        let markers = markers(form);
        let mut info = form.texts("ke_inf");
        info.extend(form.texts("re_inf"));
        Form {
            text: form
                .child_text(text_tag(form))
                .unwrap_or_default()
                .to_string(),
            irregular: info.iter().any(|tag| {
                matches!(
                    tag.as_str(),
                    "sK" | "sk" | "iK" | "ik" | "oK" | "ok" | "rK" | "rk" | "io"
                )
            }) || form.child("re_nokanji").is_some(),
            common: is_common(&markers),
            rank: rank(&markers),
            only: form.texts("re_restr"),
        }
    };
    let described = |codes: Vec<String>| {
        codes
            .into_iter()
            .map(|code| tags.get(&code).cloned().unwrap_or(code))
            .collect::<Vec<_>>()
    };

    let mut senses: Vec<Sense> = Vec::new();
    for sense in element.all("sense") {
        let mut pos = sense.texts("pos");
        if pos.is_empty() {
            // Left out when it is the same as the previous sense's.
            pos = senses
                .last()
                .map(|last| last.pos.clone())
                .unwrap_or_default();
        }
        let mut misc = sense.texts("misc");
        let by_reading = misc.iter().any(|code| code == "uk");
        // Shown by how the word is written.
        misc.retain(|code| code != "uk");
        let mut notes = described(sense.texts("field"));
        notes.extend(described(misc));
        notes.extend(described(sense.texts("dial")));
        notes.extend(sense.texts("s_inf"));
        senses.push(Sense {
            pos,
            notes,
            by_reading,
            glosses: sense.texts("gloss"),
            example: sense.all("example").find_map(example),
        });
    }
    Entry {
        spellings: element.all("k_ele").map(form).collect(),
        readings: element.all("r_ele").map(form).collect(),
        senses,
    }
}

fn example(element: &Element) -> Option<Example> {
    let sentence = |language: &str| {
        element
            .all("ex_sent")
            .find(|sentence| sentence.attr("xml:lang") == Some(language))
            .map(|sentence| sentence.text.clone())
    };
    Some(Example {
        text: sentence("jpn")?,
        english: sentence("eng")?,
    })
}

/// How common a form is, 0 to 1. `nfXX` is its band in newspapers, by 500 words.
fn priority(markers: &[String]) -> f64 {
    markers
        .iter()
        .map(|marker| match marker.as_str() {
            "ichi1" => 0.7,
            "spec1" => 0.65,
            "news1" | "gai1" => 0.6,
            "ichi2" | "news2" | "spec2" | "gai2" => 0.3,
            _ => band(marker).map_or(0.0, |band| {
                1.0 - f64::from(band.saturating_sub(1)) / 47.0 * 0.5
            }),
        })
        .fold(0.0, f64::max)
}

/// JMdict's own definition of a common word.
fn is_common(markers: &[String]) -> bool {
    markers.iter().any(|marker| {
        matches!(
            marker.as_str(),
            "news1" | "ichi1" | "spec1" | "spec2" | "gai1"
        )
    })
}

fn band(marker: &str) -> Option<u32> {
    marker.strip_prefix("nf")?.parse().ok()
}

fn rank(markers: &[String]) -> Option<u32> {
    markers
        .iter()
        .filter_map(|marker| band(marker))
        .min()
        .map(|band| band * 500)
}

/// A short name for a part of speech.
pub(crate) fn part_of_speech(code: &str) -> &str {
    match code {
        "n" | "n-adv" | "n-t" => "noun",
        "n-pr" => "proper noun",
        "n-pref" | "pref" => "prefix",
        "n-suf" | "suf" => "suffix",
        "pn" => "pronoun",
        "v1" | "v1-s" => "ichidan verb",
        "vk" => "irregular verb",
        "vs" | "vs-c" | "vs-i" | "vs-s" => "suru verb",
        "vz" => "zuru verb",
        "vi" => "intransitive",
        "vt" => "transitive",
        "adj-i" | "adj-ix" => "i-adjective",
        "adj-na" => "na-adjective",
        "adj-no" => "no-adjective",
        "adj-pn" | "adj-f" => "pre-noun",
        "adj-t" | "adv-to" => "taru-adjective",
        "adv" => "adverb",
        "aux" | "aux-v" | "aux-adj" => "auxiliary",
        "conj" => "conjunction",
        "cop" => "copula",
        "ctr" => "counter",
        "exp" => "expression",
        "int" => "interjection",
        "num" => "number",
        "prt" => "particle",
        "unc" => "unclassified",
        _ if code.starts_with("v5") => "godan verb",
        _ if code.starts_with("v4") || code.starts_with("v2") => "archaic verb",
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_forms_by_their_markers() {
        let of =
            |markers: &[&str]| priority(&markers.iter().map(|m| m.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&["nf01"]), 1.0);
        assert!(of(&["nf48"]) < of(&["nf10"]));
        assert!(of(&["ichi1"]) > of(&["news2"]));
        assert_eq!(of(&[]), 0.0);
        assert_eq!(rank(&["news1".into(), "nf09".into()]), Some(4500));
    }
}
