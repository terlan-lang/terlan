use std::collections::{BTreeMap, BTreeSet};

use super::migration::{
    is_valid_migration_name, migration_engine_inputs, LoadedMigration, MigrationDiagnostic,
    MigrationEngineInput,
};
use crate::is_valid_sha256_hex;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

/// Applied migration history row.
///
/// Inputs:
/// - Produced by a migration-history database reader.
///
/// Output:
/// - `version`: migration timestamp recorded as applied.
/// - `name`: descriptive migration name recorded as applied.
/// - `checksum`: full-file SHA-256 checksum recorded when applied.
/// - `applied_at`: canonical RFC 3339 UTC timestamp recorded by Postgres.
///
/// Transformation:
/// - Gives the pure status comparator a database-independent shape so tests
///   can lock applied/pending/missing/mismatch semantics independently from
///   live Postgres access.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct AppliedMigration {
    pub version: String,
    pub name: String,
    pub checksum: String,
    pub applied_at: String,
}

/// Migration status entry.
///
/// Inputs:
/// - Produced by `migration_status` from loaded local files and applied
///   migration history.
///
/// Output:
/// - `version`: migration timestamp.
/// - `name`: descriptive migration name.
/// - `checksum`: full-file SHA-256 checksum.
/// - `state`: current status classification.
///
/// Transformation:
/// - Captures the stable status row shape used by both filesystem-only and
///   database-backed status reporting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStatusEntry {
    pub version: String,
    pub name: String,
    pub checksum: String,
    pub applied_at: Option<String>,
    pub state: MigrationStatusState,
}

/// Migration status state.
///
/// Inputs:
/// - Produced by status comparison code.
///
/// Output:
/// - Stable status variants for local and history comparison.
///
/// Transformation:
/// - Defines the status vocabulary independently from command formatting and
///   database execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationStatusState {
    Applied,
    ChecksumMismatch,
    Missing,
    NameMismatch,
    OutOfOrder,
    Pending,
}

impl MigrationStatusState {
    /// Returns the stable CLI label for this status state.
    ///
    /// Inputs:
    /// - `self`: migration status state.
    ///
    /// Output:
    /// - Lowercase status label for human and script-readable command output.
    ///
    /// Transformation:
    /// - Keeps status text centralized so later database-backed states can be
    ///   added without duplicating string literals across command rendering.
    pub fn label(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::ChecksumMismatch => "checksum-mismatch",
            Self::Missing => "missing",
            Self::NameMismatch => "name-mismatch",
            Self::OutOfOrder => "out-of-order",
            Self::Pending => "pending",
        }
    }
}

/// Converts one database history row into an applied migration.
///
/// Inputs:
/// - `version`: timestamp string read from the migration-history table.
/// - `name`: descriptive migration name read from the table.
/// - `checksum`: full-file SHA-256 checksum read from the table.
/// - `applied_at`: canonical RFC 3339 UTC timestamp read from the table.
///
/// Output:
/// - `Ok(AppliedMigration)` when row values satisfy Terlan's migration
///   metadata contract.
/// - `Err(MigrationDiagnostic)` when database history contains invalid data.
///
/// Transformation:
/// - Reuses the same timestamp/name/checksum invariants as local migration
///   discovery so database-backed status cannot trust malformed history rows.
pub fn applied_migration_from_history_row(
    version: &str,
    name: &str,
    checksum: &str,
    applied_at: &str,
) -> Result<AppliedMigration, MigrationDiagnostic> {
    if version.len() != 14 || !version.chars().all(|character| character.is_ascii_digit()) {
        return Err(diagnostic(
            1,
            "migration history version must use fourteen digits",
        ));
    }
    if !is_valid_migration_name(name) {
        return Err(diagnostic(
            1,
            "migration history name must be snake_case letters, digits, and underscores",
        ));
    }
    if !is_valid_sha256_hex(checksum) {
        return Err(diagnostic(
            1,
            "migration history checksum must be SHA-256 lowercase hex",
        ));
    }
    let timestamp = OffsetDateTime::parse(applied_at, &Rfc3339).map_err(|_| {
        diagnostic(
            1,
            "migration history applied_at must be an RFC 3339 timestamp",
        )
    })?;
    if timestamp.offset() != time::UtcOffset::UTC || !applied_at.ends_with('Z') {
        return Err(diagnostic(
            1,
            "migration history applied_at must use UTC offset `Z`",
        ));
    }

    Ok(AppliedMigration {
        version: version.to_string(),
        name: name.to_string(),
        checksum: checksum.to_string(),
        applied_at: applied_at.to_string(),
    })
}

