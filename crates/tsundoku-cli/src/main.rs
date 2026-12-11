//! Tsundoku CLI - Japanese and Korean web novel downloader and translator.

mod agent_cli;
mod console;
mod render;

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{Shell, generate};
use console::Console;
use std::io;
use std::num::NonZeroUsize;
use tsundoku_core::config::Config;
use tsundoku_core::job::{self, JobSpec, ScoutOptions};
use tsundoku_core::scrapers::ScraperRegistry;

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

    /// Stop downloading at chapter N (1-based, inclusive).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    end: Option<u32>,

    /// Skip manual name mapping review pause.
    #[arg(long)]
    no_name_pause: bool,

    /// Disable name scouting entirely.
    #[arg(long)]
    no_name_scout: bool,

    /// Override number of name scout chapter workers.
    #[arg(long)]
    name_scout_workers: Option<NonZeroUsize>,

    /// Only scout names through chapter N.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    name_scout_limit: Option<u32>,

    /// Override number of story translation chapter workers.
    #[arg(long)]
    translation_workers: Option<NonZeroUsize>,

    /// Enable debug logging for scrapers.
    #[arg(long)]
    debug: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Prepare, claim, submit, and inspect externally translated work as JSON.
    Agent {
        #[command(subcommand)]
        command: agent_cli::AgentCommand,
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

    if let Some(Command::Agent { command }) = args.command {
        return agent_cli::run(command).await;
    }

    let novel_url = args
        .novel_url
        .as_deref()
        .context("Novel URL is required unless generating completions")?;
    let console = Console::new();

    console.section("Tsundoku - Web Novel Downloader");

    // Load configuration
    console.step("Loading configuration...");
    let mut config = Config::load().context("Failed to load configuration")?;
    config.scraping.debug = args.debug;
    if let Some(workers) = args.name_scout_workers {
        config.name_scout.workers = workers.get();
    }
    if let Some(workers) = args.translation_workers {
        config.translation.workers = workers.get();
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
        scout: ScoutOptions {
            enabled: !args.no_name_scout,
            limit: args.name_scout_limit,
            review: !args.no_name_pause,
        },
    };
    let registry = ScraperRegistry::new(&config.scraping);
    let editor_command = config.paths.editor_command.clone();
    let (handle, events) = job::spawn(config, registry, spec);
    render::Renderer::new(console.clone(), editor_command)
        .run(handle, events)
        .await?;

    console.section("Done!");
    Ok(())
}
