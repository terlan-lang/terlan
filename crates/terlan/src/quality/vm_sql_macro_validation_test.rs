use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{run_vm_sql_macro_validation, validate_database_evidence};

struct TestRepo {
    root: PathBuf,
}

impl TestRepo {
    fn new(name: &str) -> io::Result<Self> {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "terlan-vm-sql-validation-{name}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn write(&self, relative: &str, text: &str) -> io::Result<()> {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)
    }

    fn write_complete_fixture(&self) -> io::Result<()> {
        let digest = format!("sha256:{}", "a".repeat(64));
        self.write(
            "target/quality/vm-db-migration-live-evidence.json",
            &serde_json::json!({
                "schema": "terlan.vm-db-migration-live-evidence.v2",
                "package_verifier_abi": "sql_analyze",
                "package_verifier_fingerprint": digest,
                "migration_snapshot_id": digest,
                "schema_fingerprint": digest,
                "replay_migration_snapshot_id": digest,
                "replay_schema_fingerprint": digest,
                "schema_drift_rejected": true,
                "live_sql_compiler_contract": true,
                "live_sql_parameter_order": true,
                "live_sql_typed_row_decode": true
            })
            .to_string(),
        )
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn static_validation_writes_honest_deterministic_report() {
    let repo = TestRepo::new("complete").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");

    let summary = run_vm_sql_macro_validation(repo.root()).expect("quality gate");

    assert_eq!(summary.verifier_abi, "sql_analyze");
    assert_eq!(summary.validation_contract_fingerprint.len(), 64);
    assert_eq!(summary.diagnostic_count, 19);
    let report = fs::read_to_string(summary.report_path).expect("report");
    assert!(report.contains("terlan.vm-sql-macro-validation.v1"));
    assert!(report.contains("\"validationMode\": \"postgres-live\""));
    assert!(report.contains("\"complete\": true"));
    assert!(report.contains("\"liveTypedRowDecode\": true"));
    assert!(report.contains("\"snapshotBackedSelectValidation\": true"));
    assert!(report.contains("\"snapshotBackedExactNullability\": true"));
}

#[test]
fn rejects_evidence_without_package_verification() {
    let repo = TestRepo::new("missing-package").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo
        .root()
        .join("target/quality/vm-db-migration-live-evidence.json");
    let mut evidence: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    evidence["package_verifier_abi"] = "compiler-parser".into();
    fs::write(path, evidence.to_string()).unwrap();
    let error = run_vm_sql_macro_validation(repo.root()).expect_err("must fail");
    assert!(error.contains("must identify package sql_analyze verification"));
}

#[test]
fn live_validation_rejects_unproven_runtime_contract() {
    let repo = TestRepo::new("unproven-live-runtime").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let evidence_path = repo
        .root()
        .join("target/quality/vm-db-migration-live-evidence.json");
    let mut evidence: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&evidence_path).expect("read evidence"))
            .expect("parse evidence");
    evidence["live_sql_typed_row_decode"] = serde_json::Value::Bool(false);
    fs::write(evidence_path, evidence.to_string()).expect("rewrite evidence");

    let error = run_vm_sql_macro_validation(repo.root()).expect_err("must fail");
    assert!(error.contains("live SQL typed row decoding was not proven"));
}

#[test]
fn live_validation_requires_real_schema_and_migration_identities() {
    let diagnostics = validate_database_evidence("postgres-live", None, Some("sha256:bad"));

    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics
        .iter()
        .any(|item| item.contains("schema fingerprint")));
    assert!(diagnostics
        .iter()
        .any(|item| item.contains("migration snapshot id")));
}

#[test]
fn live_validation_accepts_lowercase_sha256_identities() {
    let digest = format!("sha256:{}", "a".repeat(64));

    assert!(validate_database_evidence("postgres-live", Some(&digest), Some(&digest)).is_empty());
}

#[test]
fn static_validation_rejects_database_identity_claims() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let diagnostics = validate_database_evidence("compiler-static", Some(&digest), None);

    assert_eq!(
        diagnostics,
        ["compiler-static SQL validation must not claim database schema identities"]
    );
}
