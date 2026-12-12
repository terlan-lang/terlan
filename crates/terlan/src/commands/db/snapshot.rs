//! Snapshot persistence is shared tooling; PostgreSQL catalog capture belongs to the package.
#[cfg(test)]
use super::migration::MigrationEngineInput;
#[cfg(test)]
use crate::database_schema::{
    schema_fingerprint, DatabaseSchemaSnapshot, SchemaColumn, SchemaConstraint, SchemaEnum,
    SchemaIndex, SchemaRelation, DATABASE_SCHEMA_SNAPSHOT_SCHEMA,
};
#[cfg(test)]
use std::path::{Path, PathBuf};
pub(super) use terlan_migrations::snapshot::default_snapshot_path;
#[cfg(test)]
use terlan_migrations::snapshot::{
    check_schema_snapshot, migration_snapshot_id, write_schema_snapshot,
};
#[cfg(test)]
#[path = "snapshot_test.rs"]
mod snapshot_test;
