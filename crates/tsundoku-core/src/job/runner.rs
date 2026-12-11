//! The job pipeline: prepare, download, scout, review, translate.

use super::events::{JobEvent, JobPhase, ScoutSkipReason};
use super::gate::Gate;
use super::output;
use super::{JobError, JobOutcome, JobSpec};
use crate::config::Config;
use crate::name_mapping::{NameEntry, NamePart, apply_names, is_acceptable};
use crate::name_scout::{
    NameScout, NameScoutEvent, NameScoutProgress, ScoutProgressInfo, build_chapter_payload,
};
use crate::progress::Reporter;
use crate::scrapers::{ChapterInfo, ChapterList, NovelInfo, Scraper, ScraperRegistry};
use crate::translator::{
    ProgressInfo, TranslatedText, TranslationEvent, TranslationProgress, Translator, split_lines,
};
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use tokio::sync::mpsc;
use tsundoku_store::{
    BlobHash, Library, NameChoice, NewTranslation, NovelKey, SharedLibrary, StoreError,
};

/// Owns everything a job needs; consumed by [`Runner::run`].
pub(crate) struct Runner {
    pub(crate) config: Config,
    pub(crate) registry: ScraperRegistry,
    pub(crate) library: SharedLibrary,
    pub(crate) spec: JobSpec,
    pub(crate) events: Reporter<JobEvent>,
    pub(crate) gate: Gate,
    pub(crate) review: mpsc::UnboundedReceiver<()>,
}

/// State shared by every pipeline stage.
struct Ctx<'a> {
    config: &'a Config,
    spec: &'a JobSpec,
    scraper: &'a dyn Scraper,
    novel: &'a NovelInfo,
    key: &'a NovelKey,
    library: &'a SharedLibrary,
    translator: &'a Translator,
    scout: &'a NameScout,
    events: &'a Reporter<JobEvent>,
    gate: &'a Gate,
}

impl Ctx<'_> {
    fn emit(&self, event: JobEvent) {
        self.events.report(event);
    }

    /// Runs `work` against the library off the async runtime.
    async fn library<R, F>(&self, work: F) -> Result<R, JobError>
    where
        F: FnOnce(&mut Library) -> Result<R, StoreError> + Send + 'static,
        R: Send + 'static,
    {
        Ok(self.library.call(work).await?)
    }
}

/// A chapter's original text, ready to scout and translate.
struct Chapter {
    number: u32,
    title: String,
    revision: BlobHash,
    content: String,
}

/// A chapter queued for translation, with names already substituted.
struct PendingTranslation {
    number: u32,
    title: String,
    revision: BlobHash,
    mapped_title: String,
    mapped_content: String,
}

/// A translated chapter, ready to save.
struct TranslatedChapter {
    number: u32,
    revision: BlobHash,
    title: String,
    text: TranslatedText,
}

