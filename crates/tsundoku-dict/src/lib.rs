//! Offline dictionaries for reading: given a place in a text, finds the word there.
//!
//! A dictionary is one SQLite file per [`Language`], built on this device from freely
//! licensed data by [`install`]. [`Dictionary::lookup`] needs no word boundaries: it
//! takes the longest run of text from the given place that is a word, undoing
//! inflection on the way (`食べなかった` finds `食べる`).
//!
//! Only Japanese is here so far. The file format and the results know nothing about
//! it, so another language needs a module like [`japanese`] (which characters belong to
//! it, how to undo inflection, how to import its data) and a [`Language`] variant.
//!
//! The data and the Japanese rules come from the jp-dict-search project.

#![warn(missing_docs)]

mod error;
mod install;
pub mod japanese;
mod lookup;
mod store;
mod xml;

pub use error::DictError;
pub use install::{Progress, install};
pub use lookup::{Found, Lookup, Meaning, Ruby};
pub use store::{Dictionary, Example, Info};

/// A language there is a dictionary for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Language {
    /// Japanese, from JMdict.
    Japanese,
}

impl Language {
    /// The language of a character, if there can be a dictionary for it.
    pub fn of(c: char) -> Option<Self> {
        japanese::is_japanese(c).then_some(Self::Japanese)
    }

    /// The name of its dictionary file.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Japanese => "ja.sqlite3",
        }
    }

    /// Where its data is downloaded from.
    pub fn source_url(self) -> &'static str {
        match self {
            Self::Japanese => "https://www.edrdg.org/pub/Nihongo/JMdict_e_examp.gz",
        }
    }
}
