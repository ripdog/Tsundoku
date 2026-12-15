//! A persistent queue that runs jobs one at a time.
//!
//! Entries survive restarts: the queue is saved to a JSON file after every
//! change. A job that was running when the app quit starts again from the
//! top, which is cheap because jobs skip work already in the library.

use crate::config::Config;
use crate::error::ConfigError;
use crate::job::status::JobStatus;
use crate::job::{self, JobController, JobError, JobEvent, JobSpec};
use crate::llm::ProblemKind;
use crate::progress::Reporter;
use crate::scrapers::ScraperRegistry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use thiserror::Error;
use tokio::sync::Notify;
use tsundoku_store::SharedLibrary;

/// Finished entries kept in the queue; older ones are dropped.
const MAX_FINISHED: usize = 50;

/// Identifies a queue entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct QueueId(pub u64);

/// Where an entry is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EntryState {
    /// Will run when the jobs ahead of it are done.
    Waiting,
    /// Put on hold; will not run until resumed.
    Held,
    /// Running.
    Running,
    /// Running, but paused at a chapter boundary.
    Paused,
    /// Running, waiting for the user to review names.
    NeedsReview,
    /// Finished successfully.
    Done,
    /// Stopped with an error.
    Failed,
    /// Cancelled by the user.
    Cancelled,
}

impl EntryState {
    /// Whether the job is running (possibly paused or awaiting review).
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Paused | Self::NeedsReview)
    }

    /// Whether the entry is finished, one way or another.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// One job in the queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueEntry {
    /// Identifier.
    pub id: QueueId,
    /// What to do.
    pub spec: JobSpec,
    /// Where it is in its life.
    pub state: EntryState,
    /// The novel's original title, once known.
    #[serde(default)]
    pub title: Option<String>,
    /// The novel's English title, once known.
    #[serde(default)]
    pub translated_title: Option<String>,
    /// Problems met so far (retries, refusals and the like), by kind. Kept
    /// across restarts; cleared when the job is retried.
    #[serde(default)]
    pub problems: BTreeMap<ProblemKind, u32>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Chapters downloaded or loaded, once done.
    #[serde(default)]
    pub chapters_downloaded: usize,
    /// Chapters translated, once done.
    #[serde(default)]
    pub chapters_translated: usize,
    /// Live progress while active (not saved).
    #[serde(skip)]
    pub status: JobStatus,
}

impl QueueEntry {
    /// Whether the job is for the novel at `url`.
    pub fn is_for(&self, url: &str) -> bool {
        let same = |other: &str| other.trim_end_matches('/') == url.trim_end_matches('/');
        same(&self.spec.url) || self.status.novel_url.as_deref().is_some_and(same)
    }

    /// Whether the job is running, or waiting its turn, and so will get somewhere
    /// without the user resuming it.
    pub fn is_under_way(&self) -> bool {
        matches!(
            self.state,
            EntryState::Waiting | EntryState::Running | EntryState::NeedsReview
        )
    }

    /// Puts a finished entry back in line.
    fn restart(&mut self) {
        self.state = EntryState::Waiting;
        self.error = None;
        self.problems.clear();
        self.status = JobStatus::default();
    }
}

/// Something changed in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum QueueEvent {
    /// Entries were added, removed or changed state.
    EntriesChanged,
    /// An active entry's live progress changed.
    Progress(QueueId),
}

/// Why the queue could not be opened.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum QueueError {
    /// The saved queue could not be read.
    #[error("Failed to read the job queue from {}", path.display())]
    Load {
        /// The queue file.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The saved queue is not valid.
    #[error("The job queue in {} is invalid", path.display())]
    Parse {
        /// The queue file.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: serde_json::Error,
    },
}

/// Loads the configuration each job runs with, so settings changes apply to the next job.
pub type ConfigLoader = Arc<dyn Fn() -> Result<Config, ConfigError> + Send + Sync>;

/// Builds the scrapers for a job from its configuration.
pub type RegistryFactory = Arc<dyn Fn(&Config) -> ScraperRegistry + Send + Sync>;

/// What a queue needs to run jobs.
#[derive(Clone)]
pub struct QueueSetup {
    /// File the queue is saved to; `None` keeps it in memory only.
    pub path: Option<PathBuf>,
    /// The library jobs write to.
    pub library: SharedLibrary,
    /// Loads the configuration for each job.
    pub load_config: ConfigLoader,
    /// Builds the scrapers for each job.
    pub registry: RegistryFactory,
    /// Told about every change.
    pub events: Reporter<QueueEvent>,
}

