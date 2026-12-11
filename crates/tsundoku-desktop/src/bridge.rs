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
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, version)]
        #[qproperty(QString, startup_error, cxx_name = "startupError")]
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

        /// A sync task finished: `task` names it, `result` is a JSON response.
        #[qsignal]
        #[cxx_name = "syncTaskFinished"]
        fn sync_task_finished(self: Pin<&mut Backend>, task: QString, result: QString);
    }

    extern "RustQt" {
        /// Every novel.
        #[qinvokable]
        fn novels(self: &Backend) -> QString;

        /// A novel and its chapters.
        #[qinvokable]
        fn novel(self: &Backend, key: &QString) -> QString;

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

        /// Sets the recovery passphrase (task `recovery`).
        #[qinvokable]
        #[cxx_name = "syncSetRecovery"]
        fn sync_set_recovery(self: &Backend, passphrase: &QString);

        /// Stops syncing and forgets this device's sync keys.
        #[qinvokable]
        #[cxx_name = "syncLeave"]
        fn sync_leave(self: Pin<&mut Backend>) -> QString;
    }

    unsafe extern "RustQt" {
        /// Saves an image of `window` to `snapshotPath`.
        #[qinvokable]
        unsafe fn snapshot(self: &Backend, window: *mut QObject) -> bool;
    }
}

use crate::{service, views};
use anyhow::{Context, Result, anyhow};
use core::pin::Pin;
use cxx_qt::{CxxQtThread, Threading};
use cxx_qt_lib::QString;
use serde::Serialize;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use tsundoku_core::config::Config;
use tsundoku_core::import::{self, ImportEvent};
use tsundoku_core::queue::{QueueEvent, QueueId};
use tsundoku_store::TranslationId;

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
    /// Development aid: when `TSUNDOKU_SNAPSHOT` names a file, the window saves
    /// an image of itself there and quits, after showing `TSUNDOKU_SNAPSHOT_PAGE`.
    snapshot_path: QString,
    snapshot_page: QString,
}

