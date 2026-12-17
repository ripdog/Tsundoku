//! UniFFI facade for the Android app.
//!
//! [`Tsundoku`] wraps [`tsundoku_app::App`] the way the desktop bridge does: views go
//! out as JSON envelopes (`{"ok":true,"value":…}` or `{"ok":false,"error":"…"}`), and
//! [`AppListener`] hears when something changed. Every method may block on disk or
//! network work, so Kotlin calls them off the main thread.

#![warn(missing_docs)]

use anyhow::{Context, anyhow};
use std::path::PathBuf;
use std::sync::Arc;
use tsundoku_app::{App, AppSetup, JobAction, respond, views};
use tsundoku_core::config::{AppDirs, Config};
use tsundoku_core::progress::Reporter;
use tsundoku_sync::keys::SecretWrapper;
use tsundoku_sync::{KeyStore, SyncEvent};
use zeroize::Zeroizing;

uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
mod android;

/// Why the app could not start, or a key store call failed.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum TsundokuError {
    /// Something went wrong; `reason` says what. (Not `message`: that would
    /// clash with the Kotlin exception's own.)
    #[error("{reason}")]
    Failed {
        /// What went wrong.
        reason: String,
    },
}

impl From<anyhow::Error> for TsundokuError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed {
            reason: format!("{error:#}"),
        }
    }
}

impl From<uniffi::UnexpectedUniFFICallbackError> for TsundokuError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: error.reason,
        }
    }
}

/// Hears about changes, on a background thread.
#[uniffi::export(callback_interface)]
pub trait AppListener: Send + Sync {
    /// The job queue changed (a job was added, progressed or finished).
    fn queue_changed(&self);
    /// The library changed (another device's changes arrived, or a job saved a chapter).
    fn library_changed(&self);
    /// Sync status changed.
    fn sync_changed(&self);
    /// Another device changed the shared settings.
    fn settings_changed(&self);
}

/// Seals sync secrets with a key the platform guards (the Android Keystore).
#[uniffi::export(callback_interface)]
pub trait KeyWrapper: Send + Sync {
    /// Seals `secret`.
    fn wrap(&self, secret: Vec<u8>) -> Result<Vec<u8>, TsundokuError>;
    /// Opens what `wrap` sealed.
    fn unwrap(&self, wrapped: Vec<u8>) -> Result<Vec<u8>, TsundokuError>;
}

struct PlatformWrapper(Box<dyn KeyWrapper>);

impl SecretWrapper for PlatformWrapper {
    fn wrap(&self, secret: Vec<u8>) -> Result<Vec<u8>, String> {
        self.0.wrap(secret).map_err(|error| error.to_string())
    }

    fn unwrap(&self, wrapped: Vec<u8>) -> Result<Vec<u8>, String> {
        self.0.unwrap(wrapped).map_err(|error| error.to_string())
    }
}

/// The app, as Kotlin sees it.
#[derive(uniffi::Object)]
pub struct Tsundoku {
    app: App,
    listener: Arc<dyn AppListener>,
    device_name: String,
    config_dir: PathBuf,
}

/// Writes the first config for a phone: no text-file mirror (the library is what
/// the app reads), and any output kept in the app's own storage.
fn first_config(data_dir: &std::path::Path) -> anyhow::Result<()> {
    let path = Config::config_path()?;
    if path.exists() {
        return Ok(());
    }
    let mut config = Config::default();
    config.paths.write_text_files = false;
    config.paths.output_directory = data_dir.join("out");
    config
        .save_to(&path)
        .with_context(|| format!("Failed to write {}", path.display()))
}

fn optional(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
}

