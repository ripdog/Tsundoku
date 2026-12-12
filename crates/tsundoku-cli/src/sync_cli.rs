//! `tsundoku sync`: set up and run end-to-end encrypted sync.

use crate::console::Console;
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use std::io::{BufRead, IsTerminal};
use tsundoku_core::config::Config;
use tsundoku_core::sync as core_sync;
use tsundoku_store::{Library, SharedLibrary};
use tsundoku_sync::keys::SecretsLocation;
use tsundoku_sync::setup;
use tsundoku_sync::{JoinCode, JoinKind, Joining, SyncError, SyncReport, Vault};
use zeroize::Zeroizing;

#[derive(Debug, Subcommand)]
pub enum SyncCommand {
    /// Shows whether sync is set up and which relay it uses.
    Status,
    /// Joins a vault with a setup code (from the relay) or a pairing code (from another device).
    ///
    /// The code is asked for without echoing it; a pairing code holds the vault key,
    /// so avoid putting it on the command line where shell history keeps it.
    Join {
        /// This device's name on the relay. Defaults to the host name.
        #[arg(long)]
        name: Option<String>,
    },
    /// Prints a one-time pairing code for adding another device.
    AddDevice,
    /// Lists the devices in the vault.
    Devices,
    /// Removes a device from the vault, by name or fingerprint prefix.
    Remove {
        /// Device name, or at least 8 characters of its fingerprint.
        device: String,
    },
    /// Sets the recovery passphrase, for getting the vault back if every device is lost.
    Recovery,
    /// Stops syncing on this device and forgets its sync keys. The library stays.
    Leave {
        /// Don't ask for confirmation.
        #[arg(long)]
        yes: bool,
    },
}

pub async fn run(command: Option<SyncCommand>) -> Result<()> {
    let console = Console::new();
    match command {
        None => sync_now(&console).await,
        Some(SyncCommand::Status) => status(&console).await,
        Some(SyncCommand::Join { name }) => join(&console, name).await,
        Some(SyncCommand::AddDevice) => add_device(&console).await,
        Some(SyncCommand::Devices) => devices(&console).await,
        Some(SyncCommand::Remove { device }) => remove(&console, &device).await,
        Some(SyncCommand::Recovery) => recovery(&console).await,
        Some(SyncCommand::Leave { yes }) => leave(&console, yes).await,
    }
}

async fn load_vault() -> Result<Option<Vault>> {
    tokio::task::spawn_blocking(core_sync::load_vault)
        .await?
        .context("Failed to load the sync keys")
}

async fn require_vault() -> Result<Vault> {
    load_vault()
        .await?
        .context("Sync is not set up on this device. Run `tsundoku sync join`.")
}

fn open_library() -> Result<SharedLibrary> {
    let config = Config::load().context("Failed to load configuration")?;
    let path = config.library_path()?;
    let library = Library::open(&path)
        .with_context(|| format!("Failed to open library: {}", path.display()))?;
    Ok(SharedLibrary::new(library))
}

fn describe(report: &SyncReport) -> String {
    let mut parts = Vec::new();
    if report.applied > 0 {
        parts.push(format!("{} changes received", report.applied));
    }
    if report.pushed > 0 {
        parts.push(format!("{} changes sent", report.pushed));
    }
    if report.settings_changed {
        parts.push("settings updated".to_string());
    }
    if report.rejected > 0 {
        parts.push(format!("{} changes skipped", report.rejected));
    }
    if parts.is_empty() {
        "Already up to date".to_string()
    } else {
        parts.join(", ")
    }
}

fn show(console: &Console, report: &SyncReport) {
    console.success(&describe(report));
    if let Some(warning) = report.rejected_warning() {
        console.warning(&warning);
    }
}

async fn sync_now(console: &Console) -> Result<()> {
    let library = open_library()?;
    match core_sync::sync_now(&library).await? {
        Some(report) => show(console, &report),
        None => console.info("Sync is not set up on this device. Run `tsundoku sync join`."),
    }
    Ok(())
}

