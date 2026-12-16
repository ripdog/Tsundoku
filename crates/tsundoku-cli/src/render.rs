//! Renders job events to the terminal and answers name reviews interactively.

use crate::console::{Console, Style};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;
use tsundoku_core::job::{JobEvent, JobEvents, JobHandle, JobOutcome, JobPhase, ScoutSkipReason};
use tsundoku_core::llm::{ProblemKind, thousands};
use tsundoku_core::name_scout::{NameScoutEvent, NameScoutProgress, NameScoutStatus};
use tsundoku_core::translator::{TranslationEvent, TranslationProgress, TranslationStage};

/// The live status line currently shown, if any.
enum StatusLine {
    None,
    Scout {
        workers: usize,
        stats: HashMap<usize, NameScoutProgress>,
    },
    Translate {
        workers: usize,
        stats: HashMap<usize, TranslationProgress>,
    },
}

/// Prints a job's events as they arrive.
pub struct Renderer {
    console: Console,
    editor_command: Option<String>,
    oneshot: bool,
    download_section_shown: bool,
    status: StatusLine,
    problems: BTreeMap<ProblemKind, u32>,
}

impl Renderer {
    /// Creates a renderer. `editor_command` overrides editor auto-detection for name review.
    pub fn new(console: Console, editor_command: Option<String>) -> Self {
        Self {
            console,
            editor_command,
            oneshot: false,
            download_section_shown: false,
            status: StatusLine::None,
            problems: BTreeMap::new(),
        }
    }