#[uniffi::export]
impl Tsundoku {
    /// Starts the app with its files in `config_dir` and `data_dir` (both inside the
    /// app's private storage). `device_name` is offered as this device's sync name.
    #[uniffi::constructor]
    pub fn new(
        config_dir: String,
        data_dir: String,
        device_name: String,
        listener: Box<dyn AppListener>,
        key_wrapper: Box<dyn KeyWrapper>,
    ) -> Result<Arc<Self>, TsundokuError> {
        let config_dir = PathBuf::from(config_dir);
        let data_dir = PathBuf::from(data_dir);
        if !Config::use_dirs(AppDirs {
            config: config_dir.clone(),
            data: data_dir.clone(),
        }) && Config::config_dir().ok().as_ref() != Some(&config_dir)
        {
            return Err(anyhow!("Tsundoku is already running with other folders").into());
        }
        std::fs::create_dir_all(&config_dir).context("Failed to create the config folder")?;
        std::fs::create_dir_all(&data_dir).context("Failed to create the data folder")?;
        first_config(&data_dir)?;

        let listener: Arc<dyn AppListener> = Arc::from(listener);
        let on_queue = {
            let listener = Arc::clone(&listener);
            Reporter::new(move |_| listener.queue_changed())
        };
        let on_sync = {
            let listener = Arc::clone(&listener);
            Arc::new(move |event: SyncEvent| match event {
                SyncEvent::Status(_) => listener.sync_changed(),
                SyncEvent::Changed(report) => {
                    if report.settings_changed {
                        listener.settings_changed();
                    }
                    if report.applied > 0 {
                        listener.library_changed();
                    }
                    listener.sync_changed();
                }
                _ => {}
            })
        };
        let keys =
            KeyStore::with_wrapper(config_dir.clone(), Arc::new(PlatformWrapper(key_wrapper)));
        let app = App::start(
            AppSetup {
                on_queue,
                on_sync,
                // The Android app doesn't show the dictionary yet.
                on_dictionary: Reporter::new(|()| {}),
                keys,
            },
            // In the app's own storage, which is always there.
            tsundoku_core::library_file::Opening::CreateIfMissing,
        )?;
        Ok(Arc::new(Self {
            app,
            listener,
            device_name,
            config_dir,
        }))
    }

    /// The app's version.
    pub fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Every novel, sorted by `translated`, `added`, `read` or `title`.
    pub fn novels(&self, sort: String) -> String {
        respond(self.app.novels(views::LibrarySort::parse(&sort)))
    }

    /// A novel and its chapters.
    pub fn novel(&self, key: String) -> String {
        respond(self.app.novel(&key))
    }

    /// The chapters of a novel that jobs are working on right now, by number.
    pub fn chapters_in_progress(&self, key: String) -> String {
        respond(self.app.chapters_in_progress(&key))
    }

    /// A chapter for reading.
    pub fn reader(
        &self,
        key: String,
        number: u32,
        translation: Option<String>,
        original: bool,
    ) -> String {
        let translation = optional(translation);
        respond(
            self.app
                .reader(&key, number, translation.as_deref(), original),
        )
    }

    /// The matching row after flipping languages.
    pub fn flip(
        &self,
        key: String,
        number: u32,
        translation: Option<String>,
        from_original: bool,
        row: u32,
        fraction: f32,
    ) -> String {
        let translation = optional(translation);
        respond(self.app.flip(
            &key,
            number,
            translation.as_deref(),
            from_original,
            row,
            fraction,
        ))
    }

    /// Tells the app that the reader opened a chapter, which may start translating the
    /// next one. The value is whether it did.
    pub fn chapter_opened(&self, key: String, number: u32) -> String {
        respond(self.app.chapter_opened(&key, number))
    }

    /// Records the reading position.
    pub fn save_position(
        &self,
        key: String,
        number: u32,
        translation: Option<String>,
        original: bool,
        row: u32,
        fraction: f32,
    ) -> String {
        let translation = optional(translation);
        respond(self.app.save_position(
            &key,
            number,
            translation.as_deref(),
            original,
            row,
            fraction,
        ))
    }

    /// Shows a different translation of a chapter from now on.
    pub fn prefer_translation(&self, key: String, number: u32, translation: String) -> String {
        let result = self.app.prefer_translation(&key, number, &translation);
        if result.is_ok() {
            self.listener.library_changed();
        }
        respond(result)
    }

    /// A novel's names.
    pub fn names(&self, key: String) -> String {
        respond(self.app.names(&key))
    }

    /// Sets a name by hand; an empty or missing `english` removes it.
    pub fn set_name(
        &self,
        key: String,
        original: String,
        english: Option<String>,
        part: String,
    ) -> String {
        let result = self
            .app
            .set_name(&key, &original, english.as_deref(), &part);
        if result.is_ok() {
            self.listener.library_changed();
        }
        respond(result)
    }

