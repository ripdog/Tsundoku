//! An authenticated connection to the relay.

use crate::SyncError;
use crate::crypto::{BlobId, Fingerprint, Identity, VaultKey, cbor};
use crate::protocol::{
    AuthReply, ClientAuth, ClientHello, DeviceInfo, PROTOCOL_VERSION, Request, RequestBody,
    ResponseBody, SealedBlob, SealedOp, ServerHello, ServerMessage, Welcome, enrol_message,
    purpose,
};
use crate::transport::{self, Frames};
use futures::stream::SplitSink;
use futures::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{oneshot, watch};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// How a device proves who it is.
pub enum Auth<'a> {
    /// As an enrolled device.
    Device(&'a Identity),
    /// As a new device with a one-time ticket.
    Enrol {
        /// The device's new identity.
        identity: &'a Identity,
        /// A name people recognise.
        name: &'a str,
        /// The ticket from a setup or pairing code.
        ticket: [u8; 16],
    },
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<ResponseBody, String>>>>>;
type Writer = SplitSink<Frames<TlsStream<TcpStream>>, bytes::Bytes>;

/// A live, authenticated session with the relay.
pub struct Connection {
    writer: tokio::sync::Mutex<Writer>,
    pending: Pending,
    next_id: AtomicU64,
    head: watch::Receiver<u64>,
    welcome: Welcome,
    binding: [u8; 32],
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Connection {
    /// Connects to `relay` (`host:port`), checks it is the relay with fingerprint
    /// `expected`, and authenticates.
    pub async fn connect(
        relay: &str,
        expected: &Fingerprint,
        auth: Auth<'_>,
    ) -> Result<Self, SyncError> {
        let host = relay
            .rsplit_once(':')
            .map(|(host, _)| host.trim_start_matches('[').trim_end_matches(']'))
            .ok_or_else(|| SyncError::Protocol(format!("Relay address {relay} needs a port")))?;
        let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|_| SyncError::Protocol(format!("Bad relay host {host}")))?;

        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(relay))
            .await
            .map_err(|_| SyncError::Protocol(format!("Timed out connecting to {relay}")))??;
        let _ = tcp.set_nodelay(true);

        let handshake = async {
            let tls = TlsConnector::from(transport::client_config()?)
                .connect(server_name, tcp)
                .await?;
            let binding = transport::binding(tls.get_ref().1)?;
            let mut frames = transport::frames(tls);
            transport::send(
                &mut frames,
                &ClientHello {
                    version: PROTOCOL_VERSION,
                },
            )
            .await?;

            let hello: ServerHello = transport::receive(&mut frames).await?.ok_or_else(|| {
                SyncError::Protocol("The relay closed the connection".to_string())
            })?;
            if hello.relay.fingerprint() != *expected {
                return Err(SyncError::WrongRelay);
            }
            hello
                .relay
                .verify(purpose::RELAY_SESSION, &binding, &hello.signature)?;
            if hello.version != PROTOCOL_VERSION {
                return Err(SyncError::Protocol(format!(
                    "The relay speaks protocol {} and this device {PROTOCOL_VERSION}; update the older one",
                    hello.version
                )));
            }

            let auth = match auth {
                Auth::Device(identity) => ClientAuth::Device {
                    identity: identity.public(),
                    signature: identity.sign(purpose::DEVICE_SESSION, &binding)?,
                },
                Auth::Enrol {
                    identity,
                    name,
                    ticket,
                } => ClientAuth::Enrol {
                    identity: identity.public(),
                    name: name.to_string(),
                    ticket,
                    signature: identity.sign(
                        purpose::DEVICE_ENROL,
                        &enrol_message(&binding, &ticket, name),
                    )?,
                },
            };
            transport::send(&mut frames, &auth).await?;
            match transport::receive::<_, AuthReply>(&mut frames).await? {
                Some(AuthReply::Welcome(welcome)) => {
                    transport::authenticated(&mut frames);
                    Ok((frames, welcome, binding))
                }
                Some(AuthReply::Refused(reason)) => Err(SyncError::Refused(reason)),
                None => Err(SyncError::Protocol(
                    "The relay closed the connection".to_string(),
                )),
            }
        };
        let (frames, welcome, binding) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake)
            .await
            .map_err(|_| SyncError::Protocol("The relay did not answer in time".to_string()))??;

        let (writer, mut reader) = frames.split();
        let pending: Pending = Arc::default();
        let (head_sender, head) = watch::channel(welcome.head);
        let reader_pending = Arc::clone(&pending);
        let reader = tokio::spawn(async move {
            while let Some(Ok(frame)) = reader.next().await {
                match transport::decode::<ServerMessage>(&frame) {
                    Ok(ServerMessage::Response { id, result }) => {
                        let waiter = reader_pending
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&id);
                        if let Some(waiter) = waiter {
                            let _ = waiter.send(result);
                        }
                    }
                    Ok(ServerMessage::Notify { head }) => {
                        head_sender.send_if_modified(|current| {
                            let newer = head > *current;
                            *current = (*current).max(head);
                            newer
                        });
                    }
                    Err(_) => break,
                }
            }
            // Dropping the waiters fails their requests; dropping the sender tells
            // watchers the connection is gone.
            reader_pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        });

        Ok(Self {
            writer: tokio::sync::Mutex::new(writer),
            pending,
            next_id: AtomicU64::new(1),
            head,
            welcome,
            binding,
            reader,
        })
    }

    /// What the relay said on authentication.
    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// The relay's newest op position as last heard. `changed()` fails once the
    /// connection is gone.
    pub fn heads(&self) -> watch::Receiver<u64> {
        self.head.clone()
    }

    /// Whether the connection has closed.
    pub fn is_closed(&self) -> bool {
        self.reader.is_finished()
    }

    async fn request(&self, body: RequestBody) -> Result<ResponseBody, SyncError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, sender);
        let frame = cbor(&Request { id, body })?;
        let sent = self
            .writer
            .lock()
            .await
            .send(bytes::Bytes::from(frame))
            .await;
        if let Err(error) = sent {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err(SyncError::Io(error));
        }
        match tokio::time::timeout(REQUEST_TIMEOUT, receiver).await {
            Ok(Ok(Ok(body))) => Ok(body),
            Ok(Ok(Err(reason))) => Err(SyncError::Refused(reason)),
            Ok(Err(_)) => Err(SyncError::Protocol(
                "The connection to the relay closed".to_string(),
            )),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                Err(SyncError::Protocol(
                    "The relay did not answer in time".to_string(),
                ))
            }
        }
    }

    /// Records the vault key this relay serves (and its relay auth key), making this
    /// device a member. Also supplies the relay auth key to a relay that lacks it.
    pub async fn claim_vault(&mut self, key: &VaultKey) -> Result<(), SyncError> {
        let body = RequestBody::ClaimVault {
            key_id: key.id(),
            auth_key: *key.relay_auth_key().as_bytes(),
        };
        match self.request(body).await? {
            ResponseBody::Done => {
                self.welcome.vault = Some(key.id());
                self.welcome.member = true;
                self.welcome.needs_auth_key = false;
                Ok(())
            }
            other => Err(unexpected(other)),
        }
    }

    /// Proves to the relay that this device holds `key`, making it a member.
    pub async fn prove_vault(&mut self, key: &VaultKey) -> Result<(), SyncError> {
        let proof = key.membership_proof(&self.binding, &self.welcome.device);
        match self.request(RequestBody::ProveVault { proof }).await? {
            ResponseBody::Done => {
                self.welcome.member = true;
                Ok(())
            }
            other => Err(unexpected(other)),
        }
    }

    /// Makes sure this device is a member of the vault `key` belongs to: claims an
    /// unclaimed relay, proves membership if pending, and supplies a missing relay
    /// auth key. Fails if the relay serves another vault.
    pub async fn join_vault(&mut self, key: &VaultKey) -> Result<(), SyncError> {
        match self.welcome.vault {
            Some(id) if id != key.id() => Err(SyncError::Refused(
                "The relay serves a different vault than this device's".to_string(),
            )),
            None => self.claim_vault(key).await,
            Some(_) => {
                if !self.welcome.member {
                    self.prove_vault(key).await?;
                }
                if self.welcome.needs_auth_key {
                    self.claim_vault(key).await?;
                }
                Ok(())
            }
        }
    }

    /// Stores sealed ops; returns the new head.
    pub async fn push_ops(&self, ops: Vec<SealedOp>) -> Result<u64, SyncError> {
        match self.request(RequestBody::PushOps { ops }).await? {
            ResponseBody::Pushed { head } => Ok(head),
            other => Err(unexpected(other)),
        }
    }

    /// Ops after `after`, with their positions, and the head.
    pub async fn pull_ops(
        &self,
        after: u64,
        limit: u32,
    ) -> Result<(Vec<(u64, SealedOp)>, u64), SyncError> {
        match self.request(RequestBody::PullOps { after, limit }).await? {
            ResponseBody::Ops { ops, head } => Ok((ops, head)),
            other => Err(unexpected(other)),
        }
    }

    /// Which blobs the relay lacks.
    pub async fn missing_blobs(&self, ids: Vec<BlobId>) -> Result<Vec<BlobId>, SyncError> {
        match self.request(RequestBody::MissingBlobs { ids }).await? {
            ResponseBody::Missing { ids } => Ok(ids),
            other => Err(unexpected(other)),
        }
    }

    /// Stores sealed blobs.
    pub async fn put_blobs(&self, blobs: Vec<SealedBlob>) -> Result<(), SyncError> {
        match self.request(RequestBody::PutBlobs { blobs }).await? {
            ResponseBody::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// Fetches blobs (possibly fewer than asked for; ask again for the rest).
    pub async fn get_blobs(&self, ids: Vec<BlobId>) -> Result<Vec<SealedBlob>, SyncError> {
        match self.request(RequestBody::GetBlobs { ids }).await? {
            ResponseBody::Blobs { blobs } => Ok(blobs),
            other => Err(unexpected(other)),
        }
    }

    /// A one-time ticket for adding a device, and when it expires.
    pub async fn create_invite(&self) -> Result<([u8; 16], u64), SyncError> {
        match self.request(RequestBody::CreateInvite).await? {
            ResponseBody::Invite { ticket, expires_ms } => Ok((ticket, expires_ms)),
            other => Err(unexpected(other)),
        }
    }

    /// Enrolled devices.
    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, SyncError> {
        match self.request(RequestBody::Devices).await? {
            ResponseBody::Devices { devices } => Ok(devices),
            other => Err(unexpected(other)),
        }
    }

    /// Removes a device from the vault.
    pub async fn remove_device(&self, device: Fingerprint) -> Result<(), SyncError> {
        match self.request(RequestBody::RemoveDevice { device }).await? {
            ResponseBody::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// Stores the passphrase-wrapped vault key.
    pub async fn set_recovery(&self, blob: Vec<u8>) -> Result<(), SyncError> {
        match self.request(RequestBody::SetRecovery { blob }).await? {
            ResponseBody::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// The passphrase-wrapped vault key, if stored.
    pub async fn recovery(&self) -> Result<Option<Vec<u8>>, SyncError> {
        match self.request(RequestBody::GetRecovery).await? {
            ResponseBody::Recovery { blob } => Ok(blob),
            other => Err(unexpected(other)),
        }
    }
}

fn unexpected(body: ResponseBody) -> SyncError {
    SyncError::Protocol(format!("Unexpected answer from the relay: {body:?}"))
}