impl Runner {
    pub(crate) async fn run(self) -> Result<JobOutcome, JobError> {
        let Runner {
            config,
            registry,
            library,
            spec,
            events,
            gate,
            mut review,
        } = self;

        events.report(JobEvent::PhaseStarted(JobPhase::Preparing));
        config
            .validate_with_options(spec.scout.enabled)
            .map_err(JobError::Config)?;

        let scraper = registry
            .find_for_url(&spec.url)
            .ok_or_else(|| JobError::UnsupportedUrl(spec.url.clone()))?;
        events.report(JobEvent::ScraperSelected {
            name: scraper.name(),
        });

        let novel = gate
            .cancellable(scraper.get_novel_info(&spec.url))
            .await?
            .map_err(JobError::NovelInfo)?;
        events.report(JobEvent::NovelFound {
            title: novel.title.clone(),
            novel_id: novel.novel_id.clone(),
        });

        let chapter_list = gate
            .cancellable(scraper.get_chapter_list(&novel.base_url))
            .await?
            .map_err(JobError::ChapterList)?;
        events.report(JobEvent::ChapterListFetched {
            chapters: match &chapter_list {
                ChapterList::OneShot => None,
                ChapterList::Chapters(chapters) => Some(chapters.len()),
            },
        });

        let (start, end) = chapter_range(spec.start, spec.end, &chapter_list)?;
        if !chapter_list.is_oneshot() {
            events.report(JobEvent::RangeSelected {
                start,
                end,
                total: chapter_list.len() as u32,
            });
        }

        // A novel translated before the library existed must be imported first,
        // or every chapter would be downloaded and translated again.
        let key = NovelKey::new(scraper.id(), novel.novel_id.as_str());
        let output_dir = output::expand_path(&config.paths.output_directory);
        let known = {
            let key = key.clone();
            library.call(move |library| library.novel(&key)).await?
        };
        if known.is_none()
            && let Some(folder) =
                output::find_story_folder(&output_dir, scraper.id(), &novel.novel_id).await
        {
            return Err(JobError::NotImported { folder });
        }
        {
            let key = key.clone();
            let title = novel.title.clone();
            let url = novel.base_url.clone();
            let oneshot = chapter_list.is_oneshot();
            library
                .call(move |library| {
                    library.set_novel_info(&key, Some(&title), None, Some(&url), Some(oneshot))
                })
                .await?;
        }

        let (name_count, covered) = {
            let key = key.clone();
            library
                .call(move |library| {
                    Ok::<_, StoreError>((
                        library.name_mapping(&key)?.len(),
                        library.scout_coverage(&key)?.len(),
                    ))
                })
                .await?
        };
        events.report(JobEvent::NameMappingLoaded {
            names: name_count,
            covered_chapters: covered,
        });

        // Select source-language instructions while retaining the user's configured prompts.
        let prompts = config.prompts.for_language(scraper.source_language());
        let translator = Translator::new(
            config.api.clone(),
            config.translation.clone(),
            prompts.title_translation.clone(),
            prompts.content_translation.clone(),
        );
        let scout_api = if spec.scout.enabled {
            config.scout_api_config().map_err(JobError::Config)?.clone()
        } else {
            config.api.clone()
        };
        let scout = NameScout::new(
            scout_api,
            config.name_scout.clone(),
            prompts.name_scout.clone(),
        );

        let ctx = Ctx {
            config: &config,
            spec: &spec,
            scraper,
            novel: &novel,
            key: &key,
            library: &library,
            translator: &translator,
            scout: &scout,
            events: &events,
            gate: &gate,
        };

        let (layout, chapters) = match &chapter_list {
            ChapterList::OneShot => (
                Layout::OneShot,
                vec![ChapterInfo {
                    number: 1,
                    title: novel.title.clone(),
                    url: novel.base_url.clone(),
                }],
            ),
            ChapterList::Chapters(chapters) => (
                Layout::Chapters {
                    total: chapters.len(),
                },
                chapters
                    .iter()
                    .filter(|chapter| (start..=end).contains(&chapter.number))
                    .cloned()
                    .collect(),
            ),
        };
        run_pipeline(&ctx, &output_dir, layout, &chapters, &mut review).await
    }
}

/// Settles the inclusive chapter range to process.
fn chapter_range(
    start: Option<u32>,
    end: Option<u32>,
    chapter_list: &ChapterList,
) -> Result<(u32, u32), JobError> {
    // One-shots cannot use a range
    if chapter_list.is_oneshot() {
        if start.is_some() || end.is_some() {
            return Err(JobError::InvalidRange(
                "Cannot use --start or --end with one-shot stories".to_string(),
            ));
        }
        return Ok((1, 1));
    }

    let total_chapters = chapter_list.len() as u32;
    let start_chapter = start.unwrap_or(1);
    let end_chapter = end.unwrap_or(total_chapters);

    if start_chapter > end_chapter {
        return Err(JobError::InvalidRange(format!(
            "Start chapter ({}) cannot be greater than end chapter ({})",
            start_chapter, end_chapter
        )));
    }

    if end_chapter > total_chapters {
        return Err(JobError::InvalidRange(format!(
            "End chapter ({}) exceeds total chapters ({})",
            end_chapter, total_chapters
        )));
    }

    Ok((start_chapter, end_chapter))
}

/// How a story's text files are laid out.
#[derive(Debug, Clone, Copy)]
enum Layout {
    /// `original.txt` and `oneshot.txt` in the story folder.
    OneShot,
    /// `Original/NNN - title.txt` and `NNN - translated title.txt`.
    Chapters {
        /// Chapters in the novel, for zero-padding.
        total: usize,
    },
}