    /// Renders events until the job finishes, then returns its result.
    pub async fn run(mut self, handle: JobHandle, mut events: JobEvents) -> Result<JobOutcome> {
        let mut ticker = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(event) => self.handle(event, &handle).await?,
                    None => break,
                },
                _ = ticker.tick() => self.render_status(),
            }
        }
        self.end_status();
        if !self.problems.is_empty() {
            let counts: Vec<String> = self
                .problems
                .iter()
                .map(|(kind, count)| format!("{}: {count}", kind.label()))
                .collect();
            self.console
                .warning(&format!("Problems met: {}", counts.join(", ")));
        }
        Ok(handle.wait().await?)
    }

    async fn handle(&mut self, event: JobEvent, handle: &JobHandle) -> Result<()> {
        if let Some(problem) = event.problem() {
            *self.problems.entry(problem).or_default() += 1;
        }
        match event {
            JobEvent::PhaseStarted(phase) => self.phase_started(phase),
            JobEvent::ScraperSelected { name } => {
                self.console.success(&format!("Using {} scraper", name));
                self.console.step("Fetching novel information...");
            }
            JobEvent::NovelFound {
                title, novel_id, ..
            } => {
                self.console.success(&format!("Found: {}", title));
                self.console.info(&format!("Novel ID: {}", novel_id));
                self.console.step("Fetching chapter list...");
            }
            JobEvent::ChapterListFetched { chapters } => {
                self.oneshot = chapters.is_none();
                match chapters {
                    None => self.console.success("This is a one-shot story"),
                    Some(count) => self.console.success(&format!("Found {} chapters", count)),
                }
            }
            JobEvent::RangeSelected { start, end, total } => self.console.info(&format!(
                "Processing chapters {} to {} of {}",
                start, end, total
            )),
            JobEvent::NameMappingLoaded {
                names,
                covered_chapters,
            } => self.console.info(&format!(
                "Name mapping: {} names loaded, {} chapters covered",
                names, covered_chapters
            )),
            JobEvent::TranslatingFolderTitle => {
                self.console.step("Translating novel title...");
            }
            JobEvent::StoryFolder { name, existing } => {
                if existing {
                    self.console
                        .info(&format!("Using existing folder: {}", name));
                } else {
                    self.console.success(&format!("Creating folder: {}", name));
                }
            }
            JobEvent::ChaptersAlreadyDownloaded { chapters } => {
                self.show_download_section();
                if self.oneshot {
                    self.console
                        .info("Original content already exists, loading...");
                } else {
                    self.console.info(&format!(
                        "Chapters {} already downloaded",
                        format_chapter_ranges(&chapters)
                    ));
                }
            }
            JobEvent::ChapterDownloading { number, title } => {
                self.show_download_section();
                if self.oneshot {
                    self.console.step("Downloading original content...");
                } else {
                    self.console
                        .step(&format!("Downloading chapter {}: {}", number, title));
                }
            }
            JobEvent::ChapterDownloaded { chars, .. } => {
                if self.oneshot {
                    self.console
                        .success(&format!("Saved original ({} chars)", chars));
                } else {
                    self.console.success(&format!("Saved ({} chars)", chars));
                }
            }
            JobEvent::NoChapters => self.console.warning("No chapters downloaded"),
            JobEvent::ScoutSkipped(ScoutSkipReason::Disabled) => {
                self.console.info("Name scout disabled; skipping");
            }
            JobEvent::ScoutSkipped(ScoutSkipReason::AllCovered) => {
                self.console.info("All chapters already scouted for names");
            }
            JobEvent::ScoutSkipped(ScoutSkipReason::PastLimit { limit }) => {
                self.console.info(&format!(
                    "Not scouting for names after chapter {limit}, as set for this novel \
                     (--name-scout-limit 0 lifts the limit)"
                ));
            }
            JobEvent::ScoutStarted { chapters, workers } => {
                self.console.info(&format!(
                    "Scouting {} chapters for character names with {} chapter worker{}",
                    chapters,
                    workers,
                    plural(workers)
                ));
                self.status = StatusLine::Scout {
                    workers,
                    stats: HashMap::new(),
                };
            }
            JobEvent::Scout(NameScoutEvent::Progress(progress)) => {
                if let StatusLine::Scout { stats, .. } = &mut self.status {
                    stats.insert(progress.worker, progress);
                }
                self.render_status();
            }
            JobEvent::Scout(NameScoutEvent::Notice(notice)) => {
                self.notice(notice.error, &notice.message);
                self.render_status();
            }
            JobEvent::ChapterScouted {
                number,
                names_found,
            } => {
                clear_status_line();
                self.console.success(&format!(
                    "Scouted chapter {}: found {} names",
                    number, names_found
                ));
            }
            JobEvent::ScoutFinished { total_names } => {
                self.end_status();
                self.console
                    .success(&format!("Name mapping now has {} names", total_names));
            }
            JobEvent::NameReviewRequested { names_file } => {
                self.console
                    .info(&format!("Name mapping file: {}", names_file.display()));
                open_in_editor(&self.console, self.editor_command.as_deref(), &names_file);
                self.await_review(handle).await?;
            }
            JobEvent::NameReviewRejected { error } => {
                self.console
                    .error(&format!("Failed to reload name mapping: {}", error));
                self.console.info("Please fix the JSON and try again.");
                self.await_review(handle).await?;
            }
            JobEvent::NameReviewAccepted => {
                self.console.success("Name mapping reloaded successfully");
            }
            JobEvent::TranslationStarted { chapters, workers } => {
                if !self.oneshot {
                    self.console.info(&format!(
                        "Translating with {} chapter worker{}",
                        workers,
                        plural(workers)
                    ));
                }
                if chapters > 0 {
                    if self.oneshot {
                        self.console.step("Translating content...");
                    }
                    self.status = StatusLine::Translate {
                        workers,
                        stats: HashMap::new(),
                    };
                }
            }
            JobEvent::ChaptersAlreadyTranslated { chapters } => {
                if self.oneshot {
                    self.console.info("Translation already exists, skipping...");
                } else {
                    self.console.info(&format!(
                        "Chapters {} already translated, skipping",
                        format_chapter_ranges(&chapters)
                    ));
                }
            }
            JobEvent::ChaptersLeftForLater { chapters } => {
                self.console.info(&format!(
                    "Chapters {} are left for later: the apps translate each as you read",
                    format_chapter_ranges(&chapters)
                ));
                if let Some(next) = chapters.first() {
                    self.console.info(&format!(
                        "To translate the next one now, add --start {next} --end {next}; \
                         for all of them, --mode all"
                    ));
                }
            }
            JobEvent::ChapterTranslating {
                worker,
                number,
                title,
            } => {
                if !self.oneshot {
                    clear_status_line();
                    self.console.step(&format!(
                        "Worker {} translating chapter {}: {}",
                        worker, number, title
                    ));
                }
            }
            JobEvent::Translation(TranslationEvent::Progress(progress)) => {
                if let StatusLine::Translate { stats, .. } = &mut self.status {
                    stats.insert(progress.worker, progress);
                }
            }
            JobEvent::Translation(TranslationEvent::Notice(notice)) => {
                self.notice(notice.error, &notice.message);
            }
            JobEvent::ChapterTranslated { number, file } => {
                clear_status_line();
                match file {
                    _ if self.oneshot => self.console.success("Translation saved"),
                    Some(file) => self.console.success(&format!("Saved: {}", file)),
                    None => self.console.success(&format!("Saved chapter {}", number)),
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn show_download_section(&mut self) {
        if !self.oneshot && !self.download_section_shown {
            self.download_section_shown = true;
            self.console.section("Download Phase");
        }
    }

    fn phase_started(&mut self, phase: JobPhase) {
        match phase {
            JobPhase::Preparing => self.console.step("Finding scraper for URL..."),
            JobPhase::Downloading => self.console.section(if self.oneshot {
                "Processing One-Shot Story"
            } else {
                "Processing Multi-Chapter Story"
            }),
            JobPhase::Scouting => self.console.section("Name Scout Phase"),
            JobPhase::AwaitingNameReview => self.console.section("Name Mapping Review"),
            JobPhase::Translating if !self.oneshot => {
                self.console.section("Translation Phase");
            }
            _ => {}
        }
    }

    /// Prints a warning or error above the status line.
    fn notice(&self, error: bool, message: &str) {
        if !matches!(self.status, StatusLine::None) {
            clear_status_line();
        }
        if error {
            self.console.error(message);
        } else {
            self.console.warning(message);
        }
    }

    /// Waits for the user to press Enter, then asks the job to reload the names.
    async fn await_review(&self, handle: &JobHandle) -> Result<()> {
        self.console
            .info("Review the name mappings and press Enter when done.");
        print!("> ");
        io::stdout().flush()?;
        tokio::task::spawn_blocking(|| {
            let mut input = String::new();
            io::stdin().read_line(&mut input).map(|_| ())
        })
        .await
        .context("Name review prompt failed")?
        .context("Failed to read from stdin")?;
        handle.complete_name_review();
        Ok(())
    }

    fn render_status(&self) {
        match &self.status {
            StatusLine::None => {}
            StatusLine::Scout { workers, stats } => {
                render_name_scout_stats(&self.console, stats, *workers);
            }
            StatusLine::Translate { workers, stats } => {
                render_translation_stats(&self.console, stats, *workers);
            }
        }
    }

    /// Removes the status line: scouting clears it, translation leaves its final state.
    fn end_status(&mut self) {
        match std::mem::replace(&mut self.status, StatusLine::None) {
            StatusLine::None => {}
            StatusLine::Scout { .. } => clear_status_line(),
            StatusLine::Translate { workers, stats } => {
                render_translation_stats(&self.console, &stats, workers);
                println!();
            }
        }
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// Formats chapter numbers as sorted, deduplicated ranges: `1-3, 5, 7-8`.
pub fn format_chapter_ranges(chapters: &[u32]) -> String {
    let mut chapters = chapters.to_vec();
    chapters.sort_unstable();
    chapters.dedup();

    let mut ranges = Vec::new();
    let mut iter = chapters.into_iter();

    let Some(mut start) = iter.next() else {
        return String::new();
    };
    let mut end = start;

    for chapter in iter {
        if chapter == end + 1 {
            end = chapter;
        } else {
            ranges.push(format_chapter_range(start, end));
            start = chapter;
            end = chapter;
        }
    }

    ranges.push(format_chapter_range(start, end));
    ranges.join(", ")
}

fn format_chapter_range(start: u32, end: u32) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

fn render_translation_stats(
    console: &Console,
    stats: &HashMap<usize, TranslationProgress>,
    workers: usize,
) {
    let mut aggregate = 0;
    let mut worker_parts = Vec::new();

    for worker in 1..=workers {
        let label = console.style(&format!("W{}", worker), &[Style::Cyan, Style::Bold]);

        let Some(stat) = stats.get(&worker) else {
            worker_parts.push(format!("{}: {}", label, console.muted("idle")));
            continue;
        };
        match stat.stage {
            TranslationStage::Idle => {
                worker_parts.push(format!("{}: {}", label, console.muted("idle")));
            }
            TranslationStage::Title => {
                worker_parts.push(format!(
                    "{}: {}",
                    label,
                    console.muted(&format!("ch{} title", stat.chapter))
                ));
            }
            TranslationStage::Preparing => {
                let waiting = if stat.thinking_chars > 0 {
                    format!("thinking ({} chars)", thousands(stat.thinking_chars))
                } else {
                    "preparing to respond".to_string()
                };
                worker_parts.push(format!(
                    "{}: {}",
                    label,
                    console.muted(&format!(
                        "ch{} {}/{} {waiting}",
                        stat.chapter, stat.chunk, stat.total_chunks
                    ))
                ));
            }
            TranslationStage::Content => {
                aggregate += stat.chars_per_sec;
                worker_parts.push(format!(
                    "{}: ch{} {}/{} {} chars {}",
                    label,
                    stat.chapter,
                    stat.chunk,
                    stat.total_chunks,
                    thousands(stat.chars),
                    console.style(
                        &format!("{} ch/s", thousands(stat.chars_per_sec)),
                        &[Style::Green, Style::Bold]
                    )
                ));
            }
        }
    }

    let info = console.label("INFO", Style::Blue);
    let aggregate = console.style(
        &format!("{} ch/s", thousands(aggregate)),
        &[Style::Green, Style::Bold],
    );

    print!(
        "\r\x1b[2K{} Translating. All: {}, {}",
        info,
        aggregate,
        worker_parts.join(", ")
    );
    let _ = io::stdout().flush();
}

fn render_name_scout_stats(
    console: &Console,
    stats: &HashMap<usize, NameScoutProgress>,
    workers: usize,
) {
    let mut worker_parts = Vec::new();

    for worker in 1..=workers {
        let label = console.style(&format!("W{}", worker), &[Style::Cyan, Style::Bold]);

        match stats.get(&worker) {
            Some(stat) if stat.chapter != 0 => {
                let status = match stat.status {
                    NameScoutStatus::Scouting => String::new(),
                    NameScoutStatus::Waiting if stat.reply.reply_chars > 0 => format!(
                        " {}",
                        console.muted(&format!(
                            "{} chars {} ch/s",
                            thousands(stat.reply.reply_chars),
                            thousands(stat.reply.chars_per_sec)
                        ))
                    ),
                    NameScoutStatus::Waiting if stat.reply.thinking_chars > 0 => {
                        format!(" {}", console.muted("thinking"))
                    }
                    NameScoutStatus::Waiting => format!(" {}", console.muted("preparing")),
                    NameScoutStatus::Retrying => {
                        format!(" {}", console.style("retry", &[Style::Yellow, Style::Bold]))
                    }
                    NameScoutStatus::Parsing => {
                        format!(
                            " {}",
                            console.style("parse", &[Style::Magenta, Style::Bold])
                        )
                    }
                };
                worker_parts.push(format!(
                    "{}: c{} {}/{}{} {}",
                    label,
                    stat.chapter,
                    stat.chunk,
                    stat.total_chunks,
                    status,
                    console.muted(&format!("{:.0}s", stat.elapsed_secs))
                ));
            }
            _ => worker_parts.push(format!("{}: {}", label, console.muted("idle"))),
        }
    }

    let info = console.label("INFO", Style::Blue);

    print!(
        "\r\x1b[2K{} Name scouting: {}",
        info,
        worker_parts.join(", ")
    );
    let _ = io::stdout().flush();
}

fn clear_status_line() {
    print!("\r\x1b[2K");
    let _ = io::stdout().flush();
}

/// Opens a file in the configured editor, or the first editor found on PATH.
fn open_in_editor(console: &Console, editor_command: Option<&str>, file: &Path) {
    let opened = if let Some(editor_cmd) = editor_command {
        match std::process::Command::new(editor_cmd).arg(file).spawn() {
            Ok(_) => {
                console.info(&format!("Opening in {}...", editor_cmd));
                true
            }
            Err(e) => {
                console.warning(&format!("Failed to launch {}: {}", editor_cmd, e));
                false
            }
        }
    } else {
        let editors: &[&str] = if cfg!(target_os = "windows") {
            &["notepad", "code", "notepad++"]
        } else if cfg!(target_os = "macos") {
            &["open", "code", "vim", "nano"]
        } else {
            // Linux and other Unix-like systems
            &["kate", "gedit", "code", "vim", "nano", "emacs"]
        };

        editors.iter().any(|editor| {
            let Ok(editor_path) = which::which(editor) else {
                return false;
            };
            let spawned = std::process::Command::new(&editor_path)
                .arg(file)
                .spawn()
                .is_ok();
            if spawned {
                console.info(&format!("Opening in {}...", editor));
            }
            spawned
        })
    };

    if !opened {
        console.info(&format!(
            "Could not auto-detect editor. Please open the file manually: {}",
            file.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_ranges_group_contiguous_numbers() {
        assert_eq!(format_chapter_ranges(&[1, 2, 3, 4]), "1-4");
    }

    #[test]
    fn chapter_ranges_preserve_gaps() {
        assert_eq!(format_chapter_ranges(&[1, 2, 4, 6, 7, 8]), "1-2, 4, 6-8");
    }

    #[test]
    fn chapter_ranges_sort_and_dedup() {
        assert_eq!(format_chapter_ranges(&[3, 1, 2, 2]), "1-3");
        assert_eq!(format_chapter_ranges(&[]), "");
    }
}
