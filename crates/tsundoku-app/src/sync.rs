//! Sync in the apps: the background syncer, and setting it up.

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use std::sync::{Arc, Mutex, PoisonError};
use tsundoku_core::sync::ConfigSettings;
use tsundoku_store::SharedLibrary;
use tsundoku_sync::KeyStore;
use tsundoku_sync::engine::SyncListener;
use tsundoku_sync::keys::SecretsLocation;
use tsundoku_sync::{
    Fingerprint, JoinCode, JoinKind, Joining, SettingsBridge, SyncState, Syncer, Vault, setup,
};
use zeroize::Zeroizing;

/// Sync state shared by the app.
pub struct AppSync {
    library: SharedLibrary,
    keys: KeyStore,
    listener: SyncListener,
    inner: Mutex<Inner>,
    joining: tokio::sync::Mutex<Option<Joining>>,
}

#[derive(Default)]
struct Inner {
    vault: Option<Arc<Vault>>,
    syncer: Option<Syncer>,
    load_error: Option<String>,
}

/// What the sync page shows.
#[derive(Debug, Serialize)]
pub struct StatusView {
    configured: bool,
    relay: Option<String>,
    relay_fingerprint: Option<String>,
    device_name: Option<String>,
    device: Option<String>,
    /// `keyring`, `file` or `wrapped` (a platform key store).
    keys: Option<&'static str>,
    /// `connecting`, `syncing`, `idle`, `offline` or `off`.
    state: &'static str,
    last_sync_ms: Option<u64>,
    error: Option<String>,
}

/// Where joining stands.
#[derive(Debug, Serialize)]
pub struct JoinView {
    /// `paired`, `new_vault` or `needs_recovery`.
    kind: &'static str,
    /// Whether the device is now syncing.
    done: bool,
}

/// A code for adding a device.
#[derive(Debug, Serialize)]
pub struct PairingView {
    code: String,
    /// The code as a QR code (SVG), for a phone to scan.
    qr_svg: String,
    expires_ms: u64,
}

/// `text` as a QR code: black on white whatever the theme, with the quiet zone scanners need.
pub fn qr_svg(text: &str) -> Result<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M)
        .map_err(|error| anyhow!("Could not make a QR code: {error}"))?;
    Ok(code
        .render()
        .min_dimensions(320, 320)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

/// A device in the vault.
#[derive(Debug, Serialize)]
pub struct DeviceView {
    fingerprint: String,
    short: String,
    name: String,
    last_seen_ms: u64,
    this_device: bool,
}

fn kind_name(kind: JoinKind) -> &'static str {
    match kind {
        JoinKind::Paired => "paired",
        JoinKind::NewVault => "new_vault",
        JoinKind::NeedsRecovery => "needs_recovery",
    }
}

fn settings_bridge() -> Option<Arc<dyn SettingsBridge>> {
    ConfigSettings::new()
        .ok()
        .map(|settings| Arc::new(settings) as Arc<dyn SettingsBridge>)
}

impl AppSync {
    /// Loads this device's vault from `keys` (blocking: the keyring may ask to be
    /// unlocked) and, if sync is set up, starts syncing. Call inside a tokio runtime.
    pub fn start(library: SharedLibrary, keys: KeyStore, listener: SyncListener) -> Self {
        let sync = Self {
            library,
            keys,
            listener,
            inner: Mutex::default(),
            joining: tokio::sync::Mutex::new(None),
        };
        match sync.keys.load() {
            Ok(Some(vault)) => sync.run(vault),
            Ok(None) => {}
            Err(error) => sync.lock().load_error = Some(error.to_string()),
        }
        sync
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self, vault: Vault) {
        let vault = Arc::new(vault);
        let syncer = Syncer::start(
            Arc::clone(&vault),
            self.library.clone(),
            settings_bridge(),
            Arc::clone(&self.listener),
        );
        let mut inner = self.lock();
        inner.vault = Some(vault);
        inner.syncer = Some(syncer);
        inner.load_error = None;
    }

    fn vault(&self) -> Result<Arc<Vault>> {
        self.lock()
            .vault
            .clone()
            .ok_or_else(|| anyhow!("Sync is not set up on this device"))
    }

    /// The current status.
    pub fn status(&self) -> StatusView {
        let inner = self.lock();
        let membership = inner.vault.as_ref().map(|vault| &vault.membership);
        let status = inner.syncer.as_ref().map(Syncer::status);
        StatusView {
            configured: membership.is_some(),
            relay: membership.map(|m| m.relay.clone()),
            relay_fingerprint: membership.map(|m| m.relay_fingerprint.to_string()),
            device_name: membership.map(|m| m.device_name.clone()),
            device: membership.map(|m| m.device.short()),
            keys: membership.map(|m| match m.secrets {
                SecretsLocation::Keyring => "keyring",
                SecretsLocation::File => "file",
                SecretsLocation::Wrapped => "wrapped",
            }),
            state: match status.as_ref().map(|status| &status.state) {
                None => "off",
                Some(SyncState::Connecting) => "connecting",
                Some(SyncState::Syncing) => "syncing",
                Some(SyncState::Idle) => "idle",
                Some(SyncState::Offline) => "offline",
            },
            last_sync_ms: status.as_ref().and_then(|status| status.last_sync_ms),
            error: status
                .and_then(|status| status.error)
                .or_else(|| inner.load_error.clone()),
        }
    }

