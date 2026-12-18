//! The `Backend` QML singleton.
//!
//! Invokables take plain values and return JSON text, `{"ok": true, "value": …}`
//! or `{"ok": false, "error": "…"}`, which QML parses. The views behind them
//! live in [`crate::views`], where they are tested without Qt.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("snapshot.h");
        unsafe fn saveWindowSnapshot(window: *mut QObject, path: &QString) -> bool;

        include!("clipboard.h");
        #[cxx_name = "copySecretText"]
        fn copy_secret_text(text: &QString);
        #[cxx_name = "copyText"]
        fn copy_plain_text(text: &QString);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, version)]
        #[qproperty(QString, startup_error, cxx_name = "startupError")]
        /// Without a library: where it should be, as JSON (`MissingLibrary`); else "".
        #[qproperty(QString, library_missing, cxx_name = "libraryMissing")]
        #[qproperty(QString, snapshot_path, cxx_name = "snapshotPath")]
        #[qproperty(QString, snapshot_page, cxx_name = "snapshotPage")]
        type Backend = super::BackendRust;
    }

    impl cxx_qt::Threading for Backend {}
    impl cxx_qt::Initialize for Backend {}

    extern "RustQt" {
        /// The job queue changed (entries or live progress).
        #[qsignal]
        #[cxx_name = "queueChanged"]
        fn queue_changed(self: Pin<&mut Backend>);

        /// Library contents changed outside a job.
        #[qsignal]
        #[cxx_name = "libraryChanged"]
        fn library_changed(self: Pin<&mut Backend>);

        /// An import finished; `result` is a JSON response.
        #[qsignal]
        #[cxx_name = "importFinished"]
        fn import_finished(self: Pin<&mut Backend>, result: QString);

        /// Sync status changed.
        #[qsignal]
        #[cxx_name = "syncChanged"]
        fn sync_changed(self: Pin<&mut Backend>);

        /// Sync changed the settings file.
        #[qsignal]
        #[cxx_name = "settingsChanged"]
        fn settings_changed(self: Pin<&mut Backend>);

        /// There is something new to say about the dictionary.
        #[qsignal]
        #[cxx_name = "dictionaryChanged"]
        fn dictionary_changed(self: Pin<&mut Backend>);

        /// A sync task finished: `task` names it, `result` is a JSON response.
        #[qsignal]
        #[cxx_name = "syncTaskFinished"]
        fn sync_task_finished(self: Pin<&mut Backend>, task: QString, result: QString);
    }

    extern "RustQt" {
        /// Every novel, sorted by `translated`, `added`, `read` or `title`.
        #[qinvokable]
        fn novels(self: &Backend, sort: &QString) -> QString;

        /// The home page: the novels read most recently and the job queue's state.
        #[qinvokable]
        fn home(self: &Backend) -> QString;

        /// A novel and its chapters.
        #[qinvokable]
        fn novel(self: &Backend, key: &QString) -> QString;

        /// The chapters of a novel that jobs are working on right now, by number.
        #[qinvokable]
        #[cxx_name = "chaptersInProgress"]
        fn chapters_in_progress(self: &Backend, key: &QString) -> QString;

        /// A chapter for reading.
        #[qinvokable]
        fn reader(
            self: &Backend,
            key: &QString,
            number: i32,
            translation: &QString,
            original: bool,
        ) -> QString;

        /// The matching row after flipping languages.
        #[qinvokable]
        fn flip(
            self: &Backend,
            key: &QString,
            number: i32,
            translation: &QString,
            from_original: bool,
            row: i32,
            fraction: f64,
        ) -> QString;

        /// Finds the word at `offset` in `text`; null if there is none.
        #[qinvokable]
        #[cxx_name = "lookUp"]
        fn look_up(self: &Backend, text: &QString, offset: i32) -> QString;

        /// Whether the dictionary is installed, and what an install is doing.
        #[qinvokable]
        fn dictionary(self: &Backend) -> QString;

        /// Starts installing the dictionary, or its latest version.
        #[qinvokable]
        #[cxx_name = "installDictionary"]
        fn install_dictionary(self: &Backend) -> QString;

        /// Deletes the dictionary.
        #[qinvokable]
        #[cxx_name = "removeDictionary"]
        fn remove_dictionary(self: &Backend) -> QString;

        /// Tells the app that the reader opened a chapter, which may start
        /// translating the next one.
        #[qinvokable]
        #[cxx_name = "chapterOpened"]
        fn chapter_opened(self: &Backend, key: &QString, number: i32) -> QString;

        /// Records the reading position.
        #[qinvokable]
        #[cxx_name = "savePosition"]
        fn save_position(
            self: &Backend,
            key: &QString,
            number: i32,
            translation: &QString,
            original: bool,
            row: i32,
            fraction: f64,
        ) -> QString;

        /// Shows a different translation of a chapter from now on.
        #[qinvokable]
        #[cxx_name = "preferTranslation"]
        fn prefer_translation(
            self: Pin<&mut Backend>,
            key: &QString,
            number: i32,
            translation: &QString,
        ) -> QString;

        /// A novel's names.
        #[qinvokable]
        fn names(self: &Backend, key: &QString) -> QString;

        /// Sets a name by hand; an empty `english` removes it.
        #[qinvokable]
        #[cxx_name = "setName"]
        fn set_name(
            self: Pin<&mut Backend>,
            key: &QString,
            original: &QString,
            english: &QString,
            part: &QString,
        ) -> QString;

        /// Every queue entry.
        #[qinvokable]
        fn jobs(self: &Backend) -> QString;

        /// Adds a job from a JSON request.
        #[qinvokable]
        fn enqueue(self: &Backend, request: &QString) -> QString;

        /// `pause`, `resume`, `cancel`, `retry`, `remove` or `clear_finished`.
        #[qinvokable]
        #[cxx_name = "jobAction"]
        fn job_action(self: &Backend, action: &QString, id: i32) -> QString;

        /// The names a job wants reviewed.
        #[qinvokable]
        #[cxx_name = "reviewNames"]
        fn review_names(self: &Backend, id: i32) -> QString;

        /// Saves reviewed names and lets the job continue.
        #[qinvokable]
        #[cxx_name = "submitReview"]
        fn submit_review(self: &Backend, id: i32, rows: &QString) -> QString;

        /// The configuration and where things are kept.
        #[qinvokable]
        fn settings(self: &Backend) -> QString;

        /// Saves the configuration.
        #[qinvokable]
        #[cxx_name = "saveSettings"]
        fn save_settings(self: &Backend, settings: &QString) -> QString;

        /// Imports old story folders from `folder` (empty: the output directory).
        #[qinvokable]
        #[cxx_name = "importLibrary"]
        fn import_library(self: &Backend, folder: &QString);

        /// Sync status.
        #[qinvokable]
        #[cxx_name = "syncStatus"]
        fn sync_status(self: &Backend) -> QString;

        /// This device's default name.
        #[qinvokable]
        #[cxx_name = "defaultDeviceName"]
        fn default_device_name(self: &Backend) -> QString;

        /// Syncs soon.
        #[qinvokable]
        #[cxx_name = "syncNow"]
        fn sync_now(self: &Backend);

        /// Starts joining a vault (task `join`).
        #[qinvokable]
        #[cxx_name = "syncJoin"]
        fn sync_join(self: &Backend, code: &QString, name: &QString);

        /// Finishes joining with the recovery passphrase (task `join`).
        #[qinvokable]
        #[cxx_name = "syncRecover"]
        fn sync_recover(self: &Backend, passphrase: &QString);

        /// Makes a pairing code for another device (task `pairing`).
        #[qinvokable]
        #[cxx_name = "syncPairingCode"]
        fn sync_pairing_code(self: &Backend);

        /// Lists the vault's devices (task `devices`).
        #[qinvokable]
        #[cxx_name = "syncDevices"]
        fn sync_devices(self: &Backend);

        /// Removes a device (task `remove`).
        #[qinvokable]
        #[cxx_name = "syncRemoveDevice"]
        fn sync_remove_device(self: &Backend, fingerprint: &QString);

        /// Copies a secret (a pairing code) to the clipboard, marked so clipboard
        /// managers and clipboard history leave it out.
        #[qinvokable]
        #[cxx_name = "copySecret"]
        fn copy_secret(self: &Backend, text: &QString);

        /// Copies plain text (a link) to the clipboard.
        #[qinvokable]
        #[cxx_name = "copyText"]
        fn copy_text(self: &Backend, text: &QString);

        /// A random recovery passphrase to offer (JSON envelope).
        #[qinvokable]
        #[cxx_name = "syncGeneratePassphrase"]
        fn sync_generate_passphrase(self: &Backend) -> QString;

        /// Sets the recovery passphrase (task `recovery`).
        #[qinvokable]
        #[cxx_name = "syncSetRecovery"]
        fn sync_set_recovery(self: &Backend, passphrase: &QString);

        /// Stops syncing and forgets this device's sync keys.
        #[qinvokable]
        #[cxx_name = "syncLeave"]
        fn sync_leave(self: Pin<&mut Backend>) -> QString;
    }

    extern "RustQt" {
        /// Tries again to open the library: `search` where it belongs, `new` to start
        /// an empty one there, `move` to move the earlier one there, or `folder` to
        /// use the stories folder at `folder` (a URL or path) from now on. Updates
        /// `startupError` and `libraryMissing`; both empty means the app is running.
        #[qinvokable]
        #[cxx_name = "openLibrary"]
        fn open_library(self: Pin<&mut Backend>, how: &QString, folder: &QString) -> QString;
    }

    unsafe extern "RustQt" {
        /// Saves an image of `window` to `snapshotPath`.
        #[qinvokable]
        unsafe fn snapshot(self: &Backend, window: *mut QObject) -> bool;
    }
}

