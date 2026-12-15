//! Sync glue: which settings are shared, and running sync for a frontend.
//!
//! Shared settings are the API endpoints, models and keys, prompts, translation
//! and scouting options, and site cookies. Paths, worker counts and the text-file
//! mirror stay per device.

use crate::config::Config;
use crate::error::ConfigError;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tsundoku_store::SharedLibrary;
use tsundoku_sync::client::{Auth, Connection};
use tsundoku_sync::{KeyStore, SettingsBridge, SyncError, SyncReport, Vault};

/// Config fields shared between devices, as dotted paths into the config.
pub const SHARED_SETTINGS: &[&str] = &[
    "api.key",
    "api.base_url",
    "api.model",
    "scout_api",
    "translation.mode",
    "translation.chunk_size_chars",
    "translation.retries",
    "translation.delay_between_requests_sec",
    "translation.history_length",
    "translation.paragraph_markers",
    "name_scout.chunk_size_chars",
    "name_scout.retries",
    "name_scout.delay_between_requests_sec",
    "name_scout.request_timeout_sec",
    "name_scout.json_retries",
    "scraping.delay_between_requests_sec",
    "prompts",
];

/// Sites whose login cookies are shared, as `cookies.<site>`.
const COOKIE_SITES: &[&str] = &["pixiv", "novelpia"];
const SYNCED_COOKIES_DIR: &str = "synced-cookies";

fn pointer(key: &str) -> String {
    format!("/{}", key.replace('.', "/"))
}

impl Config {
    /// The shared settings' current values.
    pub fn shared_settings(&self) -> BTreeMap<String, Value> {
        let json = serde_json::to_value(self).unwrap_or(Value::Null);
        SHARED_SETTINGS
            .iter()
            .map(|key| {
                let value = json.pointer(&pointer(key)).cloned().unwrap_or(Value::Null);
                (key.to_string(), value)
            })
            .collect()
    }

    /// Applies shared settings. Unknown keys and values that don't fit (from a
    /// newer version) are skipped. Returns whether anything changed.
    pub fn apply_shared_settings(&mut self, merged: &BTreeMap<String, Value>) -> bool {
        let before = serde_json::to_value(&*self).unwrap_or(Value::Null);
        let mut current = before.clone();
        for key in SHARED_SETTINGS {
            let Some(value) = merged.get(*key) else {
                continue;
            };
            let mut candidate = current.clone();
            if let Some(slot) = candidate.pointer_mut(&pointer(key)) {
                *slot = value.clone();
            } else if *key == "scout_api"
                && let Some(object) = candidate.as_object_mut()
            {
                // Absent when unset; add it.
                object.insert(key.to_string(), value.clone());
            }
            if serde_json::from_value::<Config>(candidate.clone()).is_ok() {
                current = candidate;
            }
        }
        if current == before {
            return false;
        }
        match serde_json::from_value::<Config>(current) {
            Ok(config) => {
                *self = config;
                true
            }
            Err(_) => false,
        }
    }
}

/// Shares a config file (and site cookies beside it) through sync.
pub struct ConfigSettings {
    dir: PathBuf,
}

impl ConfigSettings {
    /// Settings kept in Tsundoku's config directory.
    pub fn new() -> Result<Self, ConfigError> {
        Ok(Self::in_dir(Config::config_dir()?))
    }

    /// Settings kept in `dir`.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.join(crate::config::CONFIG_FILENAME)
    }
}

impl SettingsBridge for ConfigSettings {
    fn local(&self) -> Result<BTreeMap<String, Value>, String> {
        let config = Config::load_from(&self.config_path()).map_err(|e| e.to_string())?;
        let mut settings = config.shared_settings();
        for site in COOKIE_SITES {
            let cookies = newest_cookie_file(&self.dir, site)
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map(Value::String)
                .unwrap_or(Value::Null);
            settings.insert(format!("cookies.{site}"), cookies);
        }
        Ok(settings)
    }

    fn apply(&self, merged: &BTreeMap<String, Value>) -> Result<bool, String> {
        let path = self.config_path();
        let mut config = Config::load_from(&path).map_err(|e| e.to_string())?;
        let mut changed = config.apply_shared_settings(merged);
        if changed {
            config.save_to(&path).map_err(|e| e.to_string())?;
        }
        for site in COOKIE_SITES {
            let Some(Value::String(cookies)) = merged.get(&format!("cookies.{site}")) else {
                continue;
            };
            let current = newest_cookie_file(&self.dir, site)
                .and_then(|path| std::fs::read_to_string(path).ok());
            if current.as_deref() != Some(cookies.as_str()) {
                let target = self
                    .dir
                    .join(SYNCED_COOKIES_DIR)
                    .join(format!("{site}-cookies.txt"));
                write_private(&target, cookies.as_bytes()).map_err(|e| e.to_string())?;
                changed = true;
            }
        }
        Ok(changed)
    }
}

