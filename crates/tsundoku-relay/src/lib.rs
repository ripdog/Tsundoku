//! The Tsundoku sync relay.
//!
//! Stores and forwards sealed ops and blobs for one user's devices. It holds no
//! keys and sees no plaintext: only sizes, counts, timing and which devices connect.

#![warn(missing_docs)]

pub mod store;

use futures::StreamExt;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use store::Store;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_rustls::TlsAcceptor;
use tsundoku_sync::crypto::{IdentitySecret, cbor, from_cbor, now_ms, random_bytes, ticket_hash};
use tsundoku_sync::protocol::{
    AuthReply, BLOB_BUDGET, ClientAuth, ClientHello, MAX_OPS, PROTOCOL_VERSION, Request,
    RequestBody, ResponseBody, ServerHello, ServerMessage, Welcome, enrol_message, purpose,
};
use tsundoku_sync::transport::{self, Frames};
use tsundoku_sync::{Fingerprint, Identity, JoinCode, SyncError};

/// How long a connection may take to authenticate.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest device name kept.
const MAX_NAME: usize = 100;

/// Errors from the relay.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    /// Database failure.
    #[error(transparent)]
    Store(#[from] store::StoreError),
    /// Crypto, TLS or protocol failure.
    #[error(transparent)]
    Sync(#[from] SyncError),
    /// File or network failure.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The failure.
        source: std::io::Error,
    },
    /// Certificate generation failed.
    #[error("Failed to make a TLS certificate: {0}")]
    Certificate(#[from] rcgen::Error),
    /// A background task failed.
    #[error("Internal error: {0}")]
    Internal(String),
}

/// Something worth logging.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// A relay's state: its identity and database.
pub struct Relay {
    identity: Identity,
    store: Arc<Mutex<Store>>,
    acceptor: TlsAcceptor,
    heads: broadcast::Sender<u64>,
}

impl Relay {
    /// Opens the relay kept in `dir`, creating its identity on first use.
    pub fn open(dir: &Path) -> Result<Self, RelayError> {
        std::fs::create_dir_all(dir).map_err(|source| RelayError::Io {
            context: format!("Failed to create {}", dir.display()),
            source,
        })?;
        let identity = load_or_create_identity(&dir.join("identity.cbor"))?;
        let store = Store::open(&dir.join("relay.sqlite3"))?;

        // The TLS certificate is not what devices trust (they pin the identity key),
        // so a fresh one each start is fine.
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384)?;
        let certificate =
            rcgen::CertificateParams::new(vec!["tsundoku-relay".to_string()])?.self_signed(&key)?;
        let config = transport::server_config(
            certificate.der().clone(),
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )?;

        Ok(Self {
            identity,
            store: Arc::new(Mutex::new(store)),
            acceptor: TlsAcceptor::from(config),
            heads: broadcast::channel(16).0,
        })
    }

    /// The relay's identity fingerprint, which devices pin.
    pub fn fingerprint(&self) -> Fingerprint {
        self.identity.public().fingerprint()
    }

    /// Makes a one-time setup code for `address` (`host:port` as devices will reach it),
    /// valid for `valid_for`. It enrols one device without giving it the vault key.
    pub fn invite(&self, address: &str, valid_for: Duration) -> Result<JoinCode, RelayError> {
        let mut ticket = [0u8; 16];
        random_bytes(&mut ticket)?;
        let expires = now_ms() + valid_for.as_millis() as u64;
        self.lock().add_ticket(&ticket_hash(&ticket), expires)?;
        Ok(JoinCode {
            relay: address.to_string(),
            relay_fingerprint: self.fingerprint(),
            ticket,
            vault_key: None,
        })
    }

    /// Enrolled devices.
    pub fn devices(&self) -> Result<Vec<tsundoku_sync::protocol::DeviceInfo>, RelayError> {
        Ok(self.lock().devices()?)
    }

    /// Accepts connections until the listener fails.
    pub async fn serve(self: Arc<Self>, listener: TcpListener, log: Log) -> Result<(), RelayError> {
        loop {
            let (stream, peer) = listener.accept().await.map_err(|source| RelayError::Io {
                context: "Failed to accept a connection".to_string(),
                source,
            })?;
            let relay = Arc::clone(&self);
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                if let Err(error) = relay.connection(stream, peer, &log).await {
                    log(&format!("{peer}: {error}"));
                }
            });
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `work` against the database off the async threads.
    async fn db<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> Result<R, store::StoreError> + Send + 'static,
    ) -> Result<R, RelayError> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
            work(&mut store)
        })
        .await
        .map_err(|error| RelayError::Internal(error.to_string()))?
        .map_err(RelayError::from)
    }

    async fn connection(
        &self,
        stream: TcpStream,
        peer: SocketAddr,
        log: &Log,
    ) -> Result<(), RelayError> {
        let _ = stream.set_nodelay(true);
        let handshake = async {
            let tls = self
                .acceptor
                .accept(stream)
                .await
                .map_err(|source| RelayError::Io {
                    context: "TLS handshake failed".to_string(),
                    source,
                })?;
            let binding = transport::binding(tls.get_ref().1)?;
            let mut frames = transport::frames(tls);
            let device = self.authenticate(&mut frames, &binding, peer, log).await?;
            Ok::<_, RelayError>((frames, device))
        };
        let (mut frames, device) = match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
            Ok(result) => result?,
            Err(_) => return Ok(()),
        };
        let Some(device) = device else {
            return Ok(());
        };

        let mut heads = self.heads.subscribe();
        loop {
            tokio::select! {
                frame = frames.next() => {
                    let Some(frame) = frame else { return Ok(()) };
                    let frame = frame.map_err(|source| RelayError::Io {
                        context: "Connection failed".to_string(),
                        source,
                    })?;
                    let request: Request = transport::decode(&frame)?;
                    let id = request.id;
                    let result = self.handle(&device, request.body).await;
                    let result = result.map_err(|error| error.to_string());
                    transport::send(&mut frames, &ServerMessage::Response { id, result }).await?;
                }
                head = heads.recv() => {
                    match head {
                        Ok(head) => transport::send(&mut frames, &ServerMessage::Notify { head }).await?,
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let head = self.db(|store| store.head()).await?;
                            transport::send(&mut frames, &ServerMessage::Notify { head }).await?;
                        }
                        Err(broadcast::error::RecvError::Closed) => return Ok(()),
                    }
                }
            }
        }
    }

    /// Runs the handshake. `None` when the device was refused (and told why).
    async fn authenticate(
        &self,
        frames: &mut Frames<tokio_rustls::server::TlsStream<TcpStream>>,
        binding: &[u8; 32],
        peer: SocketAddr,
        log: &Log,
    ) -> Result<Option<Fingerprint>, RelayError> {
        let Some(hello) = transport::receive::<_, ClientHello>(frames).await? else {
            return Ok(None);
        };
        transport::send(
            frames,
            &ServerHello {
                version: PROTOCOL_VERSION,
                relay: self.identity.public(),
                signature: self.identity.sign(purpose::RELAY_SESSION, binding)?,
            },
        )
        .await?;
        if hello.version != PROTOCOL_VERSION {
            return Ok(None);
        }
        let Some(auth) = transport::receive::<_, ClientAuth>(frames).await? else {
            return Ok(None);
        };

        let now = now_ms();
        let outcome = match auth {
            ClientAuth::Device {
                identity,
                signature,
            } => {
                let device = identity.fingerprint();
                if identity
                    .verify(purpose::DEVICE_SESSION, binding, &signature)
                    .is_err()
                {
                    Err("Authentication failed".to_string())
                } else if self
                    .db(move |store| store.check_device(&device, now))
                    .await?
                {
                    Ok(device)
                } else {
                    Err(
                        "This device is not part of the vault (it was removed, or never joined)"
                            .to_string(),
                    )
                }
            }
            ClientAuth::Enrol {
                identity,
                name,
                ticket,
                signature,
            } => {
                let device = identity.fingerprint();
                let name: String = name.trim().chars().take(MAX_NAME).collect();
                let message = enrol_message(binding, &ticket, &name);
                if identity
                    .verify(purpose::DEVICE_ENROL, &message, &signature)
                    .is_err()
                {
                    Err("Authentication failed".to_string())
                } else {
                    let hash = ticket_hash(&ticket);
                    let enrolled = self
                        .db(move |store| {
                            let taken = store.take_ticket(&hash, now)?;
                            if taken {
                                store.enrol(&device, &name, now)?;
                            }
                            Ok(taken)
                        })
                        .await?;
                    if enrolled {
                        log(&format!("{peer}: enrolled device {}", device.short()));
                        Ok(device)
                    } else {
                        Err("That code was already used or has expired; make a new one".to_string())
                    }
                }
            }
        };

        match outcome {
            Ok(device) => {
                let (vault, head) = self.db(|store| Ok((store.vault()?, store.head()?))).await?;
                transport::send(
                    frames,
                    &AuthReply::Welcome(Welcome {
                        device,
                        vault,
                        head,
                    }),
                )
                .await?;
                Ok(Some(device))
            }
            Err(reason) => {
                log(&format!("{peer}: refused: {reason}"));
                transport::send(frames, &AuthReply::Refused(reason)).await?;
                Ok(None)
            }
        }
    }

    async fn handle(
        &self,
        device: &Fingerprint,
        body: RequestBody,
    ) -> Result<ResponseBody, RelayError> {
        // A device removed mid-session loses access at its next request.
        let current = *device;
        if !self
            .db(move |store| store.check_device(&current, now_ms()))
            .await?
        {
            return Err(RelayError::Store(store::StoreError::Conflict(
                "This device was removed from the vault".to_string(),
            )));
        }
        match body {
            RequestBody::ClaimVault { key_id } => {
                self.db(move |store| store.claim_vault(key_id)).await?;
                Ok(ResponseBody::Done)
            }
            RequestBody::PushOps { ops } => {
                if ops.len() > MAX_OPS {
                    return Err(conflict(format!("At most {MAX_OPS} ops per push")));
                }
                let head = self
                    .db(move |store| {
                        if store.vault()?.is_none() {
                            return Err(store::StoreError::Conflict(
                                "No vault has been set up on this relay".to_string(),
                            ));
                        }
                        store.push_ops(&ops)
                    })
                    .await?;
                let _ = self.heads.send(head);
                Ok(ResponseBody::Pushed { head })
            }
            RequestBody::PullOps { after, limit } => {
                let limit = (limit as usize).clamp(1, MAX_OPS);
                let (ops, head) = self.db(move |store| store.pull_ops(after, limit)).await?;
                Ok(ResponseBody::Ops { ops, head })
            }
            RequestBody::MissingBlobs { ids } => {
                let ids = self.db(move |store| store.missing_blobs(&ids)).await?;
                Ok(ResponseBody::Missing { ids })
            }
            RequestBody::PutBlobs { blobs } => {
                self.db(move |store| store.put_blobs(&blobs)).await?;
                Ok(ResponseBody::Done)
            }
            RequestBody::GetBlobs { ids } => {
                let blobs = self
                    .db(move |store| store.get_blobs(&ids, BLOB_BUDGET))
                    .await?;
                Ok(ResponseBody::Blobs { blobs })
            }
            RequestBody::CreateInvite => {
                let mut ticket = [0u8; 16];
                random_bytes(&mut ticket)?;
                let expires_ms = now_ms() + 15 * 60 * 1000;
                let hash = ticket_hash(&ticket);
                self.db(move |store| store.add_ticket(&hash, expires_ms))
                    .await?;
                Ok(ResponseBody::Invite { ticket, expires_ms })
            }
            RequestBody::Devices => {
                let devices = self.db(|store| store.devices()).await?;
                Ok(ResponseBody::Devices { devices })
            }
            RequestBody::RemoveDevice { device } => {
                if !self.db(move |store| store.remove_device(&device)).await? {
                    return Err(conflict("No such device".to_string()));
                }
                Ok(ResponseBody::Done)
            }
            RequestBody::SetRecovery { blob } => {
                if blob.len() > 64 * 1024 {
                    return Err(conflict("Recovery data is too large".to_string()));
                }
                self.db(move |store| store.set_recovery(&blob)).await?;
                Ok(ResponseBody::Done)
            }
            RequestBody::GetRecovery => {
                let blob = self.db(|store| store.recovery()).await?;
                Ok(ResponseBody::Recovery { blob })
            }
            _ => Err(conflict(
                "This relay does not support that request; update it".to_string(),
            )),
        }
    }
}

fn conflict(message: String) -> RelayError {
    RelayError::Store(store::StoreError::Conflict(message))
}

fn load_or_create_identity(path: &PathBuf) -> Result<Identity, RelayError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Identity::from_secret(from_cbor::<IdentitySecret>(&bytes)?)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let identity = Identity::generate()?;
            let bytes = cbor(identity.secret())?;
            write_private(path, &bytes).map_err(|source| RelayError::Io {
                context: format!("Failed to write {}", path.display()),
                source,
            })?;
            Ok(identity)
        }
        Err(source) => Err(RelayError::Io {
            context: format!("Failed to read {}", path.display()),
            source,
        }),
    }
}

/// Writes a file only its owner can read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