use crate::app;
use anyhow::{Context, Result, anyhow};
use core::pin::Pin;
use cxx_qt::{CxxQtThread, Threading};
use cxx_qt_lib::QString;
use serde::Serialize;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use tsundoku_app::{App, views};
use tsundoku_core::config::Config;
use tsundoku_core::library_file::Opening;
use tsundoku_core::queue::QueueEvent;

/// The backend's Qt thread, once QML has created it.
static QT_THREAD: OnceLock<CxxQtThread<qobject::Backend>> = OnceLock::new();
/// A queue notification is already on its way to the Qt thread.
static QUEUE_PENDING: AtomicBool = AtomicBool::new(false);

/// Tells QML the queue changed. Bursts of progress collapse into one signal.
pub fn notify_queue(_event: QueueEvent) {
    if QUEUE_PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let queued = QT_THREAD.get().is_some_and(|thread| {
        thread
            .queue(|backend| {
                QUEUE_PENDING.store(false, Ordering::Release);
                backend.queue_changed();
            })
            .is_ok()
    });
    if !queued {
        QUEUE_PENDING.store(false, Ordering::Release);
    }
}

/// Tells QML there is something new to say about the dictionary.
pub fn notify_dictionary(_: ()) {
    if let Some(thread) = QT_THREAD.get() {
        let _ = thread.queue(|backend| backend.dictionary_changed());
    }
}

