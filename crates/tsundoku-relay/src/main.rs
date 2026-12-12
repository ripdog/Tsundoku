//! `tsundoku-relay`: the sync relay for one user's Tsundoku devices.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tsundoku_relay::Relay;

#[derive(Parser)]
#[command(
    version,
    about = "Sync relay for Tsundoku: stores and forwards encrypted data"
)]
struct Cli {
    /// Where the relay keeps its identity and database.
    #[arg(long, env = "TSUNDOKU_RELAY_DATA")]
    data: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Runs the relay.
    Serve {
        /// Address to listen on.
        #[arg(long, default_value = "0.0.0.0:7443", env = "TSUNDOKU_RELAY_LISTEN")]
        listen: String,
    },
    /// Prints a one-time setup code for a device.
    ///
    /// Use it to set up sync on your first device, or to recover with your
    /// recovery passphrase. Add further devices from a device already in sync.
    Invite {
        /// The address devices will connect to, as `host:port`.
        #[arg(long, env = "TSUNDOKU_RELAY_ADDRESS")]
        address: String,
        /// Hours until the code expires. Keep it short: until it is used, whoever
        /// holds the code can fetch the relay's copy of the vault key (protected by
        /// the recovery passphrase) and try to guess the passphrase.
        #[arg(long, default_value_t = 1)]
        hours: u64,
    },
    /// Shows the relay's fingerprint and enrolled devices.
    Info,
}

fn data_dir(cli: &Cli) -> Result<PathBuf> {
    match &cli.data {
        Some(dir) => Ok(dir.clone()),
        None => Ok(dirs::data_dir()
            .context("No data directory; pass --data")?
            .join("tsundoku-relay")),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let dir = data_dir(&cli)?;
    let relay = Relay::open(&dir)
        .with_context(|| format!("Failed to open the relay in {}", dir.display()))?;

    match cli.command {
        Command::Serve { listen } => {
            let listener = tokio::net::TcpListener::bind(&listen)
                .await
                .with_context(|| format!("Failed to listen on {listen}"))?;
            eprintln!("Tsundoku relay listening on {listen}");
            eprintln!("Fingerprint: {}", relay.fingerprint());
            let log: tsundoku_relay::Log = Arc::new(|line| eprintln!("{line}"));
            tokio::select! {
                result = Arc::new(relay).serve(listener, log) => result?,
                _ = tokio::signal::ctrl_c() => eprintln!("Stopping"),
            }
        }
        Command::Invite { address, hours } => {
            let code = relay.invite(&address, Duration::from_secs(hours * 3600))?;
            println!("{}", code.encode()?.as_str());
            eprintln!(
                "\nOne-time setup code, valid for {hours} hour{}. On the device, run:\n  tsundoku sync join <code>\nor paste it under Settings → Sync in the desktop app.",
                if hours == 1 { "" } else { "s" }
            );
        }
        Command::Info => {
            println!("Fingerprint: {}", relay.fingerprint());
            let devices = relay.devices()?;
            if devices.is_empty() {
                println!("No devices yet. Run `tsundoku-relay invite --address HOST:PORT`.");
            }
            for device in devices {
                println!("  {}  {}", device.fingerprint.short(), device.name);
            }
        }
    }
    Ok(())
}
