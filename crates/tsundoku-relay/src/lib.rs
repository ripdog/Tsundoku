//! The Tsundoku sync relay.
//!
//! Stores and forwards sealed ops and blobs for one user's devices. It holds no
//! keys and sees no plaintext: only sizes, counts, timing and which devices connect.

#![warn(missing_docs)]

pub mod store;

use futures::StreamExt;
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use store::{Access, Store};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast};
use tokio_rustls::TlsAcceptor;
use tsundoku_sync::crypto::{IdentitySecret, cbor, from_cbor, now_ms, random_bytes, ticket_hash};
use tsundoku_sync::protocol::{
    AuthReply, BLOB_BUDGET, ClientAuth, ClientHello, MAX_OPS, PENDING_LIFETIME_MS,
    PROTOCOL_VERSION, Request, RequestBody, ResponseBody, ServerHello, ServerMessage, Welcome,
    enrol_message, purpose,
};
use tsundoku_sync::transport::{self, Frames};
use tsundoku_sync::{Fingerprint, Identity, JoinCode, RelayAuthKey, SyncError};

/// How long a connection may take to authenticate.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest device name kept.
const MAX_NAME: usize = 100;
/// Most connections still authenticating at once, from anywhere.
const MAX_HANDSHAKES: usize = 64;
/// Most connections still authenticating at once from one address. (Behind Docker's
/// userland proxy every peer has the same address, so this stays generous.)
const MAX_HANDSHAKES_PER_IP: usize = 16;
/// Most authenticated sessions at once. One person's devices need a handful.
const MAX_SESSIONS: usize = 256;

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
    limits: Limits,
}

/// Caps on concurrent connections, so a flood of unauthenticated ones cannot
/// exhaust memory or starve devices of CPU.
struct Limits {
    handshakes: Arc<Semaphore>,
    sessions: Arc<Semaphore>,
    per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl Limits {
    fn new() -> Self {
        Self {
            handshakes: Arc::new(Semaphore::new(MAX_HANDSHAKES)),
            sessions: Arc::new(Semaphore::new(MAX_SESSIONS)),
            per_ip: Arc::default(),
        }
    }

    /// A handshake slot for `ip`, or `None` if the relay is full.
    fn handshake(&self, ip: IpAddr) -> Option<HandshakeSlot> {
        let permit = Arc::clone(&self.handshakes).try_acquire_owned().ok()?;
        let mut counts = self.per_ip.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(ip).or_default();
        if *count >= MAX_HANDSHAKES_PER_IP {
            return None;
        }
        *count += 1;
        Some(HandshakeSlot {
            _permit: permit,
            ip,
            per_ip: Arc::clone(&self.per_ip),
        })
    }
}

/// Held while a connection authenticates.
struct HandshakeSlot {
    _permit: OwnedSemaphorePermit,
    ip: IpAddr,
    per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl Drop for HandshakeSlot {
    fn drop(&mut self) {
        let mut counts = self.per_ip.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.ip);
            }
        }
    }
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
            limits: Limits::new(),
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
            let (stream, peer) = match listener.accept().await {
                Ok(accepted) => accepted,
                // Out of file descriptors and the like: wait rather than give up.
                Err(error) if is_transient(&error) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                Err(source) => {
                    return Err(RelayError::Io {
                        context: "Failed to accept a connection".to_string(),
                        source,
                    });
                }
            };
            // Full: drop the connection before doing any work for it.
            let Some(slot) = self.limits.handshake(peer.ip()) else {
                continue;
            };
            let relay = Arc::clone(&self);
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                if let Err(error) = relay.connection(stream, peer, slot, &log).await {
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
        slot: HandshakeSlot,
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
            Ok::<_, RelayError>((frames, device, binding))
        };
        let (mut frames, device, binding) =
            match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
                Ok(result) => result?,
                Err(_) => return Ok(()),
            };
        drop(slot);
        let Some(device) = device else {
            return Ok(());
        };
        let Ok(_session) = Arc::clone(&self.limits.sessions).try_acquire_owned() else {
            log(&format!("{peer}: refused: too many sessions"));
            return Ok(());
        };
        transport::authenticated(&mut frames);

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
                    let result = self.handle(&device, &binding, request.body).await;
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
        let outcome: Result<(Fingerprint, Access), String> = match auth {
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
                } else {
                    match self
                        .db(move |store| store.check_device(&device, now, PENDING_LIFETIME_MS))
                        .await?
                    {
                        Some(access) => Ok((device, access)),
                        None => Err("This device is not part of the vault (it was removed, \
                                     never finished joining, or never joined)"
                            .to_string()),
                    }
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
                        Ok((device, Access::Pending))
                    } else {
                        Err("That code was already used or has expired; make a new one".to_string())
                    }
                }
            }
        };

        match outcome {
            Ok((device, access)) => {
                let (vault, auth_key, head) = self
                    .db(|store| Ok((store.vault()?, store.auth_key()?, store.head()?)))
                    .await?;
                transport::send(
                    frames,
                    &AuthReply::Welcome(Welcome {
                        device,
                        vault,
                        head,
                        member: access == Access::Member,
                        needs_auth_key: vault.is_some() && auth_key.is_none(),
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
        binding: &[u8; 32],
        body: RequestBody,
    ) -> Result<ResponseBody, RelayError> {
        // A device removed mid-session loses access at its next request.
        let current = *device;
        let Some(access) = self
            .db(move |store| store.check_device(&current, now_ms(), PENDING_LIFETIME_MS))
            .await?
        else {
            return Err(conflict(
                "This device was removed from the vault, or took too long to join".to_string(),
            ));
        };
        // Enrolling is not membership: until a device shows it holds the vault key, it
        // may only claim an empty relay, prove it, or fetch the recovery data.
        let allowed_while_pending = matches!(
            body,
            RequestBody::ClaimVault { .. }
                | RequestBody::ProveVault { .. }
                | RequestBody::GetRecovery
        );
        if access == Access::Pending && !allowed_while_pending {
            return Err(conflict(
                "This device has not shown that it holds the vault key".to_string(),
            ));
        }
        match body {
            RequestBody::ClaimVault { key_id, auth_key } => {
                let device = *device;
                self.db(move |store| store.claim_vault(&device, access, key_id, &auth_key))
                    .await?;
                Ok(ResponseBody::Done)
            }
            RequestBody::ProveVault { proof } => {
                let auth_key = self.db(|store| store.auth_key()).await?.ok_or_else(|| {
                    conflict(
                        "This relay cannot check vault membership yet: sync a device that is \
                         already in the vault, then try again"
                            .to_string(),
                    )
                })?;
                if RelayAuthKey::from_bytes(&auth_key)
                    .verify(binding, device, &proof)
                    .is_err()
                {
                    return Err(conflict(
                        "This device does not hold this relay's vault key".to_string(),
                    ));
                }
                let device = *device;
                self.db(move |store| store.make_member(&device)).await?;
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

fn is_transient(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        error.kind(),
        ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::Interrupted
            | ErrorKind::WouldBlock
    ) || matches!(error.raw_os_error(), Some(23 | 24)) // ENFILE, EMFILE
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
