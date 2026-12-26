//! Shared, deterministic database schema evidence.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const DATABASE_SCHEMA_SNAPSHOT_SCHEMA: &str = "terlan.db-schema-snapshot.v1";

/// Canonical schema snapshot persisted beside project migrations.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSchemaSnapshot {
    pub schema: String,
    pub database_product: String,
    pub migration_snapshot_id: String,
    pub schema_fingerprint: String,
    pub relations: Vec<SchemaRelation>,
    pub enums: Vec<SchemaEnum>,
    /// Opaque catalog evidence supplied and interpreted by the selected verifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_metadata: Option<serde_json::Value>,
}

/// One user-visible table or view.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaRelation {
    pub schema: String,
    pub name: String,
    pub kind: String,
    pub columns: Vec<SchemaColumn>,
    pub constraints: Vec<SchemaConstraint>,
    pub indexes: Vec<SchemaIndex>,
}

/// One relation column with database-authoritative type/nullability metadata.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaColumn {
    pub name: String,
    pub ordinal: i64,
    pub data_type: String,
    pub user_type_schema: String,
    pub user_type_name: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub identity: bool,
    pub identity_generation: Option<String>,
    pub generated: bool,
    pub generation_expression: Option<String>,
}

impl SchemaColumn {
    /// Returns the qualified database type identity captured by the snapshot.
    pub fn qualified_database_type(&self) -> String {
        format!("{}.{}", self.user_type_schema, self.user_type_name)
    }
}

/// One canonical Postgres constraint definition.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaConstraint {
    pub name: String,
    pub kind: String,
    pub definition: String,
}

/// One canonical Postgres index definition.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaIndex {
    pub name: String,
    pub definition: String,
}

/// One user-defined Postgres enum and its ordered labels.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaEnum {
    pub schema: String,
    pub name: String,
    pub labels: Vec<String>,
}

impl DatabaseSchemaSnapshot {
    /// Loads and verifies one persisted schema snapshot.
    pub fn load(path: &Path) -> Result<Self, terlan_runtime_abi::BoundaryError> {
        let text = fs::read_to_string(path).map_err(|error| {
            terlan_runtime_abi::BoundaryError::sourced(
                terlan_runtime_abi::ErrorDomain::CompilerPhase,
                "db.snapshot.read",
                "DatabaseSchemaSnapshot::load",
                format!(
                    "error[db.snapshot.read]: Cannot read schema snapshot `{}`: {error}.",
                    path.display()
                ),
                error,
            )
        })?;
        let snapshot = serde_json::from_str::<Self>(&text).map_err(|error| {
            database_schema_error(
                "DatabaseSchemaSnapshot::load",
                snapshot_corrupt_message(path, &format!("malformed JSON: {error}")),
            )
        })?;
        snapshot.validate_integrity(path)?;
        Ok(snapshot)
    }

    /// Finds and loads the nearest project schema snapshot for a source file.
    pub fn discover_for_source(
        source_path: &Path,
    ) -> Result<Option<Self>, terlan_runtime_abi::BoundaryError> {
        let start = if source_path.is_dir() {
            source_path
        } else {
            source_path.parent().unwrap_or_else(|| Path::new("."))
        };
        for ancestor in start.ancestors() {
            let candidates = [
                ancestor.join("db/schema.snapshot.json"),
                ancestor.join("schema.snapshot.json"),
            ];
            let present = candidates
                .iter()
                .filter(|candidate| candidate.is_file())
                .collect::<Vec<_>>();
            match present.as_slice() {
                [] => {}
                [path] => return Self::load(path).map(Some),
                _ => {
                    return Err(database_schema_error(
                        "DatabaseSchemaSnapshot::discover_for_source",
                        format!(
                            "error[db.snapshot.ambiguous]: Multiple schema snapshots are visible from `{}`: `{}` and `{}`.",
                            source_path.display(),
                            candidates[0].display(),
                            candidates[1].display()
                        ),
                    ));
                }
            }
        }
        Ok(None)
    }

    /// Returns one exact schema relation.
    pub fn relation(&self, schema: &str, name: &str) -> Option<&SchemaRelation> {
        self.relations
            .iter()
            .find(|relation| relation.schema == schema && relation.name == name)
    }

    /// Checks the snapshot schema version, database product, and content fingerprint.
    /// The supplied path identifies the snapshot in validation diagnostics.
    pub fn validate_integrity(&self, path: &Path) -> Result<(), terlan_runtime_abi::BoundaryError> {
        if self.schema != DATABASE_SCHEMA_SNAPSHOT_SCHEMA {
            return Err(database_schema_error(
                "DatabaseSchemaSnapshot::validate_integrity",
                unsupported_snapshot_contract_message(path, "schema version"),
            ));
        }
        if self.database_product != "PostgreSQL" {
            return Err(database_schema_error(
                "DatabaseSchemaSnapshot::validate_integrity",
                unsupported_snapshot_contract_message(path, "database product"),
            ));
        }
        let actual = schema_fingerprint(
            &self.relations,
            &self.enums,
            self.provider_metadata.as_ref(),
        )?;
        if self.schema_fingerprint != actual {
            return Err(database_schema_error(
                "DatabaseSchemaSnapshot::validate_integrity",
                snapshot_corrupt_message(
                    path,
                    "stored schema fingerprint does not match snapshot contents",
                ),
            ));
        }
        Ok(())
    }
}

/// Hashes the ordered definitions and any additional provider evidence.
/// Serialization failures retain a typed database-snapshot boundary error.
pub fn schema_fingerprint(
    relations: &[SchemaRelation],
    enums: &[SchemaEnum],
    provider_metadata: Option<&serde_json::Value>,
) -> Result<String, terlan_runtime_abi::BoundaryError> {
    let canonical = match provider_metadata {
        Some(metadata) => serde_json::to_vec(&(relations, enums, metadata)),
        None => serde_json::to_vec(&(relations, enums)),
    }
    .map_err(|error| {
        terlan_runtime_abi::BoundaryError::sourced(
            terlan_runtime_abi::ErrorDomain::CompilerPhase,
            "db.snapshot.canonicalize",
            "schema_fingerprint",
            format!("cannot canonicalize database schema: {error}"),
            error,
        )
    })?;
    let digest = Sha256::digest(canonical);
    Ok(prefixed_digest(&digest))
}

fn database_schema_error(
    operation: &'static str,
    rendered: String,
) -> terlan_runtime_abi::BoundaryError {
    terlan_runtime_abi::BoundaryError::message(
        terlan_runtime_abi::ErrorDomain::CompilerPhase,
        operation,
        rendered,
    )
}

/// Formats already computed digest bytes as lowercase hexadecimal prefixed by `sha256:`.
pub fn prefixed_digest(bytes: &[u8]) -> String {
    let digest = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("sha256:{digest}")
}

fn unsupported_snapshot_contract_message(path: &Path, field: &str) -> String {
    format!(
        "error[db.snapshot.unsupported_contract]: Schema snapshot `{}` uses an unsupported {field}.",
        path.display()
    )
}

fn snapshot_corrupt_message(path: &Path, reason: &str) -> String {
    format!(
        "error[db.snapshot.corrupt]: Schema snapshot `{}` is corrupt: {reason}.",
        path.display()
    )
}
