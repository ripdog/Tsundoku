//! Exchanging the library with the relay.
//!
//! A sync round pulls new ops (fetching the blobs they need), records local
//! settings edits, pushes this device's new ops (blobs first), and then writes
//! the merged settings back to the device's config.

use crate::SyncError;
use crate::client::{Auth, Connection};
use crate::crypto::{BlobId, VaultKey, now_ms};
use crate::keys::Vault;
use crate::protocol::{BLOB_BUDGET, SealedBlob, SealedOp};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tsundoku_store::{BlobHash, Library, Op, SharedLibrary};

const PUSH_PAGE: u32 = 200;
const PULL_PAGE: u32 = 500;
const BLOB_REQUEST: usize = 64;
const CURSOR_PUSHED: &str = "pushed";
const CURSOR_PULLED: &str = "pulled";
const SETTINGS_BASELINE: &str = "settings_baseline";
/// How many ops have been skipped for failing authentication, ever.
const REJECTED_TOTAL: &str = "rejected_ops";

/// Connects the shared settings in the library to a device's own config.
pub trait SettingsBridge: Send + Sync {
    /// The device's current values of every shared setting (`null` when unset).
    fn local(&self) -> Result<BTreeMap<String, Value>, String>;
    /// Writes merged values into the device's config. Returns whether anything changed.
    fn apply(&self, merged: &BTreeMap<String, Value>) -> Result<bool, String>;
}

/// What a sync round did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Ops this device sent.
    pub pushed: usize,
    /// Other devices' ops applied here.
    pub applied: usize,
    /// Blobs uploaded.
    pub blobs_sent: usize,
    /// Blobs downloaded.
    pub blobs_received: usize,
    /// Whether the device's settings changed.
    pub settings_changed: bool,
    /// Ops on the relay that were skipped because they failed authentication (or
    /// did not match their envelope): not written with this vault's key, or damaged.
    pub rejected: usize,
}

impl SyncReport {
    /// Whether the library or settings changed here.
    pub fn changed_here(&self) -> bool {
        self.applied > 0 || self.settings_changed
    }

    /// A warning for people when ops were skipped.
    pub fn rejected_warning(&self) -> Option<String> {
        (self.rejected > 0).then(|| {
            format!(
                "Skipped {} change{} on the relay that this vault's key did not write \
                 (damaged, or put there by something other than your devices)",
                self.rejected,
                if self.rejected == 1 { "" } else { "s" }
            )
        })
    }
}

fn op_context(device: &str, seq: u64) -> Vec<u8> {
    let mut context = b"op\0".to_vec();
    context.extend_from_slice(device.as_bytes());
    context.push(0);
    context.extend_from_slice(&seq.to_be_bytes());
    context
}

fn blob_context(id: &BlobId) -> Vec<u8> {
    let mut context = b"blob\0".to_vec();
    context.extend_from_slice(&id.0);
    context
}

async fn cursor(library: &SharedLibrary, name: &'static str) -> Result<u64, SyncError> {
    let value = library
        .call(move |library| library.sync_value(name))
        .await?;
    Ok(value.and_then(|value| value.parse().ok()).unwrap_or(0))
}

async fn set_cursor(
    library: &SharedLibrary,
    name: &'static str,
    value: u64,
) -> Result<(), SyncError> {
    library
        .call(move |library| library.set_sync_value(name, &value.to_string()))
        .await?;
    Ok(())
}

/// Runs one sync round over an open connection.
pub async fn sync_once(
    connection: &mut Connection,
    key: &VaultKey,
    library: &SharedLibrary,
    settings: Option<&dyn SettingsBridge>,
) -> Result<SyncReport, SyncError> {
    // The relay was reset (or never claimed): claim it and send everything again.
    let unclaimed = connection.welcome().vault.is_none();
    connection.join_vault(key).await?;
    if unclaimed {
        set_cursor(library, CURSOR_PUSHED, 0).await?;
        set_cursor(library, CURSOR_PULLED, 0).await?;
    }
    // A relay restored from an old backup is behind us: read and write it from the start.
    if connection.welcome().head < cursor(library, CURSOR_PULLED).await? {
        set_cursor(library, CURSOR_PUSHED, 0).await?;
        set_cursor(library, CURSOR_PULLED, 0).await?;
    }

    let mut report = SyncReport::default();
    pull(connection, key, library, &mut report).await?;
    if let Some(settings) = settings {
        record_settings(library, settings).await?;
    }
    push(connection, key, library, &mut report).await?;
    if let Some(settings) = settings {
        report.settings_changed = apply_settings(library, settings).await?;
    }
    Ok(report)
}

