//! Frontend-neutral app logic, shared by the desktop app (Qt) and the Android app.
//!
//! [`App`] owns the async runtime, library, job queue and sync. Its methods return
//! plain serialisable views; each frontend only turns them into its own types (JSON
//! for both today, through [`respond`]) and tells its UI when something changed.

#![warn(missing_docs)]

pub mod dictionary;
pub mod sync;
pub mod views;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use tsundoku_core::config::{Config, PromptsConfig, TranslationMode};
use tsundoku_core::import::{self, ImportEvent};
use tsundoku_core::job::JobSpec;
use tsundoku_core::library_file::{self, Opening};
use tsundoku_core::progress::Reporter;
use tsundoku_core::queue::{JobQueue, QueueEvent, QueueId, QueueSetup};
use tsundoku_store::{Library, NovelKey, SharedLibrary, TranslationId};
use tsundoku_sync::KeyStore;
use tsundoku_sync::engine::SyncListener;

pub use dictionary::AppDictionary;
pub use sync::AppSync;

/// What the app needs from its platform.
pub struct AppSetup {
    /// Hears about every queue change.
    pub on_queue: Reporter<QueueEvent>,
    /// Hears about sync status and changes from other devices.
    pub on_sync: SyncListener,
    /// Hears when there is something new to say about the dictionary.
    pub on_dictionary: Reporter<()>,
    /// Where sync keys are kept.
    pub keys: KeyStore,
}

impl AppSetup {
    /// The setup for a desktop: sync keys in the OS keyring (or a file).
    pub fn desktop(
        on_queue: Reporter<QueueEvent>,
        on_sync: SyncListener,
        on_dictionary: Reporter<()>,
    ) -> Result<Self> {
        Ok(Self {
            on_queue,
            on_sync,
            on_dictionary,
            keys: KeyStore::new(Config::config_dir()?),
        })
    }
}

/// The app's long-lived state.
pub struct App {
    runtime: tokio::runtime::Runtime,
    library: SharedLibrary,
    queue: JobQueue,
    sync: AppSync,
    dictionary: AppDictionary,
}

/// What a job action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobAction {
    /// Pause a running job.
    Pause,
    /// Resume a paused job.
    Resume,
    /// Cancel a job.
    Cancel,
    /// Run a failed or cancelled job again.
    Retry,
    /// Remove a finished job from the list.
    Remove,
    /// Remove every finished job (the id is ignored).
    ClearFinished,
}

impl std::str::FromStr for JobAction {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        serde_json::from_value(serde_json::Value::String(text.to_string()))
            .map_err(|_| anyhow!("Unknown job action: {text}"))
    }
}

/// The settings page's data.
#[derive(Debug, Serialize)]
pub struct SettingsView {
    config: Config,
    /// The built-in prompts, for "Reset to Default".
    default_prompts: PromptsConfig,
    config_path: PathBuf,
    library_path: PathBuf,
}