/// The story's folder of text files, mirroring what is in the library.
struct Mirror {
    dir: PathBuf,
    layout: Layout,
}

impl Mirror {
    fn chapter_number(&self, number: u32) -> String {
        match self.layout {
            Layout::OneShot => number.to_string(),
            Layout::Chapters { total } => output::chapter_number(number, total),
        }
    }

    fn original_path(&self, number: u32, title: &str) -> PathBuf {
        match self.layout {
            Layout::OneShot => self.dir.join(output::ONESHOT_ORIGINAL),
            Layout::Chapters { .. } => {
                self.dir
                    .join(output::ORIGINAL_DIR)
                    .join(output::chapter_filename(
                        &self.chapter_number(number),
                        title,
                    ))
            }
        }
    }

    async fn create(&self) -> Result<(), JobError> {
        match self.layout {
            Layout::OneShot => create_dir(&self.dir).await,
            Layout::Chapters { .. } => create_dir(&self.dir.join(output::ORIGINAL_DIR)).await,
        }
    }

    /// Writes the original text unless its file already exists.
    async fn write_original(&self, number: u32, title: &str, text: &str) -> Result<(), JobError> {
        let path = self.original_path(number, title);
        if !file_exists(&path).await {
            write_file(&path, text).await?;
        }
        Ok(())
    }

    async fn has_translation(&self, number: u32) -> Result<bool, JobError> {
        match self.layout {
            Layout::OneShot => Ok(file_exists(&self.dir.join(output::ONESHOT_TRANSLATED)).await),
            Layout::Chapters { .. } => {
                output::translation_exists(&self.dir, &self.chapter_number(number))
                    .await
                    .map_err(JobError::io(format!(
                        "Failed to list translations in {}",
                        self.dir.display()
                    )))
            }
        }
    }

    /// Writes a translation, replacing any earlier file for the chapter.
    /// Returns the file name.
    async fn write_translation(
        &self,
        number: u32,
        title: &str,
        paragraphs: &[String],
    ) -> Result<String, JobError> {
        let file = match self.layout {
            Layout::OneShot => output::ONESHOT_TRANSLATED.to_string(),
            Layout::Chapters { .. } => {
                let chapter_num_str = self.chapter_number(number);
                output::remove_translations(&self.dir, &chapter_num_str)
                    .await
                    .map_err(JobError::io(format!(
                        "Failed to replace the translation of chapter {number} in {}",
                        self.dir.display()
                    )))?;
                output::chapter_filename(&chapter_num_str, title)
            }
        };
        write_file(&self.dir.join(&file), &paragraphs.join("\n\n")).await?;
        Ok(file)
    }
}

/// Downloads, scouts and translates the chosen chapters.
async fn run_pipeline(
    ctx: &Ctx<'_>,
    output_dir: &Path,
    layout: Layout,
    chapters: &[ChapterInfo],
    review: &mut mpsc::UnboundedReceiver<()>,
) -> Result<JobOutcome, JobError> {
    ctx.emit(JobEvent::PhaseStarted(JobPhase::Downloading));
    let translated_title = novel_translated_title(ctx).await?;
    let mirror = if ctx.config.paths.write_text_files {
        let mirror = Mirror {
            dir: resolve_story_dir(ctx, output_dir, &translated_title).await,
            layout,
        };
        mirror.create().await?;
        Some(mirror)
    } else {
        None
    };

    let downloaded = download_chapters(ctx, mirror.as_ref(), chapters).await?;
    let story_dir = mirror.as_ref().map(|mirror| mirror.dir.clone());
    if downloaded.is_empty() {
        ctx.emit(JobEvent::NoChapters);
        return Ok(JobOutcome {
            story_dir,
            chapters_downloaded: 0,
            chapters_translated: 0,
        });
    }

    if scout_names(ctx, &downloaded).await? && ctx.spec.scout.review {
        review_names(ctx, review).await?;
    }

    ctx.emit(JobEvent::PhaseStarted(JobPhase::Translating));
    let chapters_translated = translate_chapters(ctx, mirror.as_ref(), &downloaded).await?;

    Ok(JobOutcome {
        story_dir,
        chapters_downloaded: downloaded.len(),
        chapters_translated,
    })
}

