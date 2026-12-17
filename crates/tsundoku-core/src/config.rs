//! Configuration management for Tsundoku.
//!
//! Handles loading, saving, and validating configuration from
//! platform-specific config directories.

use crate::error::ConfigError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Application name used for config directory.
const APP_NAME: &str = "Tsundoku";
/// The library database's file name.
pub const LIBRARY_FILE: &str = "library.sqlite3";

/// Default config filename.
pub(crate) const CONFIG_FILENAME: &str = "config.toml";

/// Placeholder value for unconfigured API keys.
const API_KEY_PLACEHOLDER: &str = "YOUR_API_KEY_HERE";

/// Main configuration structure.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Main translation API configuration.
    pub api: ApiConfig,

    /// Separate API for name scouting.
    pub scout_api: Option<ApiConfig>,

    /// Translation behavior settings.
    pub translation: TranslationConfig,

    /// Name scout settings.
    pub name_scout: NameScoutConfig,

    /// Web scraping settings.
    pub scraping: ScrapingConfig,

    /// LLM prompts.
    pub prompts: PromptsConfig,

    /// File paths.
    pub paths: PathsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api: ApiConfig::default(),
            scout_api: Some(ApiConfig::default()),
            translation: TranslationConfig::default(),
            name_scout: NameScoutConfig::default(),
            scraping: ScrapingConfig::default(),
            prompts: PromptsConfig::default(),
            paths: PathsConfig::default(),
        }
    }
}

/// API configuration for LLM endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    /// API key (required).
    pub key: String,

    /// Base URL for the API.
    pub base_url: String,

    /// Model identifier.
    pub model: String,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            key: API_KEY_PLACEHOLDER.to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
        }
    }
}

impl ApiConfig {
    /// Checks if the API key is configured (not placeholder).
    pub fn is_configured(&self) -> bool {
        !self.key.is_empty() && self.key != API_KEY_PLACEHOLDER
    }
}

/// Which chapters a job scouts and translates. It downloads all of them either way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationMode {
    /// Just in time: only the first chapter, without a name review. Each further
    /// chapter is translated when the reader opens the one before it.
    #[default]
    Jit,
    /// Every chapter.
    All,
}

impl TranslationMode {
    /// The mode for a new job: the one `chosen` for it, or else the `configured` one.
    /// Naming a last chapter, or asking to translate again, says which chapters to
    /// translate, so without a choice such a job translates all of them.
    pub fn for_job(
        chosen: Option<Self>,
        configured: Self,
        end: Option<u32>,
        retranslate: bool,
    ) -> Self {
        chosen.unwrap_or(if end.is_some() || retranslate {
            Self::All
        } else {
            configured
        })
    }
}

/// Translation behavior configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslationConfig {
    /// Which chapters jobs translate, unless the job says otherwise.
    pub mode: TranslationMode,

    /// Maximum characters per translation chunk.
    pub chunk_size_chars: usize,

    /// Number of retry attempts for failed translations.
    pub retries: u32,

    /// Delay between API requests in seconds.
    pub delay_between_requests_sec: f64,

    /// Number of message pairs to retain in conversation history.
    pub history_length: usize,

    /// Number of chapters to translate concurrently.
    pub workers: usize,

    /// Number source paragraphs so translations can be aligned paragraph by
    /// paragraph. Turn off for models that handle the markers badly; alignment
    /// then falls back to whole chunks.
    pub paragraph_markers: bool,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            mode: TranslationMode::default(),
            chunk_size_chars: 4000,
            retries: 3,
            delay_between_requests_sec: 1.0,
            history_length: 5,
            workers: 1,
            paragraph_markers: true,
        }
    }
}

/// Name scout configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NameScoutConfig {
    /// Maximum characters per name scout chunk.
    pub chunk_size_chars: usize,

    /// Number of retry attempts.
    pub retries: u32,

    /// Delay between requests in seconds.
    pub delay_between_requests_sec: f64,

    /// Timeout for each API request in seconds.
    pub request_timeout_sec: u64,

    /// Number of JSON parsing retry attempts.
    pub json_retries: u32,

    /// Number of chapters to scout concurrently.
    pub workers: usize,
}

impl Default for NameScoutConfig {
    fn default() -> Self {
        Self {
            chunk_size_chars: 2500,
            retries: 3,
            delay_between_requests_sec: 1.0,
            request_timeout_sec: 300,
            json_retries: 3,
            workers: 1,
        }
    }
}

/// Web scraping configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrapingConfig {
    /// Delay between web requests in seconds.
    pub delay_between_requests_sec: f64,
    /// Enable scraper debug logging.
    pub debug: bool,
}