/// What an import did.
#[derive(Debug, Serialize)]
pub struct ImportSummary {
    imported: Vec<ImportedNovel>,
    skipped: usize,
    notes: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ImportedNovel {
    folder: String,
    chapters: usize,
    translations: usize,
    names: usize,
}

/// Wraps a result as the JSON envelope the frontends expect:
/// `{"ok": true, "value": …}` or `{"ok": false, "error": "…"}`.
pub fn respond<T: Serialize>(result: Result<T>) -> String {
    let value = match result.and_then(|value| Ok(serde_json::to_value(value)?)) {
        Ok(value) => serde_json::json!({ "ok": true, "value": value }),
        Err(error) => serde_json::json!({ "ok": false, "error": format!("{error:#}") }),
    };
    value.to_string()
}

fn optional(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

impl App {
    /// Opens the library as `opening` says, then the job queue and sync. Without a
    /// library the error is a [`library_file::LibraryError::Missing`], which says why.
    pub fn start(setup: AppSetup, opening: Opening) -> Result<Self> {
        let config = Config::load().context("Failed to load the configuration")?;
        let library = SharedLibrary::new(library_file::open(&config, opening)?);
        let data_dir = Config::data_dir()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("Failed to start the async runtime")?;
        // The queue and dictionaries belong to this device, wherever the library is.
        let queue_path = data_dir.join("queue.json");
        let dictionary = AppDictionary::new(data_dir.join("dictionaries"), setup.on_dictionary);
        let (queue, sync) = {
            let _runtime = runtime.enter();
            let queue = JobQueue::open(QueueSetup::new(
                Some(queue_path),
                library.clone(),
                setup.on_queue,
            ))?;
            let sync = AppSync::start(library.clone(), setup.keys, setup.on_sync);
            (queue, sync)
        };
        Ok(Self {
            runtime,
            library,
            queue,
            sync,
            dictionary,
        })
    }

    /// Runs `work` against the library on the calling thread. Reads take
    /// milliseconds; jobs hold the library only briefly per write.
    pub fn library<R>(&self, work: impl FnOnce(&mut Library) -> R) -> R {
        self.library.blocking(work)
    }

    /// The shared library, for async work.
    pub fn shared_library(&self) -> SharedLibrary {
        self.library.clone()
    }

    /// Sync.
    pub fn sync(&self) -> &AppSync {
        &self.sync
    }

    /// The dictionary.
    pub fn dictionary(&self) -> &AppDictionary {
        &self.dictionary
    }

    /// Starts downloading and installing the dictionary, or the latest version of it.
    pub fn install_dictionary(&self) {
        let dictionary = self.dictionary.clone();
        self.spawn(async move { dictionary.install().await });
    }

    /// The job queue.
    pub fn queue(&self) -> &JobQueue {
        &self.queue
    }

    /// Runs a future on the app's runtime.
    pub fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(future);
    }

    /// Runs a future to completion. Call only from a thread outside the runtime.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    /// Every novel, in the order asked for.
    pub fn novels(&self, sort: views::LibrarySort) -> Result<Vec<views::NovelView>> {
        self.library(|library| views::novels(library, sort))
    }

    /// The home page: novels read most recently, and the queue's state.
    pub fn home(&self) -> Result<views::HomeView> {
        let entries = self.queue.entries();
        self.library(|library| views::home(library, &entries))
    }

    /// A novel and its chapters.
    pub fn novel(&self, key: &str) -> Result<views::NovelDetail> {
        let key = views::parse_key(key)?;
        self.library(|library| views::novel(library, &key))
    }

    /// The chapters of a novel that jobs are scouting or translating right now, by
    /// number. Apart from [`App::novel`], since it changes many times a second.
    pub fn chapters_in_progress(&self, key: &str) -> Result<BTreeMap<u32, views::ChapterActivity>> {
        let entries = self.queue.entries();
        if !entries.iter().any(|entry| entry.state.is_active()) {
            return Ok(BTreeMap::new());
        }
        let key = views::parse_key(key)?;
        let novel = self.library(|library| library.novel(&key))?;
        Ok(novel
            .and_then(|novel| novel.source_url)
            .map(|url| views::chapters_in_progress(&entries, &url))
            .unwrap_or_default())
    }

    /// A chapter for reading; `translation` picks one (default: the preferred one).
    pub fn reader(
        &self,
        key: &str,
        number: u32,
        translation: Option<&str>,
        original: bool,
    ) -> Result<views::ReaderView> {
        let key = views::parse_key(key)?;
        let translation = optional(translation);
        let mut view =
            self.library(|library| views::reader(library, &key, number, translation, original))?;
        if view.translations.is_empty()
            && let Some(url) = &view.novel_url
        {
            view.coming = views::coming(&self.queue.entries(), url, number);
        }
        Ok(view)
    }

    /// Tells the app that the reader opened a chapter. With [`TranslationMode::Jit`],
    /// opening the last translated chapter starts a job that scouts and translates the
    /// next one. Returns whether it did.
    pub fn chapter_opened(&self, key: &str, number: u32) -> Result<bool> {
        let key = views::parse_key(key)?;
        let config = Config::load()?;
        // Without a translation API (a device that only reads, say) the job could only fail.
        if config.translation.mode != TranslationMode::Jit || !config.api.is_configured() {
            return Ok(false);
        }
        let Some((url, next)) =
            self.library(|library| views::next_to_translate(library, &key, number))?
        else {
            return Ok(false);
        };
        let mut spec = JobSpec::next_chapter(url.as_str(), next);
        spec.scout.enabled = config.scout_api_config().is_ok();
        Ok(self.queue.ensure_chapter(&url, next, spec))
    }

    /// The matching row after flipping languages at `row` (and `fraction` into it).
    pub fn flip(
        &self,
        key: &str,
        number: u32,
        translation: Option<&str>,
        from_original: bool,
        row: u32,
        fraction: f32,
    ) -> Result<views::RowPosition> {
        let key = views::parse_key(key)?;
        let translation = optional(translation);
        self.library(|library| {
            views::flip(
                library,
                &key,
                number,
                translation,
                from_original,
                row,
                fraction,
            )
        })
    }

    /// Records the reading position.
    pub fn save_position(
        &self,
        key: &str,
        number: u32,
        translation: Option<&str>,
        original: bool,
        row: u32,
        fraction: f32,
    ) -> Result<()> {
        let key = views::parse_key(key)?;
        let translation = optional(translation);
        self.library(|library| {
            views::save_position(library, &key, number, translation, original, row, fraction)
        })
    }

    /// Shows a different translation of a chapter from now on.
    pub fn prefer_translation(&self, key: &str, number: u32, translation: &str) -> Result<()> {
        let key = views::parse_key(key)?;
        let translation = TranslationId::from_text(translation);
        self.library(|library| library.prefer_translation(&key, number, &translation))?;
        Ok(())
    }

    /// A novel's names.
    pub fn names(&self, key: &str) -> Result<Vec<views::NameView>> {
        let key = views::parse_key(key)?;
        self.library(|library| views::names(library, &key))
    }

    /// Sets a name by hand; an empty or missing `english` removes it.
    pub fn set_name(
        &self,
        key: &str,
        original: &str,
        english: Option<&str>,
        part: &str,
    ) -> Result<()> {
        let key: NovelKey = views::parse_key(key)?;
        let english = optional(english.map(str::trim));
        self.library(|library| library.set_name(&key, original.trim(), english, part))?;
        Ok(())
    }

    /// Every queue entry.
    pub fn jobs(&self) -> Vec<views::EntryView> {
        views::queue(self.queue.entries())
    }

    /// Adds a job; returns its id.
    pub fn enqueue(&self, request: &views::JobRequest) -> Result<u64> {
        let configured = Config::load()?.translation.mode;
        Ok(self.queue.enqueue(request.spec(configured)?).0)
    }

    /// Pauses, resumes, cancels, retries or removes a job.
    pub fn job_action(&self, action: JobAction, id: u64) -> Result<()> {
        let id = QueueId(id);
        match action {
            JobAction::Pause => self.queue.pause(id),
            JobAction::Resume => self.queue.resume(id),
            JobAction::Cancel => self.queue.cancel(id),
            JobAction::Retry => self.queue.retry(id),
            JobAction::Remove => self.queue.remove(id),
            JobAction::ClearFinished => self.queue.clear_finished(),
        }
        Ok(())
    }

    /// The review file of a job waiting for a name review.
    fn review_file(&self, id: u64) -> Result<PathBuf> {
        self.queue
            .entries()
            .into_iter()
            .find(|entry| entry.id == QueueId(id))
            .and_then(|entry| entry.status.review_file)
            .ok_or_else(|| anyhow!("That job is not waiting for a name review"))
    }

    /// The names a job wants reviewed.
    pub fn review_names(&self, id: u64) -> Result<Vec<views::ReviewRow>> {
        views::read_review(&self.review_file(id)?)
    }

    /// Saves the reviewed names and lets the job go on.
    pub fn submit_review(&self, id: u64, rows: &[views::ReviewRow]) -> Result<()> {
        views::write_review(&self.review_file(id)?, rows)?;
        self.queue.complete_review(QueueId(id));
        Ok(())
    }

    /// The settings.
    pub fn settings(&self) -> Result<SettingsView> {
        let config = Config::load()?;
        Ok(SettingsView {
            library_path: config.library_path()?,
            config_path: Config::config_path()?,
            default_prompts: PromptsConfig::default(),
            config,
        })
    }

    /// Saves the settings; returns notes for the user (problems, restart needed).
    /// Shared settings reach other devices on the next sync, which starts now.
    pub fn save_settings(&self, config: &Config) -> Result<Vec<String>> {
        let before = Config::load().ok();
        config.save()?;
        let mut notes = Vec::new();
        if let Err(error) = config.validate_with_options(true) {
            notes.push(format!("{error:#}"));
        }
        let library_moved = before
            .and_then(|before| before.library_path().ok())
            .zip(config.library_path().ok())
            .is_some_and(|(old, new)| old != new);
        if library_moved {
            notes.push(
                "Restart Tsundoku to use the library in the new folder. This library stays \
                 where it is: to take it along, quit Tsundoku and move library.sqlite3 there."
                    .to_string(),
            );
        }
        self.sync.sync_now();
        Ok(notes)
    }

    /// Imports old story folders from `folder` (default: the output directory).
    /// The returned future runs on the app's runtime ([`App::spawn`]).
    pub fn import(
        &self,
        folder: Option<PathBuf>,
    ) -> Result<impl Future<Output = Result<ImportSummary>> + Send + 'static> {
        let config = Config::load()?;
        let folder = folder.unwrap_or_else(|| config.output_dir());
        let names_dir = config.names_dir()?;
        let library = self.shared_library();
        Ok(async move {
            let notes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let reporter = {
                let notes = std::sync::Arc::clone(&notes);
                Reporter::new(move |event: ImportEvent| {
                    if let ImportEvent::Skipped { folder, reason } = event {
                        notes
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(format!("{folder}: {reason:?}"));
                    }
                })
            };
            let report = import::import_folders(&library, folder, names_dir, Some(reporter))
                .await
                .context("Import failed")?;
            let notes = std::mem::take(
                &mut *notes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            Ok(ImportSummary {
                imported: report
                    .imported
                    .iter()
                    .map(|novel| ImportedNovel {
                        folder: novel.folder.clone(),
                        chapters: novel.chapters,
                        translations: novel.translations,
                        names: novel.names,
                    })
                    .collect(),
                skipped: report.skipped.len(),
                notes,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_actions_parse_from_their_names() {
        assert_eq!("pause".parse::<JobAction>().unwrap(), JobAction::Pause);
        assert_eq!(
            "clear_finished".parse::<JobAction>().unwrap(),
            JobAction::ClearFinished
        );
        assert!("explode".parse::<JobAction>().is_err());
    }

    #[test]
    fn responses_wrap_values_and_errors() {
        assert_eq!(respond(Ok(3)), r#"{"ok":true,"value":3}"#);
        let error = respond::<()>(Err(anyhow!("outer").context("context")));
        assert!(error.contains(r#""ok":false"#) && error.contains("context: outer"));
    }
}