/// The novel's English title, translating it the first time.
async fn novel_translated_title(ctx: &Ctx<'_>) -> Result<String, JobError> {
    let key = ctx.key.clone();
    let stored = ctx
        .library(move |library| {
            Ok(library
                .novel(&key)?
                .and_then(|novel| novel.translated_title))
        })
        .await?;
    if let Some(title) = stored {
        return Ok(title);
    }

    ctx.emit(JobEvent::TranslatingFolderTitle);
    let title = ctx
        .gate
        .cancellable(ctx.translator.translate(&ctx.novel.title, true, None))
        .await?
        .map_err(JobError::FolderTitle)?;
    let key = ctx.key.clone();
    let stored_title = title.clone();
    ctx.library(move |library| library.set_novel_info(&key, None, Some(&stored_title), None, None))
        .await?;
    Ok(title)
}

/// Finds the story's folder, or names a new one from the translated title.
async fn resolve_story_dir(ctx: &Ctx<'_>, output_dir: &Path, translated_title: &str) -> PathBuf {
    let scraper_id = ctx.scraper.id();
    let novel_id = &ctx.novel.novel_id;
    let (name, existing) = match output::find_story_folder(output_dir, scraper_id, novel_id).await {
        Some(name) => (name, true),
        None => (
            output::new_folder_name(scraper_id, novel_id, translated_title),
            false,
        ),
    };
    let story_dir = output_dir.join(&name);
    ctx.emit(JobEvent::StoryFolder { name, existing });
    story_dir
}

/// Loads chapters already in the library and downloads the rest.
async fn download_chapters(
    ctx: &Ctx<'_>,
    mirror: Option<&Mirror>,
    chapters: &[ChapterInfo],
) -> Result<Vec<Chapter>, JobError> {
    let mut downloaded = Vec::new();
    let mut already_downloaded = Vec::new();

    for info in chapters {
        ctx.gate.checkpoint().await?;

        let key = ctx.key.clone();
        let number = info.number;
        let stored = ctx
            .library(move |library| library.source_chapter(&key, number))
            .await?;

        let chapter = match stored {
            Some(stored) => {
                already_downloaded.push(info.number);
                Chapter {
                    number: info.number,
                    title: info.title.clone(),
                    revision: stored.revision,
                    content: stored.text,
                }
            }
            None => {
                flush_already_downloaded(ctx, &mut already_downloaded);
                ctx.emit(JobEvent::ChapterDownloading {
                    number: info.number,
                    title: info.title.clone(),
                });
                let content = ctx
                    .gate
                    .cancellable(ctx.scraper.download_chapter(&info.url))
                    .await?
                    .map_err(|source| JobError::Download {
                        chapter: info.number,
                        source,
                    })?;
                let key = ctx.key.clone();
                let (title, url, text) = (info.title.clone(), info.url.clone(), content.clone());
                let revision = ctx
                    .library(move |library| {
                        library.add_source_chapter(&key, number, &title, Some(&url), &text)
                    })
                    .await?;
                ctx.emit(JobEvent::ChapterDownloaded {
                    number: info.number,
                    chars: content.chars().count(),
                });
                Chapter {
                    number: info.number,
                    title: info.title.clone(),
                    revision,
                    content,
                }
            }
        };
        if let Some(mirror) = mirror {
            mirror
                .write_original(chapter.number, &chapter.title, &chapter.content)
                .await?;
        }
        downloaded.push(chapter);
    }
    flush_already_downloaded(ctx, &mut already_downloaded);
    Ok(downloaded)
}

/// Reports a run of chapters that were already in the library.
fn flush_already_downloaded(ctx: &Ctx<'_>, chapters: &mut Vec<u32>) {
    if !chapters.is_empty() {
        ctx.emit(JobEvent::ChaptersAlreadyDownloaded {
            chapters: std::mem::take(chapters),
        });
    }
}

/// Hands out worker slot numbers (1-based) to concurrent chapter jobs.
struct WorkerPool(Mutex<Vec<usize>>);

