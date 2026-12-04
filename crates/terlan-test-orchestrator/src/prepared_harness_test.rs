use super::*;
use crate::cargo_harness_admission;
use crate::test_orchestrator_test::{temporary_fixture, CargoFixture};
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn fixture() -> (CargoFixture, DeclaredHarness) {
    let root = temporary_fixture("prepared-harness");
    fs::create_dir(root.0.join("src")).unwrap();
    fs::write(root.0.join("src/lib.rs"), "// fixture\n").unwrap();
    fs::write(
        root.0.join("Cargo.toml"),
        "[package]\nname = \"terlan\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    fs::write(root.0.join("harness"), "fixture").unwrap();
    let artifact = json!({
        "reason": "compiler-artifact",
        "package_id": "fixture",
        "target": {"name": "terlan", "kind": ["lib"], "src_path": root.0.join("src/lib.rs")},
        "profile": {"test": true},
        "executable": root.0.join("harness"),
        "manifest_path": root.0.join("Cargo.toml")
    });
    let declaration = cargo_harness_admission::admit(&artifact, &root.0, control()).unwrap();
    (root, declaration)
}

fn control() -> ProcessControl<'static> {
    ProcessControl::new(Duration::from_secs(5))
}

#[test]
fn prepared_declaration_round_trips_without_cargo() {
    let (root, declaration) = fixture();
    let evidence = root.0.join("prepared.json");
    publish(&evidence, &declaration).unwrap();

    assert_eq!(
        restore(&evidence, &root.0, control()).unwrap().json(),
        declaration.json()
    );
}

#[test]
fn prepared_declaration_rejects_missing_empty_and_changed_inputs() {
    let (root, declaration) = fixture();
    let evidence = root.0.join("prepared.json");
    assert!(restore(&evidence, &root.0, control()).is_err());
    fs::write(&evidence, []).unwrap();
    assert!(restore(&evidence, &root.0, control()).is_err());
    publish(&evidence, &declaration).unwrap();
    fs::write(
        root.0.join("Cargo.toml"),
        "[package]\nname = \"terlan\"\nversion = \"0.0.1\"\n",
    )
    .unwrap();
    assert!(restore(&evidence, &root.0, control()).is_err());

    let oversized = PathBuf::from(&evidence);
    fs::write(&oversized, vec![b'x'; MAX_EVIDENCE_BYTES as usize + 1]).unwrap();
    assert!(restore(&oversized, &root.0, control()).is_err());
}
