//! Tsundoku - Japanese and Korean web novel downloader and translator.
//!
//! This library provides functionality for:
//! - Scraping novels from Japanese and Korean platforms (Syosetu, Kakuyomu, Pixiv, Novelpia)
//! - Extracting and managing character name mappings
//! - Translating content using OpenAI-compatible APIs

pub mod agent_translation;
pub mod config;
pub mod console;
mod cookies;
pub mod error;
pub mod name_mapping;
pub mod name_scout;
pub mod scrapers;
pub mod translator;
pub mod utils;
pub mod work_queue;

// Re-export commonly used types
pub use config::Config;
pub use console::Console;
pub use error::{ConfigError, NameMappingError, ScraperError, TranslationError};
pub use name_mapping::{NameEntry, NameMappingStore, NamePart};
pub use name_scout::NameScout;
pub use scrapers::{ChapterInfo, ChapterList, NovelInfo, Scraper, ScraperRegistry, SourceLanguage};
pub use translator::{ProgressInfo, Translator};
