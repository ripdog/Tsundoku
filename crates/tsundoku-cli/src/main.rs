//! Tsundoku CLI - Japanese and Korean web novel downloader and translator.

mod agent_cli;
mod console;
mod render;
mod sync_cli;

use anyhow::{Context, Result, anyhow};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{Shell, generate};
use console::Console;
use std::io;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use tsundoku_core::config::{Config, TranslationMode};
use tsundoku_core::import::{self, ImportEvent, SkipReason};
use tsundoku_core::job::{self, JobSpec, ScoutOptions};
use tsundoku_core::library_file::{self, LibraryError, Opening};
use tsundoku_core::progress::Reporter;
use tsundoku_core::scrapers::ScraperRegistry;
use tsundoku_store::SharedLibrary;

/// Japanese and Korean web novel downloader and translator.
#[derive(Parser, Debug)]
#[command(name = "tsundoku")]
#[command(author, version, about, long_about = None)]
#[command(subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
struct Args {
    /// Commands for API-free agent translation.
    #[command(subcommand)]
    command: Option<Command>,

    /// URL of the novel to download.
    #[arg(required_unless_present = "generate_completions")]
    novel_url: Option<String>,

    /// Generate shell completions to stdout.
    #[arg(long, value_enum)]
    generate_completions: Option<Shell>,

    /// Start downloading from chapter N (1-based).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    start: Option<u32>,

    /// Stop downloading at chapter N (1-based, inclusive; past the last chapter means all).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    end: Option<u32>,

    /// Which chapters to scout and translate (all are downloaded). Defaults to the
    /// configured `translation.mode`, or to `all` with `--end` or `--retranslate`.
    #[arg(long, value_enum)]
    mode: Option<ModeArg>,

    /// Skip manual name mapping review pause.
    #[arg(long)]
    no_name_pause: bool,

    /// Disable name scouting entirely.
    #[arg(long)]
    no_name_scout: bool,

    /// Override number of name scout chapter workers.
    #[arg(long)]
    name_scout_workers: Option<NonZeroUsize>,

    /// Only scout names through chapter N, now and in later jobs for the novel (0: no limit).
    #[arg(long, value_name = "N")]
    name_scout_limit: Option<u32>,

    /// Override number of story translation chapter workers.
    #[arg(long)]
    translation_workers: Option<NonZeroUsize>,

    /// Translate chapters again even if already translated. Earlier
    /// translations stay in the library; the new one is shown by default.
    #[arg(long)]
    retranslate: bool,

    /// Enable debug logging for scrapers.
    #[arg(long)]
    debug: bool,
}

/// [`TranslationMode`] as a command-line value.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    /// Just in time: the first chapter, without a name review. The apps translate
    /// each further chapter as you read.
    Jit,
    /// Every chapter.
    All,
}