impl WorkerPool {
    fn new(workers: usize) -> Self {
        Self(Mutex::new((1..=workers).rev().collect()))
    }

    fn take(&self) -> usize {
        // Callers never run more jobs at once than there are workers.
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .expect("worker pool has a slot for every concurrent job")
    }

    fn give(&self, worker: usize) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(worker);
    }
}

/// Scouts chapters not yet scouted, recording their names as votes.
/// Returns whether any chapter was scouted.
async fn scout_names(ctx: &Ctx<'_>, chapters: &[Chapter]) -> Result<bool, JobError> {
    if !ctx.spec.scout.enabled {
        ctx.emit(JobEvent::ScoutSkipped(ScoutSkipReason::Disabled));
        return Ok(false);
    }

    ctx.emit(JobEvent::PhaseStarted(JobPhase::Scouting));
    let key = ctx.key.clone();
    let covered: BTreeSet<u32> = ctx
        .library(move |library| library.scout_coverage(&key))
        .await?;
    let limit = ctx.spec.scout.limit;
    let uncovered: Vec<&Chapter> = chapters
        .iter()
        .filter(|chapter| limit.is_none_or(|limit| chapter.number <= limit))
        .filter(|chapter| !covered.contains(&chapter.number))
        .collect();

    if uncovered.is_empty() {
        ctx.emit(JobEvent::ScoutSkipped(ScoutSkipReason::AllCovered));
        return Ok(false);
    }

    let workers = ctx.config.name_scout.workers;
    ctx.emit(JobEvent::ScoutStarted {
        chapters: uncovered.len(),
        workers,
    });

    let reporter = {
        let events = ctx.events.clone();
        Reporter::new(move |event| events.report(JobEvent::Scout(event)))
    };
    let pool = WorkerPool::new(workers);
    let mut queue = uncovered.into_iter();
    let mut in_flight = FuturesUnordered::new();

    loop {
        while in_flight.len() < workers
            && let Some(chapter) = queue.next()
        {
            in_flight.push(scout_worker(ctx, chapter, &pool, &reporter));
        }
        let Some(result) = in_flight.next().await else {
            break;
        };
        let (number, name_chunks) = result?;
        let names_found = name_chunks.iter().map(Vec::len).sum();
        let votes: Vec<(String, String, String)> = name_chunks
            .into_iter()
            .flatten()
            .filter(is_acceptable)
            .map(|entry| {
                (
                    entry.original,
                    entry.english,
                    entry.part.as_str().to_string(),
                )
            })
            .collect();
        let key = ctx.key.clone();
        ctx.library(move |library| {
            library.add_name_votes(&key, &votes)?;
            library.add_scout_coverage(&key, &[number])
        })
        .await?;
        ctx.emit(JobEvent::ChapterScouted {
            number,
            names_found,
        });
    }

    let key = ctx.key.clone();
    let total_names = ctx
        .library(move |library| Ok(library.name_mapping(&key)?.len()))
        .await?;
    ctx.emit(JobEvent::ScoutFinished { total_names });
    Ok(true)
}

/// Scouts one chapter on a free worker slot.
async fn scout_worker(
    ctx: &Ctx<'_>,
    chapter: &Chapter,
    pool: &WorkerPool,
    reporter: &Reporter<NameScoutEvent>,
) -> Result<(u32, Vec<Vec<NameEntry>>), JobError> {
    let worker = pool.take();
    let result = scout_chapter(ctx, chapter, worker, reporter.clone()).await;
    reporter.report(NameScoutEvent::Progress(NameScoutProgress::idle(worker)));
    pool.give(worker);
    result
}

async fn scout_chapter(
    ctx: &Ctx<'_>,
    chapter: &Chapter,
    worker: usize,
    reporter: Reporter<NameScoutEvent>,
) -> Result<(u32, Vec<Vec<NameEntry>>), JobError> {
    ctx.gate.checkpoint().await?;
    let payload = build_chapter_payload(chapter.number, &chapter.title, &chapter.content);
    let info = ScoutProgressInfo {
        chapter: chapter.number,
        worker,
        reporter,
    };
    let name_chunks = ctx
        .gate
        .cancellable(ctx.scout.collect_names_with_progress(&payload, Some(&info)))
        .await?
        .map_err(|source| JobError::Scout {
            chapter: chapter.number,
            source,
        })?;
    Ok((chapter.number, name_chunks))
}

