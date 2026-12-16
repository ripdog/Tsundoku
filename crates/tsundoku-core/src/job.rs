//! Novel download-and-translate jobs.
//!
//! A job runs the whole pipeline for one novel URL: fetch metadata, download
//! chapters, scout character names, wait for an optional name review, and
//! translate. Everything is saved to the library; text files are optionally
//! written too. It runs on its own tokio task and reports everything it does as
//! [`JobEvent`]s, so any frontend (CLI, desktop, mobile) can render it.
//! The [`JobHandle`] pauses, resumes or cancels it, and answers name reviews.
//!
//! ```no_run
//! # async fn example(config: tsundoku_core::Config) -> Result<(), Box<dyn std::error::Error>> {
//! use tsundoku_core::ScraperRegistry;
//! use tsundoku_core::job::{self, JobEvent, JobSpec};
//! use tsundoku_store::{Library, SharedLibrary};
//!
//! let registry = ScraperRegistry::new(&config.scraping);
//! let library = SharedLibrary::new(Library::open(&config.library_path()?)?);
//! let spec = JobSpec::new("https://ncode.syosetu.com/n1234ab/");
//! let (handle, mut events) = job::spawn(config, registry, library, spec);
//! while let Some(event) = events.recv().await {
//!     if let JobEvent::NameReviewRequested { .. } = event {
//!         handle.complete_name_review();
//!     }
//! }
//! let outcome = handle.wait().await?;
//! # Ok(()) }
//! ```

mod error;
mod events;
mod gate;
pub(crate) mod output;
pub mod review;
mod runner;
pub mod status;

pub use error::JobError;
pub use events::{JobEvent, JobPhase, ScoutSkipReason};

use crate::config::{Config, TranslationMode};
use crate::llm::Session;
use crate::scrapers::ScraperRegistry;
use std::path::PathBuf;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tsundoku_store::SharedLibrary;

/// What a job should do.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct JobSpec {
    /// URL of the novel.
    pub url: String,
    /// First chapter to process (1-based). Defaults to the first chapter.
    pub start: Option<u32>,
    /// Last chapter to process (1-based, inclusive). Defaults to the last chapter.
    pub end: Option<u32>,
    /// Which of those chapters to scout and translate; all are downloaded.
    pub mode: TranslationMode,
    /// Name scouting behaviour.
    pub scout: ScoutOptions,
    /// Translate chapters again even if they already have a translation. The
    /// new translation is kept alongside the old ones and shown by default.
    pub retranslate: bool,
}

impl JobSpec {
    /// Creates a spec that translates the whole novel, with name scouting and review enabled.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            start: None,
            end: None,
            mode: TranslationMode::All,
            scout: ScoutOptions::default(),
            retranslate: false,
        }
    }

    /// A spec for one chapter the reader is about to need: no name review.
    pub fn next_chapter(url: impl Into<String>, number: u32) -> Self {
        let mut spec = Self::new(url);
        spec.start = Some(number);
        spec.end = Some(number);
        spec.scout.review = false;
        spec
    }

    /// Whether this job may translate chapter `number` of its novel.
    pub fn may_translate(&self, number: u32) -> bool {
        let start = self.start.unwrap_or(1);
        match self.mode {
            TranslationMode::Jit => number == start,
            TranslationMode::All => number >= start && self.end.is_none_or(|end| number <= end),
        }
    }
}

/// Name scouting behaviour for a job.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScoutOptions {
    /// Whether to scout chapters for character names at all.
    pub enabled: bool,
    /// How far into the novel to scout.
    pub limit: ScoutLimit,
    /// Whether to wait for a name review after scouting found new chapters.
    /// [`TranslationMode::Jit`] jobs never do.
    pub review: bool,
}

/// How far into a novel a job looks for names. A limit given to one job is remembered
/// with the novel, so that later jobs for its new chapters need not repeat it.
///
/// As data it is a number: the last chapter to scout, 0 for [`ScoutLimit::Lifted`], or
/// nothing for [`ScoutLimit::Remembered`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "Option<u32>", into = "Option<u32>")]
pub enum ScoutLimit {
    /// As far as an earlier job was told to; every chapter if none was.
    #[default]
    Remembered,
    /// Up to and including this chapter, from now on.
    Through(u32),
    /// Every chapter, forgetting an earlier limit.
    Lifted,
}

impl From<Option<u32>> for ScoutLimit {
    fn from(limit: Option<u32>) -> Self {
        match limit {
            None => Self::Remembered,
            Some(0) => Self::Lifted,
            Some(number) => Self::Through(number),
        }
    }
}

impl From<ScoutLimit> for Option<u32> {
    fn from(limit: ScoutLimit) -> Self {
        match limit {
            ScoutLimit::Remembered => None,
            ScoutLimit::Lifted => Some(0),
            ScoutLimit::Through(number) => Some(number),
        }
    }
}

