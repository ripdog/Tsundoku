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
mod runner;

pub use error::JobError;
pub use events::{JobEvent, JobPhase, ScoutSkipReason};

use crate::config::Config;
use crate::scrapers::ScraperRegistry;
use std::path::PathBuf;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tsundoku_store::SharedLibrary;

/// What a job should do.
#[derive(Debug, Clone, PartialEq)]
pub struct JobSpec {
    /// URL of the novel.
    pub url: String,
    /// First chapter to process (1-based). Defaults to the first chapter.
    pub start: Option<u32>,
    /// Last chapter to process (1-based, inclusive). Defaults to the last chapter.
    pub end: Option<u32>,
    /// Name scouting behaviour.
    pub scout: ScoutOptions,
    /// Translate chapters again even if they already have a translation. The
    /// new translation is kept alongside the old ones and shown by default.
    pub retranslate: bool,
}

impl JobSpec {
    /// Creates a spec for the whole novel, with name scouting and review enabled.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            start: None,
            end: None,
            scout: ScoutOptions::default(),
            retranslate: false,
        }
    }
}

/// Name scouting behaviour for a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoutOptions {
    /// Whether to scout chapters for character names at all.
    pub enabled: bool,
    /// Only scout chapters up to and including this number.
    pub limit: Option<u32>,
    /// Whether to wait for a name review after scouting found new chapters.
    pub review: bool,
}

impl Default for ScoutOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            limit: None,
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

/// Controls a running job.
///
/// Dropping the handle does not stop the job, but a job that is paused or
/// waiting for a name review when its handle is dropped is cancelled, since
/// nothing could resume it.
#[derive(Debug)]
pub struct JobHandle {
    control: watch::Sender<JobControl>,
    review: mpsc::UnboundedSender<()>,
    task: JoinHandle<Result<JobOutcome, JobError>>,
}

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
    let runner = runner::Runner {
        config,
        registry,
        library,
        spec,
        events: events_tx.into(),
        gate: gate::Gate::new(control_rx),
        review: review_rx,
    };
    let task = tokio::spawn(runner.run());
    (
        JobHandle {
            control,
            review,
            task,
        },
        events_rx,
    )
}

impl JobHandle {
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

    /// Tells the job the user has finished editing the name mapping file.
    ///
    /// The job reloads the file. If it is invalid, the job emits
    /// [`JobEvent::NameReviewRejected`] and waits for this call again.
    pub fn complete_name_review(&self) {
        let _ = self.review.send(());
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

    fn set(&self, control: JobControl) {
        // A cancelled job stays cancelled.
        self.control.send_if_modified(|current| {
            if *current == control || *current == JobControl::Cancel {
                false
            } else {
                *current = control;
                true
            }
        });
    }
}
