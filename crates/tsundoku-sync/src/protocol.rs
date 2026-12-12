//! Messages between devices and the relay.
//!
//! One TLS 1.3 connection carries a handshake and then requests. Every frame is a
//! length-prefixed CBOR message.
//!
//! Handshake, after TLS (both sides derive `binding` from the TLS exporter):
//! 1. device → relay: [`ClientHello`]
//! 2. relay → device: [`ServerHello`], the relay signing `binding`
//! 3. device → relay: [`ClientAuth`], the device signing `binding` (and, to enrol, a ticket)
//! 4. relay → device: [`AuthReply`]
//!
//! Signing the exporter value ties each signature to this TLS session, so a
//! man in the middle with a forged certificate cannot relay the handshake.
//! Afterwards the device sends [`Request`]s and the relay answers with
//! [`ServerMessage::Response`], or sends [`ServerMessage::Notify`] when new ops arrive.
//!
//! Enrolling (with a ticket) is not membership. A newly enrolled device is *pending*
//! until it proves it holds the vault key ([`RequestBody::ProveVault`], an HMAC under
//! the relay auth key over `binding`) or creates the vault ([`RequestBody::ClaimVault`]).
//! A pending device may only do those two things or fetch the recovery data, and it
//! stops being able to connect after [`PENDING_LIFETIME_MS`].

use crate::crypto::{BlobId, Fingerprint, KeyId, MembershipProof, PublicIdentity, Signature};
use serde::{Deserialize, Serialize};

/// Protocol version spoken by this build.
pub const PROTOCOL_VERSION: u32 = 2;
/// TLS exporter label for the session binding.
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-tsundoku-relay-session-v1";
/// Largest frame either side accepts once the handshake is done.
pub const MAX_FRAME: usize = 32 * 1024 * 1024;
/// Largest frame either side accepts during the handshake, before the peer is
/// authenticated. Handshake messages are under 10 KiB.
pub const MAX_HANDSHAKE_FRAME: usize = 16 * 1024;
/// How long an enrolled device may stay pending (enrolled, but not yet shown to hold
/// the vault key) before the relay stops letting it connect.
pub const PENDING_LIFETIME_MS: u64 = 60 * 60 * 1000;
/// Most ops in one push or pull.
pub const MAX_OPS: usize = 1000;
/// Most bytes of blobs the relay returns at once.
pub const BLOB_BUDGET: usize = 8 * 1024 * 1024;

/// Signature purposes.
pub mod purpose {
    /// The relay proving its identity for a session.
    pub const RELAY_SESSION: &str = "relay session";
    /// A device proving its identity for a session.
    pub const DEVICE_SESSION: &str = "device session";
    /// A device enrolling with a ticket.
    pub const DEVICE_ENROL: &str = "device enrol";
}

/// First message from a device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientHello {
    /// Protocol version.
    pub version: u32,
}

/// The relay's answer to [`ClientHello`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerHello {
    /// Protocol version.
    pub version: u32,
    /// The relay's identity.
    pub relay: PublicIdentity,
    /// Signature over the session binding, purpose [`purpose::RELAY_SESSION`].
    pub signature: Signature,
}

/// A device authenticating.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientAuth {
    /// An enrolled device.
    Device {
        /// Its identity.
        identity: PublicIdentity,
        /// Signature over the session binding, purpose [`purpose::DEVICE_SESSION`].
        signature: Signature,
    },
    /// A new device presenting a one-time ticket.
    Enrol {
        /// Its identity.
        identity: PublicIdentity,
        /// A name people recognise, such as the host name.
        name: String,
        /// The ticket.
        #[serde(with = "serde_bytes")]
        ticket: [u8; 16],
        /// Signature over [`enrol_message`], purpose [`purpose::DEVICE_ENROL`].
        signature: Signature,
    },
}

/// What an enrolling device signs.
pub fn enrol_message(binding: &[u8], ticket: &[u8; 16], name: &str) -> Vec<u8> {
    let mut message = binding.to_vec();
    message.extend_from_slice(ticket);
    message.extend_from_slice(name.as_bytes());
    message
}

/// The relay's answer to [`ClientAuth`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthReply {
    /// Authenticated.
    Welcome(Welcome),
    /// Refused, with a reason for people.
    Refused(String),
}

/// Session facts given on authentication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Welcome {
    /// The device's fingerprint.
    pub device: Fingerprint,
    /// The vault key in use, once a device has claimed the relay.
    pub vault: Option<KeyId>,
    /// Newest op position on the relay.
    pub head: u64,
    /// Whether this device is a vault member: it has proven it holds the vault key,
    /// or created the vault. A pending device should send [`RequestBody::ProveVault`].
    pub member: bool,
    /// The relay serves a vault but holds no relay auth key to check proofs with (it
    /// was claimed by an older version): a member should supply it with
    /// [`RequestBody::ClaimVault`].
    pub needs_auth_key: bool,
}