/// The editable name list written for a review.
#[derive(Debug, Default, Serialize, Deserialize)]
struct ReviewFile {
    names: BTreeMap<String, ReviewName>,
}

/// One name in the review file. An empty or null `english` removes the name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ReviewName {
    english: Option<String>,
    #[serde(default)]
    part: NamePart,
}

impl ReviewFile {
    fn from_mapping(mapping: &BTreeMap<String, NameChoice>) -> Self {
        Self {
            names: mapping
                .iter()
                .map(|(original, choice)| {
                    (
                        original.clone(),
                        ReviewName {
                            english: Some(choice.english.clone()),
                            part: choice.part.parse().unwrap_or_default(),
                        },
                    )
                })
                .collect(),
        }
    }

    /// The manual changes that turn `before` into `self`:
    /// `(original, english or None to remove, part)`.
    fn changes_from(&self, before: &ReviewFile) -> Vec<(String, Option<String>, NamePart)> {
        let mut changes = Vec::new();
        for (original, edited) in &self.names {
            let english = edited
                .english
                .as_deref()
                .map(str::trim)
                .filter(|english| !english.is_empty())
                .map(str::to_string);
            let normalised = ReviewName {
                english: english.clone(),
                part: edited.part,
            };
            match before.names.get(original) {
                Some(old) if *old == normalised => {}
                None if english.is_none() => {}
                _ => changes.push((original.clone(), english, edited.part)),
            }
        }
        for (original, old) in &before.names {
            if !self.names.contains_key(original) {
                changes.push((original.clone(), None, old.part));
            }
        }
        changes
    }
}

/// Writes the name list for the user to edit, waits for them to confirm, and
/// records their changes as manual overrides.
async fn review_names(
    ctx: &Ctx<'_>,
    review: &mut mpsc::UnboundedReceiver<()>,
) -> Result<(), JobError> {
    ctx.emit(JobEvent::PhaseStarted(JobPhase::AwaitingNameReview));
    let names_dir = ctx.config.names_dir().map_err(JobError::Config)?;
    create_dir(&names_dir).await?;
    let names_file = output::review_file(&names_dir, ctx.scraper.id(), &ctx.novel.novel_id);

    let key = ctx.key.clone();
    let mapping = ctx
        .library(move |library| library.name_mapping(&key))
        .await?;
    let before = ReviewFile::from_mapping(&mapping);
    let json = serde_json::to_string_pretty(&before)
        .map_err(|error| JobError::io("Failed to write the name review file")(error.into()))?;
    write_file(&names_file, &json).await?;

    // Ignore confirmations sent before this review was requested.
    while review.try_recv().is_ok() {}
    ctx.emit(JobEvent::NameReviewRequested {
        names_file: names_file.clone(),
    });

    loop {
        if ctx.gate.cancellable(review.recv()).await?.is_none() {
            // The handle is gone, so nobody can ever confirm the review.
            return Err(JobError::Cancelled);
        }
        let edited = read_file(&names_file)
            .await
            .map_err(|error| error.to_string())
            .and_then(|text| {
                serde_json::from_str::<ReviewFile>(&text).map_err(|error| error.to_string())
            });
        match edited {
            Ok(edited) => {
                let changes = edited.changes_from(&before);
                let key = ctx.key.clone();
                ctx.library(move |library| {
                    for (original, english, part) in &changes {
                        library.set_name(&key, original, english.as_deref(), part.as_str())?;
                    }
                    Ok(())
                })
                .await?;
                // The library holds the result; a stale file would only mislead.
                let _ = tokio::fs::remove_file(&names_file).await;
                ctx.emit(JobEvent::NameReviewAccepted);
                return Ok(());
            }
            Err(error) => ctx.emit(JobEvent::NameReviewRejected { error }),
        }
    }
}

