//! Events reported by a running job.

use crate::llm::ProblemKind;
use crate::name_scout::NameScoutEvent;
use crate::translator::TranslationEvent;
use std::path::PathBuf;

/// Major stage of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The chapters not yet scouted come after the last one to scout.
    PastLimit {
        /// The last chapter to scout.
        limit: u32,
    },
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
        /// The novel's address, as the library keeps it. The job may have been
        /// given another form of it.
        url: String,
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
    /// The novel title is being translated, the first time the novel is seen.
    TranslatingFolderTitle,
    /// The novel's English title, from the library or just translated.
    NovelTitleTranslated {
        /// English title.
        title: String,
    },
    /// The story folder for text files was chosen (only when text files are enabled).
    StoryFolder {
        /// Folder name inside the output directory.
        name: String,
        /// True if the folder already existed.
        existing: bool,
    },
    /// These chapters were already in the library.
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
    /// These chapters have no translation, and this job leaves them that way:
    /// each is translated when the reader gets to it.
    ChaptersLeftForLater {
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
    /// A chapter was translated and saved to the library.
    ChapterTranslated {
        /// Chapter number.
        number: u32,
        /// Text file written inside the story folder, if text files are enabled.
        file: Option<String>,
    },
}

impl JobEvent {
    /// The problem this event reports, if it is one worth counting.
    pub fn problem(&self) -> Option<ProblemKind> {
        match self {
            JobEvent::Scout(NameScoutEvent::Notice(notice)) => notice.problem,
            JobEvent::Translation(TranslationEvent::Notice(notice)) => notice.problem,
            _ => None,
        }
    }
}
