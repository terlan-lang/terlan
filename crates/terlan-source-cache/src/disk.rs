//! Disposable, bounded source artifacts shared between compiler processes.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};

use super::{Key, LimitedBytes};

const APPLICATION_ID: i32 = 0x5453_4331;
const SCHEMA: &str = "terlan-source-artifact-v1";
const MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;

/// Whether a persistent artifact supplied this result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheStatus {
    /// A current, intact artifact was decoded without calling the producer.
    Hit,
    /// The producer ran; storage may be unavailable or the entry may be stale.
    Miss,
}

/// Content-addressed source cache. Storage failures are misses, never producer
/// failures. The revision must identify the producer and its serialization schema.
pub struct DiskSourceCache {
    connection: Mutex<Connection>,
    revision: Vec<u8>,
    max_entries: usize,
    max_bytes: usize,
}

impl DiskSourceCache {
    /// Opens a disposable database, returning `None` when storage is disabled,
    /// inaccessible, corrupt or owned by another application.
    pub fn open(
        path: &Path,
        revision: &[u8],
        max_entries: usize,
        max_bytes: usize,
    ) -> Option<Self> {
        if max_entries == 0 || max_bytes == 0 {
            return None;
        }
        std::fs::create_dir_all(path.parent()?).ok()?;
        let connection = Connection::open(path).ok()?;
        connection.busy_timeout(Duration::from_millis(50)).ok()?;
        let application: i32 = connection
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .ok()?;
        let tables: i64 = connection
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .ok()?;
        if application != APPLICATION_ID && (application != 0 || tables != 0) {
            return None;
        }
        let version: i32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .ok()?;
        if version != 0 && version != 1 {
            return None;
        }
        connection
            .pragma_update(None, "application_id", APPLICATION_ID)
            .ok()?;
        connection.pragma_update(None, "user_version", 1).ok()?;
        connection
            .pragma_update(None, "synchronous", "NORMAL")
            .ok()?;
        let page_size: i64 = connection
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .ok()?;
        // Allow one replacement payload plus index overhead above the live-data
        // budget. The rollback journal is bounded by the same database pages.
        let pages = max_bytes
            .checked_add(MAX_ENTRY_BYTES)?
            .checked_add(1024 * 1024)?
            / usize::try_from(page_size).ok()?
            + 1;
        connection
            .pragma_update(None, "max_page_count", i64::try_from(pages).ok()?)
            .ok()?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS artifacts (
            identity BLOB PRIMARY KEY, payload BLOB NOT NULL,
            checksum BLOB NOT NULL, used INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS artifacts_recency ON artifacts(used, identity);",
            )
            .ok()?;
        Some(Self {
            connection: Mutex::new(connection),
            revision: revision.to_vec(),
            max_entries,
            max_bytes,
        })
    }

    /// Reuses only the exact revision, context and source bytes. Publication
    /// requires lossless serialization; producer errors are never retained.
    pub fn get_or_try_insert<T, E>(
        &self,
        context: &[u8],
        source: &[u8],
        produce: impl FnOnce() -> Result<T, E>,
    ) -> Result<(T, CacheStatus), E>
    where
        T: Serialize + DeserializeOwned + PartialEq,
    {
        self.get_or_try_insert_validated(context, source, |_| true, produce)
    }

    /// Revalidate inputs discovered while producing an artifact. Both callbacks
    /// run outside the database lock and may consult the same cache.
    pub fn get_or_try_insert_validated<T, E>(
        &self,
        context: &[u8],
        source: &[u8],
        accept: impl FnOnce(&T) -> bool,
        produce: impl FnOnce() -> Result<T, E>,
    ) -> Result<(T, CacheStatus), E>
    where
        T: Serialize + DeserializeOwned + PartialEq,
    {
        let mut digest = Sha256::new();
        for field in [SCHEMA.as_bytes(), self.revision.as_slice(), context, source] {
            digest.update((field.len() as u64).to_le_bytes());
            digest.update(field);
        }
        let key: Key = digest.finalize().into();
        if let Some(value) = self.load(&key).filter(accept) {
            return Ok((value, CacheStatus::Hit));
        }
        let value = produce()?;
        let mut encoded = LimitedBytes {
            bytes: Vec::new(),
            limit: self.max_bytes.min(MAX_ENTRY_BYTES),
        };
        if serde_json::to_writer(&mut encoded, &value).is_ok()
            && serde_json::from_slice::<T>(&encoded.bytes).is_ok_and(|decoded| decoded == value)
        {
            self.store(&key, &encoded.bytes);
        }
        Ok((value, CacheStatus::Miss))
    }

    fn load<T: DeserializeOwned>(&self, key: &Key) -> Option<T> {
        let limit = self.max_bytes.min(MAX_ENTRY_BYTES);
        let (payload, checksum): (Vec<u8>, Vec<u8>) = self.connection.lock().ok()?.query_row(
            "SELECT payload, checksum FROM artifacts WHERE identity = ?1 AND length(payload) <= ?2 AND length(checksum) = 32",
            params![key.as_slice(), i64::try_from(limit).ok()?], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional().ok()??;
        if artifact_checksum(key, &payload).as_slice() != checksum {
            return None;
        }
        let value = serde_json::from_slice(&payload).ok()?;
        if let Ok(connection) = self.connection.lock() {
            let _ = connection.execute(
                "UPDATE artifacts SET used = (SELECT coalesce(max(used), 0) + 1 FROM artifacts) WHERE identity = ?1",
                [key.as_slice()],
            );
        }
        Some(value)
    }

    fn store(&self, key: &Key, payload: &[u8]) {
        let Ok(mut connection) = self.connection.lock() else {
            return;
        };
        let Ok(transaction) = connection.transaction() else {
            return;
        };
        let checksum = artifact_checksum(key, payload);
        if transaction
            .execute(
                "INSERT OR REPLACE INTO artifacts(identity, payload, checksum, used)
             VALUES (?1, ?2, ?3, (SELECT coalesce(max(used), 0) + 1 FROM artifacts))",
                params![key.as_slice(), payload, checksum.as_slice()],
            )
            .is_err()
        {
            return;
        }
        loop {
            let Ok((entries, bytes)) = transaction.query_row(
                "SELECT count(*), coalesce(sum(length(payload)), 0) FROM artifacts",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            ) else {
                return;
            };
            if usize::try_from(entries).is_ok_and(|count| count <= self.max_entries)
                && usize::try_from(bytes).is_ok_and(|count| count <= self.max_bytes)
            {
                break;
            }
            if transaction.execute(
                "DELETE FROM artifacts WHERE identity = (SELECT identity FROM artifacts ORDER BY used, identity LIMIT 1)", [],
            ).is_err() { return; }
        }
        let _ = transaction.commit();
    }
}

fn artifact_checksum(key: &Key, payload: &[u8]) -> Key {
    let mut digest = Sha256::new();
    digest.update(key);
    digest.update(payload);
    digest.finalize().into()
}

#[cfg(test)]
#[path = "disk_test.rs"]
mod tests;
