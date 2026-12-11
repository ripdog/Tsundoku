//! JSON CLI adapter for externally translated work. No Translator or NameScout is constructed.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use tsundoku_core::agent_translation::{AgentChapter, TranslationJob};
use tsundoku_core::config::Config;
use tsundoku_core::scrapers::{ChapterList, ScraperRegistry, SourceLanguage};
use tsundoku_core::work_queue::WorkQueue;

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Download originals and stage agent translation tasks; rerun to resume interrupted preparation.
    Prepare {
        /// Novel URL (no API key required).
        url: String,
        /// Dedicated workspace containing work.sqlite3, Original/, and translations/.
        #[arg(long)]
        project: PathBuf,
        /// First chapter to include.
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        start: Option<u32>,
        /// Last chapter to include, inclusive.
        #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
        end: Option<u32>,
        /// Hard Unicode character limit per source chunk (defaults to configuration).
        #[arg(long)]
        chunk_size: Option<std::num::NonZeroUsize>,
    },
    /// Claim one eligible task. A null assignment means none are ready, not necessarily all complete.
    Claim {
        #[arg(long)]
        project: PathBuf,
        /// Agent label recorded with the assignment.
        #[arg(long)]
        worker: String,
    },
    /// Submit a UTF-8 text file for a current assignment (use - to read stdin).
    Submit {
        #[arg(long)]
        project: PathBuf,
        #[arg(long)]
        task: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        file: PathBuf,
    },
    /// Explicitly release a claim for reassignment; the old token becomes invalid.
    Release {
        #[arg(long)]
        project: PathBuf,
        #[arg(long)]
        task: String,
        #[arg(long)]
        token: String,
    },
    /// Show progress and outstanding assignments, including tokens for recovery.
    Status {
        #[arg(long)]
        project: PathBuf,
    },
    /// Retrieve a persisted task, its current claim token, and any completed result.
    Inspect {
        #[arg(long)]
        project: PathBuf,
        #[arg(long)]
        task: String,
    },
    /// Atomically write completed chapters to translations/; incomplete chapters are omitted.
    Export {
        #[arg(long)]
        project: PathBuf,
    },
}

fn queue_path(project: &Path) -> PathBuf {
    project.join("work.sqlite3")
}