fn translation_reporter(ctx: &Ctx<'_>) -> Reporter<TranslationEvent> {
    let events = ctx.events.clone();
    Reporter::new(move |event| events.report(JobEvent::Translation(event)))
}

/// Translates chapters without a translation (all of them when re-translating),
/// saving each to the library. Returns how many were translated.
async fn translate_chapters(
    ctx: &Ctx<'_>,
    mirror: Option<&Mirror>,
    chapters: &[Chapter],
) -> Result<usize, JobError> {
    let key = ctx.key.clone();
    let names = ctx
        .library(move |library| library.name_mapping(&key))
        .await?;
    let apply = |text: &str| {
        apply_names(
            text,
            names
                .iter()
                .map(|(original, choice)| (original.as_str(), choice.english.as_str())),
        )
    };

    let mut pending = Vec::new();
    let mut already_translated = Vec::new();
    for chapter in chapters {
        if !ctx.spec.retranslate {
            let key = ctx.key.clone();
            let number = chapter.number;
            let current = ctx
                .library(move |library| library.current_translation(&key, number))
                .await?;
            if let Some(current) = current {
                already_translated.push(chapter.number);
                if let Some(mirror) = mirror
                    && !mirror.has_translation(chapter.number).await?
                {
                    mirror
                        .write_translation(
                            chapter.number,
                            &current.summary.title,
                            &current.paragraphs,
                        )
                        .await?;
                }
                continue;
            }
        }
        pending.push(PendingTranslation {
            number: chapter.number,
            title: chapter.title.clone(),
            revision: chapter.revision.clone(),
            mapped_title: apply(&chapter.title),
            mapped_content: apply(&chapter.content),
        });
    }

    let workers = ctx.config.translation.workers;
    ctx.emit(JobEvent::TranslationStarted {
        chapters: pending.len(),
        workers,
    });
    if !already_translated.is_empty() {
        ctx.emit(JobEvent::ChaptersAlreadyTranslated {
            chapters: already_translated,
        });
    }
    if pending.is_empty() {
        return Ok(0);
    }

    let reporter = translation_reporter(ctx);
    let pool = WorkerPool::new(workers);
    let mut queue = pending.into_iter();
    let mut in_flight = FuturesUnordered::new();
    let mut count = 0;

    loop {
        while in_flight.len() < workers
            && let Some(job) = queue.next()
        {
            in_flight.push(translate_worker(ctx, job, &pool, &reporter));
        }
        let Some(result) = in_flight.next().await else {
            break;
        };
        let chapter = result?;
        let file = match mirror {
            Some(mirror) => Some(
                mirror
                    .write_translation(chapter.number, &chapter.title, &chapter.text.paragraphs)
                    .await?,
            ),
            None => None,
        };
        let number = chapter.number;
        let translation = NewTranslation {
            novel: ctx.key.clone(),
            number,
            source: chapter.revision,
            title: chapter.title,
            paragraphs: chapter.text.paragraphs,
            alignment: chapter.text.alignment,
            model: ctx.translator.model().to_string(),
            prompt_hash: ctx.translator.prompt_hash(),
            paragraph_markers: ctx.config.translation.paragraph_markers,
        };
        ctx.library(move |library| library.add_translation(translation))
            .await?;
        ctx.emit(JobEvent::ChapterTranslated { number, file });
        count += 1;
    }
    Ok(count)
}

/// Translates one chapter on a free worker slot.
async fn translate_worker(
    ctx: &Ctx<'_>,
    job: PendingTranslation,
    pool: &WorkerPool,
    reporter: &Reporter<TranslationEvent>,
) -> Result<TranslatedChapter, JobError> {
    let worker = pool.take();
    let result = translate_chapter(ctx, job, worker, reporter.clone()).await;
    reporter.report(TranslationEvent::Progress(TranslationProgress::idle(
        worker,
    )));
    pool.give(worker);
    result
}

