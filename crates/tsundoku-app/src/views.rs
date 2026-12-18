//! What the app's pages show, built from the library and the job queue.
//!
//! Everything here is plain Rust returning serialisable views, so it can be
//! tested without a UI toolkit. Reading positions are stored in source-paragraph
//! coordinates; views convert to and from list rows.

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tsundoku_core::config::TranslationMode;
use tsundoku_core::job::ScoutLimit;
use tsundoku_core::job::review::{ReviewFile, ReviewName};
use tsundoku_core::job::status::JobStatus;
use tsundoku_core::llm::ProblemKind;
use tsundoku_core::name_mapping::NamePart;
use tsundoku_core::queue::{EntryState, QueueEntry};
use tsundoku_store::{Library, Novel, NovelKey, ReadingPosition, Translation, TranslationId};

/// Parses a novel key in `site:id` form.
pub fn parse_key(key: &str) -> Result<NovelKey> {
    let (site, id) = key
        .split_once(':')
        .ok_or_else(|| anyhow!("Not a novel key: {key}"))?;
    Ok(NovelKey::new(site, id))
}

/// A novel in the library list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NovelView {
    /// `site:id`.
    pub key: String,
    /// Site the novel comes from.
    pub site: String,
    /// The site's id for it.
    pub source_id: String,
    /// Original title.
    pub title: Option<String>,
    /// English title.
    pub translated_title: Option<String>,
    /// Where it was downloaded from.
    pub source_url: Option<String>,
    /// Chapters with original text.
    pub chapters: usize,
    /// Chapters with at least one translation.
    pub translated: usize,
    /// Where the reader left off.
    pub position: Option<ReadingPosition>,
    /// The chapter "Continue Reading" opens: the one read last if it is still there,
    /// otherwise the first. None without chapters.
    pub resume_chapter: Option<u32>,
    /// When it entered the library (ms since the Unix epoch).
    pub added_ms: Option<u64>,
    /// When a chapter was last translated.
    pub translated_ms: Option<u64>,
    /// When it was last read.
    pub read_ms: Option<u64>,
    /// The last chapter jobs look for names in, if limited.
    pub scout_limit: Option<u32>,
}

fn novel_view(library: &Library, novel: Novel) -> Result<NovelView> {
    let chapters = library.chapters(&novel.key)?;
    let activity = library.novel_activity(&novel.key)?;
    let position = library.reading_position(&novel.key)?;
    let resume_chapter = position
        .as_ref()
        .map(|position| position.number)
        .filter(|number| chapters.iter().any(|chapter| chapter.number == *number))
        .or_else(|| chapters.first().map(|chapter| chapter.number));
    Ok(NovelView {
        added_ms: activity.added_ms,
        translated_ms: activity.translated_ms,
        read_ms: activity.read_ms,
        scout_limit: library.scout_limit(&novel.key)?,
        key: novel.key.to_string(),
        site: novel.key.site.clone(),
        source_id: novel.key.source_id.clone(),
        translated: chapters.iter().filter(|c| c.translations > 0).count(),
        chapters: chapters.len(),
        position,
        resume_chapter,
        title: novel.title,
        translated_title: novel.translated_title,
        source_url: novel.source_url,
    })
}

/// How to order the library.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySort {
    /// Most recently translated first.
    #[default]
    Translated,
    /// Most recently added first.
    Added,
    /// Most recently read first.
    Read,
    /// By title (English where known).
    Title,
}

impl LibrarySort {
    /// Reads `translated`, `added`, `read` or `title`; anything else is the default.
    pub fn parse(text: &str) -> Self {
        serde_json::from_value(serde_json::Value::String(text.to_string())).unwrap_or_default()
    }
}

/// Every novel, in the order asked for. Novels without the time sorted on
/// come last; ties go by title.
pub fn novels(library: &Library, sort: LibrarySort) -> Result<Vec<NovelView>> {
    let mut novels = library
        .novels()?
        .into_iter()
        .map(|novel| novel_view(library, novel))
        .collect::<Result<Vec<_>>>()?;
    let time = |novel: &NovelView| match sort {
        LibrarySort::Translated => novel.translated_ms,
        LibrarySort::Added => novel.added_ms,
        LibrarySort::Read => novel.read_ms,
        LibrarySort::Title => None,
    };
    // `library.novels()` is already in title order; a stable sort keeps it for ties.
    novels.sort_by_key(|novel| std::cmp::Reverse(time(novel)));
    Ok(novels)
}

/// How many novels the home page offers to continue.
pub const RECENT_NOVELS: usize = 5;

/// A novel on the home page, to go on reading.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecentNovel {
    /// The novel.
    #[serde(flatten)]
    pub novel: NovelView,
    /// The title of the chapter reading resumes at: the translated one if there is
    /// one, otherwise the original.
    pub chapter_title: Option<String>,
    /// Translated chapters after that one.
    pub translated_ahead: usize,
}

/// How many jobs are in each kind of state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JobCounts {
    /// Running or paused.
    pub running: usize,
    /// Waiting for their turn, or held.
    pub waiting: usize,
    /// Stopped until names are reviewed.
    pub needs_review: usize,
    /// Stopped with an error and still in the queue.
    pub failed: usize,
}

