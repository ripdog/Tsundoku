//! The reader's dictionary: installing it, and looking words up.

use anyhow::{Result, bail};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tsundoku_core::progress::Reporter;
use tsundoku_dict::{DictError, Dictionary, Language, Lookup, Progress};

/// The Japanese dictionary, which is this device's own: it isn't synced.
#[derive(Clone)]
pub struct AppDictionary {
    shared: Arc<Shared>,
}

struct Shared {
    path: PathBuf,
    url: String,
    state: Mutex<State>,
    on_change: Reporter<()>,
}

#[derive(Default)]
struct State {
    /// Opened when first needed.
    open: Option<Dictionary>,
    installing: Option<Progress>,
    error: Option<String>,
}

/// What the settings page and the reader say about the dictionary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DictionaryView {
    /// Whether words can be looked up.
    pub installed: bool,
    /// What the data is and from when: "JMdict 2026-12-04".
    pub source: Option<String>,
    /// How many entries it has.
    pub entries: u64,
    /// The size of its file.
    pub bytes: u64,
    /// What an install is doing now, if one is running.
    pub activity: Option<String>,
    /// How far its download has got, 0 to 1, if known.
    pub progress: Option<f64>,
    /// Why the last install failed.
    pub error: Option<String>,
}

/// The answer to a lookup in a text that has a word at the place asked about.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LookupView {
    /// What was found; None if there is no dictionary yet.
    pub lookup: Option<Lookup>,
    /// What the data is and from when.
    pub source: Option<String>,
}

impl AppDictionary {
    /// The dictionary kept in `dir`. `on_change` hears when its [`DictionaryView`] does.
    pub(crate) fn new(dir: PathBuf, on_change: Reporter<()>) -> Self {
        let language = Language::Japanese;
        Self::with_source(dir, language.source_url().to_string(), on_change)
    }

    fn with_source(dir: PathBuf, url: String, on_change: Reporter<()>) -> Self {
        Self {
            shared: Arc::new(Shared {
                path: dir.join(Language::Japanese.file_name()),
                url,
                state: Mutex::default(),
                on_change,
            }),
        }
    }

