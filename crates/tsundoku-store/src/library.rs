//! The library: op log, apply rules, and queries.

use crate::clock::{DeviceId, Hlc};
use crate::error::StoreError;
use crate::model::{
    BlobHash, ChapterSummary, NameChoice, NewTranslation, Novel, NovelActivity, NovelKey,
    ReadingPosition, SourceChapter, Translation, TranslationId, TranslationSummary,
};
use crate::ops::{Op, OpKind};
use crate::schema;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// A device's library database.
///
/// Every write goes through [`Library::record`] (local changes) or
/// [`Library::apply_remote`] (another device's changes).
#[derive(Debug)]
pub struct Library {
    connection: Connection,
    device: DeviceId,
    last_hlc: Option<Hlc>,
    next_seq: u64,
}

const META_DEVICE: &str = "device_id";
const META_LAST_HLC: &str = "last_hlc";
const META_NEXT_SEQ: &str = "next_seq";

impl Library {
    /// Opens (creating if needed) the library at `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(connection)
    }

    /// Opens the library at `path`, which must exist: a missing library is
    /// [`StoreError::NotFound`], never a new empty one.
    pub fn open_existing(path: &Path) -> Result<Self, StoreError> {
        if !path.is_file() {
            return Err(StoreError::NotFound(path.to_path_buf()));
        }
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(path, flags)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(connection)
    }

    /// Writes a copy of the whole library, as it is now, to `path`, which must not exist.
    pub fn copy_to(&self, path: &Path) -> Result<(), StoreError> {
        let target = path
            .to_str()
            .ok_or_else(|| StoreError::Invalid(format!("not a usable path: {}", path.display())))?;
        self.connection.execute("VACUUM INTO ?1", [target])?;
        Ok(())
    }

    /// Opens a fresh library in memory, for tests and previews.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut connection: Connection) -> Result<Self, StoreError> {
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        schema::migrate(&mut connection)?;

        let device = match meta(&connection, META_DEVICE)? {
            Some(id) => DeviceId::from_stored(id),
            None => {
                let id = DeviceId::generate();
                set_meta(&connection, META_DEVICE, id.as_str())?;
                id
            }
        };
        let last_hlc = meta(&connection, META_LAST_HLC)?
            .map(|text| text.parse::<Hlc>().map_err(StoreError::Invalid))
            .transpose()?;
        let next_seq = meta(&connection, META_NEXT_SEQ)?
            .map(|text| {
                text.parse::<u64>()
                    .map_err(|e| StoreError::Invalid(format!("next_seq: {e}")))
            })
            .transpose()?
            .unwrap_or(1);

        Ok(Self {
            connection,
            device,
            last_hlc,
            next_seq,
        })
    }

    /// This installation's device id.
    pub fn device(&self) -> &DeviceId {
        &self.device
    }

    // ----- Blobs -----

    /// Stores `data`, returning its hash. Storing the same data twice is a no-op.
    pub fn put_blob(&mut self, data: &[u8]) -> Result<BlobHash, StoreError> {
        let hash = BlobHash::of(data);
        self.connection.execute(
            "INSERT OR IGNORE INTO blobs (hash, data) VALUES (?1, ?2)",
            params![hash.as_str(), data],
        )?;
        Ok(hash)
    }

    /// Reads a blob.
    pub fn blob(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT data FROM blobs WHERE hash = ?1",
                [hash.as_str()],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn blob_text(&self, hash: &BlobHash) -> Result<String, StoreError> {
        let data = self
            .blob(hash)?
            .ok_or_else(|| StoreError::MissingBlob(hash.to_string()))?;
        String::from_utf8(data)
            .map_err(|e| StoreError::Invalid(format!("blob {hash} is not UTF-8: {e}")))
    }

    /// Whether a blob is stored.
    pub fn has_blob(&self, hash: &BlobHash) -> Result<bool, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT 1 FROM blobs WHERE hash = ?1",
                [hash.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn require_blobs(&self, kind: &OpKind) -> Result<(), StoreError> {
        for hash in kind.blobs() {
            if !self.has_blob(hash)? {
                return Err(StoreError::MissingBlob(hash.to_string()));
            }
        }
        Ok(())
    }

    // ----- Op log -----

    /// Records a local change and applies it.
    pub fn record(&mut self, kind: OpKind) -> Result<Op, StoreError> {
        self.require_blobs(&kind)?;
        let op = Op {
            device: self.device.clone(),
            seq: self.next_seq,
            hlc: Hlc::next(self.last_hlc.as_ref(), &self.device, Hlc::now_ms()),
            kind,
        };

        let transaction = self.connection.transaction()?;
        insert_op(&transaction, &op)?;
        apply(&transaction, &op)?;
        set_meta(&transaction, META_LAST_HLC, &op.hlc.to_string())?;
        set_meta(&transaction, META_NEXT_SEQ, &(op.seq + 1).to_string())?;
        transaction.commit()?;

        self.last_hlc = Some(op.hlc.clone());
        self.next_seq = op.seq + 1;
        Ok(op)
    }

    /// Applies another device's op. Returns `false` if it was already applied.
    ///
    /// Blobs the op refers to must be stored first.
    pub fn apply_remote(&mut self, op: &Op) -> Result<bool, StoreError> {
        self.require_blobs(&op.kind)?;

        let transaction = self.connection.transaction()?;
        if !insert_op(&transaction, op)? {
            return Ok(false);
        }
        apply(&transaction, op)?;

        // Keep later local timestamps ahead of everything seen.
        let seen = Hlc {
            wall_ms: op.hlc.wall_ms,
            counter: op.hlc.counter,
            device: self.device.clone(),
        };
        let advanced = self
            .last_hlc
            .as_ref()
            .is_none_or(|last| (seen.wall_ms, seen.counter) > (last.wall_ms, last.counter));
        if advanced {
            set_meta(&transaction, META_LAST_HLC, &seen.to_string())?;
        }
        transaction.commit()?;
        if advanced {
            self.last_hlc = Some(seen);
        }
        Ok(true)
    }

    /// The sequence number of this device's newest op (0 if none).
    pub fn last_local_seq(&self) -> u64 {
        self.next_seq - 1
    }

    /// A value kept for sync bookkeeping on this device, such as a cursor. Never synced.
    pub fn sync_value(&self, name: &str) -> Result<Option<String>, StoreError> {
        meta(&self.connection, &format!("sync.{name}"))
    }

    /// Sets a sync bookkeeping value (see [`Library::sync_value`]).
    pub fn set_sync_value(&mut self, name: &str, value: &str) -> Result<(), StoreError> {
        set_meta(&self.connection, &format!("sync.{name}"), value)
    }

    /// Ops recorded by `device` with sequence numbers after `after_seq`, in order.
    pub fn ops_since(&self, device: &DeviceId, after_seq: u64) -> Result<Vec<Op>, StoreError> {
        self.ops_page(device, after_seq, u32::MAX)
    }

    /// Like [`Library::ops_since`], but at most `limit` ops.
    pub fn ops_page(
        &self,
        device: &DeviceId,
        after_seq: u64,
        limit: u32,
    ) -> Result<Vec<Op>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT body FROM ops WHERE device = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3")?;
        let bodies = statement
            .query_map(
                params![device.as_str(), after_seq as i64, limit as i64],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        bodies
            .iter()
            .map(|body| serde_json::from_str(body).map_err(StoreError::from))
            .collect()
    }

    // ----- Writes -----

    /// Sets the given novel fields; `None` fields are left as they are.
    pub fn set_novel_info(
        &mut self,
        novel: &NovelKey,
        title: Option<&str>,
        translated_title: Option<&str>,
        source_url: Option<&str>,
        oneshot: Option<bool>,
    ) -> Result<(), StoreError> {
        let current = self.novel(novel)?;
        let changed = |new: Option<&str>, old: Option<&Option<String>>| {
            new.filter(|new| old.is_none_or(|old| old.as_deref() != Some(new)))
                .map(str::to_string)
        };
        let title = changed(title, current.as_ref().map(|n| &n.title));
        let translated_title = changed(
            translated_title,
            current.as_ref().map(|n| &n.translated_title),
        );
        let source_url = changed(source_url, current.as_ref().map(|n| &n.source_url));
        let oneshot =
            oneshot.filter(|new| current.as_ref().is_none_or(|n| n.oneshot != Some(*new)));

        if current.is_some()
            && title.is_none()
            && translated_title.is_none()
            && source_url.is_none()
            && oneshot.is_none()
        {
            return Ok(());
        }
        self.record(OpKind::NovelInfo {
            novel: novel.clone(),
            title,
            translated_title,
            source_url,
            oneshot,
        })?;
        Ok(())
    }

    /// Stores a chapter's original text. Storing an unchanged revision again is a no-op.
    pub fn add_source_chapter(
        &mut self,
        novel: &NovelKey,
        number: u32,
        title: &str,
        source_url: Option<&str>,
        text: &str,
    ) -> Result<BlobHash, StoreError> {
        let revision = BlobHash::of(text.as_bytes());
        let exists = self
            .connection
            .query_row(
                "SELECT 1 FROM source_revisions WHERE novel = ?1 AND number = ?2 AND content = ?3",
                params![novel.db_key(), number, revision.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if exists {
            return Ok(revision);
        }
        self.put_blob(text.as_bytes())?;
        self.record(OpKind::SourceChapter {
            novel: novel.clone(),
            number,
            title: title.to_string(),
            source_url: source_url.map(str::to_string),
            content: revision.clone(),
        })?;
        Ok(revision)
    }

    /// Stores a translation and returns its id.
    pub fn add_translation(
        &mut self,
        translation: NewTranslation,
    ) -> Result<TranslationId, StoreError> {
        let content = self.put_blob(&serde_json::to_vec(&translation.paragraphs)?)?;
        let id = TranslationId::generate();
        self.record(OpKind::Translation {
            id: id.clone(),
            novel: translation.novel,
            number: translation.number,
            source: translation.source,
            title: translation.title,
            content,
            alignment: translation.alignment,
            model: translation.model,
            prompt_hash: translation.prompt_hash,
            paragraph_markers: translation.paragraph_markers,
        })?;
        Ok(id)
    }

    /// Chooses which translation of a chapter to show.
    pub fn prefer_translation(
        &mut self,
        novel: &NovelKey,
        number: u32,
        translation: &TranslationId,
    ) -> Result<(), StoreError> {
        self.record(OpKind::PreferTranslation {
            novel: novel.clone(),
            number,
            translation: translation.clone(),
        })?;
        Ok(())
    }

    /// Adds one vote per `(original, english, part)` entry, from this device.
    pub fn add_name_votes(
        &mut self,
        novel: &NovelKey,
        votes: &[(String, String, String)],
    ) -> Result<(), StoreError> {
        let mut tallies: BTreeMap<(&str, &str), (&str, u32)> = BTreeMap::new();
        for (original, english, part) in votes {
            let tally = tallies
                .entry((original.as_str(), english.as_str()))
                .or_insert((part.as_str(), 0));
            if tally.0 == "unknown" {
                tally.0 = part;
            }
            tally.1 += 1;
        }
        for ((original, english), (part, count)) in tallies {
            self.record(OpKind::NameVote {
                novel: novel.clone(),
                original: original.to_string(),
                english: english.to_string(),
                part: part.to_string(),
                count,
            })?;
        }
        Ok(())
    }

    /// Sets a name by hand (`Some`) or removes it (`None`).
    pub fn set_name(
        &mut self,
        novel: &NovelKey,
        original: &str,
        english: Option<&str>,
        part: &str,
    ) -> Result<(), StoreError> {
        self.record(OpKind::NameOverride {
            novel: novel.clone(),
            original: original.to_string(),
            english: english.map(str::to_string),
            part: part.to_string(),
        })?;
        Ok(())
    }

    /// Marks chapters as scouted for names.
    pub fn add_scout_coverage(
        &mut self,
        novel: &NovelKey,
        numbers: &[u32],
    ) -> Result<(), StoreError> {
        let covered = self.scout_coverage(novel)?;
        let numbers: Vec<u32> = numbers
            .iter()
            .copied()
            .filter(|number| !covered.contains(number))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if numbers.is_empty() {
            return Ok(());
        }
        self.record(OpKind::ScoutCoverage {
            novel: novel.clone(),
            numbers,
        })?;
        Ok(())
    }

    /// Remembers the last chapter to scout for names in a novel; `None` lifts the limit.
    /// Setting it to what it already is does nothing.
    pub fn set_scout_limit(
        &mut self,
        novel: &NovelKey,
        limit: Option<u32>,
    ) -> Result<(), StoreError> {
        if self.scout_limit(novel)? == limit {
            return Ok(());
        }
        self.record(OpKind::ScoutLimit {
            novel: novel.clone(),
            limit,
        })?;
        Ok(())
    }

    /// Sets a shared setting. `null` clears it.
    pub fn set_setting(&mut self, key: &str, value: serde_json::Value) -> Result<(), StoreError> {
        self.record(OpKind::Setting {
            key: key.to_string(),
            value,
        })?;
        Ok(())
    }

    /// Records the reading position in a novel.
    pub fn set_reading_position(
        &mut self,
        novel: &NovelKey,
        position: ReadingPosition,
    ) -> Result<(), StoreError> {
        self.record(OpKind::ReadingPosition {
            novel: novel.clone(),
            position,
        })?;
        Ok(())
    }

    // ----- Reads -----

    /// Looks up a novel.
    pub fn novel(&self, novel: &NovelKey) -> Result<Option<Novel>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT site, source_id, title, translated_title, source_url, oneshot
                 FROM novels WHERE novel = ?1",
                [novel.db_key()],
                novel_from_row,
            )
            .optional()?)
    }

    /// All novels, ordered by English title (falling back to original title).
    pub fn novels(&self) -> Result<Vec<Novel>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT site, source_id, title, translated_title, source_url, oneshot FROM novels
             ORDER BY coalesce(translated_title, title, novel)",
        )?;
        let novels = statement
            .query_map([], novel_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(novels)
    }

    /// When the novel was added, last translated and last read.
    pub fn novel_activity(&self, novel: &NovelKey) -> Result<NovelActivity, StoreError> {
        let (added, translated, read): (Option<String>, Option<String>, Option<String>) =
            self.connection.query_row(
                "SELECT
                   (SELECT min(hlc) FROM (
                      SELECT min(hlc) AS hlc FROM source_revisions WHERE novel = ?1
                      UNION ALL SELECT title_hlc FROM novels WHERE novel = ?1
                      UNION ALL SELECT translated_title_hlc FROM novels WHERE novel = ?1
                      UNION ALL SELECT source_url_hlc FROM novels WHERE novel = ?1)),
                   (SELECT max(hlc) FROM translations WHERE novel = ?1),
                   (SELECT hlc FROM reading_positions WHERE novel = ?1)",
                [novel.db_key()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
        let wall_ms = |hlc: Option<String>| {
            hlc.and_then(|hlc| hlc.parse::<Hlc>().ok())
                .map(|hlc| hlc.wall_ms)
        };
        Ok(NovelActivity {
            added_ms: wall_ms(added),
            translated_ms: wall_ms(translated),
            read_ms: wall_ms(read),
        })
    }

    /// The newest revision of a chapter's original text.
    pub fn source_chapter(
        &self,
        novel: &NovelKey,
        number: u32,
    ) -> Result<Option<SourceChapter>, StoreError> {
        let row = self
            .connection
            .query_row(
                "SELECT title, source_url, content FROM source_revisions
                 WHERE novel = ?1 AND number = ?2 ORDER BY hlc DESC LIMIT 1",
                params![novel.db_key(), number],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(title, source_url, content)| {
            let revision = BlobHash::from_stored(content);
            Ok(SourceChapter {
                novel: novel.clone(),
                number,
                title,
                source_url,
                text: self.blob_text(&revision)?,
                revision,
            })
        })
        .transpose()
    }

    /// A novel's chapters that have original text, in order.
    pub fn chapters(&self, novel: &NovelKey) -> Result<Vec<ChapterSummary>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT s.number, s.title,
                    (SELECT count(*) FROM translations t WHERE t.novel = s.novel AND t.number = s.number),
                    s.source_url
             FROM source_revisions s
             WHERE s.novel = ?1 AND s.hlc = (
                 SELECT max(hlc) FROM source_revisions r WHERE r.novel = s.novel AND r.number = s.number)
             ORDER BY s.number",
        )?;
        let chapters = statement
            .query_map([novel.db_key()], |row| {
                Ok(ChapterSummary {
                    number: row.get(0)?,
                    title: row.get(1)?,
                    translations: row.get::<_, i64>(2)? as usize,
                    source_url: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(chapters)
    }

    /// Every translation of a chapter (any revision), oldest first.
    pub fn translations(
        &self,
        novel: &NovelKey,
        number: u32,
    ) -> Result<Vec<TranslationSummary>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT id, number, source, title, model, device, hlc FROM translations
             WHERE novel = ?1 AND number = ?2 ORDER BY hlc",
        )?;
        let summaries = statement
            .query_map(params![novel.db_key(), number], summary_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(summaries)
    }

    /// The translation to show for a chapter: the preferred one if set, else the newest.
    pub fn current_translation(
        &self,
        novel: &NovelKey,
        number: u32,
    ) -> Result<Option<Translation>, StoreError> {
        let preferred: Option<String> = self
            .connection
            .query_row(
                "SELECT p.translation FROM preferred_translations p
                 JOIN translations t ON t.id = p.translation
                 WHERE p.novel = ?1 AND p.number = ?2",
                params![novel.db_key(), number],
                |row| row.get(0),
            )
            .optional()?;
        let id = match preferred {
            Some(id) => Some(id),
            None => self
                .connection
                .query_row(
                    "SELECT id FROM translations WHERE novel = ?1 AND number = ?2
                     ORDER BY hlc DESC LIMIT 1",
                    params![novel.db_key(), number],
                    |row| row.get(0),
                )
                .optional()?,
        };
        id.map(|id| self.translation(&TranslationId::from_stored(id)))
            .transpose()
            .map(Option::flatten)
    }

    /// The title of each chapter's current translation (preferred, else newest).
    pub fn current_titles(&self, novel: &NovelKey) -> Result<BTreeMap<u32, String>, StoreError> {
        let mut titles = BTreeMap::new();
        let mut statement = self
            .connection
            .prepare("SELECT number, title FROM translations WHERE novel = ?1 ORDER BY hlc")?;
        let rows = statement.query_map([novel.db_key()], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (number, title) = row?;
            titles.insert(number, title);
        }
        let mut statement = self.connection.prepare(
            "SELECT p.number, t.title FROM preferred_translations p
             JOIN translations t ON t.id = p.translation WHERE p.novel = ?1",
        )?;
        let rows = statement.query_map([novel.db_key()], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (number, title) = row?;
            titles.insert(number, title);
        }
        Ok(titles)
    }

    /// A translation by id, with its text.
    pub fn translation(&self, id: &TranslationId) -> Result<Option<Translation>, StoreError> {
        let row = self
            .connection
            .query_row(
                "SELECT id, number, source, title, model, device, hlc, content, alignment
                 FROM translations WHERE id = ?1",
                [id.as_str()],
                |row| {
                    Ok((
                        summary_from_row(row)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(summary, content, alignment)| {
            let paragraphs =
                serde_json::from_str(&self.blob_text(&BlobHash::from_stored(content))?)?;
            Ok(Translation {
                summary,
                paragraphs,
                alignment: serde_json::from_str(&alignment)?,
            })
        })
        .transpose()
    }

    /// The effective name mapping: manual overrides, else the most-voted rendering
    /// (ties broken alphabetically, so every device agrees).
    pub fn name_mapping(
        &self,
        novel: &NovelKey,
    ) -> Result<BTreeMap<String, NameChoice>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT original, english, part, count FROM name_votes WHERE novel = ?1")?;
        let mut tallies: HashMap<String, BTreeMap<String, (String, u32)>> = HashMap::new();
        let rows = statement.query_map([novel.db_key()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, u32>(3)?,
            ))
        })?;
        for row in rows {
            let (original, english, part, count) = row?;
            let tally = tallies
                .entry(original)
                .or_default()
                .entry(english)
                .or_insert_with(|| ("unknown".to_string(), 0));
            tally.0 = merge_part(&tally.0, &part);
            tally.1 += count;
        }

        let mut mapping: BTreeMap<String, NameChoice> = tallies
            .into_iter()
            .filter_map(|(original, renderings)| {
                // BTreeMap iterates alphabetically, so max_by_key keeps the last of
                // equal counts; reverse to prefer the alphabetically first.
                let (english, (part, votes)) = renderings
                    .into_iter()
                    .rev()
                    .max_by_key(|(_, (_, votes))| *votes)?;
                Some((
                    original,
                    NameChoice {
                        english,
                        part,
                        votes,
                        manual: false,
                    },
                ))
            })
            .collect();

        let mut statement = self
            .connection
            .prepare("SELECT original, english, part FROM name_overrides WHERE novel = ?1")?;
        let overrides = statement.query_map([novel.db_key()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in overrides {
            let (original, english, part) = row?;
            match english {
                Some(english) => {
                    mapping.insert(
                        original,
                        NameChoice {
                            english,
                            part,
                            votes: 0,
                            manual: true,
                        },
                    );
                }
                None => {
                    mapping.remove(&original);
                }
            }
        }
        Ok(mapping)
    }

    /// Chapters already scouted for names.
    pub fn scout_coverage(&self, novel: &NovelKey) -> Result<BTreeSet<u32>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT number FROM scout_coverage WHERE novel = ?1")?;
        let numbers = statement
            .query_map([novel.db_key()], |row| row.get(0))?
            .collect::<Result<BTreeSet<u32>, _>>()?;
        Ok(numbers)
    }

    /// The last chapter to scout for names, if the novel has a limit.
    pub fn scout_limit(&self, novel: &NovelKey) -> Result<Option<u32>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT last_chapter FROM scout_limits WHERE novel = ?1",
                [novel.db_key()],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Shared settings, by key. A `null` value means the setting was cleared.
    pub fn settings(&self) -> Result<BTreeMap<String, serde_json::Value>, StoreError> {
        let mut statement = self.connection.prepare("SELECT key, value FROM settings")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut settings = BTreeMap::new();
        for (key, value) in rows {
            settings.insert(key, serde_json::from_str(&value)?);
        }
        Ok(settings)
    }

    /// The last recorded reading position in a novel.
    pub fn reading_position(
        &self,
        novel: &NovelKey,
    ) -> Result<Option<ReadingPosition>, StoreError> {
        let position: Option<String> = self
            .connection
            .query_row(
                "SELECT position FROM reading_positions WHERE novel = ?1",
                [novel.db_key()],
                |row| row.get(0),
            )
            .optional()?;
        position
            .map(|text| serde_json::from_str(&text).map_err(StoreError::from))
            .transpose()
    }
}

/// Combines two name-part votes. Commutative and idempotent, so devices agree:
/// a known part beats `unknown`, and between known parts the alphabetically first wins.
fn merge_part(a: &str, b: &str) -> String {
    match (a, b) {
        ("unknown", other) | (other, "unknown") => other.to_string(),
        _ => a.min(b).to_string(),
    }
}

fn novel_from_row(row: &Row<'_>) -> rusqlite::Result<Novel> {
    Ok(Novel {
        key: NovelKey::new(row.get::<_, String>(0)?, row.get::<_, String>(1)?),
        title: row.get(2)?,
        translated_title: row.get(3)?,
        source_url: row.get(4)?,
        oneshot: row.get(5)?,
    })
}

fn summary_from_row(row: &Row<'_>) -> rusqlite::Result<TranslationSummary> {
    Ok(TranslationSummary {
        id: TranslationId::from_stored(row.get(0)?),
        number: row.get(1)?,
        source: BlobHash::from_stored(row.get(2)?),
        title: row.get(3)?,
        model: row.get(4)?,
        device: DeviceId::from_stored(row.get(5)?),
        created: hlc_column(row, 6)?,
    })
}

fn hlc_column(row: &Row<'_>, index: usize) -> rusqlite::Result<Hlc> {
    let text: String = row.get(index)?;
    text.parse().map_err(|error: String| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    })
}

fn meta(connection: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    Ok(connection
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

fn set_meta(connection: &Connection, key: &str, value: &str) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Appends an op to the log. Returns `false` if it was already there.
fn insert_op(transaction: &Transaction<'_>, op: &Op) -> Result<bool, StoreError> {
    let inserted = transaction.execute(
        "INSERT OR IGNORE INTO ops (device, seq, hlc, body) VALUES (?1, ?2, ?3, ?4)",
        params![
            op.device.as_str(),
            op.seq as i64,
            op.hlc.to_string(),
            serde_json::to_string(op)?
        ],
    )?;
    Ok(inserted == 1)
}

fn ensure_novel(transaction: &Transaction<'_>, novel: &NovelKey) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT OR IGNORE INTO novels (novel, site, source_id) VALUES (?1, ?2, ?3)",
        params![novel.db_key(), novel.site, novel.source_id],
    )?;
    Ok(())
}

/// Applies an op's effect to the tables. Must be commutative and idempotent
/// across ops (each op is applied at most once).
fn apply(transaction: &Transaction<'_>, op: &Op) -> Result<(), StoreError> {
    let hlc = op.hlc.to_string();
    match &op.kind {
        OpKind::NovelInfo {
            novel,
            title,
            translated_title,
            source_url,
            oneshot,
        } => {
            ensure_novel(transaction, novel)?;
            let key = novel.db_key();
            for (column, value) in [
                ("title", title.clone().map(rusqlite::types::Value::Text)),
                (
                    "translated_title",
                    translated_title.clone().map(rusqlite::types::Value::Text),
                ),
                (
                    "source_url",
                    source_url.clone().map(rusqlite::types::Value::Text),
                ),
                (
                    "oneshot",
                    oneshot.map(|flag| rusqlite::types::Value::Integer(flag as i64)),
                ),
            ] {
                let Some(value) = value else { continue };
                // Column names come from the fixed list above, never from data.
                transaction.execute(
                    &format!(
                        "UPDATE novels SET {column} = ?1, {column}_hlc = ?2
                         WHERE novel = ?3 AND ({column}_hlc IS NULL OR {column}_hlc < ?2)"
                    ),
                    params![value, hlc, key],
                )?;
            }
        }
        OpKind::SourceChapter {
            novel,
            number,
            title,
            source_url,
            content,
        } => {
            ensure_novel(transaction, novel)?;
            transaction.execute(
                "INSERT OR IGNORE INTO source_revisions (novel, number, content, title, source_url, hlc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![novel.db_key(), number, content.as_str(), title, source_url, hlc],
            )?;
        }
        OpKind::Translation {
            id,
            novel,
            number,
            source,
            title,
            content,
            alignment,
            model,
            prompt_hash,
            paragraph_markers,
        } => {
            ensure_novel(transaction, novel)?;
            transaction.execute(
                "INSERT OR IGNORE INTO translations
                 (id, novel, number, source, title, content, alignment, model, prompt_hash,
                  paragraph_markers, device, hlc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    id.as_str(),
                    novel.db_key(),
                    number,
                    source.as_str(),
                    title,
                    content.as_str(),
                    serde_json::to_string(alignment)?,
                    model,
                    prompt_hash,
                    paragraph_markers,
                    op.device.as_str(),
                    hlc
                ],
            )?;
        }
        OpKind::PreferTranslation {
            novel,
            number,
            translation,
        } => {
            transaction.execute(
                "INSERT INTO preferred_translations (novel, number, translation, hlc)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (novel, number) DO UPDATE
                 SET translation = excluded.translation, hlc = excluded.hlc
                 WHERE excluded.hlc > preferred_translations.hlc",
                params![novel.db_key(), number, translation.as_str(), hlc],
            )?;
        }
        OpKind::NameVote {
            novel,
            original,
            english,
            part,
            count,
        } => {
            transaction.execute(
                "INSERT INTO name_votes (novel, original, english, device, part, count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (novel, original, english, device) DO UPDATE
                 SET count = name_votes.count + excluded.count,
                     part = CASE
                         WHEN name_votes.part = 'unknown' THEN excluded.part
                         WHEN excluded.part = 'unknown' THEN name_votes.part
                         ELSE min(name_votes.part, excluded.part) END",
                params![
                    novel.db_key(),
                    original,
                    english,
                    op.device.as_str(),
                    part,
                    count
                ],
            )?;
        }
        OpKind::NameOverride {
            novel,
            original,
            english,
            part,
        } => {
            transaction.execute(
                "INSERT INTO name_overrides (novel, original, english, part, hlc)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (novel, original) DO UPDATE
                 SET english = excluded.english, part = excluded.part, hlc = excluded.hlc
                 WHERE excluded.hlc > name_overrides.hlc",
                params![novel.db_key(), original, english, part, hlc],
            )?;
        }
        OpKind::ScoutCoverage { novel, numbers } => {
            for number in numbers {
                transaction.execute(
                    "INSERT OR IGNORE INTO scout_coverage (novel, number) VALUES (?1, ?2)",
                    params![novel.db_key(), number],
                )?;
            }
        }
        OpKind::ScoutLimit { novel, limit } => {
            transaction.execute(
                "INSERT INTO scout_limits (novel, last_chapter, hlc) VALUES (?1, ?2, ?3)
                 ON CONFLICT (novel) DO UPDATE
                 SET last_chapter = excluded.last_chapter, hlc = excluded.hlc
                 WHERE excluded.hlc > scout_limits.hlc",
                params![novel.db_key(), limit, hlc],
            )?;
        }
        OpKind::ReadingPosition { novel, position } => {
            transaction.execute(
                "INSERT INTO reading_positions (novel, position, hlc) VALUES (?1, ?2, ?3)
                 ON CONFLICT (novel) DO UPDATE
                 SET position = excluded.position, hlc = excluded.hlc
                 WHERE excluded.hlc > reading_positions.hlc",
                params![novel.db_key(), serde_json::to_string(position)?, hlc],
            )?;
        }
        OpKind::Setting { key, value } => {
            transaction.execute(
                "INSERT INTO settings (key, value, hlc) VALUES (?1, ?2, ?3)
                 ON CONFLICT (key) DO UPDATE
                 SET value = excluded.value, hlc = excluded.hlc
                 WHERE excluded.hlc > settings.hlc",
                params![key, serde_json::to_string(value)?, hlc],
            )?;
        }
    }
    Ok(())
}