impl QueueSetup {
    /// A setup using the config file and the built-in scrapers.
    pub fn new(
        path: Option<PathBuf>,
        library: SharedLibrary,
        events: Reporter<QueueEvent>,
    ) -> Self {
        Self {
            path,
            library,
            load_config: Arc::new(Config::load),
            registry: Arc::new(|config: &Config| ScraperRegistry::new(&config.scraping)),
            events,
        }
    }
}

/// A queue of jobs, run one at a time. Cheap to clone.
#[derive(Clone)]
pub struct JobQueue {
    shared: Arc<Shared>,
}

struct Shared {
    setup: QueueSetup,
    data: Mutex<Data>,
    wake: Notify,
    /// Serialises saves; holds the version last written.
    saved: Mutex<u64>,
}

#[derive(Default)]
struct Data {
    entries: Vec<QueueEntry>,
    next_id: u64,
    version: u64,
    controller: Option<(QueueId, JobController)>,
}

impl Data {
    /// Adds a waiting entry at the end.
    fn push(&mut self, spec: JobSpec) -> QueueId {
        self.next_id += 1;
        let id = QueueId(self.next_id);
        self.entries.push(QueueEntry {
            id,
            spec,
            state: EntryState::Waiting,
            title: None,
            translated_title: None,
            problems: BTreeMap::new(),
            error: None,
            chapters_downloaded: 0,
            chapters_translated: 0,
            status: JobStatus::default(),
        });
        id
    }

    fn entry(&mut self, id: QueueId) -> Option<&mut QueueEntry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    fn controller(&self, id: QueueId) -> Option<&JobController> {
        self.controller
            .as_ref()
            .filter(|(running, _)| *running == id)
            .map(|(_, controller)| controller)
    }
}

/// The queue file's contents.
#[derive(Serialize, Deserialize)]
struct Saved {
    next_id: u64,
    entries: Vec<QueueEntry>,
}

impl JobQueue {
    /// Opens the queue, restoring saved entries, and starts running jobs on the
    /// current tokio runtime. Entries that were running start again.
    pub fn open(setup: QueueSetup) -> Result<Self, QueueError> {
        let mut data = Data::default();
        if let Some(path) = &setup.path
            && let Some(saved) = load(path)?
        {
            data.next_id = saved.next_id;
            data.entries = saved.entries;
        }
        for entry in &mut data.entries {
            entry.state = match entry.state {
                EntryState::Running | EntryState::NeedsReview => EntryState::Waiting,
                EntryState::Paused => EntryState::Held,
                state => state,
            };
        }

        let shared = Arc::new(Shared {
            setup,
            data: Mutex::new(data),
            wake: Notify::new(),
            saved: Mutex::new(0),
        });
        tokio::spawn(run(Arc::clone(&shared)));
        Ok(Self { shared })
    }

    /// A snapshot of every entry, in queue order.
    pub fn entries(&self) -> Vec<QueueEntry> {
        self.shared.lock().entries.clone()
    }

    /// Adds a job to the end of the queue.
    pub fn enqueue(&self, spec: JobSpec) -> QueueId {
        let id = self.shared.change(|data| data.push(spec));
        self.shared.wake.notify_one();
        id
    }

    /// Makes sure chapter `number` of the novel at `url` gets translated for the
    /// reader. Adds a job with `spec` unless an unfinished one may translate the
    /// chapter already. If such a job failed it is tried again; if the user
    /// cancelled it, it stays cancelled. Returns whether a job was started.
    pub fn ensure_chapter(&self, url: &str, number: u32, spec: JobSpec) -> bool {
        let started = self.shared.change(|data| {
            if data.entries.iter().any(|entry| {
                !entry.state.is_finished() && entry.is_for(url) && entry.spec.may_translate(number)
            }) {
                return false;
            }
            // The newest job for just this chapter says how the last try went.
            match data
                .entries
                .iter_mut()
                .rev()
                .find(|entry| entry.spec == spec)
            {
                Some(entry) if entry.state == EntryState::Cancelled => false,
                Some(entry) if entry.state == EntryState::Failed => {
                    entry.restart();
                    true
                }
                _ => {
                    data.push(spec);
                    true
                }
            }
        });
        if started {
            self.shared.wake.notify_one();
        }
        started
    }

