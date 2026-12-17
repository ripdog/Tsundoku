//! Finding and opening the library. The library lives beside the stories, which may be
//! on a drive that is not always connected, so a missing library is never quietly
//! replaced by an empty one: the frontend asks what to do.

use crate::config::Config;
use crate::error::ConfigError;
use serde::Serialize;
use std::path::{Path, PathBuf};
use thiserror::Error;
use tsundoku_store::{Library, StoreError};

/// File in [`Config::data_dir`] naming the library this device opened last.
const LAST_LIBRARY: &str = "last-library";

/// How to open the library.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Opening {
    /// Open the library that is there; if there is none, say so.
    Existing,
    /// Start an empty library, creating its folder if needed. Opens the library
    /// instead if one has appeared there since.
    New,
    /// Move the library at this path to where the library belongs, then open it.
    MoveFrom(PathBuf),
    /// Open the library, starting an empty one if there is none (Android, where it
    /// is in the app's own storage).
    CreateIfMissing,
}

/// Why there is no library to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissingLibrary {
    /// Where the library should be.
    pub path: PathBuf,
    /// The folder it should be in.
    pub folder: PathBuf,
    /// Whether that folder exists. When it doesn't, its drive may not be connected.
    pub folder_found: bool,
    /// A library this device used before, which could be moved there.
    pub earlier: Option<PathBuf>,
}

impl std::fmt::Display for MissingLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.folder_found {
            write!(f, "There is no library in {}", self.folder.display())
        } else {
            write!(
                f,
                "The library's folder, {}, was not found. Is its drive connected?",
                self.folder.display()
            )
        }
    }
}

/// Why the library could not be opened.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LibraryError {
    /// There is no library where it belongs.
    #[error("{0}")]
    Missing(MissingLibrary),
    /// A library cannot move onto another one.
    #[error("There is already a library at {}", .0.display())]
    AlreadyThere(PathBuf),
    /// The folder to move the library into does not exist.
    #[error("The folder {} was not found", .0.display())]
    NoFolder(PathBuf),
    /// The configuration does not say where.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The library could not be read or written.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// A file could not be moved or a folder created.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The failure.
        source: std::io::Error,
    },
}

fn io(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> LibraryError {
    let context = context.into();
    move |source| LibraryError::Io { context, source }
}

/// Opens the library the configuration names, as `opening` says.
pub fn open(config: &Config, opening: Opening) -> Result<Library, LibraryError> {
    let path = config.library_path()?;
    let data_dir = Config::data_dir()?;
    let earlier = Config::earlier_library_path()?;
    open_at(&path, &data_dir, &[earlier], opening)
}

/// Opens the library at `path`, remembering it in `data_dir`. `known` are other places
/// this device has kept a library.
fn open_at(
    path: &Path,
    data_dir: &Path,
    known: &[PathBuf],
    opening: Opening,
) -> Result<Library, LibraryError> {
    let library = match opening {
        Opening::Existing => match Library::open_existing(path) {
            Err(StoreError::NotFound(_)) => {
                return Err(LibraryError::Missing(missing(path, data_dir, known)));
            }
            result => result?,
        },
        Opening::New | Opening::CreateIfMissing => {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)
                    .map_err(io(format!("Failed to create {}", folder.display())))?;
            }
            Library::open(path)?
        }
        Opening::MoveFrom(from) => {
            move_library(&from, path)?;
            Library::open_existing(path)?
        }
    };
    // Only a hint for later; the library is open either way.
    let _ = std::fs::create_dir_all(data_dir).and_then(|()| {
        std::fs::write(
            data_dir.join(LAST_LIBRARY),
            path.to_string_lossy().as_bytes(),
        )
    });
    Ok(library)
}

/// What to tell the user about the library missing from `path`.
fn missing(path: &Path, data_dir: &Path, known: &[PathBuf]) -> MissingLibrary {
    let folder = path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let last = std::fs::read_to_string(data_dir.join(LAST_LIBRARY))
        .ok()
        .map(|text| PathBuf::from(text.trim()));
    let earlier = last
        .into_iter()
        .chain(known.iter().cloned())
        .find(|candidate| candidate != path && candidate.is_file());
    MissingLibrary {
        path: path.to_path_buf(),
        folder_found: folder.is_dir(),
        folder,
        earlier,
    }
}