/// Returns whether local migration identity matches one applied history row.
pub fn migration_matches_applied(name: &str, checksum: &str, applied: &AppliedMigration) -> bool {
    applied.name == name && applied.checksum == checksum
}

/// Selects migration-engine inputs that still need execution.
///
/// Inputs:
/// - `loaded`: validated local migration files in deterministic order.
/// - `applied`: validated migration-history rows loaded from the database.
///
/// Output:
/// - Pending migration-engine inputs when history is compatible with local
///   files.
/// - `Err(MigrationDiagnostic)` when history contains missing or mismatched
///   migrations that must be resolved before executing more SQL.
///
/// Transformation:
/// - Reuses the status comparator to skip already-applied migrations, preserve
///   deterministic pending order, and convert unsafe history states into
///   adapter-blocking diagnostics before a live database transaction starts.
pub fn pending_migration_engine_inputs(
    loaded: &[LoadedMigration],
    applied: &[AppliedMigration],
) -> Result<Vec<MigrationEngineInput>, MigrationDiagnostic> {
    pending_migration_inputs(&migration_engine_inputs(loaded), applied)
}

/// Revalidates the complete local execution inputs against current database history.
/// Call after acquiring the adapter's lock so previously applied files are checked too.
pub fn pending_migration_inputs(
    inputs: &[MigrationEngineInput],
    applied: &[AppliedMigration],
) -> Result<Vec<MigrationEngineInput>, MigrationDiagnostic> {
    let inputs_by_version = inputs
        .iter()
        .map(|input| (input.version.clone(), input))
        .collect::<BTreeMap<_, _>>();
    let mut pending = Vec::new();

    for status in migration_input_status(inputs, applied) {
        match status.state {
            MigrationStatusState::Applied => {}
            MigrationStatusState::Pending => {
                let Some(input) = inputs_by_version.get(&status.version) else {
                    return Err(diagnostic(
                        1,
                        "pending migration has no local execution input",
                    ));
                };
                pending.push((*input).clone());
            }
            MigrationStatusState::Missing => {
                return Err(diagnostic(
                    1,
                    migration_missing_file_message(&status.version),
                ));
            }
            MigrationStatusState::ChecksumMismatch => {
                return Err(diagnostic(
                    1,
                    migration_checksum_mismatch_message(&status.version),
                ));
            }
            MigrationStatusState::NameMismatch => {
                return Err(diagnostic(
                    1,
                    migration_name_mismatch_message(&status.version),
                ));
            }
            MigrationStatusState::OutOfOrder => {
                return Err(diagnostic(
                    1,
                    migration_out_of_order_message(&status.version),
                ));
            }
        }
    }

    Ok(pending)
}

/// Builds migration status entries from local files and applied history.
///
/// Inputs:
/// - `loaded`: validated, checksummed migration files in deterministic order.
/// - `applied`: migration-history rows loaded from a database or fixture.
///
/// Output:
/// - `MigrationStatusEntry` rows sorted by version.
///
/// Transformation:
/// - Compares local migration files with applied history by version and
///   checksum. Matching rows are `Applied`, local-only rows are `Pending`,
///   history-only rows are `Missing`, local gaps before a compatible applied
///   migration are `OutOfOrder`, and changed checksums/names have distinct
///   mismatch states.
pub fn migration_status(
    loaded: &[LoadedMigration],
    applied: &[AppliedMigration],
) -> Vec<MigrationStatusEntry> {
    migration_input_status(&migration_engine_inputs(loaded), applied)
}

