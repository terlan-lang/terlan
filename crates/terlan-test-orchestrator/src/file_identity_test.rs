use super::hash_file;
use sha2::Sha256;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use terlan_process_owner::ProcessControl;

#[test]
fn missing_file_diagnostic_identifies_the_exact_input() {
    let path = PathBuf::from(format!(
        "/missing-terlan-input-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let error = hash_file(
        &path,
        &mut Sha256::default(),
        1024,
        ProcessControl::new(Duration::from_secs(1)),
        Instant::now(),
    )
    .expect_err("missing input must fail identity admission");

    assert_eq!(error.outcome, "input-identity-failed");
    assert!(error.detail.contains(path.to_str().unwrap()));
    assert!(error.detail.contains("No such file"));
}

#[test]
fn replacement_during_hashing_names_the_changed_input_and_fails_closed() {
    let fixture = crate::test_orchestrator_test::temporary_fixture("replaced-input");
    let path = fixture.0.join("program");
    let replacement = fixture.0.join("replacement");
    std::fs::write(&path, "original").unwrap();
    std::fs::write(&replacement, "replacement").unwrap();
    let error = super::visit_file(
        &path,
        &mut Sha256::default(),
        None,
        super::ReadBounds {
            budget: 1024,
            control: ProcessControl::new(Duration::from_secs(5)),
            started: Instant::now(),
        },
        true,
        |_| std::fs::rename(&replacement, &path).unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.outcome, "input-identity-failed");
    assert!(error.detail.contains(path.to_str().unwrap()));
    assert!(error.detail.contains("input changed while being hashed"));
}