impl JobCounts {
    /// Counts the queue's entries by state.
    pub fn of(entries: &[QueueEntry]) -> Self {
        let mut counts = Self::default();
        for entry in entries {
            match entry.state {
                EntryState::Running | EntryState::Paused => counts.running += 1,
                EntryState::Waiting | EntryState::Held => counts.waiting += 1,
                EntryState::NeedsReview => counts.needs_review += 1,
                EntryState::Failed => counts.failed += 1,
                // Done or cancelled.
                _ => {}
            }
        }
        counts
    }
}

/// What the home page shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HomeView {
    /// The novels read most recently, newest first, at most [`RECENT_NOVELS`].
    /// Only novels that have been read and still have a chapter to open.
    pub recent: Vec<RecentNovel>,
    /// Novels in the library.
    pub novels: usize,
    /// The job queue, by state.
    pub jobs: JobCounts,
}

/// The home page: novels to go on reading, and the state of the library and queue.
pub fn home(library: &Library, entries: &[QueueEntry]) -> Result<HomeView> {
    let all = novels(library, LibrarySort::Read)?;
    let novel_count = all.len();
    let recent = all
        .into_iter()
        .filter(|novel| novel.read_ms.is_some())
        .filter_map(|novel| Some((novel.resume_chapter?, novel)))
        .take(RECENT_NOVELS)
        .map(|(number, novel)| {
            let key = parse_key(&novel.key)?;
            let chapters = library.chapters(&key)?;
            let translated = library.current_titles(&key)?;
            let chapter_title = translated.get(&number).cloned().or_else(|| {
                chapters
                    .iter()
                    .find(|chapter| chapter.number == number)
                    .map(|chapter| chapter.title.clone())
            });
            let translated_ahead = chapters
                .iter()
                .filter(|chapter| chapter.number > number && chapter.translations > 0)
                .count();
            Ok(RecentNovel {
                novel,
                chapter_title: chapter_title.filter(|title| !title.trim().is_empty()),
                translated_ahead,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(HomeView {
        recent,
        novels: novel_count,
        jobs: JobCounts::of(entries),
    })
}

/// What a job is doing about a chapter.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChapterActivity {
    /// In a word or two: "Name Scouting", "Translating" or "Waiting".
    pub status: String,
    /// More about it: "part 2 of 3: model is responding, …".
    pub detail: String,
}

/// The chapters of the novel at `url` that jobs are scouting or translating right now.
pub fn chapters_in_progress(entries: &[QueueEntry], url: &str) -> BTreeMap<u32, ChapterActivity> {
    entries
        .iter()
        .filter(|entry| entry.state.is_active() && entry.is_for(url))
        .flat_map(|entry| entry.status.workers.values())
        .map(|worker| {
            let activity = ChapterActivity {
                status: worker.stage.label().to_string(),
                detail: worker.detail.clone(),
            };
            (worker.chapter, activity)
        })
        .collect()
}

/// What is being done to bring the reader a translation of chapter `number` of the
/// novel at `url`; None if no job that may translate it is running or waiting.
pub fn coming(entries: &[QueueEntry], url: &str, number: u32) -> Option<ChapterActivity> {
    if let Some(activity) = chapters_in_progress(entries, url).remove(&number) {
        return Some(activity);
    }
    let entry = entries.iter().find(|entry| {
        entry.is_under_way() && entry.is_for(url) && entry.spec.may_translate(number)
    })?;
    Some(ChapterActivity {
        status: "Waiting".to_string(),
        detail: match entry.state {
            EntryState::NeedsReview => "names need your review".to_string(),
            EntryState::Running if !entry.status.activity.is_empty() => {
                entry.status.activity.to_lowercase()
            }
            _ => "in the job queue".to_string(),
        },
    })
}

/// A chapter in a novel's chapter list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChapterItem {
    /// Chapter number.
    pub number: u32,
    /// Original title.
    pub title: String,
    /// Title of the current translation.
    pub translated_title: Option<String>,
    /// Translations kept.
    pub translations: usize,
    /// The chapter's page on its site, if known.
    pub source_url: Option<String>,
}

/// A novel with its chapters.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NovelDetail {
    /// The novel.
    pub novel: NovelView,
    /// Its chapters, in order.
    pub chapters: Vec<ChapterItem>,
}

/// A novel and its chapters.
pub fn novel(library: &Library, key: &NovelKey) -> Result<NovelDetail> {
    let stored = library
        .novel(key)?
        .ok_or_else(|| anyhow!("{key} is not in the library"))?;
    let titles = library.current_titles(key)?;
    let chapters = library
        .chapters(key)?
        .into_iter()
        .map(|chapter| ChapterItem {
            translated_title: titles.get(&chapter.number).cloned(),
            number: chapter.number,
            title: chapter.title,
            translations: chapter.translations,
            source_url: chapter.source_url,
        })
        .collect();
    Ok(NovelDetail {
        novel: novel_view(library, stored)?,
        chapters,
    })
}

/// A line of original text, with its index in the chapter.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceLine {
    /// Source paragraph (line) index.
    pub index: u32,
    /// The text.
    pub text: String,
}

