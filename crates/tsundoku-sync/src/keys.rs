//! Where a device keeps its vault membership.
//!
//! The non-secret part (relay address and fingerprint, device name) is `sync.json`
//! in the config directory. The secrets (vault key, device signing keys) go in the
//! OS keyring (Secret Service / KWallet on Linux) when one is available, and
//! otherwise in `sync-secrets.cbor` in the same directory, readable only by the user.
//! Set `TSUNDOKU_KEYRING=0` to always use the file.
//!
//! A platform can supply a [`SecretWrapper`] instead (the Android Keystore): the
//! secrets are then sealed by it and kept in `sync-secrets.wrapped`.

use crate::SyncError;
use crate::crypto::{Fingerprint, Identity, IdentitySecret, VaultKey, cbor, from_cbor};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const MEMBERSHIP_FILE: &str = "sync.json";
const SECRETS_FILE: &str = "sync-secrets.cbor";
const WRAPPED_FILE: &str = "sync-secrets.wrapped";
const KEYRING_SERVICE: &str = "Tsundoku";

/// Where the secrets are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretsLocation {
    /// The OS keyring.
    Keyring,
    /// `sync-secrets.cbor`, mode 0600.
    File,
    /// `sync-secrets.wrapped`, sealed by the platform's [`SecretWrapper`].
    Wrapped,
}

/// Seals secrets with a key the platform guards (such as the Android Keystore),
/// so the file holding them is useless on its own.
pub trait SecretWrapper: Send + Sync {
    /// Seals `secret`.
    fn wrap(&self, secret: Vec<u8>) -> Result<Vec<u8>, String>;
    /// Opens what [`wrap`](Self::wrap) sealed.
    fn unwrap(&self, wrapped: Vec<u8>) -> Result<Vec<u8>, String>;
}

/// The non-secret facts about this device's vault membership.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Membership {
    /// Relay address, `host:port`.
    pub relay: String,
    /// The relay identity this device was paired with.
    pub relay_fingerprint: Fingerprint,
    /// This device's name on the relay.
    pub device_name: String,
    /// This device's identity fingerprint.
    pub device: Fingerprint,
    /// Where the secrets are.
    pub secrets: SecretsLocation,
}

/// Everything needed to sync.
pub struct Vault {
    /// Non-secret facts.
    pub membership: Membership,
    /// The shared vault key.
    pub key: VaultKey,
    /// This device's signing identity.
    pub identity: Identity,
}

#[derive(Serialize, Deserialize)]
struct Secrets {
    #[serde(with = "serde_bytes")]
    vault_key: [u8; 32],
    identity: IdentitySecret,
}

impl Drop for Secrets {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.vault_key);
    }
}

/// Reads and writes a device's membership in a config directory.
#[derive(Clone)]
pub struct KeyStore {
    dir: PathBuf,
    wrapper: Option<std::sync::Arc<dyn SecretWrapper>>,
}

impl std::fmt::Debug for KeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyStore")
            .field("dir", &self.dir)
            .field("wrapper", &self.wrapper.is_some())
            .finish()
    }
}