/// Syncs if set up, warning rather than failing. Returns whether settings changed.
pub async fn auto_sync(console: &Console, library: &SharedLibrary) -> bool {
    match core_sync::sync_now(library).await {
        Ok(Some(report)) => {
            if report.changed_here() || report.pushed > 0 {
                console.info(&format!("Sync: {}", describe(&report)));
            }
            if let Some(warning) = report.rejected_warning() {
                console.warning(&warning);
            }
            report.settings_changed
        }
        Ok(None) => false,
        Err(error) => {
            console.warning(&format!("Sync skipped: {error}"));
            false
        }
    }
}

async fn status(console: &Console) -> Result<()> {
    let store = core_sync::key_store()?;
    let Some(membership) = store.membership()? else {
        console.info("Sync is not set up on this device. Run `tsundoku sync join`.");
        return Ok(());
    };
    console.info(&format!("Relay: {}", membership.relay));
    console.info(&format!(
        "Relay fingerprint: {}",
        membership.relay_fingerprint
    ));
    console.info(&format!(
        "This device: {} ({})",
        membership.device_name,
        membership.device.short()
    ));
    console.info(match membership.secrets {
        SecretsLocation::Keyring => "Keys: in the system keyring",
        SecretsLocation::File => {
            "Keys: in sync-secrets.cbor in the config folder (no keyring found)"
        }
        SecretsLocation::Wrapped => "Keys: sealed by a platform key store",
    });
    Ok(())
}

/// Reads a secret without echoing it, or a line from stdin when not on a terminal.
fn read_secret(prompt: &str) -> Result<Zeroizing<String>> {
    if std::io::stdin().is_terminal() {
        Ok(Zeroizing::new(rpassword::prompt_password(prompt)?))
    } else {
        let mut line = Zeroizing::new(String::new());
        std::io::stdin().lock().read_line(&mut line)?;
        Ok(Zeroizing::new(
            line.trim_end_matches(['\n', '\r']).to_string(),
        ))
    }
}

