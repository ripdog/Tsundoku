//! End-to-end encrypted, post-quantum sync for the Tsundoku library.
//!
//! Devices exchange the library's op log and blobs through a relay that only ever
//! holds ciphertext. See `docs/ROADMAP.md` (Cryptography, Relay server) for the design.

#![warn(missing_docs)]

pub mod client;
pub mod code;
pub mod crypto;
pub mod engine;
pub mod keys;
pub mod protocol;
pub mod setup;
pub mod transport;

pub use code::JoinCode;
pub use crypto::{
    BlobId, Fingerprint, Identity, MembershipProof, PublicIdentity, RelayAuthKey, VaultKey,
};
pub use engine::{SettingsBridge, SyncEvent, SyncReport, SyncState, SyncStatus, Syncer, sync_once};
pub use keys::{KeyStore, Vault};
pub use setup::{JoinKind, Joining};

/// Errors from sync.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SyncError {
    /// A cryptographic operation failed.
    #[error("Cryptography error: {0}")]
    Crypto(&'static str),
    /// Data uses an algorithm suite this build does not know.
    #[error("Unsupported algorithm suite {0}; update Tsundoku")]
    UnsupportedSuite(u8),
    /// Data was sealed with a different vault key.
    #[error("Data is encrypted with a different vault key")]
    WrongKey,
    /// A signature did not verify.
    #[error("A signature did not verify")]
    BadSignature,
    /// The recovery passphrase is wrong.
    #[error("The recovery passphrase is wrong")]
    WrongPassphrase,
    /// Data could not be encoded or decoded.
    #[error("Encoding error: {0}")]
    Encoding(String),
    /// A pairing or setup code is malformed.
    #[error("That code is not valid: {0}")]
    BadCode(&'static str),
    /// TLS failed.
    #[error("TLS error: {0}")]
    Tls(String),
    /// Network or file I/O failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The relay broke the protocol or closed the connection.
    #[error("Relay protocol error: {0}")]
    Protocol(String),
    /// The relay refused a request.
    #[error("The relay refused: {0}")]
    Refused(String),
    /// The relay is not the one this device was paired with.
    #[error("The relay's identity does not match the one this device was paired with")]
    WrongRelay,
    /// The library failed.
    #[error("Library error: {0}")]
    Library(#[from] tsundoku_store::StoreError),
    /// The relay holds changes this build cannot read.
    #[error("Another device wrote changes this version of Tsundoku cannot read; update Tsundoku")]
    NewerData,
    /// The key store failed.
    #[error("Key store error: {0}")]
    KeyStore(String),
}
