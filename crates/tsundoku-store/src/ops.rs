//! The op log: every change to the library, as data.

use crate::clock::{DeviceId, Hlc};
use crate::model::{BlobHash, NovelKey, ReadingPosition, Segment, TranslationId};
use serde::{Deserialize, Serialize};

/// One recorded change. `(device, seq)` identifies it uniquely.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Op {
    /// Device that made the change.
    pub device: DeviceId,
    /// Per-device sequence number, starting at 1.
    pub seq: u64,
    /// When the change was made.
    pub hlc: Hlc,
    /// The change.
    pub kind: OpKind,
}

/// A change to the library. New variants may be added; old ones never change shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
#[non_exhaustive]
pub enum OpKind {
    /// Sets novel fields. Each present field is last-writer-wins.
    NovelInfo {
        /// Novel.
        novel: NovelKey,
        /// Original-language title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// English title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        translated_title: Option<String>,
        /// Source URL.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_url: Option<String>,
        /// One-shot flag.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        oneshot: Option<bool>,
    },
    /// Adds a revision of a chapter's original text (stored in blob `content`).
    SourceChapter {
        /// Novel.
        novel: NovelKey,
        /// Chapter number.
        number: u32,
        /// Original-language title.
        title: String,
        /// Download URL.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_url: Option<String>,
        /// Text blob.
        content: BlobHash,
    },
    /// Adds a translation (paragraphs stored as a JSON array in blob `content`).
    Translation {
        /// Id.
        id: TranslationId,
        /// Novel.
        novel: NovelKey,
        /// Chapter number.
        number: u32,
        /// Source revision translated.
        source: BlobHash,
        /// Translated title.
        title: String,
        /// Paragraphs blob.
        content: BlobHash,
        /// Paragraph alignment.
        alignment: Vec<Segment>,
        /// Model.
        model: String,
        /// Hash of the prompts used.
        prompt_hash: String,
        /// Whether paragraph markers were requested.
        paragraph_markers: bool,
    },
    /// Chooses which translation of a chapter to show. Last-writer-wins.
    PreferTranslation {
        /// Novel.
        novel: NovelKey,
        /// Chapter number.
        number: u32,
        /// Chosen translation.
        translation: TranslationId,
    },
    /// Adds votes, from the op's device, for rendering a name in English.
    NameVote {
        /// Novel.
        novel: NovelKey,
        /// Original-language name.
        original: String,
        /// English rendering.
        english: String,
        /// `given`, `family` or `unknown`.
        part: String,
        /// Votes to add.
        count: u32,
    },
    /// Sets a name by hand, or removes it when `english` is `None`. Last-writer-wins.
    NameOverride {
        /// Novel.
        novel: NovelKey,
        /// Original-language name.
        original: String,
        /// English rendering, or `None` to drop the name.
        english: Option<String>,
        /// `given`, `family` or `unknown`.
        part: String,
    },
    /// Marks chapters as scouted for names.
    ScoutCoverage {
        /// Novel.
        novel: NovelKey,
        /// Chapter numbers.
        numbers: Vec<u32>,
    },
    /// Sets the last chapter to scout for names in a novel, or lifts the limit when
    /// `limit` is `None`. Last-writer-wins.
    ScoutLimit {
        /// Novel.
        novel: NovelKey,
        /// Last chapter to scout.
        limit: Option<u32>,
    },
    /// Records the reading position in a novel. Last-writer-wins.
    ReadingPosition {
        /// Novel.
        novel: NovelKey,
        /// Position.
        position: ReadingPosition,
    },
    /// Sets a shared setting, such as an API model or prompt. Last-writer-wins per key.
    Setting {
        /// Dotted key, e.g. `api.model`.
        key: String,
        /// The value; `null` clears it.
        value: serde_json::Value,
    },
}

impl OpKind {
    /// Blobs this op refers to, which must be present before it is applied.
    pub fn blobs(&self) -> Vec<&BlobHash> {
        match self {
            OpKind::SourceChapter { content, .. } => vec![content],
            OpKind::Translation {
                content, source, ..
            } => vec![content, source],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_serialise_with_a_tag_and_omit_unset_fields() {
        let kind = OpKind::NovelInfo {
            novel: NovelKey::new("syosetu", "n1"),
            title: Some("題".to_string()),
            translated_title: None,
            source_url: None,
            oneshot: None,
        };
        let json = serde_json::to_value(&kind).unwrap();
        assert_eq!(json["op"], "novel_info");
        assert!(json.get("translated_title").is_none());
        assert_eq!(serde_json::from_value::<OpKind>(json).unwrap(), kind);
    }
}