impl Default for ScrapingConfig {
    fn default() -> Self {
        Self {
            delay_between_requests_sec: 1.0,
            debug: false,
        }
    }
}

/// LLM system prompts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptsConfig {
    /// Prompt for title translation.
    pub title_translation: String,

    /// Prompt for content translation.
    pub content_translation: String,

    /// Prompt for name extraction.
    pub name_scout: String,
}

impl PromptsConfig {
    /// Adapts configured prompts to a platform's source language without changing the config file.
    /// Japanese prompts are preserved verbatim for existing platforms.
    pub fn for_language(&self, language: crate::scrapers::SourceLanguage) -> Self {
        if language == crate::scrapers::SourceLanguage::Japanese {
            return self.clone();
        }
        let adapt = |prompt: &str| {
            prompt
                .replace("Japanese", "Korean")
                .replace("japanese", "korean")
                .replace("romaji", "Korean romanization")
        };
        Self {
            title_translation: format!(
                "{}\nThe source language is Korean. Use established English names for recognizable fictional characters.",
                adapt(&self.title_translation)
            ),
            content_translation: format!(
                "{}\nThe source language is Korean. Use established English names for recognizable fictional characters. Render Korean forms of address naturally in context; do not introduce Japanese honorifics.",
                adapt(&self.content_translation)
            ),
            name_scout: format!(
                "{}\nThe source language is Korean. Prefer established English names for recognizable fictional characters (for example, 말포이 = Malfoy), not phonetic Korean romanizations. Extract exact name parts without attached Korean particles or forms of address. Preserve the JSON schema above.",
                adapt(&self.name_scout)
            ),
        }
    }
}

impl Default for PromptsConfig {
    fn default() -> Self {
        Self {
            title_translation: "You are a Japanese to English translator. Translate the following Japanese novel title to English. Provide only the translated title, nothing else.".to_string(),
            content_translation: "You are a Japanese to English translator specializing in web novels. Translate the following Japanese text to natural English, preserving the author's style and tone. Character names have already been converted to English - do not change them.".to_string(),
            name_scout: r#"You read Japanese fiction text and extract character name parts.
Return ONLY JSON with this shape:
{"names":[{"original":"<exact name characters>","part":"family|given|unknown","english":"<best English rendering>"}]}
Treat given and family names separately. Use romaji or common English equivalents. No explanations."#.to_string(),
        }
    }
}

/// File path configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    /// Directory for translated novels.
    pub output_directory: PathBuf,

    /// Directory for name mapping cache.
    pub names_directory: Option<PathBuf>,

    /// Library database. Defaults to `library.sqlite3` in `output_directory`, or in
    /// the platform data directory while `output_directory` is a relative path.
    pub library_path: Option<PathBuf>,

    /// Also write each story as `.txt` files in `output_directory`.
    pub write_text_files: bool,

    /// Command to open editor for reviewing name mappings.
    /// If not set, will try to auto-detect a suitable editor.
    /// Examples: "kate", "vim", "nano", "code", "notepad"
    pub editor_command: Option<String>,
}

impl Default for PathsConfig {
    fn default() -> Self {
        Self {
            output_directory: PathBuf::from("."),
            names_directory: None,
            library_path: None,
            write_text_files: true,
            editor_command: None,
        }
    }
}

/// Where Tsundoku keeps its files on a platform without the usual user
/// directories (Android): set once at startup with [`Config::use_dirs`].
#[derive(Debug, Clone)]
pub struct AppDirs {
    /// Holds `config.toml`, names, cookies and sync membership.
    pub config: PathBuf,
    /// Holds the library database, the job queue and dictionaries.
    pub data: PathBuf,
}

static APP_DIRS: std::sync::OnceLock<AppDirs> = std::sync::OnceLock::new();

impl Config {
    /// Uses `dirs` instead of the platform's user directories, for the rest of
    /// the process. Only the first call has any effect; returns whether it was this one.
    pub fn use_dirs(dirs: AppDirs) -> bool {
        APP_DIRS.set(dirs).is_ok()
    }

    /// Returns the platform-specific config directory path.
    pub fn config_dir() -> Result<PathBuf, ConfigError> {
        if let Some(dirs) = APP_DIRS.get() {
            return Ok(dirs.config.clone());
        }
        dirs::config_dir()
            .map(|p| p.join(APP_NAME))
            .ok_or(ConfigError::NoConfigDir)
    }

    /// Returns the full path to the config file.
    pub fn config_path() -> Result<PathBuf, ConfigError> {
        Ok(Self::config_dir()?.join(CONFIG_FILENAME))
    }