/// Tells QML about sync: status changes, and changes arriving from other devices.
pub fn notify_sync(event: tsundoku_sync::SyncEvent) {
    let Some(thread) = QT_THREAD.get() else {
        return;
    };
    let _ = thread.queue(move |mut backend| match event {
        tsundoku_sync::SyncEvent::Status(_) => backend.sync_changed(),
        tsundoku_sync::SyncEvent::Changed(report) => {
            if report.settings_changed {
                backend.as_mut().settings_changed();
            }
            if report.applied > 0 {
                backend.as_mut().library_changed();
            }
            backend.sync_changed();
        }
        _ => {}
    });
}

/// State behind the `Backend` QML singleton.
pub struct BackendRust {
    version: QString,
    startup_error: QString,
    library_missing: QString,
    /// Development aid: when `TSUNDOKU_SNAPSHOT` names a file, the window saves
    /// an image of itself there and quits, after showing `TSUNDOKU_SNAPSHOT_PAGE`.
    snapshot_path: QString,
    snapshot_page: QString,
}

impl Default for BackendRust {
    fn default() -> Self {
        let env = |name| QString::from(std::env::var(name).unwrap_or_default());
        let (startup_error, library_missing) = describe(app::first());
        Self {
            version: QString::from(env!("CARGO_PKG_VERSION")),
            startup_error,
            library_missing,
            snapshot_path: env("TSUNDOKU_SNAPSHOT"),
            snapshot_page: env("TSUNDOKU_SNAPSHOT_PAGE"),
        }
    }
}