    /// Holds a waiting entry, or pauses a running one at the next chapter boundary.
    pub fn pause(&self, id: QueueId) {
        self.shared.change(|data| {
            let controller = data.controller(id).cloned();
            let Some(entry) = data.entry(id) else { return };
            match entry.state {
                EntryState::Waiting => entry.state = EntryState::Held,
                EntryState::Running | EntryState::NeedsReview => {
                    entry.state = EntryState::Paused;
                    if let Some(controller) = controller {
                        controller.pause();
                    }
                }
                _ => {}
            }
        });
    }

    /// Releases a held entry, or resumes a paused one.
    pub fn resume(&self, id: QueueId) {
        self.shared.change(|data| {
            let controller = data.controller(id).cloned();
            let Some(entry) = data.entry(id) else { return };
            match entry.state {
                EntryState::Held => entry.state = EntryState::Waiting,
                EntryState::Paused => {
                    entry.state = if entry.status.review_file.is_some() {
                        EntryState::NeedsReview
                    } else {
                        EntryState::Running
                    };
                    if let Some(controller) = controller {
                        controller.resume();
                    }
                }
                _ => {}
            }
        });
        self.shared.wake.notify_one();
    }

    /// Cancels an entry. A running job stops promptly; work it saved is kept.
    pub fn cancel(&self, id: QueueId) {
        self.shared.change(|data| {
            if let Some(controller) = data.controller(id) {
                controller.cancel();
                return;
            }
            if let Some(entry) = data.entry(id)
                && !entry.state.is_finished()
            {
                entry.state = EntryState::Cancelled;
            }
        });
    }

    /// Puts a finished entry back in the queue.
    pub fn retry(&self, id: QueueId) {
        self.shared.change(|data| {
            if let Some(entry) = data.entry(id)
                && entry.state.is_finished()
            {
                entry.restart();
            }
        });
        self.shared.wake.notify_one();
    }

    /// Removes an entry that is not running.
    pub fn remove(&self, id: QueueId) {
        self.shared.change(|data| {
            data.entries
                .retain(|entry| entry.id != id || entry.state.is_active());
        });
    }

    /// Removes every finished entry.
    pub fn clear_finished(&self) {
        self.shared.change(|data| {
            data.entries.retain(|entry| !entry.state.is_finished());
        });
    }

    /// Tells a job waiting for a name review that the review file is ready.
    pub fn complete_review(&self, id: QueueId) {
        if let Some(controller) = self.shared.lock().controller(id) {
            controller.complete_name_review();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies a change to the entries, saves them, and reports it.
    fn change<R>(&self, change: impl FnOnce(&mut Data) -> R) -> R {
        let (result, saved) = {
            let mut data = self.lock();
            let result = change(&mut data);
            trim_finished(&mut data.entries);
            data.version += 1;
            let saved = Saved {
                next_id: data.next_id,
                entries: data.entries.clone(),
            };
            (result, (data.version, saved))
        };
        self.save(saved);
        self.setup.events.report(QueueEvent::EntriesChanged);
        result
    }

    /// Writes the queue, unless a newer version was already written.
    fn save(&self, (version, saved): (u64, Saved)) {
        let Some(path) = &self.setup.path else { return };
        let mut last = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        if *last >= version {
            return;
        }
        *last = version;
        // A failed save only loses queue state across a restart; never stop jobs for it.
        let _ = write(path, &saved);
    }
}

/// Drops the oldest finished entries beyond the limit.
fn trim_finished(entries: &mut Vec<QueueEntry>) {
    let finished = entries
        .iter()
        .filter(|entry| entry.state.is_finished())
        .count();
    let mut excess = finished.saturating_sub(MAX_FINISHED);
    entries.retain(|entry| {
        if excess > 0 && entry.state.is_finished() {
            excess -= 1;
            false
        } else {
            true
        }
    });
}

fn load(path: &Path) -> Result<Option<Saved>, QueueError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(QueueError::Load {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|source| QueueError::Parse {
            path: path.to_path_buf(),
            source,
        })
}

fn write(path: &Path, saved: &Saved) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(saved)?)?;
    std::fs::rename(&temporary, path)
}

