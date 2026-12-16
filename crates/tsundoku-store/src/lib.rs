//! Tsundoku's library: a local SQLite store of novels, source chapters,
//! translations, character names and reading progress.
//!
//! # Sync-ready by construction
//!
//! Every change is recorded as an [`Op`] in an append-only log and then
//! applied to the tables, which are only a materialised view of the log.
//! Remote ops (from other devices, once sync exists) go through the same
//! [`Library::apply_remote`] path. Every merge rule is commutative and
//! idempotent, so devices converge whatever order ops arrive in:
//!
//! - Source chapters and translations are immutable and content-addressed.
//! - Novel fields, preferred translations, name overrides, scout limits and
//!   reading positions are last-writer-wins by [`Hlc`].
//! - Name votes are per-device counters, merged by summing.
//! - Scout coverage is a grow-only set.
//!
//! Large text lives in content-addressed blobs that ops refer to by hash.

#![warn(missing_docs)]

mod clock;
mod error;
mod library;
mod model;
mod ops;
mod schema;
mod shared;

pub use clock::{DeviceId, Hlc};
pub use error::StoreError;
pub use library::Library;
pub use model::{
    BlobHash, ChapterSummary, NameChoice, NewTranslation, Novel, NovelActivity, NovelKey,
    ReadingPosition, Segment, SourceChapter, Translation, TranslationId, TranslationSummary,
};
pub use ops::{Op, OpKind};
pub use shared::SharedLibrary;
