//! Events reported by a running job.

use crate::name_scout::NameScoutEvent;
use crate::translator::TranslationEvent;
use std::path::PathBuf;

/// Major stage of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobPhase {
    /// Resolving the scraper, novel info and chapter list.
    Preparing,
    /// Downloading original chapters.
    Downloading,
    /// Scouting chapters for character names.
    Scouting,
    /// Waiting for the user to review the name mapping.
    AwaitingNameReview,
    /// Translating chapters.
    Translating,
}

/// Why name scouting did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScoutSkipReason {
    /// Scouting is disabled for this job.
    Disabled,
    /// Every chapter in range was already scouted.
    AllCovered,
}

/// Something a job did, in the order it happened.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum JobEvent {
    /// A new stage started.
    PhaseStarted(JobPhase),
    /// A scraper was chosen for the URL.
    ScraperSelected {
        /// Human-readable scraper name.
        name: &'static str,
    },
    /// Novel metadata was fetched.
    NovelFound {
        /// Original-language title.
        title: String,
        /// Platform identifier.
        novel_id: String,
    },
    /// The chapter list was fetched.
    ChapterListFetched {
        /// Number of chapters, or `None` for a one-shot story.
        chapters: Option<usize>,
    },
    /// The chapter range to process was settled (multi-chapter stories only).
    RangeSelected {
        /// First chapter.
        start: u32,
        /// Last chapter, inclusive.
        end: u32,
        /// Total chapters in the novel.
        total: u32,
    },
    /// The novel's name mapping was loaded.
    NameMappingLoaded {
        /// Names known.
        names: usize,
        /// Chapters already scouted.
        covered_chapters: usize,
    },
    /// No story folder exists yet, so the title is being translated to name one.
    TranslatingFolderTitle,
    /// The story folder was chosen.
    StoryFolder {
        /// Folder name inside the output directory.
        name: String,
        /// True if the folder already existed.
        existing: bool,
    },
    /// These chapters were already downloaded and were loaded from disk.
    ChaptersAlreadyDownloaded {
        /// Chapter numbers.
        chapters: Vec<u32>,
    },
    /// A chapter download started.
    ChapterDownloading {
        /// Chapter number.
        number: u32,
        /// Original-language title.
        title: String,
    },
    /// A chapter was downloaded and saved.
    ChapterDownloaded {
        /// Chapter number.
        number: u32,
        /// Length in characters.
        chars: usize,
    },
    /// No chapters in the range could be processed, so the job ends early.
    NoChapters,
    /// Name scouting did not run.
    ScoutSkipped(ScoutSkipReason),
    /// Name scouting started.
    ScoutStarted {
        /// Chapters to scout.
        chapters: usize,
        /// Concurrent workers.
        workers: usize,
    },
    /// Live name scouting progress or a notice.
    Scout(NameScoutEvent),
    /// A chapter was scouted and its names recorded.
    ChapterScouted {
        /// Chapter number.
        number: u32,
        /// Names found in the chapter.
        names_found: usize,
    },
    /// Name scouting finished.
    ScoutFinished {
        /// Names now in the mapping.
        total_names: usize,
    },
    /// The job is waiting for the user to review the name mapping file.
    ///
    /// Answer with [`super::JobHandle::complete_name_review`].
    NameReviewRequested {
        /// The name mapping file to edit.
        names_file: PathBuf,
    },
    /// The edited name mapping file could not be loaded; the job is still waiting.
    NameReviewRejected {
        /// Why the file was rejected.
        error: String,
    },
    /// The edited name mapping was loaded.
    NameReviewAccepted,
    /// Translation started.
    TranslationStarted {
        /// Chapters to translate.
        chapters: usize,
        /// Concurrent workers.
        workers: usize,
    },
    /// These chapters were already translated and are skipped.
    ChaptersAlreadyTranslated {
        /// Chapter numbers.
        chapters: Vec<u32>,
    },
    /// A worker started translating a chapter.
    ChapterTranslating {
        /// Worker slot.
        worker: usize,
        /// Chapter number.
        number: u32,
        /// Original-language title.
        title: String,
    },
    /// Live translation progress or a notice.
    Translation(TranslationEvent),
    /// A chapter was translated and saved.
    ChapterTranslated {
        /// Chapter number.
        number: u32,
        /// File name inside the story folder.
        file: String,
    },
}