/// Formats an error with its causes, as one line.
pub fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        // Many errors already include their source's message; don't repeat it.
        let cause_text = cause.to_string();
        if !text.ends_with(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

/// Runs waiting entries one at a time, forever.
async fn run(shared: Arc<Shared>) {
    loop {
        let next = shared.change(|data| {
            if data.entries.iter().any(|entry| entry.state.is_active()) {
                return None;
            }
            let entry = data
                .entries
                .iter_mut()
                .find(|entry| entry.state == EntryState::Waiting)?;
            entry.state = EntryState::Running;
            entry.error = None;
            entry.status = JobStatus::default();
            Some((entry.id, entry.spec.clone()))
        });
        let Some((id, spec)) = next else {
            shared.wake.notified().await;
            continue;
        };
        run_entry(&shared, id, spec).await;
    }
}

async fn run_entry(shared: &Arc<Shared>, id: QueueId, spec: JobSpec) {
    let load_config = Arc::clone(&shared.setup.load_config);
    let config = match tokio::task::spawn_blocking(move || load_config()).await {
        Ok(Ok(config)) => config,
        Ok(Err(error)) => {
            finish(shared, id, Err(error_chain(&JobError::Config(error))), 0, 0);
            return;
        }
        Err(error) => {
            finish(
                shared,
                id,
                Err(format!("Failed to load the configuration: {error}")),
                0,
                0,
            );
            return;
        }
    };
    let registry = (shared.setup.registry)(&config);

    let (handle, mut events) = {
        let mut data = shared.lock();
        let Some(state) = data.entry(id).map(|entry| entry.state) else {
            return;
        };
        if state == EntryState::Cancelled {
            return;
        }
        let (handle, events) = job::spawn(config, registry, shared.setup.library.clone(), spec);
        if state == EntryState::Paused {
            handle.pause();
        }
        data.controller = Some((id, handle.controller()));
        (handle, events)
    };

    while let Some(event) = events.recv().await {
        let state_changed = {
            let mut data = shared.lock();
            let paused = data
                .controller(id)
                .is_some_and(|controller| controller.control() == job::JobControl::Pause);
            let Some(entry) = data.entry(id) else {
                continue;
            };
            entry.status.apply(&event);
            let before = entry.state;
            let mut saved = false;
            if let Some(problem) = event.problem() {
                *entry.problems.entry(problem).or_default() += 1;
                saved = true;
            }
            match &event {
                JobEvent::NovelFound { title, .. } => {
                    entry.title = Some(title.clone());
                    saved = true;
                }
                JobEvent::NovelTitleTranslated { title } => {
                    entry.translated_title = Some(title.clone());
                    saved = true;
                }
                JobEvent::NameReviewRequested { .. } if !paused => {
                    entry.state = EntryState::NeedsReview;
                }
                JobEvent::NameReviewAccepted if !paused => entry.state = EntryState::Running,
                _ => {}
            }
            entry.state != before || saved
        };
        if state_changed {
            shared.change(|_| ());
        } else {
            shared.setup.events.report(QueueEvent::Progress(id));
        }
    }

    match handle.wait().await {
        Ok(outcome) => finish(
            shared,
            id,
            Ok(()),
            outcome.chapters_downloaded,
            outcome.chapters_translated,
        ),
        Err(JobError::Cancelled) => {
            shared.change(|data| {
                data.controller = None;
                if let Some(entry) = data.entry(id) {
                    entry.state = EntryState::Cancelled;
                    entry.status.workers.clear();
                }
            });
        }
        Err(error) => finish(shared, id, Err(error_chain(&error)), 0, 0),
    }
}

fn finish(
    shared: &Shared,
    id: QueueId,
    result: Result<(), String>,
    downloaded: usize,
    translated: usize,
) {
    shared.change(|data| {
        data.controller = None;
        let Some(entry) = data.entry(id) else { return };
        entry.status.workers.clear();
        entry.status.review_file = None;
        match result {
            Ok(()) => {
                entry.state = EntryState::Done;
                entry.chapters_downloaded = downloaded;
                entry.chapters_translated = translated;
            }
            Err(error) => {
                entry.state = EntryState::Failed;
                entry.error = Some(error);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, thiserror::Error)]
    #[error("outer: {0}")]
    struct Repeats(#[source] Inner);

    #[derive(Debug, thiserror::Error)]
    #[error("inner")]
    struct Inner;

    #[derive(Debug, thiserror::Error)]
    #[error("outer")]
    struct Adds(#[source] Inner);

    #[test]
    fn error_chain_skips_repeated_sources() {
        assert_eq!(error_chain(&Repeats(Inner)), "outer: inner");
        assert_eq!(error_chain(&Adds(Inner)), "outer: inner");
    }
}