impl Default for BackendRust {
    fn default() -> Self {
        let env = |name| QString::from(std::env::var(name).unwrap_or_default());
        Self {
            version: QString::from(env!("CARGO_PKG_VERSION")),
            startup_error: QString::from(service::get().err().unwrap_or_default()),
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

/// Wraps a result as the JSON response QML expects.
fn respond<T: Serialize>(result: Result<T>) -> QString {
    let value = match result.and_then(|value| Ok(serde_json::to_value(value)?)) {
        Ok(value) => serde_json::json!({ "ok": true, "value": value }),
        Err(error) => serde_json::json!({ "ok": false, "error": format!("{error:#}") }),
    };
    QString::from(value.to_string())
}

fn running() -> Result<&'static service::Service> {
    service::get().map_err(|error| anyhow!(error))
}

fn key(key: &QString) -> Result<tsundoku_store::NovelKey> {
    views::parse_key(&key.to_string())
}

fn chapter(number: i32) -> Result<u32> {
    u32::try_from(number).map_err(|_| anyhow!("Not a chapter number: {number}"))
}

fn optional(text: &QString) -> Option<String> {
    Some(text.to_string()).filter(|text| !text.is_empty())
}

impl qobject::Backend {
    fn novels(&self) -> QString {
        respond(running().and_then(|service| service.library(|library| views::novels(library))))
    }

    fn novel(&self, novel: &QString) -> QString {
        respond((|| {
            let novel = key(novel)?;
            running()?.library(|library| views::novel(library, &novel))
        })())
    }

    fn reader(
        &self,
        novel: &QString,
        number: i32,
        translation: &QString,
        original: bool,
    ) -> QString {
        respond((|| {
            let (novel, number) = (key(novel)?, chapter(number)?);
            let translation = optional(translation);
            running()?.library(|library| {
                views::reader(library, &novel, number, translation.as_deref(), original)
            })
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
            let (novel, number) = (key(novel)?, chapter(number)?);
            let translation = optional(translation);
            running()?.library(|library| {
                views::flip(
                    library,
                    &novel,
                    number,
                    translation.as_deref(),
                    from_original,
                    row.max(0) as u32,
                    fraction as f32,
                )
            })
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
            let (novel, number) = (key(novel)?, chapter(number)?);
            let translation = optional(translation);
            running()?.library(|library| {
                views::save_position(
                    library,
                    &novel,
                    number,
                    translation.as_deref(),
                    original,
                    row.max(0) as u32,
                    fraction as f32,
                )
            })
        })())
    }

    fn prefer_translation(
        self: Pin<&mut Self>,
        novel: &QString,
        number: i32,
        translation: &QString,
    ) -> QString {
        let result = (|| {
            let (novel, number) = (key(novel)?, chapter(number)?);
            let translation = TranslationId::from_text(&translation.to_string());
            running()?
                .library(|library| library.prefer_translation(&novel, number, &translation))?;
            Ok(())
        })();
        let changed = result.is_ok();
        let response = respond(result);
        if changed {
            self.library_changed();
        }
        response
    }

    fn names(&self, novel: &QString) -> QString {
        respond((|| {
            let novel = key(novel)?;
            running()?.library(|library| views::names(library, &novel))
        })())
    }

    fn set_name(
        self: Pin<&mut Self>,
        novel: &QString,
        original: &QString,
        english: &QString,
        part: &QString,
    ) -> QString {
        let result = (|| {
            let novel = key(novel)?;
            let original = original.to_string();
            let english = optional(english).map(|english| english.trim().to_string());
            let part = part.to_string();
            running()?.library(|library| {
                library.set_name(&novel, original.trim(), english.as_deref(), &part)
            })?;
            Ok(())
        })();
        let changed = result.is_ok();
        let response = respond(result);
        if changed {
            self.library_changed();
        }
        response
    }

    fn jobs(&self) -> QString {
        respond(running().map(|service| views::queue(service.queue().entries())))
    }

    fn enqueue(&self, request: &QString) -> QString {
        respond((|| {
            let request: views::JobRequest = serde_json::from_str(&request.to_string())?;
            let id = running()?.queue().enqueue(request.spec()?);
            Ok(id.0)
        })())
    }

    fn job_action(&self, action: &QString, id: i32) -> QString {
        respond((|| {
            let queue = running()?.queue();
            let id = QueueId(id.max(0) as u64);
            match action.to_string().as_str() {
                "pause" => queue.pause(id),
                "resume" => queue.resume(id),
                "cancel" => queue.cancel(id),
                "retry" => queue.retry(id),
                "remove" => queue.remove(id),
                "clear_finished" => queue.clear_finished(),
                other => return Err(anyhow!("Unknown job action: {other}")),
            }
            Ok(())
        })())
    }

    fn review_names(&self, id: i32) -> QString {
        respond((|| {
            let path = review_file(id)?;
            views::read_review(&path)
        })())
    }

    fn submit_review(&self, id: i32, rows: &QString) -> QString {
        respond((|| {
            let path = review_file(id)?;
            let rows: Vec<views::ReviewRow> = serde_json::from_str(&rows.to_string())?;
            views::write_review(&path, &rows)?;
            running()?
                .queue()
                .complete_review(QueueId(id.max(0) as u64));
            Ok(())
        })())
    }

    fn settings(&self) -> QString {
        respond((|| {
            let config = Config::load()?;
            Ok(serde_json::json!({
                "config": config,
                "config_path": Config::config_path()?,
                "library_path": config.library_path()?,
            }))
        })())
    }

    fn save_settings(&self, settings: &QString) -> QString {
        respond((|| {
            let config: Config = serde_json::from_str(&settings.to_string())
                .context("The settings are not valid")?;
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
                notes.push("Restart Tsundoku to use the new library location.".to_string());
            }
            if let Ok(service) = running() {
                service.sync().sync_now();
            }
            Ok(notes)
        })())
    }

    fn import_library(&self, folder: &QString) {
        let folder = optional(folder);
        let thread = self.qt_thread();
        let finish = move |result: QString| {
            let _ = thread.queue(move |mut backend| {
                backend.as_mut().import_finished(result);
                backend.library_changed();
            });
        };
        let setup = (|| {
            let service = running()?;
            let config = Config::load()?;
            let folder = folder
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| config.output_dir());
            Ok((service, folder, config.names_dir()?))
        })();
        let (service, folder, names_dir) = match setup {
            Ok(setup) => setup,
            Err(error) => return finish(respond::<()>(Err(error))),
        };
        let library = service.shared_library();
        service.spawn(async move {
            let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let reporter = {
                let lines = std::sync::Arc::clone(&lines);
                tsundoku_core::progress::Reporter::new(move |event: ImportEvent| {
                    if let ImportEvent::Skipped { folder, reason } = event {
                        lines
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(format!("{folder}: {reason:?}"));
                    }
                })
            };
            let result = import::import_folders(&library, folder, names_dir, Some(reporter))
                .await
                .map(|report| {
                    serde_json::json!({
                        "imported": report.imported.iter().map(|novel| serde_json::json!({
                            "folder": novel.folder,
                            "chapters": novel.chapters,
                            "translations": novel.translations,
                            "names": novel.names,
                        })).collect::<Vec<_>>(),
                        "skipped": report.skipped.len(),
                    })
                })
                .map_err(anyhow::Error::from);
            finish(respond(result));
        });
    }

