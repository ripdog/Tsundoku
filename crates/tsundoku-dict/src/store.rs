//! The dictionary file: its schema, writing it, and reading entries back.

use crate::{DictError, Language};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Bump when the schema or what is stored changes; older files must be rebuilt.
const SCHEMA_VERSION: &str = "1";

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE entries (
    id       INTEGER PRIMARY KEY,
    detail   TEXT NOT NULL         -- JSON Entry
);
-- Every written form, normalised by the language, with how common that form is.
CREATE TABLE forms (
    key      TEXT NOT NULL,
    entry_id INTEGER NOT NULL,
    priority REAL NOT NULL,
    PRIMARY KEY (key, entry_id)
) WITHOUT ROWID;
";

/// A dictionary entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// Spellings in characters that don't say how they are read (kanji).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spellings: Vec<Form>,
    /// Spellings that do (kana).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readings: Vec<Form>,
    pub senses: Vec<Sense>,
}

/// One way of writing an entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Form {
    pub text: String,
    /// Not how the word is normally written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub irregular: bool,
    /// Among the common words of the language.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub common: bool,
    /// Among this many of the most frequent words, where counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    /// Readings only: the spellings it applies to (empty: all of them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
}

/// One meaning of an entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sense {
    /// Parts of speech, as the source's codes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pos: Vec<String>,
    /// Notes on usage, field and dialect, for people.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Normally written by its reading.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_reading: bool,
    pub glosses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<Example>,
}

/// An example sentence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Example {
    /// The sentence.
    pub text: String,
    /// What it means in English.
    pub english: String,
}

/// What a dictionary file says about itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Info {
    /// What the data is called: "JMdict".
    pub source: String,
    /// The day the data was made (`2026-12-04`), if it says.
    pub date: Option<String>,
    /// How many entries it has.
    pub entries: u64,
}

/// An installed dictionary.
pub struct Dictionary {
    conn: Connection,
    pub(crate) language: Language,
    info: Info,
}

impl Dictionary {
    /// Opens the dictionary file at `path`.
    pub fn open(path: &Path, language: Language) -> Result<Self, DictError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let meta = |key: &str| {
            conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get::<_, String>(0)
            })
            .optional()
        };
        if meta("schema")?.as_deref() != Some(SCHEMA_VERSION) {
            return Err(DictError::OtherVersion);
        }
        let info = Info {
            source: meta("source")?.unwrap_or_default(),
            date: meta("date")?,
            entries: meta("entries")?.and_then(|n| n.parse().ok()).unwrap_or(0),
        };
        Ok(Self {
            conn,
            language,
            info,
        })
    }

    /// What the file says about itself.
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// The entries with the form `key`, and how common they are in that form.
    pub(crate) fn with_form(&self, key: &str) -> Result<Vec<(i64, f64)>, DictError> {
        let mut find = self
            .conn
            .prepare_cached("SELECT entry_id, priority FROM forms WHERE key = ?1")?;
        let rows = find.query_map([key], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn entry(&self, id: i64) -> Result<Entry, DictError> {
        let json: String = self
            .conn
            .prepare_cached("SELECT detail FROM entries WHERE id = ?1")?
            .query_row([id], |row| row.get(0))?;
        serde_json::from_str(&json).map_err(|error| DictError::BadData(error.to_string()))
    }
}

/// Writes a new dictionary file. Nothing is kept unless [`Writer::finish`] is called.
pub(crate) struct Writer {
    conn: Connection,
    entries: u64,
}

impl Writer {
    pub fn create(path: &Path) -> Result<Self, DictError> {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let conn = Connection::open(path)?;
        // The file is thrown away if anything goes wrong, so it needs no journal.
        conn.execute_batch("PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;")?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch("BEGIN")?;
        Ok(Self { conn, entries: 0 })
    }

    /// Adds an entry, found by each of `forms`: a normalised form and its priority.
    pub fn add(
        &mut self,
        id: i64,
        entry: &Entry,
        forms: impl IntoIterator<Item = (String, f64)>,
    ) -> Result<(), DictError> {
        let json =
            serde_json::to_string(entry).map_err(|error| DictError::BadData(error.to_string()))?;
        self.conn
            .prepare_cached("INSERT INTO entries VALUES (?1, ?2)")?
            .execute(params![id, json])?;
        // Forms that are the same once normalised count as the commoner one.
        let mut add = self.conn.prepare_cached(
            "INSERT INTO forms VALUES (?1, ?2, ?3)
             ON CONFLICT DO UPDATE SET priority = max(priority, excluded.priority)",
        )?;
        for (key, priority) in forms {
            add.execute(params![key, id, priority])?;
        }
        self.entries += 1;
        Ok(())
    }

    pub fn finish(self, source: &str, date: Option<&str>) -> Result<(), DictError> {
        if self.entries == 0 {
            return Err(DictError::BadData("it has no entries".to_string()));
        }
        {
            let mut add = self.conn.prepare("INSERT INTO meta VALUES (?1, ?2)")?;
            add.execute(["schema", SCHEMA_VERSION])?;
            add.execute(["source", source])?;
            add.execute(["entries", &self.entries.to_string()])?;
            if let Some(date) = date {
                add.execute(["date", date])?;
            }
        }
        self.conn.execute_batch("COMMIT; VACUUM;")?;
        Ok(())
    }
}