async fn translate_chapter(
    ctx: &Ctx<'_>,
    job: PendingTranslation,
    worker: usize,
    reporter: Reporter<TranslationEvent>,
) -> Result<TranslatedChapter, JobError> {
    ctx.gate.checkpoint().await?;
    ctx.emit(JobEvent::ChapterTranslating {
        worker,
        number: job.number,
        title: job.title.clone(),
    });

    let info = ProgressInfo {
        chapter: job.number,
        worker,
        reporter,
    };
    let title = ctx
        .gate
        .cancellable(
            ctx.translator
                .translate(&job.mapped_title, true, Some(&info)),
        )
        .await?
        .map_err(|source| JobError::TranslateTitle {
            chapter: job.number,
            source,
        })?;
    // Name substitution never adds or removes lines, so paragraph indices
    // still refer to the original text.
    let paragraphs = split_lines(&job.mapped_content);
    let text = ctx
        .gate
        .cancellable(ctx.translator.translate_content(&paragraphs, Some(&info)))
        .await?
        .map_err(|source| JobError::Translate {
            chapter: job.number,
            source,
        })?;

    Ok(TranslatedChapter {
        number: job.number,
        revision: job.revision,
        title,
        text,
    })
}

async fn file_exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

async fn create_dir(path: &Path) -> Result<(), JobError> {
    tokio::fs::create_dir_all(path)
        .await
        .map_err(JobError::io(format!("Failed to create {}", path.display())))
}

async fn read_file(path: &Path) -> Result<String, JobError> {
    tokio::fs::read_to_string(path)
        .await
        .map_err(JobError::io(format!("Failed to read {}", path.display())))
}

async fn write_file(path: &Path, content: &str) -> Result<(), JobError> {
    tokio::fs::write(path, content)
        .await
        .map_err(JobError::io(format!("Failed to write {}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrapers::ChapterInfo;

    fn chapters(count: u32) -> ChapterList {
        ChapterList::Chapters(
            (1..=count)
                .map(|number| ChapterInfo {
                    title: format!("Chapter {number}"),
                    url: format!("https://example.com/{number}"),
                    number,
                })
                .collect(),
        )
    }

    #[test]
    fn range_defaults_to_whole_novel() {
        assert_eq!(chapter_range(None, None, &chapters(5)).ok(), Some((1, 5)));
        assert_eq!(
            chapter_range(Some(2), Some(4), &chapters(5)).ok(),
            Some((2, 4))
        );
    }

    #[test]
    fn range_rejects_inverted_overlong_and_oneshot_ranges() {
        assert!(matches!(
            chapter_range(Some(4), Some(2), &chapters(5)),
            Err(JobError::InvalidRange(_))
        ));
        assert!(matches!(
            chapter_range(None, Some(6), &chapters(5)),
            Err(JobError::InvalidRange(_))
        ));
        assert!(matches!(
            chapter_range(Some(1), None, &ChapterList::OneShot),
            Err(JobError::InvalidRange(_))
        ));
        assert_eq!(
            chapter_range(None, None, &ChapterList::OneShot).ok(),
            Some((1, 1))
        );
    }

    fn review(entries: &[(&str, Option<&str>, NamePart)]) -> ReviewFile {
        ReviewFile {
            names: entries
                .iter()
                .map(|(original, english, part)| {
                    (
                        original.to_string(),
                        ReviewName {
                            english: english.map(str::to_string),
                            part: *part,
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn review_changes_cover_edits_removals_and_additions_only() {
        let before = review(&[
            ("太郎", Some("Taro"), NamePart::Given),
            ("田中", Some("Tanaka"), NamePart::Family),
            ("花子", Some("Hanako"), NamePart::Given),
            ("次郎", Some("Jiro"), NamePart::Given),
        ]);
        let after = review(&[
            ("太郎", Some(" Taro "), NamePart::Given),
            ("田中", Some("Tanaka"), NamePart::Unknown),
            ("花子", Some(""), NamePart::Given),
            ("三郎", Some("Saburo"), NamePart::Given),
            ("四郎", None, NamePart::Given),
        ]);
        let mut changes = after.changes_from(&before);
        changes.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            changes,
            vec![
                (
                    "三郎".to_string(),
                    Some("Saburo".to_string()),
                    NamePart::Given
                ),
                ("次郎".to_string(), None, NamePart::Given),
                (
                    "田中".to_string(),
                    Some("Tanaka".to_string()),
                    NamePart::Unknown
                ),
                ("花子".to_string(), None, NamePart::Given),
            ]
        );
    }
}
