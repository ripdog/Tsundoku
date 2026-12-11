//! The name review file: the job's names, offered to the user for editing.

use crate::name_mapping::NamePart;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tsundoku_store::NameChoice;

/// The editable name list written for a review.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ReviewFile {
    /// Names by original spelling.
    pub names: BTreeMap<String, ReviewName>,
}

/// One name in the review file. An empty or null `english` removes the name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewName {
    /// English rendering; empty or `None` removes the name.
    pub english: Option<String>,
    /// Which part of a name this is.
    #[serde(default)]
    pub part: NamePart,
}

impl ReviewFile {
    /// Parses a review file.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// Serialises for writing to disk, pretty-printed for hand editing.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// The current names, as offered for review.
    pub fn from_mapping(mapping: &BTreeMap<String, NameChoice>) -> Self {
        Self {
            names: mapping
                .iter()
                .map(|(original, choice)| {
                    (
                        original.clone(),
                        ReviewName {
                            english: Some(choice.english.clone()),
                            part: choice.part.parse().unwrap_or_default(),
                        },
                    )
                })
                .collect(),
        }
    }

    /// The manual changes that turn `before` into `self`:
    /// `(original, english or None to remove, part)`.
    pub fn changes_from(&self, before: &ReviewFile) -> Vec<(String, Option<String>, NamePart)> {
        let mut changes = Vec::new();
        for (original, edited) in &self.names {
            let english = edited
                .english
                .as_deref()
                .map(str::trim)
                .filter(|english| !english.is_empty())
                .map(str::to_string);
            let normalised = ReviewName {
                english: english.clone(),
                part: edited.part,
            };
            match before.names.get(original) {
                Some(old) if *old == normalised => {}
                None if english.is_none() => {}
                _ => changes.push((original.clone(), english, edited.part)),
            }
        }
        for (original, old) in &before.names {
            if !self.names.contains_key(original) {
                changes.push((original.clone(), None, old.part));
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(entries: &[(&str, Option<&str>, NamePart)]) -> ReviewFile {
        ReviewFile {
            names: entries
                .iter()
                .map(|(original, english, part)| {
                    (
                        original.to_string(),
                        ReviewName {
                            english: english.map(str::to_string),
                            part: *part,
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn review_changes_cover_edits_removals_and_additions_only() {
        let before = review(&[
            ("太郎", Some("Taro"), NamePart::Given),
            ("田中", Some("Tanaka"), NamePart::Family),
            ("花子", Some("Hanako"), NamePart::Given),
            ("次郎", Some("Jiro"), NamePart::Given),
        ]);
        let after = review(&[
            ("太郎", Some(" Taro "), NamePart::Given),
            ("田中", Some("Tanaka"), NamePart::Unknown),
            ("花子", Some(""), NamePart::Given),
            ("三郎", Some("Saburo"), NamePart::Given),
            ("四郎", None, NamePart::Given),
        ]);
        let mut changes = after.changes_from(&before);
        changes.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            changes,
            vec![
                (
                    "三郎".to_string(),
                    Some("Saburo".to_string()),
                    NamePart::Given
                ),
                ("次郎".to_string(), None, NamePart::Given),
                (
                    "田中".to_string(),
                    Some("Tanaka".to_string()),
                    NamePart::Unknown
                ),
                ("花子".to_string(), None, NamePart::Given),
            ]
        );
    }
}