/// A translated paragraph and the source lines it renders.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParagraphView {
    /// The text.
    pub text: String,
    /// The original lines this paragraph renders (non-empty ones only).
    pub original: Vec<String>,
}

/// One translation of a chapter, for the translation picker.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TranslationOption {
    /// Translation id.
    pub id: String,
    /// Model that made it.
    pub model: String,
    /// When it was made, in milliseconds since the Unix epoch.
    pub created_ms: u64,
    /// Whether it is the one shown.
    pub shown: bool,
}

/// A chapter, ready to read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReaderView {
    /// `site:id`.
    pub novel_key: String,
    /// Novel title (English if known).
    pub novel_title: String,
    /// Where the novel comes from, if known.
    pub novel_url: Option<String>,
    /// Chapter number.
    pub number: u32,
    /// Original chapter title.
    pub title: String,
    /// The non-empty original lines.
    pub original: Vec<SourceLine>,
    /// The translation shown, if any.
    pub translation_id: Option<String>,
    /// Its title.
    pub translated_title: Option<String>,
    /// Its paragraphs.
    pub paragraphs: Vec<ParagraphView>,
    /// Every translation of the chapter.
    pub translations: Vec<TranslationOption>,
    /// With no translation yet: what the job that makes one is doing, if there is one.
    pub coming: Option<ChapterActivity>,
    /// Previous chapter with text.
    pub previous: Option<u32>,
    /// Next chapter with text.
    pub next: Option<u32>,
    /// Row to resume at in the requested view, if the reader was in this chapter.
    pub resume_row: Option<u32>,
    /// How far through that row.
    pub resume_fraction: f32,
}

/// The chapter to translate now that chapter `number` is being read, with the novel's
/// URL: the next one, if this one is translated and that one is not.
pub fn next_to_translate(
    library: &Library,
    key: &NovelKey,
    number: u32,
) -> Result<Option<(String, u32)>> {
    let chapters = library.chapters(key)?;
    let reading_last_translated = chapters
        .iter()
        .any(|chapter| chapter.number == number && chapter.translations > 0);
    let next = chapters
        .iter()
        .find(|chapter| chapter.number > number)
        .filter(|chapter| reading_last_translated && chapter.translations == 0);
    let url = library.novel(key)?.and_then(|novel| novel.source_url);
    Ok(url.zip(next.map(|chapter| chapter.number)))
}

/// Loads a chapter for reading. `translation` picks a translation other than
/// the current one; `original` asks for resume rows in the original view.
pub fn reader(
    library: &Library,
    key: &NovelKey,
    number: u32,
    translation: Option<&str>,
    original: bool,
) -> Result<ReaderView> {
    let source = library
        .source_chapter(key, number)?
        .ok_or_else(|| anyhow!("Chapter {number} is not in the library"))?;
    let lines: Vec<SourceLine> = source
        .paragraphs()
        .into_iter()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| SourceLine {
            index: index as u32,
            text: line.to_string(),
        })
        .collect();

    let shown = load_translation(library, key, number, translation)?;
    let paragraphs = shown
        .as_ref()
        .map(|translation| paragraph_views(translation, &source.paragraphs()))
        .unwrap_or_default();
    let translations = library
        .translations(key, number)?
        .into_iter()
        .map(|summary| TranslationOption {
            shown: shown.as_ref().is_some_and(|t| t.summary.id == summary.id),
            id: summary.id.as_str().to_string(),
            model: summary.model,
            created_ms: summary.created.wall_ms,
        })
        .collect();

    let numbers: Vec<u32> = library.chapters(key)?.iter().map(|c| c.number).collect();
    let previous = numbers.iter().rev().find(|n| **n < number).copied();
    let next = numbers.iter().find(|n| **n > number).copied();

    let (resume_row, resume_fraction) = match library.reading_position(key)? {
        Some(position) if position.number == number => {
            let target = if original || shown.is_none() {
                row_for_source(&lines, position.paragraph).map(|row| (row, position.fraction))
            } else {
                shown
                    .as_ref()
                    .and_then(|t| t.target_position(position.paragraph, position.fraction))
            };
            match target {
                Some((row, fraction)) => (Some(row), fraction),
                None => (None, 0.0),
            }
        }
        _ => (None, 0.0),
    };

    let stored = library.novel(key)?;
    let novel_url = stored.as_ref().and_then(|novel| novel.source_url.clone());
    let novel_title = stored
        .and_then(|novel| novel.translated_title.or(novel.title))
        .unwrap_or_else(|| key.to_string());
    Ok(ReaderView {
        novel_key: key.to_string(),
        novel_title,
        novel_url,
        number,
        title: source.title,
        original: lines,
        translation_id: shown.as_ref().map(|t| t.summary.id.as_str().to_string()),
        translated_title: shown.as_ref().map(|t| t.summary.title.clone()),
        paragraphs,
        translations,
        // The library doesn't know about jobs; the caller does.
        coming: None,
        previous,
        next,
        resume_row,
        resume_fraction,
    })
}