    /// Loads configuration from the default location.
    ///
    /// If the config file doesn't exist, creates a default one.
    pub fn load() -> Result<Self, ConfigError> {
        let path = Self::config_path()?;
        Self::load_from(&path)
    }

    /// Loads configuration from a specific path.
    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            // Create default config
            let config = Config::default();
            config.save_to(path)?;
            return Ok(config);
        }

        let content = std::fs::read_to_string(path)?;
        let config: Config =
            toml::from_str(&content).map_err(|e| ConfigError::ParseError(e.to_string()))?;

        Ok(config)
    }

    /// Saves configuration to the default location.
    pub fn save(&self) -> Result<(), ConfigError> {
        let path = Self::config_path()?;
        self.save_to(&path)
    }

    /// Saves configuration to a specific path.
    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let content =
            toml::to_string_pretty(self).map_err(|e| ConfigError::ParseError(e.to_string()))?;

        std::fs::write(path, content)?;
        Ok(())
    }

    /// Validates the configuration.
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_with_options(true)
    }

    /// Validates the configuration with optional name scout requirements.
    pub fn validate_with_options(&self, require_scout_api: bool) -> Result<(), ConfigError> {
        if !self.api.is_configured() {
            return Err(ConfigError::MissingValue(
                "api.key (set your API key in config file)".to_string(),
            ));
        }

        if require_scout_api {
            match self.scout_api.as_ref().filter(|api| api.is_configured()) {
                Some(_) => {}
                None => {
                    return Err(ConfigError::MissingValue(
                        "scout_api.key (set your name scout API key in config file)".to_string(),
                    ));
                }
            }
        }

        if self.translation.chunk_size_chars == 0 {
            return Err(ConfigError::InvalidValue {
                key: "translation.chunk_size_chars".to_string(),
                message: "must be greater than 0".to_string(),
            });
        }

        if self.translation.workers == 0 {
            return Err(ConfigError::InvalidValue {
                key: "translation.workers".to_string(),
                message: "must be greater than 0".to_string(),
            });
        }

        if self.name_scout.chunk_size_chars == 0 {
            return Err(ConfigError::InvalidValue {
                key: "name_scout.chunk_size_chars".to_string(),
                message: "must be greater than 0".to_string(),
            });
        }

        if self.name_scout.workers == 0 {
            return Err(ConfigError::InvalidValue {
                key: "name_scout.workers".to_string(),
                message: "must be greater than 0".to_string(),
            });
        }

        Ok(())
    }

    /// The output directory, with a leading `~/` expanded.
    pub fn output_dir(&self) -> PathBuf {
        crate::job::output::expand_path(&self.paths.output_directory)
    }

    /// Where this device keeps files of its own: the job queue, dictionaries, and on
    /// Android the library.
    pub fn data_dir() -> Result<PathBuf, ConfigError> {
        APP_DIRS
            .get()
            .map(|dirs| dirs.data.clone())
            .or_else(|| dirs::data_dir().map(|dir| dir.join(APP_NAME)))
            .ok_or(ConfigError::NoConfigDir)
    }

    /// The library database: `paths.library_path` if set, otherwise `library.sqlite3`
    /// in the output directory, beside the stories. On Android, and while the output
    /// directory is a relative path (which would move with the working directory), it
    /// is in [`Config::data_dir`] instead.
    pub fn library_path(&self) -> Result<PathBuf, ConfigError> {
        let in_data_dir = APP_DIRS.get().is_some();
        self.library_path_given(Self::data_dir()?, in_data_dir)
    }

    fn library_path_given(
        &self,
        data_dir: PathBuf,
        in_data_dir: bool,
    ) -> Result<PathBuf, ConfigError> {
        if let Some(path) = &self.paths.library_path {
            return Ok(crate::job::output::expand_path(path));
        }
        let output = self.output_dir();
        let folder = if in_data_dir || !output.is_absolute() {
            data_dir
        } else {
            output
        };
        Ok(folder.join(LIBRARY_FILE))
    }

    /// Where the library was kept before it moved beside the stories.
    pub fn earlier_library_path() -> Result<PathBuf, ConfigError> {
        Ok(Self::data_dir()?.join(LIBRARY_FILE))
    }

    /// Returns the effective names directory, using config or default.
    pub fn names_dir(&self) -> Result<PathBuf, ConfigError> {
        if let Some(ref dir) = self.paths.names_directory {
            Ok(dir.clone())
        } else {
            Ok(Self::config_dir()?.join("names"))
        }
    }

    /// Returns the API config to use for name scouting.
    pub fn scout_api_config(&self) -> Result<&ApiConfig, ConfigError> {
        self.scout_api
            .as_ref()
            .filter(|api| api.is_configured())
            .ok_or_else(|| {
                ConfigError::MissingValue(
                    "scout_api.key (set your name scout API key in config file)".to_string(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn test_language_prompts() {
        use crate::scrapers::SourceLanguage;
        let prompts = PromptsConfig::default();
        let japanese = prompts.for_language(SourceLanguage::Japanese);
        assert_eq!(japanese.name_scout, prompts.name_scout);
        let korean = prompts.for_language(SourceLanguage::Korean);
        assert!(korean.title_translation.contains("Korean to English"));
        assert!(
            korean
                .content_translation
                .contains("source language is Korean")
        );
        assert!(korean.name_scout.contains("말포이 = Malfoy"));
        assert!(!korean.name_scout.contains("romaji"));
        assert!(korean.name_scout.contains("family|given|unknown"));
    }

    #[test]
    fn the_library_lives_beside_the_stories_once_they_have_a_fixed_place() {
        let data = PathBuf::from("/data");
        let mut config = Config::default();
        let path =
            |config: &Config, android| config.library_path_given(data.clone(), android).unwrap();
        assert_eq!(
            path(&config, false),
            data.join("library.sqlite3"),
            "\".\" is no fixed place"
        );

        config.paths.output_directory = PathBuf::from("/stories");
        assert_eq!(
            path(&config, false),
            PathBuf::from("/stories/library.sqlite3")
        );
        assert_eq!(
            path(&config, true),
            data.join("library.sqlite3"),
            "Android keeps its own"
        );

        config.paths.output_directory = PathBuf::from("~/stories");
        let home = dirs::home_dir().unwrap();
        assert_eq!(path(&config, false), home.join("stories/library.sqlite3"));

        config.paths.library_path = Some(PathBuf::from("/elsewhere/my.sqlite3"));
        assert_eq!(path(&config, false), PathBuf::from("/elsewhere/my.sqlite3"));
    }

    #[test]
    fn jit_is_the_default_unless_a_job_says_what_to_translate() {
        use TranslationMode::{All, Jit};
        // Config files from before the setting existed get it too.
        let old: Config = toml::from_str("[translation]\nworkers = 2\n").unwrap();
        assert_eq!(old.translation.mode, Jit);
        let all: Config = toml::from_str("[translation]\nmode = \"all\"\n").unwrap();
        assert_eq!(all.translation.mode, All);

        assert_eq!(TranslationMode::for_job(None, Jit, None, false), Jit);
        assert_eq!(TranslationMode::for_job(None, All, None, false), All);
        assert_eq!(TranslationMode::for_job(None, Jit, Some(5), false), All);
        assert_eq!(TranslationMode::for_job(None, Jit, None, true), All);
        assert_eq!(TranslationMode::for_job(Some(Jit), All, Some(5), true), Jit);
    }

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert!(!config.api.is_configured());
        assert!(config.scout_api.is_some());
        assert!(!config.scout_api.as_ref().unwrap().is_configured());
        assert_eq!(config.translation.chunk_size_chars, 4000);
        assert_eq!(config.translation.workers, 1);
        assert_eq!(config.name_scout.workers, 1);
        assert_eq!(config.name_scout.request_timeout_sec, 300);
        assert_eq!(config.scraping.delay_between_requests_sec, 1.0);
    }

    #[test]
    fn test_api_configured_check() {
        let mut api = ApiConfig::default();
        assert!(!api.is_configured());

        api.key = "sk-real-key".to_string();
        assert!(api.is_configured());
    }

    #[test]
    fn test_config_round_trip() {
        let config = Config::default();
        let file = NamedTempFile::new().unwrap();

        config.save_to(file.path()).unwrap();

        let loaded = Config::load_from(file.path()).unwrap();
        assert_eq!(loaded.api.model, config.api.model);
        assert_eq!(
            loaded.translation.chunk_size_chars,
            config.translation.chunk_size_chars
        );
    }

    #[test]
    fn test_config_validation() {
        let config = Config::default();
        assert!(config.validate().is_err()); // API key not set

        let mut config = Config::default();
        config.api.key = "real-key".to_string();
        config.scout_api.as_mut().unwrap().key = "scout-key".to_string();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_config_validation_without_scout() {
        let mut config = Config::default();
        config.api.key = "real-key".to_string();
        assert!(config.validate_with_options(false).is_ok());
    }

    #[test]
    fn test_scout_api_required() {
        let config = Config::default();
        assert!(config.scout_api_config().is_err());
    }
}