    /// The state with the dictionary opened, if there is one that can be.
    fn opened(&self) -> MutexGuard<'_, State> {
        let mut state = self.shared.lock();
        // The file is about to be replaced while it is being built.
        if state.open.is_none()
            && state.installing != Some(Progress::Building)
            && self.shared.path.exists()
        {
            match Dictionary::open(&self.shared.path, Language::Japanese) {
                Ok(dictionary) => state.open = Some(dictionary),
                // From another version: the same as having none.
                Err(DictError::OtherVersion) => {}
                Err(error) => state.error = Some(error.to_string()),
            }
        }
        state
    }

    /// What there is to say about the dictionary.
    pub fn view(&self) -> DictionaryView {
        let state = self.opened();
        let info = state.open.as_ref().map(Dictionary::info);
        let (activity, progress) = match state.installing {
            None => (None, None),
            Some(Progress::Downloading { received, total }) => (
                Some("Downloading".to_string()),
                total
                    .filter(|total| *total > 0)
                    .map(|total| received as f64 / total as f64),
            ),
            Some(_) => (Some("Preparing".to_string()), None),
        };
        DictionaryView {
            installed: info.is_some(),
            source: state.source(),
            entries: info.map_or(0, |info| info.entries),
            bytes: (self.shared.path.metadata()).map_or(0, |file| file.len()),
            activity,
            progress,
            error: state.error.clone(),
        }
    }

    /// Finds the word at `offset` (in UTF-16 units) in `text`. Returns None if there
    /// is none there, or nothing in a language with a dictionary.
    pub fn lookup(&self, text: &str, offset: usize) -> Result<Option<LookupView>> {
        let state = self.opened();
        let Some(dictionary) = &state.open else {
            let unit = char::decode_utf16(text.encode_utf16().skip(offset)).next();
            let ours = unit.and_then(|c| c.ok()).and_then(Language::of).is_some();
            return Ok(ours.then_some(LookupView {
                lookup: None,
                source: None,
            }));
        };
        Ok(dictionary.lookup(text, offset)?.map(|lookup| LookupView {
            lookup: Some(lookup),
            source: state.source(),
        }))
    }

    /// Downloads the latest data and replaces the dictionary. Progress, and why it
    /// failed if it does, are in the [`DictionaryView`].
    pub(crate) async fn install(&self) {
        {
            let mut state = self.shared.lock();
            if state.installing.is_some() {
                return;
            }
            state.error = None;
            state.installing = Some(Progress::Downloading {
                received: 0,
                total: None,
            });
        }
        self.shared.on_change.report(());
        let shared = &self.shared;
        let result =
            tsundoku_dict::install(Language::Japanese, &shared.url, &shared.path, |progress| {
                let mut state = shared.lock();
                state.installing = Some(progress);
                if progress == Progress::Building {
                    // Some systems don't replace a file that is open.
                    state.open = None;
                }
                drop(state);
                shared.on_change.report(());
            })
            .await;
        {
            let mut state = shared.lock();
            state.installing = None;
            state.error = result.err().map(|error| error.to_string());
        }
        shared.on_change.report(());
    }

    /// Deletes the dictionary.
    pub fn remove(&self) -> Result<()> {
        {
            let mut state = self.shared.lock();
            if state.installing.is_some() {
                bail!("The dictionary is being installed");
            }
            state.open = None;
            state.error = None;
            match std::fs::remove_file(&self.shared.path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into());
                }
                _ => {}
            }
        }
        self.shared.on_change.report(());
        Ok(())
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn source(&self) -> Option<String> {
        let info = self.open.as_ref()?.info();
        Some(match &info.date {
            Some(date) => format!("{} {date}", info.source),
            None => info.source.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    const DATA: &str = r#"<!DOCTYPE JMdict [<!ENTITY n "noun">]>
<!-- JMdict created: 2026-12-04 -->
<JMdict><entry><ent_seq>1</ent_seq><k_ele><keb>大地</keb></k_ele><r_ele><reb>だいち</reb></r_ele>
<sense><pos>&n;</pos><gloss>earth</gloss></sense></entry></JMdict>"#;

    #[tokio::test]
    async fn installs_looks_up_and_removes() {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_string(DATA))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let (changes, mut changed) = tokio::sync::mpsc::unbounded_channel();
        let dictionary =
            AppDictionary::with_source(dir.path().join("new"), server.uri(), changes.into());

        assert!(!dictionary.view().installed);
        // There is a word, but nothing to find it in; and there is no word.
        let nothing = LookupView {
            lookup: None,
            source: None,
        };
        assert_eq!(dictionary.lookup("「大地", 1).unwrap(), Some(nothing));
        assert_eq!(dictionary.lookup("「大地", 0).unwrap(), None);
        assert_eq!(dictionary.lookup("「大地", 9).unwrap(), None);

        dictionary.install().await;
        assert!(changed.try_recv().is_ok());
        let view = dictionary.view();
        assert_eq!(view.source.as_deref(), Some("JMdict 2026-12-04"));
        assert!(view.installed && view.bytes > 0 && view.activity.is_none());
        let found = dictionary.lookup("「大地", 1).unwrap().unwrap();
        assert_eq!(
            found.lookup.unwrap().found[0].meanings[0].glosses,
            ["earth"]
        );

        dictionary.remove().unwrap();
        assert!(!dictionary.view().installed);
    }

    #[tokio::test]
    async fn says_why_an_install_failed() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let dictionary = AppDictionary::with_source(
            dir.path().to_path_buf(),
            server.uri(),
            Reporter::new(|()| {}),
        );
        dictionary.install().await;
        let view = dictionary.view();
        assert!(!view.installed && view.activity.is_none());
        assert!(view.error.unwrap().contains("404"));
    }
}
