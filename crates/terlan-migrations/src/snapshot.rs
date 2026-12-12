//! Snapshot persistence and migration identity shared by database adapters.

use crate::schema::{prefixed_digest, DatabaseSchemaSnapshot};
use crate::MigrationEngineInput;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Returns the `schema.snapshot.json` path beside the migration directory.
pub fn default_snapshot_path(migration_directory: &Path) -> PathBuf {
    migration_directory
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("schema.snapshot.json")
}

/// Writes a snapshot atomically enough to avoid leaving a partial cache file.
pub fn write_schema_snapshot(path: &Path, snapshot: &DatabaseSchemaSnapshot) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| {
        format!(
            "cannot create schema snapshot directory `{}`: {error}",
            parent.display()
        )
    })?;
    let text = serde_json::to_string_pretty(snapshot)
        .map_err(|error| format!("cannot serialize schema snapshot: {error}"))?;
    let temporary = temporary_snapshot_path(path);
    fs::write(&temporary, format!("{text}\n")).map_err(|error| {
        format!(
            "cannot write schema snapshot `{}`: {error}",
            temporary.display()
        )
    })?;
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!(
            "cannot replace schema snapshot `{}`: {error}",
            path.display()
        )
    })
}

/// Checks a persisted snapshot against a newly captured database contract.
pub fn check_schema_snapshot(path: &Path, current: &DatabaseSchemaSnapshot) -> Result<(), String> {
    let persisted = DatabaseSchemaSnapshot::load(path)?;
    if persisted == *current {
        return Ok(());
    }
    if persisted.migration_snapshot_id == current.migration_snapshot_id
        && persisted.schema_fingerprint != current.schema_fingerprint
    {
        return Err(dirty_schema_message(path, &persisted, current));
    }
    Err(schema_snapshot_drift_message(path, &persisted, current))
}

fn dirty_schema_message(
    path: &Path,
    persisted: &DatabaseSchemaSnapshot,
    current: &DatabaseSchemaSnapshot,
) -> String {
    format!(
        "error[db.schema.dirty]: Schema at snapshot `{}` changed while migration identity {} remained unchanged: expected schema {}, found {}.",
        path.display(),
        persisted.migration_snapshot_id,
        persisted.schema_fingerprint,
        current.schema_fingerprint
    )
}

fn schema_snapshot_drift_message(
    path: &Path,
    persisted: &DatabaseSchemaSnapshot,
    current: &DatabaseSchemaSnapshot,
) -> String {
    format!(
        "error[db.snapshot.drift]: Schema snapshot `{}` is stale: expected migrations {} and schema {}, found migrations {} and schema {}.",
        path.display(),
        persisted.migration_snapshot_id,
        persisted.schema_fingerprint,
        current.migration_snapshot_id,
        current.schema_fingerprint
    )
}

/// Hashes ordered migration versions, names, and checksums with a versioned domain prefix.
pub fn migration_snapshot_id(migrations: &[MigrationEngineInput]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"terlan.migration-snapshot.v1\0");
    for migration in migrations {
        hasher.update(migration.version.as_bytes());
        hasher.update([0]);
        hasher.update(migration.name.as_bytes());
        hasher.update([0]);
        hasher.update(migration.checksum.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    prefixed_digest(&digest)
}

fn temporary_snapshot_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("schema.snapshot.json");
    path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()))
}
