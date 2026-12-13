//! Library data types.

use crate::clock::{DeviceId, Hlc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::Range;

/// Identifies a novel across devices: the scraper's site id and the site's novel id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NovelKey {
    /// Scraper id, e.g. `syosetu`.
    pub site: String,
    /// The site's identifier for the novel, e.g. `n9669bk`.
    pub source_id: String,
}

impl NovelKey {
    /// Creates a key.
    pub fn new(site: impl Into<String>, source_id: impl Into<String>) -> Self {
        Self {
            site: site.into(),
            source_id: source_id.into(),
        }
    }

    /// Single-column database form.
    pub(crate) fn db_key(&self) -> String {
        format!("{}:{}", self.site, self.source_id)
    }
}

impl fmt::Display for NovelKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.site, self.source_id)
    }
}

/// Content hash of a blob (BLAKE3, hex).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlobHash(String);

impl BlobHash {
    /// Hashes `data`.
    pub fn of(data: &[u8]) -> Self {
        Self(blake3::hash(data).to_hex().to_string())
    }

    /// The hash as hex text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn from_stored(hash: String) -> Self {
        Self(hash)
    }
}

impl fmt::Display for BlobHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Unique id of one translation of one chapter revision.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TranslationId(String);

impl TranslationId {
    /// Generates a new random id.
    pub fn generate() -> Self {
        Self(uuid::Uuid::new_v4().simple().to_string())
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// An id given as text, such as one a user interface handed back.
    pub fn from_text(id: &str) -> Self {
        Self(id.to_string())
    }

    pub(crate) fn from_stored(id: String) -> Self {
        Self(id)
    }
}

impl fmt::Display for TranslationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Links a range of source paragraphs to the translated paragraphs that render
/// them. Ranges are half-open paragraph indices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// Source paragraph (line) indices.
    pub source: Range<u32>,
    /// Translated paragraph indices.
    pub target: Range<u32>,
}

/// A novel in the library.
#[derive(Debug, Clone, PartialEq)]
pub struct Novel {
    /// Identity.
    pub key: NovelKey,
    /// Original-language title, once known.
    pub title: Option<String>,
    /// English title, once translated.
    pub translated_title: Option<String>,
    /// URL the novel was fetched from.
    pub source_url: Option<String>,
    /// Whether the story is a single-chapter one-shot.
    pub oneshot: Option<bool>,
}

/// When things last happened to a novel, in milliseconds since the Unix epoch
/// (from the library's own timestamps, so the same on every device).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NovelActivity {
    /// When it entered the library: its first downloaded chapter, or its
    /// details if it has no chapters yet.
    pub added_ms: Option<u64>,
    /// When a chapter was last translated.
    pub translated_ms: Option<u64>,
    /// When the reading position last moved.
    pub read_ms: Option<u64>,
}

/// One revision of a chapter's original text.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceChapter {
    /// Novel.
    pub novel: NovelKey,
    /// Chapter number (1-based).
    pub number: u32,
    /// Original-language title.
    pub title: String,
    /// URL the chapter was downloaded from.
    pub source_url: Option<String>,
    /// Hash of the text; identifies this revision.
    pub revision: BlobHash,
    /// The text. Paragraphs are its lines.
    pub text: String,
}

impl SourceChapter {
    /// The chapter's paragraphs: its lines, including empty spacer lines.
    pub fn paragraphs(&self) -> Vec<&str> {
        split_paragraphs(&self.text)
    }
}