    /// Every queue entry.
    pub fn jobs(&self) -> String {
        respond(Ok(self.app.jobs()))
    }

    /// Adds a job, described as JSON (`url`, `start`, `end`, `mode`, `scout`, `review`, …).
    pub fn enqueue(&self, request: String) -> String {
        respond((|| {
            let request: views::JobRequest =
                serde_json::from_str(&request).context("The job request is not valid")?;
            self.app.enqueue(&request)
        })())
    }

    /// `pause`, `resume`, `cancel`, `retry`, `remove` or `clear_finished` a job.
    pub fn job_action(&self, action: String, id: u64) -> String {
        respond((|| self.app.job_action(action.parse::<JobAction>()?, id))())
    }

    /// The names a job wants reviewed.
    pub fn review_names(&self, id: u64) -> String {
        respond(self.app.review_names(id))
    }

    /// Saves reviewed names (JSON rows) and lets the job go on.
    pub fn submit_review(&self, id: u64, rows: String) -> String {
        respond((|| {
            let rows: Vec<views::ReviewRow> =
                serde_json::from_str(&rows).context("The reviewed names are not valid")?;
            self.app.submit_review(id, &rows)
        })())
    }

    /// The settings.
    pub fn settings(&self) -> String {
        respond(self.app.settings())
    }

    /// Saves the settings (the whole config, as JSON).
    pub fn save_settings(&self, config: String) -> String {
        respond((|| {
            let config: Config =
                serde_json::from_str(&config).context("The settings are not valid")?;
            self.app.save_settings(&config)
        })())
    }

    /// Saves cookies from a site login (the WebView's cookie header for `domain`),
    /// where the scrapers find them. They sync to other devices.
    pub fn save_login_cookies(&self, site: String, domain: String, header: String) -> String {
        let result =
            tsundoku_core::cookies::save_login_cookies(&self.config_dir, &site, &domain, &header)
                .map(|_| ())
                .map_err(anyhow::Error::from);
        if result.is_ok() {
            self.app.sync().sync_now();
        }
        respond(result)
    }

    /// Sync status.
    pub fn sync_status(&self) -> String {
        respond(Ok(self.app.sync().status()))
    }

    /// The name offered for this device.
    pub fn default_device_name(&self) -> String {
        self.device_name.clone()
    }

    /// Syncs soon.
    pub fn sync_now(&self) {
        self.app.sync().sync_now();
    }

    /// Starts joining a vault with a setup or pairing code.
    pub fn sync_join(&self, code: String, name: String) -> String {
        let code = Zeroizing::new(code);
        let name = Some(name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| self.device_name.clone());
        respond(self.app.block_on(self.app.sync().join(code, name)))
    }

    /// Finishes joining with the recovery passphrase.
    pub fn sync_recover(&self, passphrase: String) -> String {
        let passphrase = Zeroizing::new(passphrase);
        respond(
            self.app
                .block_on(self.app.sync().finish_join(Some(passphrase))),
        )
    }

    /// Makes a one-time pairing code for adding another device.
    pub fn sync_pairing_code(&self) -> String {
        respond(self.app.block_on(self.app.sync().pairing_code()))
    }

    /// The vault's devices.
    pub fn sync_devices(&self) -> String {
        respond(self.app.block_on(self.app.sync().devices()))
    }

    /// Removes another device from the vault.
    pub fn sync_remove_device(&self, fingerprint: String) -> String {
        respond(self.app.block_on(self.app.sync().remove(&fingerprint)))
    }

    /// A random recovery passphrase to offer.
    pub fn sync_generate_passphrase(&self) -> String {
        respond(self.app.sync().generate_passphrase())
    }

    /// Sets the recovery passphrase.
    pub fn sync_set_recovery(&self, passphrase: String) -> String {
        let passphrase = Zeroizing::new(passphrase);
        respond(self.app.block_on(self.app.sync().set_recovery(passphrase)))
    }

    /// Stops syncing and forgets this device's sync keys.
    pub fn sync_leave(&self) -> String {
        let result = self.app.sync().leave();
        self.listener.sync_changed();
        respond(result)
    }
}