/// The cookie file a scraper would use for `site`: the newest `.txt` naming it.
fn newest_cookie_file(dir: &Path, site: &str) -> Option<PathBuf> {
    fn walk(dir: &Path, site: &str, best: &mut Option<(PathBuf, std::time::SystemTime)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, site, best);
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.ends_with(".txt") || !name.contains(site) {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().is_none_or(|(_, time)| modified > *time) {
                *best = Some((path, modified));
            }
        }
    }
    let mut best = None;
    walk(dir, site, &mut best);
    best.map(|(path, _)| path)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(path)?, bytes)
}

/// The key store in Tsundoku's config directory.
pub fn key_store() -> Result<KeyStore, ConfigError> {
    Ok(KeyStore::new(Config::config_dir()?))
}

/// Loads this device's vault, if sync is set up. Blocks (keyring access).
pub fn load_vault() -> Result<Option<Vault>, SyncError> {
    key_store()
        .map_err(|e| SyncError::KeyStore(e.to_string()))?
        .load()
}

/// Runs one sync round if sync is set up. `Ok(None)` if it is not.
pub async fn sync_now(library: &SharedLibrary) -> Result<Option<SyncReport>, SyncError> {
    let vault = tokio::task::spawn_blocking(load_vault)
        .await
        .map_err(|e| SyncError::KeyStore(e.to_string()))??;
    let Some(vault) = vault else {
        return Ok(None);
    };
    let settings = ConfigSettings::new().map_err(|e| SyncError::KeyStore(e.to_string()))?;
    let mut connection = Connection::connect(
        &vault.membership.relay,
        &vault.membership.relay_fingerprint,
        Auth::Device(&vault.identity),
    )
    .await?;
    let report =
        tsundoku_sync::sync_once(&mut connection, &vault.key, library, Some(&settings)).await?;
    Ok(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_settings_round_trip_and_skip_local_ones() {
        let mut config = Config::default();
        config.api.model = "model-a".to_string();
        config.translation.workers = 7;
        let shared = config.shared_settings();
        assert_eq!(shared["api.model"], "model-a");
        assert!(shared.contains_key("scout_api"));
        assert!(!shared.contains_key("translation.workers"));

        let mut other = Config::default();
        other.translation.workers = 2;
        assert!(other.apply_shared_settings(&shared));
        assert_eq!(other.api.model, "model-a");
        assert_eq!(
            other.translation.workers, 2,
            "worker counts stay per device"
        );
        assert!(
            !other.apply_shared_settings(&shared),
            "applying again changes nothing"
        );
    }

    #[test]
    fn bad_or_unknown_values_are_skipped() {
        let mut config = Config::default();
        let merged = BTreeMap::from([
            ("api.model".to_string(), Value::String("ok".to_string())),
            (
                "translation.retries".to_string(),
                Value::String("lots".to_string()),
            ),
            ("future.setting".to_string(), Value::Bool(true)),
        ]);
        assert!(config.apply_shared_settings(&merged));
        assert_eq!(config.api.model, "ok");
        assert_eq!(
            config.translation.retries,
            Config::default().translation.retries
        );
    }

    #[test]
    fn cookies_and_config_sync_through_the_bridge() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        std::fs::write(first.path().join("pixiv-cookies.txt"), "cookie data").unwrap();
        let mut config = Config::default();
        config.api.model = "shared-model".to_string();
        config
            .save_to(&first.path().join(crate::config::CONFIG_FILENAME))
            .unwrap();

        let local = ConfigSettings::in_dir(first.path()).local().unwrap();
        assert_eq!(local["cookies.pixiv"], "cookie data");
        assert_eq!(local["cookies.novelpia"], Value::Null);

        let bridge = ConfigSettings::in_dir(second.path());
        assert!(bridge.apply(&local).unwrap());
        let applied = bridge.local().unwrap();
        assert_eq!(applied["api.model"], "shared-model");
        assert_eq!(applied["cookies.pixiv"], "cookie data");
        assert!(!bridge.apply(&local).unwrap());
    }
}