    /// Runs `work` on the app's runtime and reports it as `syncTaskFinished(task, …)`.
    fn sync_task<T, F>(&self, task: &'static str, work: impl FnOnce(&'static service::Service) -> F)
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
        let service = match running() {
            Ok(service) => service,
            Err(error) => return finish(respond::<()>(Err(error))),
        };
        let future = work(service);
        service.spawn(async move {
            finish(respond(future.await));
        });
    }

    fn sync_status(&self) -> QString {
        respond(running().map(|service| service.sync().status()))
    }

    fn default_device_name(&self) -> QString {
        QString::from(tsundoku_sync::setup::default_device_name())
    }

    fn sync_now(&self) {
        if let Ok(service) = running() {
            service.sync().sync_now();
        }
    }

    fn sync_join(&self, code: &QString, name: &QString) {
        let code = zeroize::Zeroizing::new(code.to_string());
        let name = name.to_string();
        self.sync_task("join", move |service| service.sync().join(code, name));
    }

    fn sync_recover(&self, passphrase: &QString) {
        let passphrase = zeroize::Zeroizing::new(passphrase.to_string());
        self.sync_task("join", move |service| {
            service.sync().finish_join(Some(passphrase))
        });
    }

    fn sync_pairing_code(&self) {
        self.sync_task("pairing", |service| service.sync().pairing_code());
    }

    fn sync_devices(&self) {
        self.sync_task("devices", |service| service.sync().devices());
    }

    fn sync_remove_device(&self, fingerprint: &QString) {
        let fingerprint = fingerprint.to_string();
        self.sync_task("remove", move |service| async move {
            service.sync().remove(&fingerprint).await
        });
    }

    fn sync_set_recovery(&self, passphrase: &QString) {
        let passphrase = zeroize::Zeroizing::new(passphrase.to_string());
        self.sync_task("recovery", move |service| {
            service.sync().set_recovery(passphrase)
        });
    }

    fn sync_leave(self: Pin<&mut Self>) -> QString {
        let result = running().and_then(|service| service.sync().leave());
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

/// The review file of a job waiting for a name review.
fn review_file(id: i32) -> Result<std::path::PathBuf> {
    running()?
        .queue()
        .entries()
        .into_iter()
        .find(|entry| entry.id == QueueId(id.max(0) as u64))
        .and_then(|entry| entry.status.review_file)
        .ok_or_else(|| anyhow!("That job is not waiting for a name review"))
}