impl KeyStore {
    /// A key store in `dir` (Tsundoku's config directory).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            wrapper: None,
        }
    }

    /// A key store in `dir` whose secrets are sealed by `wrapper` instead of
    /// going to the OS keyring.
    pub fn with_wrapper(
        dir: impl Into<PathBuf>,
        wrapper: std::sync::Arc<dyn SecretWrapper>,
    ) -> Self {
        Self {
            dir: dir.into(),
            wrapper: Some(wrapper),
        }
    }

    fn wrapped_path(&self) -> PathBuf {
        self.dir.join(WRAPPED_FILE)
    }

    fn membership_path(&self) -> PathBuf {
        self.dir.join(MEMBERSHIP_FILE)
    }

    fn secrets_path(&self) -> PathBuf {
        self.dir.join(SECRETS_FILE)
    }

    /// The membership, without loading secrets. `None` if sync is not set up.
    pub fn membership(&self) -> Result<Option<Membership>, SyncError> {
        match std::fs::read_to_string(self.membership_path()) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| SyncError::KeyStore(format!("{MEMBERSHIP_FILE} is damaged: {e}"))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SyncError::Io(error)),
        }
    }

    /// Loads the vault. `None` if sync is not set up. Blocks (keyring access).
    pub fn load(&self) -> Result<Option<Vault>, SyncError> {
        let Some(membership) = self.membership()? else {
            return Ok(None);
        };
        let bytes = match membership.secrets {
            SecretsLocation::Keyring => Zeroizing::new(
                keyring_entry(&membership.device)?
                    .get_secret()
                    .map_err(|e| {
                        SyncError::KeyStore(format!(
                            "Could not read the sync keys from the keyring: {e}"
                        ))
                    })?,
            ),
            SecretsLocation::File => {
                Zeroizing::new(std::fs::read(self.secrets_path()).map_err(|e| {
                    SyncError::KeyStore(format!(
                        "Could not read {}: {e}",
                        self.secrets_path().display()
                    ))
                })?)
            }
            SecretsLocation::Wrapped => {
                let wrapper = self.wrapper.as_ref().ok_or_else(|| {
                    SyncError::KeyStore(
                        "The sync keys are sealed by a platform key store that is not available here"
                            .to_string(),
                    )
                })?;
                let wrapped = std::fs::read(self.wrapped_path()).map_err(|e| {
                    SyncError::KeyStore(format!(
                        "Could not read {}: {e}",
                        self.wrapped_path().display()
                    ))
                })?;
                Zeroizing::new(wrapper.unwrap(wrapped).map_err(|e| {
                    SyncError::KeyStore(format!("Could not unseal the sync keys: {e}"))
                })?)
            }
        };
        let secrets: Secrets = from_cbor(&bytes)?;
        let key = VaultKey::from_bytes(&secrets.vault_key)?;
        let identity = Identity::from_secret(secrets.identity.clone())?;
        if identity.public().fingerprint() != membership.device {
            return Err(SyncError::KeyStore(
                "The stored sync keys belong to a different device".to_string(),
            ));
        }
        Ok(Some(Vault {
            membership,
            key,
            identity,
        }))
    }

    /// Saves a vault, preferring the keyring. Blocks (keyring access).
    pub fn save(&self, vault: &mut Vault) -> Result<(), SyncError> {
        std::fs::create_dir_all(&self.dir)?;
        let secrets = Secrets {
            vault_key: *vault.key.to_bytes(),
            identity: vault.identity.secret().clone(),
        };
        let bytes = Zeroizing::new(cbor(&secrets)?);

        if let Some(wrapper) = &self.wrapper {
            let wrapped = wrapper
                .wrap(bytes.to_vec())
                .map_err(|e| SyncError::KeyStore(format!("Could not seal the sync keys: {e}")))?;
            write_private(&self.wrapped_path(), &wrapped)?;
            vault.membership.secrets = SecretsLocation::Wrapped;
            let _ = std::fs::remove_file(self.secrets_path());
            return self.save_membership(&vault.membership);
        }

        let in_keyring = keyring_enabled()
            && keyring_entry(&vault.membership.device)
                .and_then(|entry| {
                    entry
                        .set_secret(&bytes)
                        .map_err(|e| SyncError::KeyStore(e.to_string()))
                })
                .is_ok();
        if in_keyring {
            vault.membership.secrets = SecretsLocation::Keyring;
            let _ = std::fs::remove_file(self.secrets_path());
        } else {
            write_private(&self.secrets_path(), &bytes)?;
            vault.membership.secrets = SecretsLocation::File;
        }
        self.save_membership(&vault.membership)
    }

    fn save_membership(&self, membership: &Membership) -> Result<(), SyncError> {
        let json = serde_json::to_string_pretty(membership)
            .map_err(|e| SyncError::KeyStore(e.to_string()))?;
        std::fs::write(self.membership_path(), json)?;
        Ok(())
    }

    /// Forgets this device's membership and secrets. Blocks (keyring access).
    pub fn forget(&self) -> Result<(), SyncError> {
        if let Some(membership) = self.membership()?
            && membership.secrets == SecretsLocation::Keyring
            && let Ok(entry) = keyring_entry(&membership.device)
        {
            let _ = entry.delete_credential();
        }
        for path in [
            self.secrets_path(),
            self.wrapped_path(),
            self.membership_path(),
        ] {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(SyncError::Io(error)),
            }
        }
        Ok(())
    }
}