fn load_translation(
    library: &Library,
    key: &NovelKey,
    number: u32,
    id: Option<&str>,
) -> Result<Option<Translation>> {
    Ok(match id.filter(|id| !id.is_empty()) {
        Some(id) => library
            .translation(&TranslationId::from_text(id))?
            .filter(|t| t.summary.number == number),
        None => library.current_translation(key, number)?,
    })
}

fn paragraph_views(translation: &Translation, source: &[&str]) -> Vec<ParagraphView> {
    translation
        .paragraphs
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let range = translation
                .alignment
                .iter()
                .find(|segment| segment.target.contains(&(index as u32)))
                .map(|segment| segment.source.clone())
                .unwrap_or(0..0);
            ParagraphView {
                text: text.clone(),
                original: source
                    .get(range.start as usize..(range.end as usize).min(source.len()))
                    .unwrap_or_default()
                    .iter()
                    .filter(|line| !line.trim().is_empty())
                    .map(|line| line.to_string())
                    .collect(),
            }
        })
        .collect()
}

/// The row showing source line `index`, or the next shown line after it.
fn row_for_source(lines: &[SourceLine], index: u32) -> Option<u32> {
    if lines.is_empty() {
        return None;
    }
    let row = lines.partition_point(|line| line.index < index);
    Some(row.min(lines.len() - 1) as u32)
}

/// A position in one of the reader's views.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RowPosition {
    /// List row.
    pub row: u32,
    /// How far through the row.
    pub fraction: f32,
}

/// Converts a row position in one view into source coordinates.
fn to_source(
    library: &Library,
    key: &NovelKey,
    number: u32,
    translation: Option<&str>,
    from_original: bool,
    row: u32,
    fraction: f32,
) -> Result<(u32, f32, Option<Translation>, Vec<SourceLine>)> {
    let source = library
        .source_chapter(key, number)?
        .ok_or_else(|| anyhow!("Chapter {number} is not in the library"))?;
    let lines: Vec<SourceLine> = source
        .paragraphs()
        .into_iter()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, _)| SourceLine {
            index: index as u32,
            text: String::new(),
        })
        .collect();
    let shown = load_translation(library, key, number, translation)?;
    let (paragraph, fraction) = if from_original || shown.is_none() {
        let index = lines.get(row as usize).map_or(0, |line| line.index);
        (index, fraction)
    } else {
        shown
            .as_ref()
            .and_then(|t| t.source_position(row, fraction))
            .unwrap_or((0, 0.0))
    };
    Ok((paragraph, fraction, shown, lines))
}

/// Where the reader should land after flipping between original and translation.
pub fn flip(
    library: &Library,
    key: &NovelKey,
    number: u32,
    translation: Option<&str>,
    from_original: bool,
    row: u32,
    fraction: f32,
) -> Result<RowPosition> {
    let (paragraph, source_fraction, shown, lines) = to_source(
        library,
        key,
        number,
        translation,
        from_original,
        row,
        fraction,
    )?;
    let target = if from_original {
        shown
            .as_ref()
            .and_then(|t| t.target_position(paragraph, source_fraction))
    } else {
        row_for_source(&lines, paragraph).map(|row| (row, source_fraction))
    };
    let (row, fraction) = target.unwrap_or((0, 0.0));
    Ok(RowPosition { row, fraction })
}

/// Records where the reader is, from a row in one of the views.
pub fn save_position(
    library: &mut Library,
    key: &NovelKey,
    number: u32,
    translation: Option<&str>,
    original: bool,
    row: u32,
    fraction: f32,
) -> Result<()> {
    let (paragraph, fraction, _, _) =
        to_source(library, key, number, translation, original, row, fraction)?;
    let position = ReadingPosition {
        number,
        paragraph,
        fraction: (fraction * 100.0).round() / 100.0,
    };
    // Skip writes that change nothing; each one is an op that will be synced.
    if library.reading_position(key)?.as_ref() != Some(&position) {
        library.set_reading_position(key, position)?;
    }
    Ok(())
}

/// A name in a novel's glossary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NameView {
    /// Original spelling.
    pub original: String,
    /// English rendering.
    pub english: String,
    /// Which part of a name.
    pub part: String,
    /// Votes for the rendering (0 if set by hand).
    pub votes: u32,
    /// Set by hand.
    pub manual: bool,
}

/// A novel's names, by original spelling.
pub fn names(library: &Library, key: &NovelKey) -> Result<Vec<NameView>> {
    Ok(library
        .name_mapping(key)?
        .into_iter()
        .map(|(original, choice)| NameView {
            original,
            english: choice.english,
            part: choice.part,
            votes: choice.votes,
            manual: choice.manual,
        })
        .collect())
}

/// A queue entry with its live status.
#[derive(Debug, Clone, Serialize)]
pub struct EntryView {
    /// The entry.
    #[serde(flatten)]
    pub entry: QueueEntry,
    /// Its live progress.
    pub status: JobStatus,
    /// Problems met, most frequent first: "network errors: 3".
    pub problem_counts: Vec<ProblemCount>,
}

