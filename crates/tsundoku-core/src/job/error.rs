//! Errors that end a job.

use crate::error::{ConfigError, NameMappingError, ScraperError, TranslationError};
use thiserror::Error;

/// Why a job stopped before finishing.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum JobError {
    /// The configuration is missing something the job needs.
    #[error("Invalid configuration")]
    Config(#[source] ConfigError),

    /// No scraper handles the URL.
    #[error("No scraper found for URL: {0}")]
    UnsupportedUrl(String),

    /// Fetching novel metadata failed.
    #[error("Failed to fetch novel info")]
    NovelInfo(#[source] ScraperError),

    /// Fetching the chapter list failed.
    #[error("Failed to fetch chapter list")]
    ChapterList(#[source] ScraperError),

    /// The requested chapter range is invalid for this novel.
    #[error("{0}")]
    InvalidRange(String),

    /// Downloading a chapter failed.
    #[error("Failed to download chapter {chapter}")]
    Download {
        /// Chapter number.
        chapter: u32,
        /// Underlying scraper error.
        #[source]
        source: ScraperError,
    },

    /// Loading the novel's name mapping failed.
    #[error("Failed to initialize name mapping store")]
    NameMappingLoad(#[source] NameMappingError),

    /// Saving the novel's name mapping failed.
    #[error("Failed to save name mapping")]
    NameMappingSave(#[source] NameMappingError),

    /// Name scouting a chapter failed.
    #[error("Failed to scout names for chapter {chapter}")]
    Scout {
        /// Chapter number.
        chapter: u32,
        /// Underlying API error.
        #[source]
        source: TranslationError,
    },

    /// Translating the novel title for its folder name failed.
    #[error("Failed to translate title for folder name")]
    FolderTitle(#[source] TranslationError),

    /// Translating a chapter title failed.
    #[error("Failed to translate title for chapter {chapter}")]
    TranslateTitle {
        /// Chapter number.
        chapter: u32,
        /// Underlying API error.
        #[source]
        source: TranslationError,
    },

    /// Translating chapter content failed.
    #[error("Failed to translate chapter {chapter}")]
    Translate {
        /// Chapter number.
        chapter: u32,
        /// Underlying API error.
        #[source]
        source: TranslationError,
    },

    /// Reading or writing story files failed.
    #[error("{context}")]
    Io {
        /// What was being done.
        context: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The job was cancelled.
    #[error("Job cancelled")]
    Cancelled,

    /// The job's task panicked.
    #[error("Job panicked: {0}")]
    Panicked(String),
}

impl JobError {
    /// Wraps an I/O error with a description of what was being done.
    pub(crate) fn io(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> Self {
        let context = context.into();
        move |source| Self::Io { context, source }
    }
}
