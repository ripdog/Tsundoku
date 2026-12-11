//! Importing story folders and name files written before the library existed.
//!
//! Each `[site: id] Title` folder in the output directory becomes a novel:
//! `Original/NNN - title.txt` (or `original.txt` for a one-shot) become source
//! chapters, `NNN - title.txt` (or `oneshot.txt`) become translations, and the
//! novel's names file supplies name votes, hand-picked names and scout coverage.
//! Novels already in the library are left alone, so importing twice is safe.

use crate::job::output::{ONESHOT_ORIGINAL, ONESHOT_TRANSLATED, ORIGINAL_DIR};
use crate::name_mapping::NameMappingData;
use crate::progress::Reporter;
use crate::translator::split_lines;
use regex::Regex;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use thiserror::Error;
use tsundoku_store::{
    BlobHash, Library, NewTranslation, NovelKey, OpKind, Segment, SharedLibrary, StoreError,
};

/// Model recorded for imported translations, whose real model is unknown.
pub const IMPORTED_MODEL: &str = "unknown (imported)";

/// `[site: id] Title`
static FOLDER_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[([^:\]]+): ([^\]]+)\] ?(.*)$").expect("Invalid FOLDER_REGEX"));

/// `[id] Title`, the naming used before folders recorded the site.
static LEGACY_FOLDER_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[[^\]]+\]").expect("Invalid LEGACY_FOLDER_REGEX"));

/// `NNN - title.txt`
static CHAPTER_FILE_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+) - (.*)\.txt$").expect("Invalid CHAPTER_FILE_REGEX"));

/// What happened to one folder.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ImportEvent {
    /// A novel was imported.
    Imported(ImportedNovel),
    /// A folder was left out.
    Skipped {
        /// Folder name inside the output directory.
        folder: String,
        /// Why.
        reason: SkipReason,
    },
}

/// A novel added to the library.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedNovel {
    /// Folder name inside the output directory.
    pub folder: String,
    /// The novel.
    pub novel: NovelKey,
    /// Source chapters imported.
    pub chapters: usize,
    /// Translations imported.
    pub translations: usize,
    /// Names imported.
    pub names: usize,
    /// Translated files with no original to pair with, which were left out.
    pub unmatched_translations: Vec<String>,
}

/// Why a folder was not imported.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum SkipReason {
    /// The novel is already in the library.
    AlreadyInLibrary,
    /// The folder uses the old `[id] Title` naming, which does not say which
    /// site the novel came from. Run a job for the novel once with the old
    /// version, or rename the folder to `[site: id] Title`.
    LegacyName,
    /// A file could not be read; nothing from the folder was imported.
    Unreadable(String),
}

/// Everything an import did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportReport {
    /// Novels added.
    pub imported: Vec<ImportedNovel>,
    /// Folders left out, with the reason.
    pub skipped: Vec<(String, SkipReason)>,
}