impl cxx_qt::Initialize for qobject::Backend {
    fn initialize(self: Pin<&mut Self>) {
        let _ = QT_THREAD.set(self.qt_thread());
    }
}

/// `startupError` and `libraryMissing` for how starting went.
fn describe(started: app::Started) -> (QString, QString) {
    match started {
        app::Started::Running => (QString::default(), QString::default()),
        app::Started::Failed(error) => (QString::from(error), QString::default()),
        app::Started::Missing(missing) => (
            QString::default(),
            QString::from(serde_json::to_string(&missing).unwrap_or_default()),
        ),
    }
}

/// A folder chosen in a dialog (a `file:` URL) or typed (a path).
fn folder_path(text: &str) -> Result<std::path::PathBuf> {
    let text = text.trim();
    if text.starts_with("file:") {
        return url::Url::parse(text)
            .ok()
            .and_then(|url| url.to_file_path().ok())
            .ok_or_else(|| anyhow!("Not a folder: {text}"));
    }
    if text.is_empty() {
        return Err(anyhow!("Choose a folder"));
    }
    Ok(std::path::PathBuf::from(text))
}

/// Wraps a result as the JSON response QML expects.
fn respond<T: Serialize>(result: Result<T>) -> QString {
    QString::from(tsundoku_app::respond(result))
}

fn running() -> Result<&'static App> {
    app::get().map_err(|error| anyhow!(error))
}

fn chapter(number: i32) -> Result<u32> {
    u32::try_from(number).map_err(|_| anyhow!("Not a chapter number: {number}"))
}

fn job_id(id: i32) -> u64 {
    id.max(0) as u64
}

fn optional(text: &QString) -> Option<String> {
    Some(text.to_string()).filter(|text| !text.is_empty())
}

impl qobject::Backend {
    fn novels(&self, sort: &QString) -> QString {
        let sort = views::LibrarySort::parse(&sort.to_string());
        respond(running().and_then(|app| app.novels(sort)))
    }

    fn home(&self) -> QString {
        respond(running().and_then(|app| app.home()))
    }

    fn novel(&self, novel: &QString) -> QString {
        respond(running().and_then(|app| app.novel(&novel.to_string())))
    }

    fn look_up(&self, text: &QString, offset: i32) -> QString {
        respond(running().and_then(|app| {
            let offset = usize::try_from(offset)?;
            app.dictionary().lookup(&text.to_string(), offset)
        }))
    }

    fn dictionary(&self) -> QString {
        respond(running().map(|app| app.dictionary().view()))
    }

    fn install_dictionary(&self) -> QString {
        respond(running().map(App::install_dictionary))
    }

    fn remove_dictionary(&self) -> QString {
        respond(running().and_then(|app| app.dictionary().remove()))
    }

    fn chapters_in_progress(&self, novel: &QString) -> QString {
        respond(running().and_then(|app| app.chapters_in_progress(&novel.to_string())))
    }

    fn reader(
        &self,
        novel: &QString,
        number: i32,
        translation: &QString,
        original: bool,
    ) -> QString {
        respond((|| {
            let translation = optional(translation);
            running()?.reader(
                &novel.to_string(),
                chapter(number)?,
                translation.as_deref(),
                original,
            )
        })())
    }