async fn pull(
    connection: &Connection,
    key: &VaultKey,
    library: &SharedLibrary,
    report: &mut SyncReport,
) -> Result<(), SyncError> {
    loop {
        let after = cursor(library, CURSOR_PULLED).await?;
        let (sealed, _head) = connection.pull_ops(after, PULL_PAGE).await?;
        let Some(&(last, _)) = sealed.last() else {
            return Ok(());
        };

        let mut ops = Vec::with_capacity(sealed.len());
        let mut rejected = 0;
        for (_, sealed) in &sealed {
            match open_op(key, sealed)? {
                Some(op) => ops.push(op),
                None => rejected += 1,
            }
        }
        report.rejected += rejected;

        // Blobs first: an op can only be applied once its blobs are stored.
        let wanted: Vec<BlobHash> = ops
            .iter()
            .flat_map(|op| op.kind.blobs())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let missing = library
            .call(move |library| {
                wanted
                    .into_iter()
                    .filter_map(|hash| match library.has_blob(&hash) {
                        Ok(true) => None,
                        Ok(false) => Some(Ok(hash)),
                        Err(error) => Some(Err(error)),
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        report.blobs_received += fetch_blobs(connection, key, library, missing).await?;

        let applied = library
            .call(move |library| {
                let mut applied = 0;
                for op in &ops {
                    if library.apply_remote(op)? {
                        applied += 1;
                    }
                }
                library.set_sync_value(CURSOR_PULLED, &last.to_string())?;
                if rejected > 0 {
                    let total = library
                        .sync_value(REJECTED_TOTAL)?
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(0);
                    library
                        .set_sync_value(REJECTED_TOTAL, &(total + rejected as u64).to_string())?;
                }
                Ok::<_, tsundoku_store::StoreError>(applied)
            })
            .await?;
        report.applied += applied;
    }
}

/// Opens a sealed op. `Ok(None)` when it fails authentication or does not match its
/// envelope: anyone who can write to the relay could have put it there, so it is
/// skipped rather than stopping sync for good. An op that authenticates but cannot be
/// read came from a newer version of Tsundoku, so sync waits for an update instead.
fn open_op(key: &VaultKey, sealed: &SealedOp) -> Result<Option<Op>, SyncError> {
    let plain = match key.open(&op_context(&sealed.device, sealed.seq), &sealed.data) {
        Ok(plain) => plain,
        Err(SyncError::UnsupportedSuite(_)) => return Err(SyncError::NewerData),
        Err(SyncError::WrongKey | SyncError::Crypto(_)) => return Ok(None),
        Err(other) => return Err(other),
    };
    let op: Op = serde_json::from_slice(&plain).map_err(|_| SyncError::NewerData)?;
    if op.device.as_str() != sealed.device || op.seq != sealed.seq {
        return Ok(None);
    }
    Ok(Some(op))
}

async fn fetch_blobs(
    connection: &Connection,
    key: &VaultKey,
    library: &SharedLibrary,
    hashes: Vec<BlobHash>,
) -> Result<usize, SyncError> {
    let mut remaining: BTreeMap<BlobId, BlobHash> = hashes
        .into_iter()
        .map(|hash| (key.blob_id(hash.as_str()), hash))
        .collect();
    let mut received = 0;
    while !remaining.is_empty() {
        let ids: Vec<BlobId> = remaining.keys().take(BLOB_REQUEST).copied().collect();
        let blobs = connection.get_blobs(ids).await?;
        if blobs.is_empty() {
            return Err(SyncError::Protocol(
                "The relay is missing data another device referred to".to_string(),
            ));
        }
        let mut verified = Vec::with_capacity(blobs.len());
        for blob in blobs {
            let Some(hash) = remaining.remove(&blob.id) else {
                continue;
            };
            let data = key.open(&blob_context(&blob.id), &blob.data)?;
            if BlobHash::of(&data) != hash {
                return Err(SyncError::Protocol(
                    "A blob does not match its hash".to_string(),
                ));
            }
            verified.push(data);
        }
        received += verified.len();
        library
            .call(move |library| {
                for data in verified {
                    library.put_blob(&data)?;
                }
                Ok::<_, tsundoku_store::StoreError>(())
            })
            .await?;
    }
    Ok(received)
}

async fn push(
    connection: &Connection,
    key: &VaultKey,
    library: &SharedLibrary,
    report: &mut SyncReport,
) -> Result<(), SyncError> {
    loop {
        let pushed = cursor(library, CURSOR_PUSHED).await?;
        let ops = library
            .call(move |library| {
                let device = library.device().clone();
                library.ops_page(&device, pushed, PUSH_PAGE)
            })
            .await?;
        let Some(last) = ops.last().map(|op| op.seq) else {
            return Ok(());
        };

        let hashes: BTreeMap<BlobId, BlobHash> = ops
            .iter()
            .flat_map(|op| op.kind.blobs())
            .map(|hash| (key.blob_id(hash.as_str()), hash.clone()))
            .collect();
        let missing = connection
            .missing_blobs(hashes.keys().copied().collect())
            .await?;
        report.blobs_sent += missing.len();
        let mut batch = Vec::new();
        let mut batch_size = 0;
        for id in missing {
            let hash = hashes[&id].clone();
            let data = library
                .call(move |library| library.blob(&hash))
                .await?
                .ok_or_else(|| SyncError::Protocol("A local blob is missing".to_string()))?;
            let sealed = key.seal(&blob_context(&id), &data)?;
            if batch_size > 0 && batch_size + sealed.len() > BLOB_BUDGET {
                connection.put_blobs(std::mem::take(&mut batch)).await?;
                batch_size = 0;
            }
            batch_size += sealed.len();
            batch.push(SealedBlob { id, data: sealed });
        }
        if !batch.is_empty() {
            connection.put_blobs(batch).await?;
        }

        let mut sealed = Vec::with_capacity(ops.len());
        for op in &ops {
            let device = op.device.as_str().to_string();
            let plain = serde_json::to_vec(op).map_err(|e| SyncError::Encoding(e.to_string()))?;
            sealed.push(SealedOp {
                data: key.seal(&op_context(&device, op.seq), &plain)?,
                device,
                seq: op.seq,
            });
        }
        report.pushed += sealed.len();
        connection.push_ops(sealed).await?;
        set_cursor(library, CURSOR_PUSHED, last).await?;
    }
}

/// Records settings the user changed on this device since the last sync as ops.
///
/// A setting this device has never synced is only recorded if the vault has no
/// value for it yet, so a newly paired device adopts the vault's settings.
async fn record_settings(
    library: &SharedLibrary,
    settings: &dyn SettingsBridge,
) -> Result<(), SyncError> {
    let local = settings.local().map_err(SyncError::KeyStore)?;
    library
        .call(move |library| {
            let baseline = baseline(library)?;
            let shared = library.settings()?;
            for (key, value) in local {
                let changed = match baseline.get(&key) {
                    Some(synced) => *synced != value,
                    None => !shared.contains_key(&key),
                };
                if changed && shared.get(&key) != Some(&value) {
                    library.set_setting(&key, value)?;
                }
            }
            Ok::<_, SyncError>(())
        })
        .await
}

/// Writes the merged settings to the device's config and remembers them as synced.
async fn apply_settings(
    library: &SharedLibrary,
    settings: &dyn SettingsBridge,
) -> Result<bool, SyncError> {
    let shared = library.call(|library| library.settings()).await?;
    let changed = settings.apply(&shared).map_err(SyncError::KeyStore)?;
    let now = settings.local().map_err(SyncError::KeyStore)?;
    let text = serde_json::to_string(&now).map_err(|e| SyncError::Encoding(e.to_string()))?;
    library
        .call(move |library| library.set_sync_value(SETTINGS_BASELINE, &text))
        .await?;
    Ok(changed)
}

fn baseline(library: &Library) -> Result<BTreeMap<String, Value>, SyncError> {
    Ok(library
        .sync_value(SETTINGS_BASELINE)?
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

// ----- Running continuously -----

/// What the background syncer is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    /// Connecting to the relay.
    Connecting,
    /// Exchanging changes.
    Syncing,
    /// Up to date and listening for changes.
    Idle,
    /// Cannot reach the relay, or it refused; retrying later.
    Offline,
}

/// The background syncer's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    /// Current state.
    pub state: SyncState,
    /// When the last round finished (Unix ms).
    pub last_sync_ms: Option<u64>,
    /// The latest problem, if the last attempt failed.
    pub error: Option<String>,
}

/// Something for the app to react to.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum SyncEvent {
    /// The status changed.
    Status(SyncStatus),
    /// Changes from other devices arrived.
    Changed(SyncReport),
}

/// Listens for sync events.
pub type SyncListener = Arc<dyn Fn(SyncEvent) + Send + Sync>;

/// A background syncer. Stops when dropped.
pub struct Syncer {
    nudge: Arc<Notify>,
    status: watch::Receiver<SyncStatus>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Syncer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Syncer {
    /// Starts syncing in the background on the current tokio runtime: right away,
    /// whenever the relay has news, whenever this device records changes, and on
    /// [`Syncer::sync_now`].
    pub fn start(
        vault: Arc<Vault>,
        library: SharedLibrary,
        settings: Option<Arc<dyn SettingsBridge>>,
        listener: SyncListener,
    ) -> Self {
        let nudge = Arc::new(Notify::new());
        let (status_sender, status) = watch::channel(SyncStatus {
            state: SyncState::Connecting,
            last_sync_ms: None,
            error: None,
        });
        let task = tokio::spawn(run(
            vault,
            library,
            settings,
            listener,
            Arc::clone(&nudge),
            status_sender,
        ));
        Self {
            nudge,
            status,
            task,
        }
    }

    /// Asks for a sync round now (for example, after settings were saved).
    pub fn sync_now(&self) {
        self.nudge.notify_one();
    }

    /// The current status.
    pub fn status(&self) -> SyncStatus {
        self.status.borrow().clone()
    }
}

async fn run(
    vault: Arc<Vault>,
    library: SharedLibrary,
    settings: Option<Arc<dyn SettingsBridge>>,
    listener: SyncListener,
    nudge: Arc<Notify>,
    status: watch::Sender<SyncStatus>,
) {
    let set_status = |state: SyncState, error: Option<String>, synced: bool| {
        status.send_modify(|current| {
            current.state = state;
            current.error = error;
            if synced {
                current.last_sync_ms = Some(now_ms());
            }
        });
        let current = status.borrow().clone();
        listener(SyncEvent::Status(current));
    };
    let mut backoff = Duration::from_secs(2);

    loop {
        // Keep the last error on show while reconnecting. (Read it first: a borrow
        // held across `set_status` would deadlock against its write.)
        let last_error = status.borrow().error.clone();
        set_status(SyncState::Connecting, last_error, false);
        let membership = &vault.membership;
        let mut connection = match Connection::connect(
            &membership.relay,
            &membership.relay_fingerprint,
            Auth::Device(&vault.identity),
        )
        .await
        {
            Ok(connection) => connection,
            Err(error) => {
                // Refusals (removed device, wrong relay) won't fix themselves soon.
                let wait = match error {
                    SyncError::Refused(_) | SyncError::WrongRelay => Duration::from_secs(600),
                    _ => backoff,
                };
                set_status(SyncState::Offline, Some(error.to_string()), false);
                backoff = (backoff * 2).min(Duration::from_secs(300));
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = nudge.notified() => {}
                }
                continue;
            }
        };
        backoff = Duration::from_secs(2);
        let mut heads = connection.heads();

        'session: loop {
            set_status(SyncState::Syncing, None, false);
            match sync_once(&mut connection, &vault.key, &library, settings.as_deref()).await {
                Ok(report) => {
                    set_status(SyncState::Idle, report.rejected_warning(), true);
                    if report.changed_here() {
                        listener(SyncEvent::Changed(report));
                    }
                }
                Err(error) => {
                    set_status(SyncState::Offline, Some(error.to_string()), false);
                    if connection.is_closed() {
                        break 'session;
                    }
                    let wait = match error {
                        SyncError::NewerData | SyncError::Refused(_) => Duration::from_secs(600),
                        _ => Duration::from_secs(30),
                    };
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = nudge.notified() => {}
                    }
                    continue 'session;
                }
            }

            // Wait for something to sync.
            loop {
                tokio::select! {
                    changed = heads.changed() => {
                        if changed.is_err() {
                            break 'session;
                        }
                        let pulled = cursor(&library, CURSOR_PULLED).await.unwrap_or(0);
                        if *heads.borrow() > pulled {
                            continue 'session;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {
                        let pushed = cursor(&library, CURSOR_PUSHED).await.unwrap_or(0);
                        let local = library.call(|library| library.last_local_seq()).await;
                        if local > pushed {
                            continue 'session;
                        }
                        if connection.is_closed() {
                            break 'session;
                        }
                    }
                    _ = nudge.notified() => continue 'session,
                }
            }
        }
    }
}