/// How many times a job met one kind of problem.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProblemCount {
    /// The kind, as an identifier: `network`, `refusal`, ...
    pub kind: ProblemKind,
    /// The kind, for people: "network errors".
    pub label: String,
    /// How many times.
    pub count: u32,
}

/// Every queue entry, in order.
pub fn queue(entries: Vec<QueueEntry>) -> Vec<EntryView> {
    entries
        .into_iter()
        .map(|entry| {
            let mut problem_counts: Vec<ProblemCount> = entry
                .problems
                .iter()
                .map(|(kind, count)| ProblemCount {
                    kind: *kind,
                    label: kind.label().to_string(),
                    count: *count,
                })
                .collect();
            problem_counts.sort_by_key(|problem| std::cmp::Reverse(problem.count));
            EntryView {
                status: entry.status.clone(),
                problem_counts,
                entry,
            }
        })
        .collect()
}

/// A job request from the add-job form.
#[derive(Debug, Clone, Deserialize)]
pub struct JobRequest {
    /// Novel URL.
    pub url: String,
    /// First chapter, if limited.
    #[serde(default)]
    pub start: Option<u32>,
    /// Last chapter, if limited.
    #[serde(default)]
    pub end: Option<u32>,
    /// Which chapters to translate (default: see [`TranslationMode::for_job`]).
    #[serde(default)]
    pub mode: Option<TranslationMode>,
    /// Look for character names first.
    #[serde(default = "yes")]
    pub scout: bool,
    /// Stop for a name review after scouting (never with [`TranslationMode::Jit`]).
    #[serde(default = "yes")]
    pub review: bool,
    /// Translate chapters again even if already translated.
    #[serde(default)]
    pub retranslate: bool,
    /// Only look for names in chapters up to this one, now and in later jobs for the
    /// novel. 0 lifts the limit; without a number, the novel keeps the one it has.
    #[serde(default)]
    pub scout_limit: ScoutLimit,
}

fn yes() -> bool {
    true
}

impl JobRequest {
    /// The job this asks for, with the `configured` mode where it doesn't choose one.
    pub fn spec(&self, configured: TranslationMode) -> Result<tsundoku_core::JobSpec> {
        let url = self.url.trim();
        if url.is_empty() {
            return Err(anyhow!("Enter the novel's URL"));
        }
        if let (Some(start), Some(end)) = (self.start, self.end)
            && start > end
        {
            return Err(anyhow!("The first chapter comes after the last one"));
        }
        let mut spec = tsundoku_core::JobSpec::new(url);
        spec.start = self.start.filter(|n| *n > 0);
        spec.end = self.end.filter(|n| *n > 0);
        spec.mode = TranslationMode::for_job(self.mode, configured, spec.end, self.retranslate);
        spec.scout.enabled = self.scout;
        spec.scout.review = self.scout && self.review && spec.mode != TranslationMode::Jit;
        spec.scout.limit = self.scout_limit;
        spec.retranslate = self.retranslate;
        Ok(spec)
    }
}

/// A row of the name review editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRow {
    /// Original spelling.
    pub original: String,
    /// English rendering; empty removes the name.
    pub english: String,
    /// `family`, `given` or `unknown`.
    pub part: String,
}

/// Reads a name review file into editor rows.
pub fn read_review(path: &std::path::Path) -> Result<Vec<ReviewRow>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read {}", path.display()))?;
    let file = ReviewFile::from_json(&text).context("The name review file is not valid")?;
    Ok(file
        .names
        .into_iter()
        .map(|(original, name)| ReviewRow {
            original,
            english: name.english.unwrap_or_default(),
            part: name.part.as_str().to_string(),
        })
        .collect())
}