/// A request from a device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// Echoed in the response.
    pub id: u64,
    /// What is asked.
    pub body: RequestBody,
}

/// Request kinds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum RequestBody {
    /// Records which vault key this relay serves, and the relay auth key that
    /// membership proofs are checked with. Only the first claim succeeds; it makes
    /// the claiming device a member. A member may claim again with the same key id
    /// to supply a missing relay auth key.
    ClaimVault {
        /// The key's id.
        key_id: KeyId,
        /// The vault's relay auth key ([`crate::VaultKey::relay_auth_key`]).
        #[serde(with = "serde_bytes")]
        auth_key: [u8; 32],
    },
    /// Proves this device holds the vault key, making it a member.
    ProveVault {
        /// [`crate::VaultKey::membership_proof`] for this session and device.
        proof: MembershipProof,
    },
    /// Stores ops. Ones already stored are ignored.
    PushOps {
        /// Sealed ops.
        ops: Vec<SealedOp>,
    },
    /// Ops after a relay position, oldest first.
    PullOps {
        /// Position already seen.
        after: u64,
        /// Most to return (capped at [`MAX_OPS`]).
        limit: u32,
    },
    /// Which of these blobs the relay lacks.
    MissingBlobs {
        /// Blob ids.
        ids: Vec<BlobId>,
    },
    /// Stores blobs.
    PutBlobs {
        /// Sealed blobs.
        blobs: Vec<SealedBlob>,
    },
    /// Fetches blobs, up to [`BLOB_BUDGET`] bytes; ask again for the rest.
    GetBlobs {
        /// Blob ids.
        ids: Vec<BlobId>,
    },
    /// A one-time ticket for enrolling another device.
    CreateInvite,
    /// Enrolled devices.
    Devices,
    /// Stops a device from connecting.
    RemoveDevice {
        /// The device.
        device: Fingerprint,
    },
    /// Stores the passphrase-wrapped vault key (replacing any earlier one).
    SetRecovery {
        /// The wrapped key.
        #[serde(with = "serde_bytes")]
        blob: Vec<u8>,
    },
    /// Fetches the passphrase-wrapped vault key.
    GetRecovery,
}

/// An op, sealed with the vault key. `device` and `seq` are visible to the relay
/// (and bound into the seal) so it can order and de-duplicate ops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SealedOp {
    /// Library device id.
    pub device: String,
    /// Per-device sequence number.
    pub seq: u64,
    /// The envelope.
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// A blob, sealed with the vault key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SealedBlob {
    /// Its id.
    pub id: BlobId,
    /// The envelope.
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// A message from the relay after authentication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerMessage {
    /// Answers the request with the same id.
    Response {
        /// Request id.
        id: u64,
        /// The answer, or an error for people.
        result: Result<ResponseBody, String>,
    },
    /// New ops are on the relay.
    Notify {
        /// Newest position.
        head: u64,
    },
}

/// Response kinds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ResponseBody {
    /// Done, nothing to report.
    Done,
    /// Ops stored.
    Pushed {
        /// Newest position.
        head: u64,
    },
    /// Ops, with their positions.
    Ops {
        /// `(position, op)`, oldest first.
        ops: Vec<(u64, SealedOp)>,
        /// Newest position.
        head: u64,
    },
    /// Blobs the relay lacks.
    Missing {
        /// Blob ids.
        ids: Vec<BlobId>,
    },
    /// Blobs found (possibly fewer than asked for).
    Blobs {
        /// Sealed blobs.
        blobs: Vec<SealedBlob>,
    },
    /// A ticket for [`RequestBody::CreateInvite`].
    Invite {
        /// The ticket.
        #[serde(with = "serde_bytes")]
        ticket: [u8; 16],
        /// When it stops working (Unix ms).
        expires_ms: u64,
    },
    /// Enrolled devices.
    Devices {
        /// The devices.
        devices: Vec<DeviceInfo>,
    },
    /// The wrapped vault key, if one was stored.
    Recovery {
        /// The blob.
        #[serde(default, with = "serde_bytes")]
        blob: Option<Vec<u8>>,
    },
}

/// An enrolled device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Fingerprint.
    pub fingerprint: Fingerprint,
    /// Name given at enrolment.
    pub name: String,
    /// When it enrolled (Unix ms).
    pub enrolled_ms: u64,
    /// When it last connected (Unix ms).
    pub last_seen_ms: u64,
}