/// Moves the library at `from` to `to`, whose folder must exist. The old file is kept
/// beside where it was, as `….moved`, in case anything goes wrong.
pub fn move_library(from: &Path, to: &Path) -> Result<(), LibraryError> {
    if to.exists() {
        return Err(LibraryError::AlreadyThere(to.to_path_buf()));
    }
    let folder = to.parent().unwrap_or(Path::new("/"));
    if !folder.is_dir() {
        return Err(LibraryError::NoFolder(folder.to_path_buf()));
    }
    let partial = with_suffix(to, ".partial");
    let _ = std::fs::remove_file(&partial);
    {
        // A copy through SQLite includes changes still in the write-ahead log.
        let library = Library::open_existing(from)?;
        library.copy_to(&partial)?;
    }
    std::fs::rename(&partial, to).map_err(io(format!(
        "Failed to move the library to {}",
        to.display()
    )))?;
    let kept = with_suffix(from, ".moved");
    std::fs::rename(from, &kept).map_err(io(format!(
        "The library was copied to {}, but {} could not be renamed",
        to.display(),
        from.display()
    )))?;
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Places {
        _root: tempfile::TempDir,
        data: PathBuf,
        stories: PathBuf,
        old: PathBuf,
    }

    fn places() -> Places {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let stories = root.path().join("drive/stories");
        Places {
            old: data.join("library.sqlite3"),
            data,
            stories,
            _root: root,
        }
    }

    impl Places {
        fn path(&self) -> PathBuf {
            self.stories.join("library.sqlite3")
        }

        fn open(&self, opening: Opening) -> Result<Library, LibraryError> {
            open_at(
                &self.path(),
                &self.data,
                std::slice::from_ref(&self.old),
                opening,
            )
        }

        fn missing(&self) -> MissingLibrary {
            match self.open(Opening::Existing) {
                Err(LibraryError::Missing(missing)) => missing,
                other => panic!("expected a missing library, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_missing_drive_is_reported_and_nothing_is_created() {
        let places = places();
        let missing = places.missing();
        assert!(!missing.folder_found);
        assert_eq!(missing.folder, places.stories);
        assert_eq!(missing.earlier, None);
        assert!(!places.stories.exists());
        assert!(missing.to_string().contains("Is its drive connected?"));

        // The drive is back, but holds no library yet.
        std::fs::create_dir_all(&places.stories).unwrap();
        let missing = places.missing();
        assert!(missing.folder_found);
        assert!(!places.path().exists());
    }

    #[test]
    fn a_new_library_creates_its_folder_and_is_remembered() {
        let places = places();
        drop(places.open(Opening::New).unwrap());
        assert!(places.path().is_file());
        assert!(places.open(Opening::Existing).is_ok());

        // Elsewhere now: the library last used is offered.
        let other = places.stories.with_file_name("other");
        std::fs::create_dir_all(&other).unwrap();
        let result = open_at(
            &other.join("library.sqlite3"),
            &places.data,
            &[],
            Opening::Existing,
        );
        match result {
            Err(LibraryError::Missing(missing)) => {
                assert_eq!(missing.earlier, Some(places.path()));
            }
            other => panic!("expected a missing library, got {other:?}"),
        }
    }

    #[test]
    fn the_library_from_before_moves_beside_the_stories() {
        let places = places();
        let device = {
            let mut old = Library::open(&places.old).unwrap();
            old.set_scout_limit(&tsundoku_store::NovelKey::new("syosetu", "n1"), Some(3))
                .unwrap();
            old.device().clone()
        };
        std::fs::create_dir_all(&places.stories).unwrap();
        assert_eq!(places.missing().earlier, Some(places.old.clone()));

        let library = places.open(Opening::MoveFrom(places.old.clone())).unwrap();
        assert_eq!(library.device(), &device);
        assert_eq!(library.last_local_seq(), 1);
        assert!(!places.old.exists());
        assert!(places.data.join("library.sqlite3.moved").is_file());
        drop(library);

        // Never onto another library, and only into a folder that is there.
        let again = std::fs::copy(places.path(), &places.old).map(|_| ());
        again.unwrap();
        assert!(matches!(
            move_library(&places.old, &places.path()),
            Err(LibraryError::AlreadyThere(_))
        ));
        assert!(matches!(
            move_library(&places.old, &places.stories.join("gone/library.sqlite3")),
            Err(LibraryError::NoFolder(_))
        ));
        assert!(places.old.is_file());
    }
}