impl From<ModeArg> for TranslationMode {
    fn from(mode: ModeArg) -> Self {
        match mode {
            ModeArg::Jit => Self::Jit,
            ModeArg::All => Self::All,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Add story folders and name files from older versions to the library.
    ///
    /// Novels already in the library are skipped, so this is safe to rerun.
    Import {
        /// Folder holding the story folders. Defaults to the configured output directory.
        output_dir: Option<PathBuf>,
    },
    /// Sync the library and settings with your other devices (end-to-end encrypted).
    ///
    /// With no subcommand, syncs now. Jobs also sync before and after they run.
    Sync {
        #[command(subcommand)]
        command: Option<sync_cli::SyncCommand>,
    },
    /// Show where the library is, or start or move it.
    ///
    /// The library lives in the output directory, beside the stories.
    Library {
        #[command(subcommand)]
        command: Option<LibraryCommand>,
    },
    /// Prepare, claim, submit, and inspect externally translated work as JSON.
    Agent {
        #[command(subcommand)]
        command: agent_cli::AgentCommand,
    },
}

#[derive(Debug, Subcommand)]
enum LibraryCommand {
    /// Start an empty library where the library belongs.
    New,
    /// Move a library there: the one this device used before, or the one at FROM.
    Move {
        /// The library to move.
        from: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(shell) = args.generate_completions {
        let mut command = Args::command();
        generate(shell, &mut command, "tsundoku", &mut io::stdout());
        return Ok(());
    }

    match args.command {
        Some(Command::Agent { command }) => return agent_cli::run(command).await,
        Some(Command::Import { output_dir }) => return run_import(output_dir).await,
        Some(Command::Sync { command }) => return sync_cli::run(command).await,
        Some(Command::Library { command }) => return run_library(command),
        None => {}
    }

    let novel_url = args
        .novel_url
        .as_deref()
        .context("Novel URL is required unless generating completions")?;
    let console = Console::new();

    console.section("Tsundoku - Web Novel Downloader");

    // Load configuration
    console.step("Loading configuration...");
    let load_config = || -> Result<Config> {
        let mut config = Config::load().context("Failed to load configuration")?;
        config.scraping.debug = args.debug;
        if let Some(workers) = args.name_scout_workers {
            config.name_scout.workers = workers.get();
        }
        if let Some(workers) = args.translation_workers {
            config.translation.workers = workers.get();
        }
        Ok(config)
    };
    let mut config = load_config()?;

    // Bring in other devices' chapters, names and settings before deciding what to do.
    let library = open_library(&config)?;
    if sync_cli::auto_sync(&console, &library).await {
        config = load_config()?;
    }

    // Check if this is first run (API key not configured)
    if !config.api.is_configured() {
        let config_path = Config::config_path()?;
        console.warning(&format!(
            "API key not configured. Please edit: {}",
            config_path.display()
        ));
        console.info("Set your OpenAI-compatible API key in the config file and run again.");
        return Ok(());
    }

    if !args.no_name_scout
        && config
            .scout_api
            .as_ref()
            .filter(|api| api.is_configured())
            .is_none()
    {
        let config_path = Config::config_path()?;
        console.warning(&format!(
            "Name scout API key not configured. Please edit: {}",
            config_path.display()
        ));
        console.info("Set scout_api.key in the config file and run again.");
        return Ok(());
    }

    config
        .validate_with_options(!args.no_name_scout)
        .context("Invalid configuration")?;
    console.success("Configuration loaded");

    let spec = JobSpec {
        url: novel_url.to_string(),
        start: args.start,
        end: args.end,
        mode: TranslationMode::for_job(
            args.mode.map(Into::into),
            config.translation.mode,
            args.end,
            args.retranslate,
        ),
        scout: ScoutOptions {
            enabled: !args.no_name_scout,
            limit: args.name_scout_limit.into(),
            review: !args.no_name_pause,
        },
        retranslate: args.retranslate,
    };
    let registry = ScraperRegistry::new(&config.scraping);
    let editor_command = config.paths.editor_command.clone();
    let (handle, events) = job::spawn(config, registry, library.clone(), spec);
    let outcome = render::Renderer::new(console.clone(), editor_command)
        .run(handle, events)
        .await;
    // Share what was done, even if the job stopped part-way.
    sync_cli::auto_sync(&console, &library).await;
    outcome?;

    console.section("Done!");
    Ok(())
}

/// Opens the library the config names. A missing library is an error that says
/// what to do about it, never a new empty library.
pub(crate) fn open_library(config: &Config) -> Result<SharedLibrary> {
    match library_file::open(config, Opening::Existing) {
        Ok(library) => Ok(SharedLibrary::new(library)),
        Err(LibraryError::Missing(missing)) => {
            let mut message = format!("{missing}\n");
            if let Some(earlier) = missing.earlier.as_ref().filter(|_| missing.folder_found) {
                message.push_str(&format!(
                    "To move the library at {} there, run: tsundoku library move\n",
                    earlier.display()
                ));
            }
            message.push_str(
                "To start an empty library there, run: tsundoku library new\n\
                 To use another folder, set paths.output_directory in the config file.",
            );
            Err(anyhow!(message))
        }
        Err(error) => Err(error).context("Failed to open the library"),
    }
}

/// `tsundoku library`: where the library is, or start or move it.
fn run_library(command: Option<LibraryCommand>) -> Result<()> {
    let console = Console::new();
    let config = Config::load().context("Failed to load configuration")?;
    let path = config.library_path()?;
    let opening = match command {
        None => {
            open_library(&config)?;
            console.info(&format!("Library: {}", path.display()));
            return Ok(());
        }
        Some(LibraryCommand::New) => {
            if path.exists() {
                return Err(anyhow!("There is already a library at {}", path.display()));
            }
            Opening::New
        }
        Some(LibraryCommand::Move { from }) => {
            let from = match from {
                Some(from) => from,
                None => match library_file::open(&config, Opening::Existing) {
                    Err(LibraryError::Missing(missing)) => missing
                        .earlier
                        .context("No other library was found; name the one to move")?,
                    Ok(_) => {
                        return Err(anyhow!("There is already a library at {}", path.display()));
                    }
                    Err(error) => return Err(error).context("Failed to open the library"),
                },
            };
            Opening::MoveFrom(from)
        }
    };
    library_file::open(&config, opening).context("Failed to set up the library")?;
    console.success(&format!("Library: {}", path.display()));
    Ok(())
}

/// Imports story folders from before the library existed.
async fn run_import(output_dir: Option<PathBuf>) -> Result<()> {
    let console = Console::new();
    console.section("Tsundoku - Import");
    let config = Config::load().context("Failed to load configuration")?;
    let output_dir = output_dir.unwrap_or_else(|| config.output_dir());
    let names_dir = config.names_dir()?;
    let library = open_library(&config)?;
    console.info(&format!("Importing from: {}", output_dir.display()));
    console.info(&format!("Library: {}", config.library_path()?.display()));

    let reporter = {
        let console = console.clone();
        Reporter::new(move |event| {
            match event {
            ImportEvent::Imported(novel) => {
                console.success(&format!(
                    "{}: {} chapters, {} translations, {} names",
                    novel.folder, novel.chapters, novel.translations, novel.names
                ));
                for file in &novel.unmatched_translations {
                    console.warning(&format!("  Skipped {file}: no original to pair it with"));
                }
            }
            ImportEvent::Skipped {
                folder,
                reason: SkipReason::LegacyName,
            } => console.warning(&format!(
                "{folder}: old folder name without the site; rename it to \"[site: id] Title\" to import it"
            )),
            ImportEvent::Skipped {
                folder,
                reason: SkipReason::Unreadable(error),
            } => console.error(&format!("{folder}: not imported: {error}")),
            ImportEvent::Skipped { .. } => {}
            _ => {}
        }
        })
    };
    let report = import::import_folders(&library, output_dir, names_dir, Some(reporter))
        .await
        .context("Import failed")?;

    sync_cli::auto_sync(&console, &library).await;

    let already = report
        .skipped
        .iter()
        .filter(|(_, reason)| *reason == SkipReason::AlreadyInLibrary)
        .count();
    console.section("Done!");
    console.info(&format!(
        "Imported {} novels; {} already in the library; {} skipped",
        report.imported.len(),
        already,
        report.skipped.len() - already
    ));
    Ok(())
}
