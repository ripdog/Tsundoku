//! The relay's database: devices, tickets, sealed ops and blobs. No plaintext, no keys.

use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use tsundoku_sync::crypto::KeyId;
use tsundoku_sync::protocol::{DeviceInfo, SealedBlob, SealedOp};
use tsundoku_sync::{BlobId, Fingerprint};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value BLOB NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS devices (
    fingerprint  BLOB PRIMARY KEY,
    name         TEXT NOT NULL,
    enrolled_ms  INTEGER NOT NULL,
    last_seen_ms INTEGER NOT NULL,
    removed      INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tickets (
    hash       BLOB PRIMARY KEY,
    expires_ms INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS ops (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    device   TEXT NOT NULL,
    seq      INTEGER NOT NULL,
    data     BLOB NOT NULL,
    UNIQUE (device, seq)
);
CREATE TABLE IF NOT EXISTS blobs (
    id   BLOB PRIMARY KEY,
    data BLOB NOT NULL
) WITHOUT ROWID;
"#;

const META_VAULT: &str = "vault_key_id";
const META_RECOVERY: &str = "recovery";

/// Errors from the relay database.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite failed.
    #[error("Database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A request conflicts with stored state.
    #[error("{0}")]
    Conflict(String),
}

/// The relay database.
pub struct Store {
    connection: Connection,
}

impl Store {
    /// Opens (creating if needed) the database at `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self { connection })
    }

    // ----- Tickets and devices -----

    /// Stores a ticket hash valid until `expires_ms`.
    pub fn add_ticket(&self, hash: &[u8; 32], expires_ms: u64) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO tickets (hash, expires_ms) VALUES (?1, ?2)",
            params![hash.as_slice(), expires_ms as i64],
        )?;
        Ok(())
    }

    /// Uses up a ticket. `false` if it is unknown, used or expired.
    pub fn take_ticket(&mut self, hash: &[u8; 32], now_ms: u64) -> Result<bool, StoreError> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM tickets WHERE expires_ms < ?1", [now_ms as i64])?;
        let taken =
            transaction.execute("DELETE FROM tickets WHERE hash = ?1", [hash.as_slice()])? > 0;
        transaction.commit()?;
        Ok(taken)
    }

    /// Enrols a device (again, if it was removed).
    pub fn enrol(&self, device: &Fingerprint, name: &str, now_ms: u64) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO devices (fingerprint, name, enrolled_ms, last_seen_ms) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (fingerprint) DO UPDATE
             SET name = excluded.name, enrolled_ms = excluded.enrolled_ms,
                 last_seen_ms = excluded.last_seen_ms, removed = 0",
            params![device.0.as_slice(), name, now_ms as i64],
        )?;
        Ok(())
    }

    /// Whether a device is enrolled and not removed; marks it seen if so.
    pub fn check_device(&self, device: &Fingerprint, now_ms: u64) -> Result<bool, StoreError> {
        let changed = self.connection.execute(
            "UPDATE devices SET last_seen_ms = ?2 WHERE fingerprint = ?1 AND removed = 0",
            params![device.0.as_slice(), now_ms as i64],
        )?;
        Ok(changed > 0)
    }

    /// Enrolled devices.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT fingerprint, name, enrolled_ms, last_seen_ms FROM devices
             WHERE removed = 0 ORDER BY enrolled_ms",
        )?;
        let rows = statement.query_map([], |row| {
            let bytes: Vec<u8> = row.get(0)?;
            Ok((
                bytes,
                row.get(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut devices = Vec::new();
        for row in rows {
            let (bytes, name, enrolled, seen) = row?;
            let Ok(fingerprint) = <[u8; 32]>::try_from(bytes.as_slice()) else {
                continue;
            };
            devices.push(DeviceInfo {
                fingerprint: Fingerprint(fingerprint),
                name,
                enrolled_ms: enrolled as u64,
                last_seen_ms: seen as u64,
            });
        }
        Ok(devices)
    }

    /// Removes a device. `false` if it was not enrolled.
    pub fn remove_device(&self, device: &Fingerprint) -> Result<bool, StoreError> {
        let changed = self.connection.execute(
            "UPDATE devices SET removed = 1 WHERE fingerprint = ?1 AND removed = 0",
            [device.0.as_slice()],
        )?;
        Ok(changed > 0)
    }

    // ----- Vault -----

    /// The vault key this relay serves, once claimed.
    pub fn vault(&self) -> Result<Option<KeyId>, StoreError> {
        let bytes: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [META_VAULT],
                |row| row.get(0),
            )
            .optional()?;
        Ok(bytes.and_then(|bytes| Some(KeyId(bytes.as_slice().try_into().ok()?))))
    }

    /// Claims the relay for a vault key. Claiming again with the same key is fine.
    pub fn claim_vault(&self, key: KeyId) -> Result<(), StoreError> {
        match self.vault()? {
            Some(existing) if existing == key => Ok(()),
            Some(_) => Err(StoreError::Conflict(
                "This relay already serves a different vault".to_string(),
            )),
            None => {
                self.connection.execute(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                    params![META_VAULT, key.0.as_slice()],
                )?;
                Ok(())
            }
        }
    }

    /// Stores the wrapped vault key for recovery.
    pub fn set_recovery(&self, blob: &[u8]) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![META_RECOVERY, blob],
        )?;
        Ok(())
    }

    /// The wrapped vault key, if stored.
    pub fn recovery(&self) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [META_RECOVERY],
                |row| row.get(0),
            )
            .optional()?)
    }

    // ----- Ops -----

    /// Newest op position (0 when empty).
    pub fn head(&self) -> Result<u64, StoreError> {
        let head: i64 =
            self.connection
                .query_row("SELECT COALESCE(MAX(position), 0) FROM ops", [], |row| {
                    row.get(0)
                })?;
        Ok(head as u64)
    }

    /// Stores ops, ignoring ones already stored. Returns the new head.
    pub fn push_ops(&mut self, ops: &[SealedOp]) -> Result<u64, StoreError> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert = transaction
                .prepare("INSERT OR IGNORE INTO ops (device, seq, data) VALUES (?1, ?2, ?3)")?;
            for op in ops {
                insert.execute(params![op.device, op.seq as i64, op.data])?;
            }
        }
        transaction.commit()?;
        self.head()
    }

    /// Ops after `after`, oldest first, and the head.
    pub fn pull_ops(
        &self,
        after: u64,
        limit: usize,
    ) -> Result<(Vec<(u64, SealedOp)>, u64), StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT position, device, seq, data FROM ops WHERE position > ?1 ORDER BY position LIMIT ?2",
        )?;
        let ops = statement
            .query_map(params![after as i64, limit as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    SealedOp {
                        device: row.get(1)?,
                        seq: row.get::<_, i64>(2)? as u64,
                        data: row.get(3)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((ops, self.head()?))
    }

    // ----- Blobs -----

    /// The ids among `ids` not stored.
    pub fn missing_blobs(&self, ids: &[BlobId]) -> Result<Vec<BlobId>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT 1 FROM blobs WHERE id = ?1")?;
        let mut missing = Vec::new();
        for id in ids {
            if !statement.exists([id.0.as_slice()])? {
                missing.push(*id);
            }
        }
        Ok(missing)
    }

    /// Stores blobs.
    pub fn put_blobs(&mut self, blobs: &[SealedBlob]) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert =
                transaction.prepare("INSERT OR IGNORE INTO blobs (id, data) VALUES (?1, ?2)")?;
            for blob in blobs {
                insert.execute(params![blob.id.0.as_slice(), blob.data])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Blobs among `ids`, stopping once `budget` bytes are collected (always at least one).
    pub fn get_blobs(&self, ids: &[BlobId], budget: usize) -> Result<Vec<SealedBlob>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT data FROM blobs WHERE id = ?1")?;
        let mut blobs = Vec::new();
        let mut total = 0;
        for id in ids {
            let data: Option<Vec<u8>> = statement
                .query_row([id.0.as_slice()], |row| row.get(0))
                .optional()?;
            if let Some(data) = data {
                if total > 0 && total + data.len() > budget {
                    break;
                }
                total += data.len();
                blobs.push(SealedBlob { id: *id, data });
            }
        }
        Ok(blobs)
    }
}
