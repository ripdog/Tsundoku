//! Joining a vault, adding devices, recovery and device management.

use crate::Fingerprint;
use crate::SyncError;
use crate::client::{Auth, Connection};
use crate::code::JoinCode;
use crate::crypto::{Identity, VaultKey, unwrap_with_passphrase, wrap_with_passphrase};
use crate::keys::{Membership, SecretsLocation, Vault};
use crate::protocol::DeviceInfo;

/// A device part-way through joining: enrolled on the relay, but not yet holding
/// the vault key if it came from a setup code for an existing vault.
pub struct Joining {
    connection: Connection,
    identity: Identity,
    relay: String,
    relay_fingerprint: Fingerprint,
    device_name: String,
    key: Option<VaultKey>,
}

/// How joining can finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinKind {
    /// A pairing code: the vault key came with it.
    Paired,
    /// A setup code for an empty relay: this device creates the vault.
    NewVault,
    /// A setup code for a relay that already holds a vault: the recovery
    /// passphrase is needed.
    NeedsRecovery,
}

impl Joining {
    /// Enrols this device with the relay named in `code`. The code's ticket is used up.
    pub async fn start(code: &JoinCode, device_name: &str) -> Result<Self, SyncError> {
        let identity = Identity::generate()?;
        let connection = Connection::connect(
            &code.relay,
            &code.relay_fingerprint,
            Auth::Enrol {
                identity: &identity,
                name: device_name,
                ticket: code.ticket,
            },
        )
        .await?;
        let key = code
            .vault_key
            .map(|bytes| VaultKey::from_bytes(&bytes))
            .transpose()?;
        if let (Some(key), Some(served)) = (&key, connection.welcome().vault)
            && key.id() != served
        {
            return Err(SyncError::WrongKey);
        }
        Ok(Self {
            connection,
            identity,
            relay: code.relay.clone(),
            relay_fingerprint: code.relay_fingerprint,
            device_name: device_name.to_string(),
            key,
        })
    }

    /// What finishing needs.
    pub fn kind(&self) -> JoinKind {
        match (&self.key, self.connection.welcome().vault) {
            (Some(_), _) => JoinKind::Paired,
            (None, None) => JoinKind::NewVault,
            (None, Some(_)) => JoinKind::NeedsRecovery,
        }
    }

    /// Finishes joining. `passphrase` is needed for [`JoinKind::NeedsRecovery`]; a
    /// wrong one fails with [`SyncError::WrongPassphrase`] and can be retried.
    ///
    /// Returns the vault, not yet saved: save it with [`crate::keys::KeyStore::save`].
    pub async fn finish(&mut self, passphrase: Option<&str>) -> Result<Vault, SyncError> {
        let key = match self.kind() {
            JoinKind::Paired => self.key.take().ok_or(SyncError::WrongKey)?,
            JoinKind::NewVault => {
                let key = VaultKey::generate()?;
                self.connection.claim_vault(key.id()).await?;
                key
            }
            JoinKind::NeedsRecovery => {
                let Some(blob) = self.connection.recovery().await? else {
                    return Err(SyncError::Refused(
                        "This relay already holds a vault with no recovery passphrase. Add this \
                         device from one already in sync instead."
                            .to_string(),
                    ));
                };
                let passphrase = passphrase.ok_or(SyncError::WrongPassphrase)?;
                let blob_for_task = blob.clone();
                let passphrase = passphrase.to_string();
                // Argon2id takes a moment; keep it off the async threads.
                let key = tokio::task::spawn_blocking(move || {
                    unwrap_with_passphrase(&blob_for_task, &passphrase)
                })
                .await
                .map_err(|e| SyncError::KeyStore(e.to_string()))??;
                if Some(key.id()) != self.connection.welcome().vault {
                    return Err(SyncError::WrongKey);
                }
                key
            }
        };
        let identity = Identity::from_secret(self.identity.secret().clone())?;
        Ok(Vault {
            membership: Membership {
                relay: self.relay.clone(),
                relay_fingerprint: self.relay_fingerprint,
                device_name: self.device_name.clone(),
                device: identity.public().fingerprint(),
                secrets: SecretsLocation::Keyring,
            },
            key,
            identity,
        })
    }
}

async fn connect(vault: &Vault) -> Result<Connection, SyncError> {
    Connection::connect(
        &vault.membership.relay,
        &vault.membership.relay_fingerprint,
        Auth::Device(&vault.identity),
    )
    .await
}

/// A pairing code for adding another device, and when its ticket expires (Unix ms).
/// The code carries the vault key: show it only to the device being added.
pub async fn pairing_code(vault: &Vault) -> Result<(JoinCode, u64), SyncError> {
    let connection = connect(vault).await?;
    let (ticket, expires_ms) = connection.create_invite().await?;
    let code = JoinCode {
        relay: vault.membership.relay.clone(),
        relay_fingerprint: vault.membership.relay_fingerprint,
        ticket,
        vault_key: Some(*vault.key.to_bytes()),
    };
    Ok((code, expires_ms))
}

/// Stores the vault key on the relay, wrapped with a passphrase, so the vault can be
/// recovered if every device is lost.
pub async fn set_recovery_passphrase(vault: &Vault, passphrase: &str) -> Result<(), SyncError> {
    if passphrase.chars().count() < 12 {
        return Err(SyncError::Refused(
            "Use a recovery passphrase of at least 12 characters".to_string(),
        ));
    }
    let bytes = vault.key.to_bytes();
    let passphrase = passphrase.to_string();
    let blob = tokio::task::spawn_blocking(move || {
        let key = VaultKey::from_bytes(&bytes)?;
        wrap_with_passphrase(&key, &passphrase)
    })
    .await
    .map_err(|e| SyncError::KeyStore(e.to_string()))??;
    connect(vault).await?.set_recovery(blob).await
}

/// The devices in the vault.
pub async fn devices(vault: &Vault) -> Result<Vec<DeviceInfo>, SyncError> {
    connect(vault).await?.devices().await
}

/// Removes a device from the vault. It keeps what it already has and knows the
/// vault key, but can no longer reach the relay.
pub async fn remove_device(vault: &Vault, device: Fingerprint) -> Result<(), SyncError> {
    connect(vault).await?.remove_device(device).await
}

/// A default name for this device: its host name.
pub fn default_device_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Tsundoku device".to_string())
}