    /// Syncs soon (after a settings change, or on request).
    pub fn sync_now(&self) {
        if let Some(syncer) = &self.lock().syncer {
            syncer.sync_now();
        }
    }

    /// Starts joining with a setup or pairing code.
    pub async fn join(&self, code: Zeroizing<String>, name: String) -> Result<JoinView> {
        if self.lock().vault.is_some() {
            bail!("Sync is already set up on this device. Leave the vault first to join another.");
        }
        let code = JoinCode::decode(&code)?;
        let name = Some(name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(setup::default_device_name);
        let joining = Joining::start(&code, &name).await?;
        let kind = joining.kind();
        *self.joining.lock().await = Some(joining);
        if kind == JoinKind::NeedsRecovery {
            return Ok(JoinView {
                kind: kind_name(kind),
                done: false,
            });
        }
        self.finish_join(None).await
    }

    /// Finishes joining; `passphrase` is needed when the vault must be recovered.
    pub async fn finish_join(&self, passphrase: Option<Zeroizing<String>>) -> Result<JoinView> {
        let mut slot = self.joining.lock().await;
        let joining = slot
            .as_mut()
            .ok_or_else(|| anyhow!("Start again with a setup or pairing code"))?;
        let kind = joining.kind();
        let mut vault = joining
            .finish(passphrase.as_deref().map(String::as_str))
            .await?;
        *slot = None;
        drop(slot);

        let store = self.keys.clone();
        let vault =
            tokio::task::spawn_blocking(move || store.save(&mut vault).map(|()| vault)).await??;
        self.run(vault);
        Ok(JoinView {
            kind: kind_name(kind),
            done: true,
        })
    }

    /// A one-time pairing code for adding a device.
    pub async fn pairing_code(&self) -> Result<PairingView> {
        let vault = self.vault()?;
        let (code, expires_ms) = setup::pairing_code(&vault).await?;
        let code = code.encode()?.to_string();
        Ok(PairingView {
            qr_svg: qr_svg(&code)?,
            code,
            expires_ms,
        })
    }

    /// The vault's devices.
    pub async fn devices(&self) -> Result<Vec<DeviceView>> {
        let vault = self.vault()?;
        let this = vault.membership.device;
        Ok(setup::devices(&vault)
            .await?
            .into_iter()
            .map(|device| DeviceView {
                fingerprint: device.fingerprint.to_string(),
                short: device.fingerprint.short(),
                name: device.name,
                last_seen_ms: device.last_seen_ms,
                this_device: device.fingerprint == this,
            })
            .collect())
    }

    /// Removes another device from the vault.
    pub async fn remove(&self, fingerprint: &str) -> Result<()> {
        let vault = self.vault()?;
        let device =
            Fingerprint::parse(fingerprint).ok_or_else(|| anyhow!("Not a device fingerprint"))?;
        if device == vault.membership.device {
            bail!("That is this device; use Leave instead");
        }
        setup::remove_device(&vault, device).await?;
        Ok(())
    }

    /// A random recovery passphrase to offer (strong enough to be accepted).
    pub fn generate_passphrase(&self) -> Result<String> {
        Ok(setup::generate_passphrase()?.as_str().to_string())
    }

    /// Sets the recovery passphrase.
    pub async fn set_recovery(&self, passphrase: Zeroizing<String>) -> Result<()> {
        let vault = self.vault()?;
        setup::set_recovery_passphrase(&vault, &passphrase).await?;
        Ok(())
    }

    /// Stops syncing and forgets this device's sync keys. Blocks (keyring access).
    pub fn leave(&self) -> Result<()> {
        self.keys.forget()?;
        let mut inner = self.lock();
        inner.syncer = None;
        inner.vault = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_fit_in_a_qr_code() {
        // Pairing codes run to about 200 characters.
        let code = format!("tsundoku1-{}", "a".repeat(400));
        let svg = qr_svg(&code).unwrap();
        assert!(svg.contains("<svg"), "{svg}");
        assert!(svg.contains("#000000") && svg.contains("#ffffff"));
    }

    #[test]
    fn text_too_long_for_a_qr_code_is_an_error() {
        assert!(qr_svg(&"x".repeat(5000)).is_err());
    }
}
