//! The job pipeline: prepare, download, scout, review, translate.

use super::events::{JobEvent, JobPhase, ScoutSkipReason};
use super::gate::Gate;
use super::output;
use super::{JobError, JobOutcome, JobSpec};
use crate::config::Config;
use crate::name_mapping::{NameEntry, NameMappingStore};
use crate::name_scout::{
    NameScout, NameScoutEvent, NameScoutProgress, ScoutProgressInfo, build_chapter_payload,
};
use crate::progress::Reporter;
use crate::scrapers::{ChapterInfo, ChapterList, NovelInfo, Scraper, ScraperRegistry};
use crate::translator::{ProgressInfo, TranslationEvent, TranslationProgress, Translator};
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use tokio::sync::mpsc;

/// Owns everything a job needs; consumed by [`Runner::run`].
pub(crate) struct Runner {
    pub(crate) config: Config,
    pub(crate) registry: ScraperRegistry,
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
    translator: &'a Translator,
    scout: &'a NameScout,
    events: &'a Reporter<JobEvent>,
    gate: &'a Gate,
}

impl Ctx<'_> {
    fn emit(&self, event: JobEvent) {
        self.events.report(event);
    }
}

/// A downloaded chapter, ready to scout and translate.
struct Chapter {
    number: u32,
    title: String,
    content: String,
}

/// A chapter queued for translation, with names already substituted.
struct PendingTranslation {
    number: u32,
    title: String,
    chapter_num_str: String,
    mapped_title: String,
    mapped_content: String,
}

/// A translated chapter, ready to save.
struct TranslatedChapter {
    number: u32,
    file: String,
    content: String,
}