    fn flip(
        &self,
        novel: &QString,
        number: i32,
        translation: &QString,
        from_original: bool,
        row: i32,
        fraction: f64,
    ) -> QString {
        respond((|| {
            let translation = optional(translation);
            running()?.flip(
                &novel.to_string(),
                chapter(number)?,
                translation.as_deref(),
                from_original,
                row.max(0) as u32,
                fraction as f32,
            )
        })())
    }

    fn chapter_opened(&self, novel: &QString, number: i32) -> QString {
        respond((|| {
            running()?.chapter_opened(&novel.to_string(), chapter(number)?)
        })())
    }

    fn save_position(
        &self,
        novel: &QString,
        number: i32,
        translation: &QString,
        original: bool,
        row: i32,
        fraction: f64,
    ) -> QString {
        respond((|| {
            let translation = optional(translation);
            running()?.save_position(
                &novel.to_string(),
                chapter(number)?,
                translation.as_deref(),
                original,
                row.max(0) as u32,
                fraction as f32,
            )
        })())
    }

    fn prefer_translation(
        self: Pin<&mut Self>,
        novel: &QString,
        number: i32,
        translation: &QString,
    ) -> QString {
        let result = (|| {
            running()?.prefer_translation(
                &novel.to_string(),
                chapter(number)?,
                &translation.to_string(),
            )
        })();
        let changed = result.is_ok();
        let response = respond(result);
        if changed {
            self.library_changed();
        }
        response
    }

    fn names(&self, novel: &QString) -> QString {
        respond(running().and_then(|app| app.names(&novel.to_string())))
    }

    fn set_name(
        self: Pin<&mut Self>,
        novel: &QString,
        original: &QString,
        english: &QString,
        part: &QString,
    ) -> QString {
        let english = optional(english);
        let result = running().and_then(|app| {
            app.set_name(
                &novel.to_string(),
                &original.to_string(),
                english.as_deref(),
                &part.to_string(),
            )
        });
        let changed = result.is_ok();
        let response = respond(result);
        if changed {
            self.library_changed();
        }
        response
    }

    fn jobs(&self) -> QString {
        respond(running().map(App::jobs))
    }

    fn enqueue(&self, request: &QString) -> QString {
        respond((|| {
            let request: views::JobRequest = serde_json::from_str(&request.to_string())?;
            running()?.enqueue(&request)
        })())
    }

    fn job_action(&self, action: &QString, id: i32) -> QString {
        respond((|| {
            running()?.job_action(action.to_string().parse()?, job_id(id))
        })())
    }

    fn review_names(&self, id: i32) -> QString {
        respond(running().and_then(|app| app.review_names(job_id(id))))
    }

    fn submit_review(&self, id: i32, rows: &QString) -> QString {
        respond((|| {
            let rows: Vec<views::ReviewRow> = serde_json::from_str(&rows.to_string())?;
            running()?.submit_review(job_id(id), &rows)
        })())
    }

    fn open_library(mut self: Pin<&mut Self>, how: &QString, folder: &QString) -> QString {
        let opening = (|| {
            Ok(match how.to_string().as_str() {
                "search" => Opening::Existing,
                "new" => Opening::New,
                "move" => {
                    let earlier = match app::start(Opening::Existing) {
                        app::Started::Missing(missing) => missing.earlier,
                        _ => None,
                    };
                    Opening::MoveFrom(earlier.context("There is no other library to move")?)
                }
                "folder" => {
                    let mut config = Config::load()?;
                    config.paths.output_directory = folder_path(&folder.to_string())?;
                    config.save()?;
                    Opening::Existing
                }
                other => return Err(anyhow!("Unknown way to open the library: {other}")),
            })
        })();
        let opening = match opening {
            Ok(opening) => opening,
            Err(error) => return respond::<()>(Err(error)),
        };
        let (error, missing) = describe(app::start(opening));
        self.as_mut().set_startup_error(error);
        self.as_mut().set_library_missing(missing);
        respond(Ok(()))
    }