/// Writes editor rows back to a name review file.
pub fn write_review(path: &std::path::Path, rows: &[ReviewRow]) -> Result<()> {
    let names = rows
        .iter()
        .filter(|row| !row.original.trim().is_empty())
        .map(|row| {
            (
                row.original.trim().to_string(),
                ReviewName {
                    english: Some(row.english.trim().to_string()),
                    part: row.part.parse().unwrap_or(NamePart::Unknown),
                },
            )
        })
        .collect();
    std::fs::write(path, ReviewFile { names }.to_json())
        .with_context(|| format!("Failed to write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsundoku_core::job::JobSpec;
    use tsundoku_core::job::status::{JobStatus, WorkerStage, WorkerStatus};
    use tsundoku_core::queue::QueueId;
    use tsundoku_store::{NewTranslation, Segment};

    fn entry(spec: JobSpec, state: EntryState) -> QueueEntry {
        QueueEntry {
            id: QueueId(1),
            spec,
            state,
            title: None,
            translated_title: None,
            problems: BTreeMap::new(),
            error: None,
            chapters_downloaded: 0,
            chapters_translated: 0,
            status: JobStatus::default(),
        }
    }

    #[test]
    fn says_what_jobs_are_doing_to_chapters() {
        let mut job = entry(JobSpec::new("https://x/"), EntryState::Running);
        job.status.activity = "Downloading chapter 4".into();
        let jobs = |job: &QueueEntry| vec![job.clone()];
        let waiting = coming(&jobs(&job), "https://x", 2).unwrap();
        assert_eq!(waiting.status, "Waiting");
        assert_eq!(waiting.detail, "downloading chapter 4");
        assert!(chapters_in_progress(&jobs(&job), "https://x").is_empty());

        for (stage, status) in [
            (WorkerStage::Scouting, "Name Scouting"),
            (WorkerStage::Translating, "Translating"),
        ] {
            let worker = WorkerStatus {
                chapter: 2,
                stage,
                detail: "part 1 of 2: model is preparing to respond".into(),
            };
            job.status.workers.insert(0, worker.clone());
            let activity = coming(&jobs(&job), "https://x", 2).unwrap();
            assert_eq!(activity.status, status);
            assert_eq!(activity.detail, worker.detail);
            let busy = chapters_in_progress(&jobs(&job), "https://x");
            assert_eq!(busy, BTreeMap::from([(2, activity)]));
            assert!(chapters_in_progress(&jobs(&job), "https://y").is_empty());
        }

        job.state = EntryState::Failed;
        assert_eq!(coming(&jobs(&job), "https://x", 2), None);
        assert!(chapters_in_progress(&jobs(&job), "https://x").is_empty());
    }

    fn key() -> NovelKey {
        NovelKey::new("syosetu", "n1")
    }

    /// A chapter with lines 0, 2, 3 (line 1 blank); the first translation is
    /// paragraph-aligned, the second chunk-aligned.
    fn library() -> (Library, String, String) {
        let mut library = Library::open_in_memory().unwrap();
        library
            .set_novel_info(
                &key(),
                Some("題"),
                Some("Title"),
                Some("https://x"),
                Some(false),
            )
            .unwrap();
        let source = library
            .add_source_chapter(&key(), 1, "第一話", None, "一\n\n三\n四")
            .unwrap();
        library
            .add_source_chapter(&key(), 2, "第二話", Some("https://x/2"), "次")
            .unwrap();
        let translate = |paragraphs: Vec<&str>, alignment, model: &str| NewTranslation {
            novel: key(),
            number: 1,
            source: source.clone(),
            title: format!("One ({model})"),
            paragraphs: paragraphs.into_iter().map(str::to_string).collect(),
            alignment,
            model: model.to_string(),
            prompt_hash: String::new(),
            paragraph_markers: true,
        };
        let marked = library
            .add_translation(translate(
                vec!["One", "Three", "Four"],
                vec![
                    Segment {
                        source: 0..1,
                        target: 0..1,
                    },
                    Segment {
                        source: 2..3,
                        target: 1..2,
                    },
                    Segment {
                        source: 3..4,
                        target: 2..3,
                    },
                ],
                "marked",
            ))
            .unwrap();
        let chunked = library
            .add_translation(translate(
                vec!["All of it", "in two"],
                vec![Segment {
                    source: 0..4,
                    target: 0..2,
                }],
                "chunked",
            ))
            .unwrap();
        (
            library,
            marked.as_str().to_string(),
            chunked.as_str().to_string(),
        )
    }

    #[test]
    fn lists_novels_and_chapters_with_translated_titles() {
        let (library, _, _) = library();
        let novels = novels(&library, LibrarySort::Title).unwrap();
        assert_eq!(novels.len(), 1);
        assert_eq!((novels[0].chapters, novels[0].translated), (2, 1));
        assert_eq!(parse_key(&novels[0].key).unwrap(), key());
        assert_eq!(novels[0].scout_limit, None);

        let detail = novel(&library, &key()).unwrap();
        assert_eq!(
            detail.chapters[0].translated_title.as_deref(),
            Some("One (chunked)")
        );
        assert_eq!(detail.chapters[1].translated_title, None);
        assert_eq!(
            detail.chapters[1].source_url.as_deref(),
            Some("https://x/2")
        );
        assert!(parse_key("nonsense").is_err());
    }

    #[test]
    fn novels_tell_how_far_to_look_for_names() {
        let (mut library, _, _) = library();
        library.set_scout_limit(&key(), Some(20)).unwrap();
        let detail = novel(&library, &key()).unwrap();
        assert_eq!(detail.novel.scout_limit, Some(20));
    }

    #[test]
    fn continuing_opens_the_chapter_read_last_or_the_first() {
        let (mut library, _, _) = library();
        let resume =
            |library: &Library| novels(library, LibrarySort::Title).unwrap()[0].resume_chapter;
        assert_eq!(resume(&library), Some(1));
        let at = |number| ReadingPosition {
            number,
            paragraph: 0,
            fraction: 0.0,
        };
        library.set_reading_position(&key(), at(2)).unwrap();
        assert_eq!(resume(&library), Some(2));
        // A position in a chapter the library no longer has falls back to the first.
        library.set_reading_position(&key(), at(9)).unwrap();
        assert_eq!(resume(&library), Some(1));

        let mut empty = Library::open_in_memory().unwrap();
        empty
            .set_novel_info(&key(), Some("題"), None, None, None)
            .unwrap();
        assert_eq!(resume(&empty), None);
    }

    #[test]
    fn sorts_the_library() {
        let mut library = Library::open_in_memory().unwrap();
        let older = NovelKey::new("syosetu", "a");
        let newer = NovelKey::new("syosetu", "b");
        library
            .set_novel_info(&older, Some("Zの物語"), Some("Zed"), None, None)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        library
            .set_novel_info(&newer, Some("Aの物語"), Some("Ay"), None, None)
            .unwrap();
        let order = |library: &Library, sort| -> Vec<String> {
            novels(library, sort)
                .unwrap()
                .into_iter()
                .map(|novel| novel.source_id)
                .collect()
        };
        assert_eq!(order(&library, LibrarySort::Added), ["b", "a"]);
        assert_eq!(order(&library, LibrarySort::Title), ["b", "a"]);
        // Neither is translated or read: title order.
        assert_eq!(order(&library, LibrarySort::Translated), ["b", "a"]);

        std::thread::sleep(std::time::Duration::from_millis(5));
        library
            .set_reading_position(
                &older,
                ReadingPosition {
                    number: 1,
                    paragraph: 0,
                    fraction: 0.0,
                },
            )
            .unwrap();
        assert_eq!(order(&library, LibrarySort::Read), ["a", "b"]);
        assert_eq!(LibrarySort::parse("added"), LibrarySort::Added);
        assert_eq!(LibrarySort::parse("nonsense"), LibrarySort::Translated);
    }

    #[test]
    fn home_offers_the_novels_read_last() {
        let (mut library, _, _) = library();
        // Never read: not offered.
        assert!(home(&library, &[]).unwrap().recent.is_empty());

        let at = |number| ReadingPosition {
            number,
            paragraph: 0,
            fraction: 0.0,
        };
        library.set_reading_position(&key(), at(1)).unwrap();
        let view = home(&library, &[]).unwrap();
        assert_eq!(view.novels, 1);
        assert_eq!(view.recent.len(), 1);
        let recent = &view.recent[0];
        assert_eq!(recent.novel.resume_chapter, Some(1));
        // The translated title, and chapter 2 is not translated.
        assert_eq!(recent.chapter_title.as_deref(), Some("One (chunked)"));
        assert_eq!(recent.translated_ahead, 0);

        // At chapter 2, which has only its original title.
        library.set_reading_position(&key(), at(2)).unwrap();
        let view = home(&library, &[]).unwrap();
        assert_eq!(view.recent[0].chapter_title.as_deref(), Some("第二話"));

        // Newest first, and no more than five.
        for id in 0..RECENT_NOVELS {
            std::thread::sleep(std::time::Duration::from_millis(2));
            let other = NovelKey::new("kakuyomu", id.to_string());
            library
                .set_novel_info(&other, Some("題"), None, None, None)
                .unwrap();
            library
                .add_source_chapter(&other, 1, "一", None, "本文")
                .unwrap();
            library.set_reading_position(&other, at(1)).unwrap();
        }
        let view = home(&library, &[]).unwrap();
        assert_eq!(view.novels, RECENT_NOVELS + 1);
        let shown: Vec<_> = view
            .recent
            .iter()
            .map(|recent| recent.novel.source_id.as_str())
            .collect();
        assert_eq!(shown, ["4", "3", "2", "1", "0"]);
    }

    #[test]
    fn home_counts_jobs_by_state() {
        let job = |state| entry(JobSpec::new("https://x/"), state);
        let entries = [
            job(EntryState::Running),
            job(EntryState::Paused),
            job(EntryState::Waiting),
            job(EntryState::NeedsReview),
            job(EntryState::Failed),
            job(EntryState::Done),
            job(EntryState::Cancelled),
        ];
        assert_eq!(
            JobCounts::of(&entries),
            JobCounts {
                running: 2,
                waiting: 1,
                needs_review: 1,
                failed: 1,
            }
        );
    }

    #[test]
    fn reader_shows_lines_paragraphs_and_neighbours() {
        let (library, marked, chunked) = library();
        let view = reader(&library, &key(), 1, Some(&marked), false).unwrap();
        assert_eq!(
            view.original.iter().map(|l| l.index).collect::<Vec<_>>(),
            [0, 2, 3]
        );
        assert_eq!(view.paragraphs[1].text, "Three");
        assert_eq!(view.paragraphs[1].original, vec!["三"]);
        assert_eq!((view.previous, view.next), (None, Some(2)));
        assert_eq!(view.translations.len(), 2);
        assert!(view.translations[0].shown);

        // The current translation is the newest; chunk paragraphs show the whole chunk.
        let view = reader(&library, &key(), 1, None, false).unwrap();
        assert_eq!(view.translation_id.as_deref(), Some(chunked.as_str()));
        assert_eq!(view.paragraphs[0].original, vec!["一", "三", "四"]);

        let untranslated = reader(&library, &key(), 2, None, false).unwrap();
        assert!(untranslated.paragraphs.is_empty());
        assert_eq!(untranslated.previous, Some(1));
    }

    #[test]
    fn flipping_and_resuming_keep_the_place() {
        let (mut library, marked, _) = library();
        // Translation row 1 ("Three") is original row 1 (line 2).
        let flipped = flip(&library, &key(), 1, Some(&marked), false, 1, 0.5).unwrap();
        assert_eq!(
            flipped,
            RowPosition {
                row: 1,
                fraction: 0.5
            }
        );
        let back = flip(&library, &key(), 1, Some(&marked), true, 2, 0.25).unwrap();
        assert_eq!(
            back,
            RowPosition {
                row: 2,
                fraction: 0.25
            }
        );

        save_position(&mut library, &key(), 1, Some(&marked), false, 2, 0.5).unwrap();
        let ops = library.ops_since(library.device(), 0).unwrap().len();
        save_position(&mut library, &key(), 1, Some(&marked), false, 2, 0.5).unwrap();
        assert_eq!(library.ops_since(library.device(), 0).unwrap().len(), ops);
        let position = library.reading_position(&key()).unwrap().unwrap();
        assert_eq!((position.paragraph, position.fraction), (3, 0.5));

        let view = reader(&library, &key(), 1, Some(&marked), false).unwrap();
        assert_eq!((view.resume_row, view.resume_fraction), (Some(2), 0.5));
        let view = reader(&library, &key(), 1, Some(&marked), true).unwrap();
        assert_eq!(view.resume_row, Some(2));
        let elsewhere = reader(&library, &key(), 2, None, false).unwrap();
        assert_eq!(elsewhere.resume_row, None);
    }

    #[test]
    fn job_requests_validate_and_build_specs() {
        let request: JobRequest =
            serde_json::from_str(r#"{"url": " https://x ", "end": 5, "scout": false}"#).unwrap();
        let spec = request.spec(TranslationMode::Jit).unwrap();
        assert_eq!(spec.url, "https://x");
        assert_eq!(spec.mode, TranslationMode::All, "a last chapter was named");
        assert_eq!(spec.end, Some(5));
        assert!(!spec.scout.enabled && !spec.scout.review);

        let backwards: JobRequest =
            serde_json::from_str(r#"{"url": "https://x", "start": 5, "end": 2}"#).unwrap();
        assert!(backwards.spec(TranslationMode::All).is_err());
        let empty: JobRequest = serde_json::from_str(r#"{"url": ""}"#).unwrap();
        assert!(empty.spec(TranslationMode::All).is_err());

        let limited: JobRequest =
            serde_json::from_str(r#"{"url": "https://x", "scout_limit": 20}"#).unwrap();
        let spec = limited.spec(TranslationMode::All).unwrap();
        assert!(spec.scout.enabled && spec.scout.review);
        assert_eq!(spec.scout.limit, ScoutLimit::Through(20));
        let lifted: JobRequest =
            serde_json::from_str(r#"{"url": "https://x", "scout_limit": 0}"#).unwrap();
        let spec = lifted.spec(TranslationMode::All).unwrap();
        assert_eq!(spec.scout.limit, ScoutLimit::Lifted);

        // Just in time: scouted, but never reviewed. A request can still ask for everything.
        let plain: JobRequest = serde_json::from_str(r#"{"url": "https://x"}"#).unwrap();
        let spec = plain.spec(TranslationMode::Jit).unwrap();
        assert_eq!(spec.mode, TranslationMode::Jit);
        assert!(spec.scout.enabled && !spec.scout.review);
        assert_eq!(spec.scout.limit, ScoutLimit::Remembered);
        let all: JobRequest =
            serde_json::from_str(r#"{"url": "https://x", "mode": "all"}"#).unwrap();
        let spec = all.spec(TranslationMode::Jit).unwrap();
        assert_eq!(spec.mode, TranslationMode::All);
        assert!(spec.scout.review);
    }

    #[test]
    fn reading_the_last_translated_chapter_calls_for_the_next() {
        let (mut library, _, _) = library();
        let next = |library: &Library, number| next_to_translate(library, &key(), number).unwrap();
        // Chapter 1 is translated and chapter 2 is not.
        assert_eq!(next(&library, 1), Some(("https://x".to_string(), 2)));
        // An untranslated chapter calls for nothing, nor does one the library lacks.
        library
            .add_source_chapter(&key(), 3, "第三話", None, "終")
            .unwrap();
        assert_eq!(next(&library, 2), None);
        assert_eq!(next(&library, 9), None);

        let source = library.source_chapter(&key(), 2).unwrap().unwrap().revision;
        library
            .add_translation(NewTranslation {
                novel: key(),
                number: 2,
                source,
                title: "Two".to_string(),
                paragraphs: vec!["Next".to_string()],
                alignment: Vec::new(),
                model: "m".to_string(),
                prompt_hash: String::new(),
                paragraph_markers: true,
            })
            .unwrap();
        // Rereading an earlier chapter does not run ahead; the last one does.
        assert_eq!(next(&library, 1), None);
        assert_eq!(next(&library, 2), Some(("https://x".to_string(), 3)));
    }

    #[test]
    fn review_rows_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("review.json");
        let rows = vec![
            ReviewRow {
                original: "太郎".into(),
                english: "Taro".into(),
                part: "given".into(),
            },
            ReviewRow {
                original: " ".into(),
                english: "ignored".into(),
                part: "given".into(),
            },
        ];
        write_review(&path, &rows).unwrap();
        assert_eq!(read_review(&path).unwrap(), rows[..1]);
    }
}