async fn join(console: &Console, name: Option<String>) -> Result<()> {
    let store = core_sync::key_store()?;
    if store.membership()?.is_some() {
        bail!(
            "Sync is already set up on this device. Run `tsundoku sync leave` first to join another vault."
        );
    }
    let text = read_secret("Setup or pairing code: ")?;
    let code = JoinCode::decode(&text)?;
    let name = name.unwrap_or_else(setup::default_device_name);

    console.step(&format!("Connecting to {}...", code.relay));
    let mut joining = Joining::start(&code, &name).await?;
    let vault = match joining.kind() {
        JoinKind::Paired => {
            console.success("Joined the vault");
            joining.finish(None).await?
        }
        JoinKind::NewVault => {
            console.success("Created a new vault on the relay");
            joining.finish(None).await?
        }
        JoinKind::NeedsRecovery => {
            console.info(
                "This relay already holds a vault. Enter its recovery passphrase to restore it.",
            );
            let mut attempts = 0;
            loop {
                let passphrase = read_secret("Recovery passphrase: ")?;
                match joining.finish(Some(&passphrase)).await {
                    Ok(vault) => break vault,
                    Err(SyncError::WrongPassphrase) if attempts < 2 => {
                        attempts += 1;
                        console.warning("That passphrase is wrong; try again");
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
    };

    let mut vault = vault;
    let store_for_save = store.clone();
    let vault =
        tokio::task::spawn_blocking(move || store_for_save.save(&mut vault).map(|()| vault))
            .await??;
    match vault.membership.secrets {
        SecretsLocation::Keyring => console.info("Sync keys saved in the system keyring"),
        SecretsLocation::File => console.warning(
            "No system keyring found; sync keys saved in sync-secrets.cbor in the config folder (readable only by you)",
        ),
        SecretsLocation::Wrapped => console.info("Sync keys sealed by the platform key store"),
    }

    console.step("Syncing...");
    let library = open_library()?;
    match core_sync::sync_now(&library).await {
        Ok(Some(report)) => console.success(&describe(&report)),
        Ok(None) => {}
        Err(error) => console.warning(&format!("First sync failed: {error}")),
    }
    if joining.kind() == JoinKind::NewVault {
        console.info("Set a recovery passphrase with `tsundoku sync recovery`, in case every device is lost.");
    }
    Ok(())
}

async fn add_device(console: &Console) -> Result<()> {
    let vault = require_vault().await?;
    let (code, expires_ms) = setup::pairing_code(&vault).await?;
    let minutes = expires_ms.saturating_sub(tsundoku_sync::crypto::now_ms()) / 60_000;
    console.warning(
        "This code contains your vault key. Use it only on your own device, and don't paste it anywhere else.",
    );
    println!("{}", code.encode()?.as_str());
    console.info(&format!(
        "On the new device run `tsundoku sync join` (or use Settings → Sync in the app). The code works once, for {minutes} minutes."
    ));
    Ok(())
}

async fn devices(console: &Console) -> Result<()> {
    let vault = require_vault().await?;
    for device in setup::devices(&vault).await? {
        let this = if device.fingerprint == vault.membership.device {
            " (this device)"
        } else {
            ""
        };
        console.info(&format!(
            "{}  {}{this}",
            device.fingerprint.short(),
            device.name
        ));
    }
    Ok(())
}

async fn remove(console: &Console, which: &str) -> Result<()> {
    let vault = require_vault().await?;
    let devices = setup::devices(&vault).await?;
    let matches: Vec<_> = devices
        .iter()
        .filter(|device| device.name == which || device.fingerprint.matches(which))
        .collect();
    let device = match matches.as_slice() {
        [device] => device,
        [] => bail!("No device matches \"{which}\"; see `tsundoku sync devices`"),
        _ => bail!("Several devices match \"{which}\"; give more of the fingerprint"),
    };
    if device.fingerprint == vault.membership.device {
        bail!("That is this device; use `tsundoku sync leave` instead");
    }
    setup::remove_device(&vault, device.fingerprint).await?;
    console.success(&format!("Removed {}", device.name));
    console.info(
        "It keeps what it already synced and still knows the vault key, but can no longer reach the relay.",
    );
    Ok(())
}

async fn recovery(console: &Console) -> Result<()> {
    let vault = require_vault().await?;
    console.info("The passphrase protects a copy of the vault key kept on the relay. Use a long one you won't forget, or leave it empty to have one generated.");
    let first = read_secret("New recovery passphrase (empty to generate one): ")?;
    let passphrase = if first.is_empty() {
        let generated = setup::generate_passphrase()?;
        console.info("Your recovery passphrase (write it down; it is not shown again):");
        println!("{}", generated.as_str());
        generated
    } else {
        if let Some(problem) = setup::passphrase_problem(&first) {
            bail!(problem);
        }
        let second = read_secret("Repeat it: ")?;
        if *first != *second {
            bail!("The passphrases don't match");
        }
        first
    };
    console.step("Protecting the vault key (this takes a few seconds)...");
    setup::set_recovery_passphrase(&vault, &passphrase).await?;
    console.success("Recovery passphrase set");
    Ok(())
}

async fn leave(console: &Console, yes: bool) -> Result<()> {
    let store = core_sync::key_store()?;
    if store.membership()?.is_none() {
        console.info("Sync is not set up on this device.");
        return Ok(());
    }
    if !yes {
        let answer =
            read_secret_visible("Stop syncing on this device and forget its sync keys? [y/N] ")?;
        if !answer.trim().eq_ignore_ascii_case("y") {
            return Ok(());
        }
    }
    tokio::task::spawn_blocking(move || store.forget()).await??;
    console.success("Sync keys forgotten. The library on this device is unchanged.");
    console.info(
        "Remove this device from another one with `tsundoku sync remove` to revoke its access.",
    );
    Ok(())
}

fn read_secret_visible(prompt: &str) -> Result<String> {
    use std::io::Write;
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line)
}