// Called only on blocking workers. Never leave partially written chapter files.
fn write_atomic(destination: &Path, text: &str) -> Result<()> {
    let directory = destination.parent().context("Output path has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(destination)
        .with_context(|| format!("Write {}", destination.display()))?;
    Ok(())
}

pub async fn run(command: AgentCommand) -> Result<()> {
    let response = match command {
        AgentCommand::Prepare {
            url,
            project,
            start,
            end,
            chunk_size,
        } => prepare(url, project, start, end, chunk_size.map(|n| n.get())).await?,
        AgentCommand::Claim { project, worker } => {
            tokio::task::spawn_blocking(move || -> Result<_> {
                let mut queue = WorkQueue::open(&queue_path(&project))?;
                TranslationJob::from_queue(&queue)?;
                Ok(json!({"assignment":queue.claim(&worker)?,"status":queue.status()?}))
            })
            .await??
        }
        AgentCommand::Submit {
            project,
            task,
            token,
            file,
        } => {
            tokio::task::spawn_blocking(move || -> Result<_> {
                let text = if file == Path::new("-") {
                    std::io::read_to_string(std::io::stdin())?
                } else {
                    std::fs::read_to_string(&file)
                        .with_context(|| format!("Read translation {}", file.display()))?
                };
                let mut queue = WorkQueue::open(&queue_path(&project))?;
                TranslationJob::from_queue(&queue)?;
                TranslationJob::submit(&mut queue, &task, &token, &text)?;
                Ok(json!({"accepted":true,"task":task,"status":queue.status()?}))
            })
            .await??
        }
        AgentCommand::Release {
            project,
            task,
            token,
        } => {
            tokio::task::spawn_blocking(move || -> Result<_> {
                let mut queue = WorkQueue::open(&queue_path(&project))?;
                queue.release(&task, &token)?;
                Ok(json!({"released":true,"task":task,"status":queue.status()?}))
            })
            .await??
        }
        AgentCommand::Status { project } => {
            tokio::task::spawn_blocking(move || -> Result<_> {
                let queue = WorkQueue::open(&queue_path(&project))?;
                Ok(json!({"status":queue.status()?,"assignments":queue.assignments()?}))
            })
            .await??
        }
        AgentCommand::Inspect { project, task } => {
            tokio::task::spawn_blocking(move || -> Result<_> {
                let queue = WorkQueue::open(&queue_path(&project))?;
                let record = queue
                    .task(&task)?
                    .with_context(|| format!("Unknown task {task}"))?;
                Ok(json!({"task":record}))
            })
            .await??
        }
        AgentCommand::Export { project } => {
            tokio::task::spawn_blocking(move || -> Result<_> {
                let queue = WorkQueue::open(&queue_path(&project))?;
                let job = TranslationJob::from_queue(&queue)?;
                let outputs = job.completed_outputs(&queue)?;
                let directory = project.join("translations");
                std::fs::create_dir_all(&directory)?;
                let mut files = Vec::new();
                for (name, text) in outputs {
                    let destination = directory.join(name);
                    write_atomic(&destination, &text)?;
                    files.push(destination);
                }
                Ok(json!({"files":files,"status":queue.status()?}))
            })
            .await??
        }
    };
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

async fn prepare(
    url: String,
    project: PathBuf,
    start: Option<u32>,
    end: Option<u32>,
    chunk_size: Option<usize>,
) -> Result<serde_json::Value> {
    tokio::fs::create_dir_all(&project).await?;
    let lock_path = project.join(".prepare.lock");
    let _preparation_lock = tokio::task::spawn_blocking(move || -> Result<_> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        file.try_lock()
            .context("Another process is preparing this workspace")?;
        Ok(file)
    })
    .await??;
    let config = tokio::task::spawn_blocking(Config::load).await??;
    if !config.scraping.delay_between_requests_sec.is_finite()
        || config.scraping.delay_between_requests_sec < 0.0
    {
        bail!("scraping.delay_between_requests_sec must be finite and nonnegative");
    }
    let scraping = config.scraping.clone();
    let registry = tokio::task::spawn_blocking(move || ScraperRegistry::new(&scraping)).await?;
    let scraper = registry
        .find_for_url(&url)
        .context("No scraper handles this URL")?;
    let path = queue_path(&project);
    let resume = tokio::fs::try_exists(&path).await?;
    let job = if resume {
        let path = path.clone();
        let job = tokio::task::spawn_blocking(move || {
            TranslationJob::from_queue(&WorkQueue::open(&path)?)
        })
        .await??;
        if url.trim_end_matches('/') != job.novel_url.trim_end_matches('/') {
            bail!("Workspace belongs to a different URL");
        }
        if chunk_size.is_some_and(|n| n != job.chunk_size)
            || start.is_some_and(|n| job.chapters.first().is_none_or(|c| c.number != n))
            || end.is_some_and(|n| job.chapters.last().is_none_or(|c| c.number != n))
        {
            bail!("Preparation options differ from the immutable workspace; use a new project");
        }
        job
    } else {
        let size = chunk_size.unwrap_or(config.translation.chunk_size_chars);
        if size == 0 {
            bail!("Chunk size must be positive");
        }
        let info = scraper
            .get_novel_info(&url)
            .await
            .context("Fetch novel metadata")?;
        let list = scraper
            .get_chapter_list(&info.base_url)
            .await
            .context("Fetch chapter list")?;
        let all = match list {
            ChapterList::OneShot => vec![AgentChapter {
                number: 1,
                title: info.title.clone(),
                url: info.base_url,
            }],
            ChapterList::Chapters(chapters) => chapters
                .into_iter()
                .map(|c| AgentChapter {
                    number: c.number,
                    title: c.title,
                    url: c.url,
                })
                .collect(),
        };
        let first = start.unwrap_or(1);
        let last = end.unwrap_or_else(|| all.last().map(|c| c.number).unwrap_or(0));
        if first > last
            || !all.iter().any(|c| c.number == first)
            || !all.iter().any(|c| c.number == last)
        {
            bail!("Invalid chapter range {first}..={last}");
        }
        let chapters = all
            .into_iter()
            .filter(|c| c.number >= first && c.number <= last)
            .collect();
        let language = scraper.source_language();
        let job = TranslationJob::new(
            url.clone(),
            info.title,
            scraper.id().into(),
            match language {
                SourceLanguage::Japanese => "Japanese",
                SourceLanguage::Korean => "Korean",
            }
            .into(),
            size,
            &config.prompts.for_language(language),
            chapters,
        );
        if tokio::fs::try_exists(&project).await? {
            let mut entries = tokio::fs::read_dir(&project).await?;
            while let Some(entry) = entries.next_entry().await? {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name != ".prepare.lock" && !name.starts_with(".queue-init-") {
                    bail!("New project directory must be empty");
                }
            }
        } else {
            tokio::fs::create_dir_all(&project).await?;
        }
        let path = path.clone();
        let metadata = serde_json::to_value(&job)?;
        tokio::task::spawn_blocking(move || WorkQueue::create(&path, &metadata).map(|_| ()))
            .await??;
        job
    };
    let original_dir = project.join("Original");
    tokio::fs::create_dir_all(&original_dir).await?;
    let path_clone = path.clone();
    let initial = job.novel_title_task();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut queue = WorkQueue::open(&path_clone)?;
        if queue.task(&initial.id)?.is_none() {
            queue.add_tasks(&[initial])?;
        }
        Ok(())
    })
    .await??;
    for chapter in &job.chapters {
        let check_path = path.clone();
        let title_id = TranslationJob::chapter_title_id(chapter.number);
        let staged = tokio::task::spawn_blocking(move || {
            WorkQueue::open(&check_path)?
                .task(&title_id)
                .map(|t| t.is_some())
        })
        .await??;
        if staged {
            continue;
        }
        // Only a committed staging batch counts as prepared. Redownload after an interrupted
        // file write rather than trusting a possibly truncated original cache.
        eprintln!("Downloading chapter {}...", chapter.number);
        let source = scraper
            .download_chapter(&chapter.url)
            .await
            .with_context(|| format!("Download chapter {}", chapter.number))?;
        let tasks = job.chapter_tasks(chapter, &source)?;
        let destination = original_dir.join(format!("chapter-{}.txt", chapter.number));
        let stage_path = path.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            write_atomic(&destination, &source)?;
            WorkQueue::open(&stage_path)?.add_tasks(&tasks)?;
            Ok(())
        })
        .await??;
    }
    tokio::task::spawn_blocking(move || -> Result<_> {
        let mut queue = WorkQueue::open(&path)?;
        queue.seal()?;
        Ok(json!({"project":project,"novel_title":job.title,"status":queue.status()?}))
    })
    .await?
}
