//! Joining a vault, adding devices, recovery and device management.

use crate::Fingerprint;
use crate::SyncError;
use crate::client::{Auth, Connection};
use crate::code::JoinCode;
use crate::crypto::{
    Identity, VaultKey, random_bytes, unwrap_with_passphrase, wrap_with_passphrase,
};
use crate::keys::{Membership, SecretsLocation, Vault};
use crate::protocol::DeviceInfo;
use zeroize::Zeroizing;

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
        let kind = self.kind();
        let key = match kind {
            JoinKind::Paired => self.key.take().ok_or(SyncError::WrongKey)?,
            JoinKind::NewVault => {
                let key = VaultKey::generate()?;
                self.connection.claim_vault(&key).await?;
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
        // Enrolling only made this device pending; show the relay it holds the key.
        if let Err(error) = self.connection.join_vault(&key).await {
            if kind == JoinKind::Paired {
                // Keep the key so finishing can be retried.
                self.key = Some(key);
            }
            return Err(error);
        }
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

/// Fewest guesses (as a power of ten) a recovery passphrase must need, as zxcvbn
/// estimates them. Whoever holds the relay's data, or an unused setup code, can guess
/// the passphrase offline. Each guess costs an Argon2id run over 256 MiB, so 10^14
/// guesses is thousands of GPU-years.
pub const MIN_PASSPHRASE_GUESSES_LOG10: f64 = 14.0;

/// Why `passphrase` is too weak to protect the vault key, or `None` if it will do.
pub fn passphrase_problem(passphrase: &str) -> Option<String> {
    if passphrase.chars().count() < 12 {
        return Some("Use a recovery passphrase of at least 12 characters".to_string());
    }
    let estimate = zxcvbn::zxcvbn(passphrase, &["tsundoku", "recovery", "passphrase"]);
    if estimate.guesses_log10() >= MIN_PASSPHRASE_GUESSES_LOG10 {
        return None;
    }
    let mut problem =
        "That passphrase would be too easy to guess: add more uncommon words, or use a \
         generated one."
            .to_string();
    if let Some(warning) = estimate.feedback().and_then(|feedback| feedback.warning()) {
        problem.push_str(&format!(" ({warning})"));
    }
    Some(problem)
}

/// A random recovery passphrase: six groups of four letters and numbers (120 bits),
/// avoiding look-alike characters, such as `k7mq-xp3d-…`.
pub fn generate_passphrase() -> Result<Zeroizing<String>, SyncError> {
    // 32 symbols, so every byte maps to one evenly. No 0, 1, l or o.
    const ALPHABET: &[u8; 32] = b"23456789abcdefghijkmnpqrstuvwxyz";
    let mut bytes = Zeroizing::new([0u8; 24]);
    random_bytes(bytes.as_mut())?;
    let mut passphrase = Zeroizing::new(String::with_capacity(29));
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            passphrase.push('-');
        }
        passphrase.push(ALPHABET[usize::from(*byte) % ALPHABET.len()] as char);
    }
    Ok(passphrase)
}

/// Stores the vault key on the relay, wrapped with a passphrase, so the vault can be
/// recovered if every device is lost. Refuses passphrases that [`passphrase_problem`]
/// finds too weak.
pub async fn set_recovery_passphrase(vault: &Vault, passphrase: &str) -> Result<(), SyncError> {
    if let Some(problem) = passphrase_problem(passphrase) {
        return Err(SyncError::Refused(problem));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weak_recovery_passphrases_are_refused() {
        for weak in [
            "short",
            "password1234",
            "ilovemydogbuster2020",
            "a long recovery passphrase",
            "aaaaaaaaaaaaaaaaaaaa",
            "tsundoku recovery 2026",
        ] {
            assert!(
                passphrase_problem(weak).is_some(),
                "{weak} should be refused"
            );
        }
        for strong in [
            "vellum otter quarry nimbus fjord saffron",
            "Kq7!mZ2#xP9$wL4&",
        ] {
            assert_eq!(passphrase_problem(strong), None, "{strong} should do");
        }
    }

    #[test]
    fn generated_passphrases_are_strong_and_different() {
        let first = generate_passphrase().unwrap();
        let second = generate_passphrase().unwrap();
        assert_ne!(*first, *second);
        assert_eq!(first.len(), 29);
        assert_eq!(first.matches('-').count(), 5);
        assert_eq!(passphrase_problem(&first), None);
    }
}