    fn settings(&self) -> QString {
        respond(running().and_then(App::settings))
    }

    fn save_settings(&self, settings: &QString) -> QString {
        respond((|| {
            let config: Config = serde_json::from_str(&settings.to_string())
                .context("The settings are not valid")?;
            running()?.save_settings(&config)
        })())
    }

    fn import_library(&self, folder: &QString) {
        let folder = optional(folder).map(std::path::PathBuf::from);
        let thread = self.qt_thread();
        let finish = move |result: QString| {
            let _ = thread.queue(move |mut backend| {
                backend.as_mut().import_finished(result);
                backend.library_changed();
            });
        };
        match running().and_then(|app| Ok((app, app.import(folder)?))) {
            Ok((app, import)) => app.spawn(async move { finish(respond(import.await)) }),
            Err(error) => finish(respond::<()>(Err(error))),
        }
    }

    /// Runs `work` on the app's runtime and reports it as `syncTaskFinished(task, …)`.
    fn sync_task<T, F>(&self, task: &'static str, work: impl FnOnce(&'static App) -> F)
    where
        F: std::future::Future<Output = Result<T>> + Send + 'static,
        T: Serialize + Send + 'static,
    {
        let thread = self.qt_thread();
        let finish = move |result: QString| {
            let _ = thread.queue(move |backend| {
                backend.sync_task_finished(QString::from(task), result);
            });
        };
        let app = match running() {
            Ok(app) => app,
            Err(error) => return finish(respond::<()>(Err(error))),
        };
        let future = work(app);
        app.spawn(async move {
            finish(respond(future.await));
        });
    }

    fn sync_status(&self) -> QString {
        respond(running().map(|app| app.sync().status()))
    }

    fn default_device_name(&self) -> QString {
        QString::from(tsundoku_sync::setup::default_device_name())
    }

    fn sync_now(&self) {
        if let Ok(app) = running() {
            app.sync().sync_now();
        }
    }

    fn sync_join(&self, code: &QString, name: &QString) {
        let code = zeroize::Zeroizing::new(code.to_string());
        let name = name.to_string();
        self.sync_task("join", move |app| app.sync().join(code, name));
    }

    fn sync_recover(&self, passphrase: &QString) {
        let passphrase = zeroize::Zeroizing::new(passphrase.to_string());
        self.sync_task("join", move |app| app.sync().finish_join(Some(passphrase)));
    }

    fn sync_pairing_code(&self) {
        self.sync_task("pairing", |app| app.sync().pairing_code());
    }

    fn sync_devices(&self) {
        self.sync_task("devices", |app| app.sync().devices());
    }

    fn sync_remove_device(&self, fingerprint: &QString) {
        let fingerprint = fingerprint.to_string();
        self.sync_task("remove", move |app| async move {
            app.sync().remove(&fingerprint).await
        });
    }

    fn copy_secret(&self, text: &QString) {
        qobject::copy_secret_text(text);
    }

    fn copy_text(&self, text: &QString) {
        qobject::copy_plain_text(text);
    }

    fn sync_generate_passphrase(&self) -> QString {
        let result = running().and_then(|app| app.sync().generate_passphrase());
        respond(result)
    }

    fn sync_set_recovery(&self, passphrase: &QString) {
        let passphrase = zeroize::Zeroizing::new(passphrase.to_string());
        self.sync_task("recovery", move |app| app.sync().set_recovery(passphrase));
    }

    fn sync_leave(self: Pin<&mut Self>) -> QString {
        let result = running().and_then(|app| app.sync().leave());
        let response = respond(result);
        self.sync_changed();
        response
    }

    /// # Safety
    /// `window` must be a live QObject pointer, as QML passes it.
    unsafe fn snapshot(&self, window: *mut qobject::QObject) -> bool {
        unsafe { qobject::saveWindowSnapshot(window, &self.snapshot_path) }
    }
}