/// Splits source text into paragraphs (lines), tolerating `\r\n`.
pub(crate) fn split_paragraphs(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Overview of one chapter for listings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterSummary {
    /// Chapter number.
    pub number: u32,
    /// Original-language title of the newest revision.
    pub title: String,
    /// Translations of any revision of this chapter.
    pub translations: usize,
    /// Where the newest revision was downloaded from.
    pub source_url: Option<String>,
}

/// A translation to add to the library.
#[derive(Debug, Clone, PartialEq)]
pub struct NewTranslation {
    /// Novel.
    pub novel: NovelKey,
    /// Chapter number.
    pub number: u32,
    /// Source revision that was translated.
    pub source: BlobHash,
    /// Translated chapter title.
    pub title: String,
    /// Translated paragraphs.
    pub paragraphs: Vec<String>,
    /// How translated paragraphs map to source paragraphs.
    pub alignment: Vec<Segment>,
    /// Model that produced it.
    pub model: String,
    /// Hash of the prompts used, to tell prompt changes apart.
    pub prompt_hash: String,
    /// Whether paragraph markers were requested.
    pub paragraph_markers: bool,
}

/// Metadata of a stored translation.
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationSummary {
    /// Id.
    pub id: TranslationId,
    /// Chapter number.
    pub number: u32,
    /// Source revision translated.
    pub source: BlobHash,
    /// Translated title.
    pub title: String,
    /// Model used.
    pub model: String,
    /// Device that produced it.
    pub device: DeviceId,
    /// When it was produced.
    pub created: Hlc,
}

/// A stored translation with its text.
#[derive(Debug, Clone, PartialEq)]
pub struct Translation {
    /// Metadata.
    pub summary: TranslationSummary,
    /// Translated paragraphs.
    pub paragraphs: Vec<String>,
    /// How translated paragraphs map to source paragraphs.
    pub alignment: Vec<Segment>,
}

impl Translation {
    /// The source position matching translated paragraph `paragraph`, `fraction`
    /// of the way through it. Positions are `(paragraph index, fraction in 0..1)`.
    ///
    /// Paragraph-aligned segments map one to one; chunk-aligned segments map
    /// proportionally. Returns `None` if the translation has no alignment.
    pub fn source_position(&self, paragraph: u32, fraction: f32) -> Option<(u32, f32)> {
        map_position(
            self.alignment.iter().map(|s| (&s.target, &s.source)),
            paragraph,
            fraction,
        )
    }

    /// The translated position matching source paragraph `paragraph`, `fraction`
    /// of the way through it. A source line outside every segment (such as a
    /// blank line) maps to the start of the next segment.
    pub fn target_position(&self, paragraph: u32, fraction: f32) -> Option<(u32, f32)> {
        map_position(
            self.alignment.iter().map(|s| (&s.source, &s.target)),
            paragraph,
            fraction,
        )
    }
}

/// Maps a position through `(from, to)` range pairs, which are in order.
fn map_position<'a>(
    pairs: impl Iterator<Item = (&'a Range<u32>, &'a Range<u32>)>,
    index: u32,
    fraction: f32,
) -> Option<(u32, f32)> {
    let fraction = fraction.clamp(0.0, 1.0);
    let mut last: Option<&Range<u32>> = None;
    for (from, to) in pairs {
        if to.is_empty() {
            continue;
        }
        if from.contains(&index) {
            let through = ((index - from.start) as f32 + fraction) / from.len() as f32;
            let scaled = through * to.len() as f32;
            let offset = (scaled.floor() as u32).min(to.len() as u32 - 1);
            return Some((to.start + offset, (scaled - offset as f32).clamp(0.0, 1.0)));
        }
        if from.start > index {
            return Some((to.start, 0.0));
        }
        last = Some(to);
    }
    last.map(|to| (to.end - 1, 1.0))
}

/// The effective English rendering of one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameChoice {
    /// English rendering.
    pub english: String,
    /// `given`, `family` or `unknown`.
    pub part: String,
    /// Total votes for this rendering (0 for a manual override).
    pub votes: u32,
    /// Whether the user set it by hand.
    pub manual: bool,
}

/// Where a reader is in a novel, independent of language, font size and screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingPosition {
    /// Chapter number.
    pub number: u32,
    /// Source paragraph index the reader is at.
    pub paragraph: u32,
    /// How far through that paragraph, 0.0–1.0.
    pub fraction: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translation(alignment: Vec<Segment>) -> Translation {
        Translation {
            summary: TranslationSummary {
                id: TranslationId("t".into()),
                number: 1,
                source: BlobHash("h".into()),
                title: String::new(),
                model: String::new(),
                device: crate::clock::DeviceId::from_stored("d".into()),
                created: "0000000000000000-00000000-d".parse().unwrap(),
            },
            paragraphs: Vec::new(),
            alignment,
        }
    }

    fn segment(source: Range<u32>, target: Range<u32>) -> Segment {
        Segment { source, target }
    }

    #[test]
    fn paragraph_alignment_maps_one_to_one_keeping_fraction() {
        // Source lines 0, 2, 3 (line 1 blank) became paragraphs 0, 1, 2.
        let t = translation(vec![
            segment(0..1, 0..1),
            segment(2..3, 1..2),
            segment(3..4, 2..3),
        ]);
        assert_eq!(t.source_position(1, 0.25), Some((2, 0.25)));
        assert_eq!(t.target_position(3, 0.5), Some((2, 0.5)));
        // The blank line jumps to the next paragraph.
        assert_eq!(t.target_position(1, 0.7), Some((1, 0.0)));
        // Past the end stays on the last paragraph.
        assert_eq!(t.target_position(9, 0.0), Some((2, 1.0)));
    }

    #[test]
    fn chunk_alignment_maps_proportionally() {
        // Four source lines rendered as two paragraphs.
        let t = translation(vec![segment(0..4, 0..2)]);
        assert_eq!(t.target_position(0, 0.0), Some((0, 0.0)));
        assert_eq!(t.target_position(1, 0.0), Some((0, 0.5)));
        assert_eq!(t.target_position(3, 0.5), Some((1, 0.75)));
        assert_eq!(t.source_position(1, 0.5), Some((3, 0.0)));
        assert_eq!(translation(Vec::new()).source_position(0, 0.0), None);
    }
}