fn migration_input_status(
    inputs: &[MigrationEngineInput],
    applied: &[AppliedMigration],
) -> Vec<MigrationStatusEntry> {
    let local_by_version = inputs
        .iter()
        .map(|migration| (migration.version.as_str(), migration))
        .collect::<BTreeMap<_, _>>();
    let applied_by_version = applied
        .iter()
        .map(|migration| (migration.version.as_str(), migration))
        .collect::<BTreeMap<_, _>>();
    let latest_compatible_applied_version = local_by_version
        .iter()
        .filter_map(|(version, local)| {
            applied_by_version
                .get(version)
                .filter(|history| migration_matches_applied(&local.name, &local.checksum, history))
                .map(|_| *version)
        })
        .max();
    let versions = local_by_version
        .keys()
        .chain(applied_by_version.keys())
        .copied()
        .collect::<BTreeSet<_>>();

    versions
        .into_iter()
        .map(|version| {
            match (
                local_by_version.get(version),
                applied_by_version.get(version),
            ) {
                (Some(local), Some(history)) => {
                    let state = if local.name != history.name {
                        MigrationStatusState::NameMismatch
                    } else if local.checksum != history.checksum {
                        MigrationStatusState::ChecksumMismatch
                    } else {
                        MigrationStatusState::Applied
                    };
                    MigrationStatusEntry {
                        version: local.version.clone(),
                        name: local.name.clone(),
                        checksum: local.checksum.clone(),
                        applied_at: Some(history.applied_at.clone()),
                        state,
                    }
                }
                (Some(local), None) => {
                    let state = if latest_compatible_applied_version
                        .is_some_and(|applied_version| version < applied_version)
                    {
                        MigrationStatusState::OutOfOrder
                    } else {
                        MigrationStatusState::Pending
                    };
                    MigrationStatusEntry {
                        version: local.version.clone(),
                        name: local.name.clone(),
                        checksum: local.checksum.clone(),
                        applied_at: None,
                        state,
                    }
                }
                (None, Some(history)) => MigrationStatusEntry {
                    version: history.version.clone(),
                    name: history.name.clone(),
                    checksum: history.checksum.clone(),
                    applied_at: Some(history.applied_at.clone()),
                    state: MigrationStatusState::Missing,
                },
                (None, None) => unreachable!("version set is built from local and applied maps"),
            }
        })
        .collect()
}

/// Formats the stable missing local migration-file diagnostic.
pub fn migration_missing_file_message(version: &str) -> String {
    format!(
        "error[db.migration.file_missing]: Database history migration `{version}` has no local migration file."
    )
}

/// Formats the stable applied migration checksum diagnostic.
pub fn migration_checksum_mismatch_message(version: &str) -> String {
    format!(
        "error[db.migration.checksum_mismatch]: Local migration `{version}` does not match its applied checksum."
    )
}

/// Formats the stable applied migration name diagnostic.
pub fn migration_name_mismatch_message(version: &str) -> String {
    format!(
        "error[db.migration.name_mismatch]: Local migration `{version}` does not match its applied name."
    )
}

/// Formats the stable out-of-order migration-history diagnostic.
pub fn migration_out_of_order_message(version: &str) -> String {
    format!(
        "error[db.migration.out_of_order]: Database history contains a later applied migration before local migration `{version}`."
    )
}

/// Builds a migration status/history diagnostic.
///
/// Inputs:
/// - `line`: one-based source line number for compatibility with migration
///   diagnostics.
/// - `message`: stable diagnostic message.
///
/// Output:
/// - `MigrationDiagnostic` containing both fields.
///
/// Transformation:
/// - Allocates the message once at the status/history boundary.
fn diagnostic(line: usize, message: impl Into<String>) -> MigrationDiagnostic {
    MigrationDiagnostic {
        line,
        message: message.into(),
    }
}