/// Why an import stopped.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ImportError {
    /// The output directory could not be listed.
    #[error("Failed to list {}", path.display())]
    ListDir {
        /// The directory.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// Writing to the library failed.
    #[error("Library error")]
    Library(#[from] StoreError),
}

/// Imports every story folder in `output_dir`, with names from `names_dir`.
pub async fn import_folders(
    library: &SharedLibrary,
    output_dir: PathBuf,
    names_dir: PathBuf,
    reporter: Option<Reporter<ImportEvent>>,
) -> Result<ImportReport, ImportError> {
    library
        .call(move |library| import_blocking(library, &output_dir, &names_dir, reporter.as_ref()))
        .await
}

/// Blocking version of [`import_folders`].
pub fn import_blocking(
    library: &mut Library,
    output_dir: &Path,
    names_dir: &Path,
    reporter: Option<&Reporter<ImportEvent>>,
) -> Result<ImportReport, ImportError> {
    let list_error = |source| ImportError::ListDir {
        path: output_dir.to_path_buf(),
        source,
    };
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(output_dir).map_err(list_error)? {
        let entry = entry.map_err(list_error)?;
        if std::fs::metadata(entry.path()).is_ok_and(|metadata| metadata.is_dir()) {
            folders.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    folders.sort();

    let mut report = ImportReport::default();
    for folder in folders {
        let event = match import_folder(library, output_dir, names_dir, &folder)? {
            Some(Ok(novel)) => {
                report.imported.push(novel.clone());
                ImportEvent::Imported(novel)
            }
            Some(Err(reason)) => {
                report.skipped.push((folder.clone(), reason.clone()));
                ImportEvent::Skipped { folder, reason }
            }
            None => continue,
        };
        if let Some(reporter) = reporter {
            reporter.report(event);
        }
    }
    Ok(report)
}

/// Imports one folder. `None` means it is not a story folder at all.
fn import_folder(
    library: &mut Library,
    output_dir: &Path,
    names_dir: &Path,
    folder: &str,
) -> Result<Option<Result<ImportedNovel, SkipReason>>, StoreError> {
    let Some(captures) = FOLDER_REGEX.captures(folder) else {
        return Ok(LEGACY_FOLDER_REGEX
            .is_match(folder)
            .then_some(Err(SkipReason::LegacyName)));
    };
    let key = NovelKey::new(&captures[1], &captures[2]);
    let title = captures[3].to_string();

    if library.novel(&key)?.is_some() {
        return Ok(Some(Err(SkipReason::AlreadyInLibrary)));
    }
    let loaded = match LoadedNovel::read(&output_dir.join(folder), names_dir, &key, &title) {
        Ok(loaded) => loaded,
        Err(message) => return Ok(Some(Err(SkipReason::Unreadable(message)))),
    };
    Ok(Some(Ok(loaded.write(library, folder)?)))
}

/// A chapter file: its title (from the file name) and text.
struct ChapterFile {
    title: String,
    text: String,
}

/// A folder's contents, read in full before anything is written.
struct LoadedNovel {
    key: NovelKey,
    title: String,
    oneshot: bool,
    originals: BTreeMap<u32, ChapterFile>,
    translations: BTreeMap<u32, ChapterFile>,
    unmatched: Vec<String>,
    names: Option<NameMappingData>,
}

impl LoadedNovel {
    fn read(dir: &Path, names_dir: &Path, key: &NovelKey, title: &str) -> Result<Self, String> {
        let mut originals = BTreeMap::new();
        let mut translations = BTreeMap::new();
        let mut unmatched = Vec::new();

        let oneshot_original = dir.join(ONESHOT_ORIGINAL);
        let oneshot = oneshot_original.is_file();
        if oneshot {
            let file = |text| ChapterFile {
                title: title.to_string(),
                text,
            };
            originals.insert(1, file(read_text(&oneshot_original)?));
            let translated = dir.join(ONESHOT_TRANSLATED);
            if translated.is_file() {
                translations.insert(1, file(read_text(&translated)?));
            }
        } else {
            let original_dir = dir.join(ORIGINAL_DIR);
            if original_dir.is_dir() {
                originals = read_chapter_files(&original_dir)?;
            }
            for (number, file) in read_chapter_files(dir)? {
                if originals.contains_key(&number) {
                    translations.insert(number, file);
                } else {
                    unmatched.push(format!("{number} - {}.txt", file.title));
                }
            }
        }

        let names_file = names_dir.join(if cfg!(windows) {
            format!("{} - {}.json", key.site, key.source_id)
        } else {
            format!("{}: {}.json", key.site, key.source_id)
        });
        let names = if names_file.is_file() {
            let text = read_text(&names_file)?;
            Some(
                serde_json::from_str(&text)
                    .map_err(|error| format!("{}: {error}", names_file.display()))?,
            )
        } else {
            None
        };

        Ok(Self {
            key: key.clone(),
            title: title.to_string(),
            oneshot,
            originals,
            translations,
            unmatched,
            names,
        })
    }

    fn write(self, library: &mut Library, folder: &str) -> Result<ImportedNovel, StoreError> {
        let key = &self.key;
        let translated_title = (!self.title.is_empty()).then_some(self.title.as_str());
        library.set_novel_info(key, None, translated_title, None, Some(self.oneshot))?;

        let mut revisions: BTreeMap<u32, (BlobHash, usize)> = BTreeMap::new();
        for (number, file) in &self.originals {
            let revision =
                library.add_source_chapter(key, *number, &file.title, None, &file.text)?;
            revisions.insert(*number, (revision, split_lines(&file.text).len()));
        }

        for (number, file) in &self.translations {
            let (source, source_lines) = revisions[number].clone();
            let paragraphs: Vec<String> = file
                .text
                .lines()
                .map(str::trim_end)
                .filter(|line| !line.trim().is_empty())
                .map(str::to_string)
                .collect();
            let alignment = vec![Segment {
                source: 0..source_lines as u32,
                target: 0..paragraphs.len() as u32,
            }];
            library.add_translation(NewTranslation {
                novel: key.clone(),
                number: *number,
                source,
                title: file.title.clone(),
                paragraphs,
                alignment,
                model: IMPORTED_MODEL.to_string(),
                prompt_hash: String::new(),
                paragraph_markers: false,
            })?;
        }

        let mut name_count = 0;
        if let Some(names) = &self.names {
            name_count = import_names(library, key, names)?;
        }

        Ok(ImportedNovel {
            folder: folder.to_string(),
            novel: key.clone(),
            chapters: self.originals.len(),
            translations: self.translations.len(),
            names: name_count,
            unmatched_translations: self.unmatched,
        })
    }
}

/// Records the old file's votes, keeps its chosen renderings where they differ
/// from what the votes alone would pick, and copies its coverage.
fn import_names(
    library: &mut Library,
    key: &NovelKey,
    names: &NameMappingData,
) -> Result<usize, StoreError> {
    let mut originals: Vec<&String> = names.names.keys().collect();
    originals.sort();
    for original in &originals {
        let info = &names.names[*original];
        let mut votes: Vec<(&String, &u32)> = info.votes.iter().collect();
        votes.sort();
        for (english, count) in votes {
            if *count == 0 {
                continue;
            }
            library.record(OpKind::NameVote {
                novel: key.clone(),
                original: original.to_string(),
                english: english.clone(),
                part: info.part.as_str().to_string(),
                count: *count,
            })?;
        }
    }

    let mapping = library.name_mapping(key)?;
    for original in &originals {
        let info = &names.names[*original];
        let Some(english) = &info.english else {
            continue;
        };
        if mapping.get(*original).map(|choice| &choice.english) != Some(english) {
            library.set_name(key, original, Some(english), info.part.as_str())?;
        }
    }

    library.add_scout_coverage(key, &names.coverage)?;
    Ok(originals.len())
}

/// Reads `NNN - title.txt` files in `dir`, keyed by chapter number. If two
/// files share a number, the first by name wins.
fn read_chapter_files(dir: &Path) -> Result<BTreeMap<u32, ChapterFile>, String> {
    let entries = std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
        if entry.path().is_file() {
            paths.push(entry.path());
        }
    }
    paths.sort();

    let mut files = BTreeMap::new();
    for path in paths {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(captures) = CHAPTER_FILE_REGEX.captures(&name) else {
            continue;
        };
        let Ok(number) = captures[1].parse::<u32>() else {
            continue;
        };
        if files.contains_key(&number) {
            continue;
        }
        files.insert(
            number,
            ChapterFile {
                title: captures[2].to_string(),
                text: read_text(&path)?,
            },
        );
    }
    Ok(files)
}

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn novel() -> NovelKey {
        NovelKey::new("syosetu", "n1")
    }

    #[test]
    fn imports_chapters_translations_names_and_coverage() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("out");
        let names = root.path().join("names");
        let story = out.join("[syosetu: n1] The Story");
        write(&story.join("Original/01 - 第一話.txt"), "一行目\n\n三行目");
        write(&story.join("Original/02 - 第二話.txt"), "二話");
        write(
            &story.join("01 - Chapter One.txt"),
            "Line one.\n\nLine three.\n",
        );
        write(&story.join("03 - Orphan.txt"), "No original.");
        write(&out.join("[n2] Old Style/Original/1 - x.txt"), "x");
        write(&out.join("not a story/readme.txt"), "x");
        write(
            &names.join(if cfg!(windows) {
                "syosetu - n1.json"
            } else {
                "syosetu: n1.json"
            }),
            r#"{
                "names": {
                    "太郎": {"part": "given", "votes": {"Taro": 3, "Tarou": 1}, "english": "Taro", "count": 3},
                    "花子": {"part": "given", "votes": {"Hanako": 2}, "english": "Hana", "count": 2}
                },
                "coverage": [1, 2]
            }"#,
        );

        let mut library = Library::open_in_memory().unwrap();
        let report = import_blocking(&mut library, &out, &names, None).unwrap();

        assert_eq!(report.imported.len(), 1);
        let imported = &report.imported[0];
        assert_eq!(imported.novel, novel());
        assert_eq!(
            (imported.chapters, imported.translations, imported.names),
            (2, 1, 2)
        );
        assert_eq!(imported.unmatched_translations, vec!["3 - Orphan.txt"]);
        assert_eq!(
            report.skipped,
            vec![("[n2] Old Style".to_string(), SkipReason::LegacyName)]
        );

        let stored = library.novel(&novel()).unwrap().unwrap();
        assert_eq!(stored.translated_title.as_deref(), Some("The Story"));
        assert_eq!(stored.oneshot, Some(false));
        assert_eq!(
            library.source_chapter(&novel(), 1).unwrap().unwrap().title,
            "第一話"
        );

        let translation = library.current_translation(&novel(), 1).unwrap().unwrap();
        assert_eq!(translation.paragraphs, vec!["Line one.", "Line three."]);
        assert_eq!(translation.summary.model, IMPORTED_MODEL);
        assert_eq!(
            translation.alignment,
            vec![Segment {
                source: 0..3,
                target: 0..2
            }]
        );

        let mapping = library.name_mapping(&novel()).unwrap();
        assert_eq!(mapping["太郎"].english, "Taro");
        assert_eq!(mapping["太郎"].votes, 3);
        assert!(!mapping["太郎"].manual);
        // A rendering chosen by hand survives as an override.
        assert_eq!(mapping["花子"].english, "Hana");
        assert!(mapping["花子"].manual);
        assert_eq!(library.scout_coverage(&novel()).unwrap().len(), 2);

        // Importing again changes nothing.
        let ops = library.ops_since(library.device(), 0).unwrap().len();
        let again = import_blocking(&mut library, &out, &names, None).unwrap();
        assert!(again.imported.is_empty());
        assert!(again.skipped.contains(&(
            "[syosetu: n1] The Story".to_string(),
            SkipReason::AlreadyInLibrary
        )));
        assert_eq!(library.ops_since(library.device(), 0).unwrap().len(), ops);
    }

    #[test]
    fn imports_oneshots_and_skips_unreadable_folders_whole() {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("out");
        write(&out.join("[pixiv: 7] Short/original.txt"), "本文");
        write(&out.join("[pixiv: 7] Short/oneshot.txt"), "Text");
        write(&out.join("[kakuyomu: 9] Broken/Original/1 - 一.txt"), "一");
        std::fs::write(
            out.join("[kakuyomu: 9] Broken/Original/2 - 二.txt"),
            [0xff, 0xfe, 0x00],
        )
        .unwrap();

        let mut library = Library::open_in_memory().unwrap();
        let report = import_blocking(&mut library, &out, &root.path().join("names"), None).unwrap();

        assert_eq!(report.imported.len(), 1);
        let oneshot = NovelKey::new("pixiv", "7");
        assert_eq!(
            library.novel(&oneshot).unwrap().unwrap().oneshot,
            Some(true)
        );
        assert_eq!(
            library
                .current_translation(&oneshot, 1)
                .unwrap()
                .unwrap()
                .paragraphs,
            vec!["Text"]
        );

        assert!(matches!(
            &report.skipped[..],
            [(folder, SkipReason::Unreadable(_))] if folder == "[kakuyomu: 9] Broken"
        ));
        assert!(
            library
                .novel(&NovelKey::new("kakuyomu", "9"))
                .unwrap()
                .is_none()
        );
    }
}