fn keyring_enabled() -> bool {
    !matches!(
        std::env::var("TSUNDOKU_KEYRING").as_deref(),
        Ok("0" | "off" | "false" | "no")
    )
}

fn keyring_entry(device: &Fingerprint) -> Result<keyring::Entry, SyncError> {
    keyring::Entry::new(KEYRING_SERVICE, &format!("sync-keys-{device}"))
        .map_err(|e| SyncError::KeyStore(format!("The keyring is not available: {e}")))
}

/// Writes a file only its owner can read, replacing it atomically.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), SyncError> {
    let temporary = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for a platform key store: XORs with a fixed byte.
    struct Xor;
    impl SecretWrapper for Xor {
        fn wrap(&self, secret: Vec<u8>) -> Result<Vec<u8>, String> {
            Ok(secret.into_iter().map(|b| b ^ 0x5a).collect())
        }
        fn unwrap(&self, wrapped: Vec<u8>) -> Result<Vec<u8>, String> {
            self.wrap(wrapped)
        }
    }

    #[test]
    fn a_platform_wrapper_seals_the_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::with_wrapper(dir.path(), std::sync::Arc::new(Xor));
        let identity = Identity::generate().unwrap();
        let mut vault = Vault {
            membership: Membership {
                relay: "relay:7443".to_string(),
                relay_fingerprint: Fingerprint([1; 32]),
                device_name: "phone".to_string(),
                device: identity.public().fingerprint(),
                secrets: SecretsLocation::File,
            },
            key: VaultKey::generate().unwrap(),
            identity,
        };
        store.save(&mut vault).unwrap();
        assert_eq!(vault.membership.secrets, SecretsLocation::Wrapped);
        assert!(!dir.path().join(SECRETS_FILE).exists());
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.key.id(), vault.key.id());

        // Without the platform's key store the sealed file can't be opened.
        assert!(KeyStore::new(dir.path()).load().is_err());
        store.forget().unwrap();
        assert!(!dir.path().join(WRAPPED_FILE).exists());
    }

    #[test]
    fn vaults_round_trip_through_the_file_store() {
        // SAFETY: tests in this module are the only ones touching this variable.
        unsafe { std::env::set_var("TSUNDOKU_KEYRING", "0") };
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(dir.path());
        assert!(store.load().unwrap().is_none());

        let identity = Identity::generate().unwrap();
        let mut vault = Vault {
            membership: Membership {
                relay: "relay:7443".to_string(),
                relay_fingerprint: Fingerprint([1; 32]),
                device_name: "laptop".to_string(),
                device: identity.public().fingerprint(),
                secrets: SecretsLocation::Keyring,
            },
            key: VaultKey::generate().unwrap(),
            identity,
        };
        store.save(&mut vault).unwrap();
        assert_eq!(vault.membership.secrets, SecretsLocation::File);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(SECRETS_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.membership, vault.membership);
        assert_eq!(loaded.key.id(), vault.key.id());
        assert_eq!(loaded.identity.public(), vault.identity.public());

        store.forget().unwrap();
        assert!(store.load().unwrap().is_none());
        assert!(!dir.path().join(SECRETS_FILE).exists());
    }
}