impl Runner {
    pub(crate) async fn run(self) -> Result<JobOutcome, JobError> {
        let Runner {
            config,
            registry,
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

        let names_dir = config.names_dir().map_err(JobError::Config)?;
        let mut names = NameMappingStore::new(&names_dir, scraper.id(), &novel.novel_id)
            .map_err(JobError::NameMappingLoad)?;
        events.report(JobEvent::NameMappingLoaded {
            names: names.len(),
            covered_chapters: names.coverage().len(),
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
            translator: &translator,
            scout: &scout,
            events: &events,
            gate: &gate,
        };
        let output_dir = output::expand_path(&config.paths.output_directory);

        match &chapter_list {
            ChapterList::OneShot => run_oneshot(&ctx, &output_dir, &mut names, &mut review).await,
            ChapterList::Chapters(chapters) => {
                run_chapters(
                    &ctx,
                    &output_dir,
                    chapters,
                    (start, end),
                    &mut names,
                    &mut review,
                )
                .await
            }
        }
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

/// Downloads, scouts and translates a one-shot story.
async fn run_oneshot(
    ctx: &Ctx<'_>,
    output_dir: &Path,
    names: &mut NameMappingStore,
    review: &mut mpsc::UnboundedReceiver<()>,
) -> Result<JobOutcome, JobError> {
    ctx.emit(JobEvent::PhaseStarted(JobPhase::Downloading));
    let story_dir = resolve_story_dir(ctx, output_dir).await?;
    create_dir(&story_dir).await?;

    ctx.gate.checkpoint().await?;
    let original_path = story_dir.join(output::ONESHOT_ORIGINAL);
    let content = if file_exists(&original_path).await {
        ctx.emit(JobEvent::ChaptersAlreadyDownloaded { chapters: vec![1] });
        read_file(&original_path).await?
    } else {
        ctx.emit(JobEvent::ChapterDownloading {
            number: 1,
            title: ctx.novel.title.clone(),
        });
        let content = ctx
            .gate
            .cancellable(ctx.scraper.download_chapter(&ctx.novel.base_url))
            .await?
            .map_err(|source| JobError::Download { chapter: 1, source })?;
        write_file(&original_path, &content).await?;
        ctx.emit(JobEvent::ChapterDownloaded {
            number: 1,
            chars: content.chars().count(),
        });
        content
    };

    let chapter = Chapter {
        number: 1,
        title: ctx.novel.title.clone(),
        content,
    };
    if scout_names(ctx, names, std::slice::from_ref(&chapter)).await? && ctx.spec.scout.review {
        review_names(ctx, names, review).await?;
    }

    ctx.emit(JobEvent::PhaseStarted(JobPhase::Translating));
    let translated_path = story_dir.join(output::ONESHOT_TRANSLATED);
    if file_exists(&translated_path).await {
        ctx.emit(JobEvent::TranslationStarted {
            chapters: 0,
            workers: 1,
        });
        ctx.emit(JobEvent::ChaptersAlreadyTranslated { chapters: vec![1] });
        return Ok(JobOutcome {
            story_dir,
            chapters_downloaded: 1,
            chapters_translated: 0,
        });
    }

    ctx.emit(JobEvent::TranslationStarted {
        chapters: 1,
        workers: 1,
    });
    ctx.gate.checkpoint().await?;
    let worker = 1;
    ctx.emit(JobEvent::ChapterTranslating {
        worker,
        number: 1,
        title: chapter.title.clone(),
    });
    let reporter = translation_reporter(ctx);
    let info = ProgressInfo {
        chapter: 1,
        worker,
        reporter: reporter.clone(),
    };
    let mapped_content = names.apply_to_text(&chapter.content);
    let translated = ctx
        .gate
        .cancellable(
            ctx.translator
                .translate(&mapped_content, false, Some(&info)),
        )
        .await?
        .map_err(|source| JobError::Translate { chapter: 1, source })?;
    reporter.report(TranslationEvent::Progress(TranslationProgress::idle(
        worker,
    )));

    write_file(&translated_path, &translated).await?;
    ctx.emit(JobEvent::ChapterTranslated {
        number: 1,
        file: output::ONESHOT_TRANSLATED.to_string(),
    });

    Ok(JobOutcome {
        story_dir,
        chapters_downloaded: 1,
        chapters_translated: 1,
    })
}

/// Downloads, scouts and translates a range of a multi-chapter story.
async fn run_chapters(
    ctx: &Ctx<'_>,
    output_dir: &Path,
    chapters: &[ChapterInfo],
    (start, end): (u32, u32),
    names: &mut NameMappingStore,
    review: &mut mpsc::UnboundedReceiver<()>,
) -> Result<JobOutcome, JobError> {
    ctx.emit(JobEvent::PhaseStarted(JobPhase::Downloading));
    let story_dir = resolve_story_dir(ctx, output_dir).await?;
    let original_dir = story_dir.join(output::ORIGINAL_DIR);
    create_dir(&original_dir).await?;

    let total_chapters = chapters.len();
    let mut downloaded = Vec::new();
    let mut already_downloaded = Vec::new();

    for info in chapters
        .iter()
        .filter(|chapter| (start..=end).contains(&chapter.number))
    {
        ctx.gate.checkpoint().await?;

        let chapter_num_str = output::chapter_number(info.number, total_chapters);
        let original_path =
            original_dir.join(output::chapter_filename(&chapter_num_str, &info.title));

        let content = if file_exists(&original_path).await {
            already_downloaded.push(info.number);
            read_file(&original_path).await?
        } else {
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
            write_file(&original_path, &content).await?;
            ctx.emit(JobEvent::ChapterDownloaded {
                number: info.number,
                chars: content.chars().count(),
            });
            content
        };

        downloaded.push(Chapter {
            number: info.number,
            title: info.title.clone(),
            content,
        });
    }
    flush_already_downloaded(ctx, &mut already_downloaded);

    if downloaded.is_empty() {
        ctx.emit(JobEvent::NoChapters);
        return Ok(JobOutcome {
            story_dir,
            chapters_downloaded: 0,
            chapters_translated: 0,
        });
    }

    if scout_names(ctx, names, &downloaded).await? && ctx.spec.scout.review {
        review_names(ctx, names, review).await?;
    }

    ctx.emit(JobEvent::PhaseStarted(JobPhase::Translating));
    let chapters_translated =
        translate_chapters(ctx, names, &downloaded, &story_dir, total_chapters).await?;

    Ok(JobOutcome {
        story_dir,
        chapters_downloaded: downloaded.len(),
        chapters_translated,
    })
}

/// Reports a run of chapters that were loaded from disk instead of downloaded.
fn flush_already_downloaded(ctx: &Ctx<'_>, chapters: &mut Vec<u32>) {
    if !chapters.is_empty() {
        ctx.emit(JobEvent::ChaptersAlreadyDownloaded {
            chapters: std::mem::take(chapters),
        });
    }
}

/// Finds the story's folder, or names a new one from the translated title.
async fn resolve_story_dir(ctx: &Ctx<'_>, output_dir: &Path) -> Result<PathBuf, JobError> {
    let scraper_id = ctx.scraper.id();
    let novel_id = &ctx.novel.novel_id;

    if let Some(name) = output::find_story_folder(output_dir, scraper_id, novel_id).await {
        let story_dir = output_dir.join(&name);
        ctx.emit(JobEvent::StoryFolder {
            name,
            existing: true,
        });
        return Ok(story_dir);
    }

    ctx.emit(JobEvent::TranslatingFolderTitle);
    let translated_title = ctx
        .gate
        .cancellable(ctx.translator.translate(&ctx.novel.title, true, None))
        .await?
        .map_err(JobError::FolderTitle)?;
    let name = output::new_folder_name(scraper_id, novel_id, &translated_title);
    let story_dir = output_dir.join(&name);
    ctx.emit(JobEvent::StoryFolder {
        name,
        existing: false,
    });
    Ok(story_dir)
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

/// Scouts chapters not yet covered by the name mapping, recording their names.
/// Returns whether any chapter was scouted.
async fn scout_names(
    ctx: &Ctx<'_>,
    names: &mut NameMappingStore,
    chapters: &[Chapter],
) -> Result<bool, JobError> {
    if !ctx.spec.scout.enabled {
        ctx.emit(JobEvent::ScoutSkipped(ScoutSkipReason::Disabled));
        return Ok(false);
    }

    ctx.emit(JobEvent::PhaseStarted(JobPhase::Scouting));
    let limit = ctx.spec.scout.limit;
    let uncovered: Vec<&Chapter> = chapters
        .iter()
        .filter(|chapter| limit.is_none_or(|limit| chapter.number <= limit))
        .filter(|chapter| !names.is_chapter_covered(chapter.number))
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
        for entries in &name_chunks {
            names.record_votes(entries);
        }
        names.add_coverage(&[number]);
        names.save().map_err(JobError::NameMappingSave)?;
        ctx.emit(JobEvent::ChapterScouted {
            number,
            names_found: name_chunks.iter().map(Vec::len).sum(),
        });
    }

    ctx.emit(JobEvent::ScoutFinished {
        total_names: names.len(),
    });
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

/// Waits for the user to edit and confirm the name mapping file.
async fn review_names(
    ctx: &Ctx<'_>,
    names: &mut NameMappingStore,
    review: &mut mpsc::UnboundedReceiver<()>,
) -> Result<(), JobError> {
    ctx.emit(JobEvent::PhaseStarted(JobPhase::AwaitingNameReview));
    // Ignore confirmations sent before this review was requested.
    while review.try_recv().is_ok() {}
    ctx.emit(JobEvent::NameReviewRequested {
        names_file: names.filepath().to_path_buf(),
    });

    loop {
        if ctx.gate.cancellable(review.recv()).await?.is_none() {
            // The handle is gone, so nobody can ever confirm the review.
            return Err(JobError::Cancelled);
        }
        match names.reload_from_disk() {
            Ok(()) => {
                ctx.emit(JobEvent::NameReviewAccepted);
                return Ok(());
            }
            Err(error) => ctx.emit(JobEvent::NameReviewRejected {
                error: error.to_string(),
            }),
        }
    }
}

fn translation_reporter(ctx: &Ctx<'_>) -> Reporter<TranslationEvent> {
    let events = ctx.events.clone();
    Reporter::new(move |event| events.report(JobEvent::Translation(event)))
}

/// Translates chapters that have no translated file yet. Returns how many
/// were translated.
async fn translate_chapters(
    ctx: &Ctx<'_>,
    names: &NameMappingStore,
    chapters: &[Chapter],
    story_dir: &Path,
    total_chapters: usize,
) -> Result<usize, JobError> {
    let mut pending = Vec::new();
    let mut already_translated = Vec::new();

    for chapter in chapters {
        let chapter_num_str = output::chapter_number(chapter.number, total_chapters);
        let exists = output::translation_exists(story_dir, &chapter_num_str)
            .await
            .map_err(JobError::io(format!(
                "Failed to list translations in {}",
                story_dir.display()
            )))?;
        if exists {
            already_translated.push(chapter.number);
            continue;
        }
        pending.push(PendingTranslation {
            number: chapter.number,
            title: chapter.title.clone(),
            chapter_num_str,
            mapped_title: names.apply_to_text(&chapter.title),
            mapped_content: names.apply_to_text(&chapter.content),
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
        write_file(&story_dir.join(&chapter.file), &chapter.content).await?;
        ctx.emit(JobEvent::ChapterTranslated {
            number: chapter.number,
            file: chapter.file,
        });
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
    let translated_title = ctx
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
    let content = ctx
        .gate
        .cancellable(
            ctx.translator
                .translate(&job.mapped_content, false, Some(&info)),
        )
        .await?
        .map_err(|source| JobError::Translate {
            chapter: job.number,
            source,
        })?;

    Ok(TranslatedChapter {
        number: job.number,
        file: output::chapter_filename(&job.chapter_num_str, &translated_title),
        content,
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
}
