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
    removed      INTEGER NOT NULL DEFAULT 0,
    -- 0 while pending: enrolled, but not yet shown to hold the vault key.
    member       INTEGER NOT NULL DEFAULT 0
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
const META_AUTH_KEY: &str = "vault_auth_key";

/// What an enrolled device may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// It holds the vault key (it proved so, or created the vault).
    Member,
    /// Enrolled with a ticket, but not yet shown to hold the vault key.
    Pending,
}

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
        // Databases from before pending devices: their devices joined when enrolling
        // was membership, so they stay members.
        let has_devices: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'devices')",
            [],
            |row| row.get(0),
        )?;
        let has_member: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('devices') WHERE name = 'member')",
            [],
            |row| row.get(0),
        )?;
        if has_devices && !has_member {
            connection.execute_batch(
                "ALTER TABLE devices ADD COLUMN member INTEGER NOT NULL DEFAULT 0;
                 UPDATE devices SET member = 1;",
            )?;
        }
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

    /// Enrols a device (again, if it was removed), as pending.
    pub fn enrol(&self, device: &Fingerprint, name: &str, now_ms: u64) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO devices (fingerprint, name, enrolled_ms, last_seen_ms, member)
             VALUES (?1, ?2, ?3, ?3, 0)
             ON CONFLICT (fingerprint) DO UPDATE
             SET name = excluded.name, enrolled_ms = excluded.enrolled_ms,
                 last_seen_ms = excluded.last_seen_ms, removed = 0, member = 0",
            params![device.0.as_slice(), name, now_ms as i64],
        )?;
        Ok(())
    }

    /// What a device may do: `None` if it is not enrolled, was removed, or stayed
    /// pending longer than `pending_lifetime_ms`. Marks it seen otherwise.
    pub fn check_device(
        &self,
        device: &Fingerprint,
        now_ms: u64,
        pending_lifetime_ms: u64,
    ) -> Result<Option<Access>, StoreError> {
        let oldest_pending = now_ms.saturating_sub(pending_lifetime_ms);
        let member: Option<bool> = self
            .connection
            .query_row(
                "UPDATE devices SET last_seen_ms = ?2
                 WHERE fingerprint = ?1 AND removed = 0 AND (member = 1 OR enrolled_ms >= ?3)
                 RETURNING member",
                params![device.0.as_slice(), now_ms as i64, oldest_pending as i64],
                |row| row.get(0),
            )
            .optional()?;
        Ok(member.map(|member| {
            if member {
                Access::Member
            } else {
                Access::Pending
            }
        }))
    }

    /// Makes an enrolled device a member.
    pub fn make_member(&self, device: &Fingerprint) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE devices SET member = 1 WHERE fingerprint = ?1 AND removed = 0",
            [device.0.as_slice()],
        )?;
        Ok(())
    }

    /// Enrolled devices.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT fingerprint, name, enrolled_ms, last_seen_ms FROM devices
             WHERE removed = 0 AND member = 1 ORDER BY enrolled_ms",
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

    /// The relay auth key membership proofs are checked with, once stored.
    pub fn auth_key(&self) -> Result<Option<[u8; 32]>, StoreError> {
        let bytes: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [META_AUTH_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(bytes.and_then(|bytes| bytes.as_slice().try_into().ok()))
    }

    /// `device` (with `access`) claims the relay for vault `key` with relay auth key
    /// `auth_key`. The first claim makes the claimer a member. Later claims with the
    /// same key id are fine for members, and fill in a missing auth key; they never
    /// replace one, and never make a pending device a member.
    pub fn claim_vault(
        &mut self,
        device: &Fingerprint,
        access: Access,
        key: KeyId,
        auth_key: &[u8; 32],
    ) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        let existing: Option<Vec<u8>> = transaction
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [META_VAULT],
                |row| row.get(0),
            )
            .optional()?;
        match existing {
            Some(existing) if existing != key.0 => {
                return Err(StoreError::Conflict(
                    "This relay already serves a different vault".to_string(),
                ));
            }
            Some(_) if access == Access::Pending => {
                return Err(StoreError::Conflict(
                    "This relay already serves a vault; prove this device holds its key"
                        .to_string(),
                ));
            }
            Some(_) => {}
            None => {
                transaction.execute(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                    params![META_VAULT, key.0.as_slice()],
                )?;
                transaction.execute(
                    "UPDATE devices SET member = 1 WHERE fingerprint = ?1 AND removed = 0",
                    [device.0.as_slice()],
                )?;
            }
        }
        transaction.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
            params![META_AUTH_KEY, auth_key.as_slice()],
        )?;
        transaction.commit()?;
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60 * 1000;

    #[test]
    fn pending_devices_expire_and_members_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("relay.sqlite3")).unwrap();
        let (a, b) = (Fingerprint([1; 32]), Fingerprint([2; 32]));
        store.enrol(&a, "a", 0).unwrap();
        store.enrol(&b, "b", 0).unwrap();
        assert_eq!(
            store.check_device(&a, 10, HOUR).unwrap(),
            Some(Access::Pending)
        );
        assert!(
            store.devices().unwrap().is_empty(),
            "pending devices are not listed"
        );

        // The first claim makes its claimer a member.
        store
            .claim_vault(&a, Access::Pending, KeyId([7; 8]), &[9; 32])
            .unwrap();
        assert_eq!(
            store.check_device(&a, 10, HOUR).unwrap(),
            Some(Access::Member)
        );
        assert_eq!(store.auth_key().unwrap(), Some([9; 32]));

        // A pending device cannot claim its way in, and nobody replaces the auth key.
        assert!(
            store
                .claim_vault(&b, Access::Pending, KeyId([7; 8]), &[1; 32])
                .is_err()
        );
        store
            .claim_vault(&a, Access::Member, KeyId([7; 8]), &[1; 32])
            .unwrap();
        assert_eq!(store.auth_key().unwrap(), Some([9; 32]));
        assert!(
            store
                .claim_vault(&a, Access::Member, KeyId([8; 8]), &[9; 32])
                .is_err()
        );

        // Pending too long: locked out. Members are not.
        assert_eq!(store.check_device(&b, HOUR + 1, HOUR).unwrap(), None);
        assert_eq!(
            store.check_device(&a, 10 * HOUR, HOUR).unwrap(),
            Some(Access::Member)
        );
        store.make_member(&b).unwrap();
        assert_eq!(
            store.check_device(&b, 10 * HOUR, HOUR).unwrap(),
            Some(Access::Member)
        );

        // Re-enrolling (after removal) starts pending again.
        store.remove_device(&b).unwrap();
        store.enrol(&b, "b", 10 * HOUR).unwrap();
        assert_eq!(
            store.check_device(&b, 10 * HOUR, HOUR).unwrap(),
            Some(Access::Pending)
        );
    }

    #[test]
    fn devices_from_older_relays_stay_members_and_can_supply_the_auth_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.sqlite3");
        {
            let old = Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID;
                 CREATE TABLE devices (
                     fingerprint BLOB PRIMARY KEY, name TEXT NOT NULL,
                     enrolled_ms INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL,
                     removed INTEGER NOT NULL DEFAULT 0
                 ) WITHOUT ROWID;
                 INSERT INTO devices VALUES (x'0101010101010101010101010101010101010101010101010101010101010101', 'old', 0, 0, 0);
                 INSERT INTO meta VALUES ('vault_key_id', x'0707070707070707');",
            )
            .unwrap();
        }
        let mut store = Store::open(&path).unwrap();
        let old = Fingerprint([1; 32]);
        assert_eq!(
            store.check_device(&old, 10 * HOUR, HOUR).unwrap(),
            Some(Access::Member)
        );
        assert_eq!(store.auth_key().unwrap(), None);
        store
            .claim_vault(&old, Access::Member, KeyId([7; 8]), &[9; 32])
            .unwrap();
        assert_eq!(store.auth_key().unwrap(), Some([9; 32]));

        // Opening again changes nothing.
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.devices().unwrap().len(), 1);
    }
}
