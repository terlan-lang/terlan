use super::*;
use crate::test_orchestrator_test::temporary_fixture;
use std::fs;
use std::path::Path;
use std::time::Duration;
use terlan_process_owner::ProcessControl;

fn source_snapshot(global: &str, phase: &str) -> crate::source_inventory::SourceSnapshot {
    crate::source_inventory::SourceSnapshot {
        sha256: global.repeat(64),
        phase_receipt_sha256: phase.repeat(64),
        files: 1,
        bytes: 1,
        covered_paths: Default::default(),
    }
}

fn executable(root: &Path, name: &str, contents: &str) -> std::path::PathBuf {
    let path = root.join(name);
    fs::write(&path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

#[test]
fn phase_receipts_bind_scoped_source_identity_not_unrelated_source_changes() {
    let mut inputs = ValidationInputs::default();
    inputs.source.before = Some(source_snapshot("a", "b"));
    let first = inputs.phase_receipt_identity().unwrap();
    inputs.source.before = Some(source_snapshot("c", "b"));
    assert_eq!(first, inputs.phase_receipt_identity().unwrap());
    inputs.source.before = Some(source_snapshot("c", "d"));
    assert_ne!(first, inputs.phase_receipt_identity().unwrap());
}

#[test]
fn phase_receipts_ignore_job_local_environment_observations() {
    let mut inputs = ValidationInputs::default();
    inputs.source.before = Some(source_snapshot("a", "b"));
    inputs.environment = serde_json::json!({
        "scope":"frozen-direct-child-environment-v1",
        "inherited_identity_sha256":"same",
        "test_identity_sha256":"same",
        "phases":[{"name":"first", "identity_sha256":"one"}],
    });
    let first = inputs.phase_receipt_identity().unwrap();
    inputs.environment["phases"] = serde_json::json!([
        {"name":"second", "identity_sha256":"two"},
        {"name":"third", "identity_sha256":"three"},
    ]);

    assert_eq!(first, inputs.phase_receipt_identity().unwrap());
    inputs.environment["test_identity_sha256"] = "changed".into();
    assert_eq!(first, inputs.phase_receipt_identity().unwrap());
}

#[test]
fn phase_receipt_identity_ignores_job_local_executable_linkage() {
    let fixture = temporary_fixture("validation-input-harness");
    let control = ProcessControl::new(Duration::from_secs(5));
    let first_driver = executable(&fixture.0, "first-driver", "first driver");
    let second_driver = executable(&fixture.0, "second-driver", "second driver");
    let first_harness = executable(&fixture.0, "first-harness", "first linkage");
    let second_harness = executable(&fixture.0, "second-harness", "second linkage");

    let mut first = ValidationInputs {
        executables: crate::executable_binding::ExecutableBinding::capture(
            &[("driver", first_driver)],
            control,
        )
        .unwrap(),
        ..Default::default()
    };
    first
        .executables
        .bind_harness(&first_harness, control)
        .unwrap();
    let mut second = ValidationInputs {
        executables: crate::executable_binding::ExecutableBinding::capture(
            &[("driver", second_driver)],
            control,
        )
        .unwrap(),
        ..Default::default()
    };
    second
        .executables
        .bind_harness(&second_harness, control)
        .unwrap();

    assert_eq!(
        first.phase_receipt_identity().unwrap(),
        second.phase_receipt_identity().unwrap()
    );
}