impl Default for JobSpec {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl Default for ScoutOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            limit: ScoutLimit::Remembered,
            review: true,
        }
    }
}

/// Requested run state of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobControl {
    /// Keep working.
    Run,
    /// Finish in-flight chapters, then start no new ones until resumed.
    Pause,
    /// Stop as soon as possible, abandoning in-flight chapters.
    Cancel,
}

/// Summary of a finished job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOutcome {
    /// Folder holding the story's text files, if text files are enabled.
    pub story_dir: Option<PathBuf>,
    /// Chapters within the requested range that are now downloaded.
    pub chapters_downloaded: usize,
    /// Chapters translated by this run (excluding ones translated earlier).
    pub chapters_translated: usize,
}

/// Receiver of a job's events. Closes when the job finishes.
pub type JobEvents = mpsc::UnboundedReceiver<JobEvent>;

/// Starts a job on the current tokio runtime.
///
/// `config` should already have any per-run overrides applied (worker counts,
/// debug flags). Events start flowing immediately.
pub fn spawn(
    config: Config,
    registry: ScraperRegistry,
    library: SharedLibrary,
    spec: JobSpec,
) -> (JobHandle, JobEvents) {
    let (control, control_rx) = watch::channel(JobControl::Run);
    let (review, review_rx) = mpsc::unbounded_channel();
    let (events_tx, events_rx) = mpsc::unbounded_channel();
    let session = Session::new();
    let runner = runner::Runner {
        config,
        registry,
        library,
        spec,
        events: events_tx.into(),
        gate: gate::Gate::new(control_rx),
        review: review_rx,
        session: session.clone(),
    };
    let task = tokio::spawn(runner.run());
    (
        JobHandle {
            controller: JobController {
                control,
                review,
                session,
            },
            task,
        },
        events_rx,
    )
}

/// Controls a running job. Cheap to clone; every clone controls the same job.
#[derive(Debug, Clone)]
pub struct JobController {
    control: watch::Sender<JobControl>,
    review: mpsc::UnboundedSender<()>,
    /// The job's model requests; each uninterrupted stretch of work is one session.
    session: Session,
}

impl JobController {
    /// Pauses at the next chapter boundary. In-flight chapters finish first.
    pub fn pause(&self) {
        self.set(JobControl::Pause);
    }

    /// Resumes a paused job.
    pub fn resume(&self) {
        self.set(JobControl::Run);
    }

    /// Cancels the job, abandoning in-flight chapters. Work already saved is kept.
    pub fn cancel(&self) {
        self.set(JobControl::Cancel);
    }

    /// The most recently requested run state.
    pub fn control(&self) -> JobControl {
        *self.control.borrow()
    }

    /// Tells the job the user has finished editing the name review file.
    ///
    /// The job reloads the file. If it is invalid, the job emits
    /// [`JobEvent::NameReviewRejected`] and waits for this call again.
    pub fn complete_name_review(&self) {
        let _ = self.review.send(());
    }

    fn set(&self, control: JobControl) {
        // A cancelled job stays cancelled.
        self.control.send_if_modified(|current| {
            if *current == control || *current == JobControl::Cancel {
                false
            } else {
                // Before the job sees that it may go on. Work that was still finishing
                // when the job was paused belongs to the earlier session.
                if *current == JobControl::Pause && control == JobControl::Run {
                    self.session.renew();
                }
                *current = control;
                true
            }
        });
    }
}

/// A running job: control it, then [`wait`](JobHandle::wait) for the outcome.
///
/// Dropping the handle (and every [`JobController`]) while the job runs lets it
/// finish on its own; dropping them while it is paused or awaiting name review
/// cancels it, since nothing could resume it.
#[derive(Debug)]
pub struct JobHandle {
    controller: JobController,
    task: JoinHandle<Result<JobOutcome, JobError>>,
}

impl JobHandle {
    /// A controller for this job, usable while another task waits on it.
    pub fn controller(&self) -> JobController {
        self.controller.clone()
    }

    /// Pauses at the next chapter boundary. In-flight chapters finish first.
    pub fn pause(&self) {
        self.controller.pause();
    }

    /// Resumes a paused job.
    pub fn resume(&self) {
        self.controller.resume();
    }

    /// Cancels the job, abandoning in-flight chapters. Work already saved is kept.
    pub fn cancel(&self) {
        self.controller.cancel();
    }

    /// The most recently requested run state.
    pub fn control(&self) -> JobControl {
        self.controller.control()
    }

    /// Tells the job the user has finished editing the name review file.
    pub fn complete_name_review(&self) {
        self.controller.complete_name_review();
    }

    /// Waits for the job to finish.
    pub async fn wait(self) -> Result<JobOutcome, JobError> {
        self.task.await.unwrap_or_else(|error| {
            if error.is_panic() {
                Err(JobError::Panicked(error.to_string()))
            } else {
                Err(JobError::Cancelled)
            }
        })
    }
}
