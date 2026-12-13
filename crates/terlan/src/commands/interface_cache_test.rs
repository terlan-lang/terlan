use tempfile::tempdir;

use super::{publish, read_interface, read_manifest, InterfacePublication};
use crate::commands::artifacts::DependencyManifest;
use crate::validation::phase_manifest::current_syntax_contract_identity;

#[test]
fn compiler_manifest_round_trips_through_shared_storage() {
    let root = tempdir().unwrap();
    let manifest = DependencyManifest {
        module: "app.Main".to_string(),
        syntax_contract_identity: current_syntax_contract_identity().unwrap(),
        source_hash: u64::MAX,
        interface_hash: 2,
        interface_doc_hash: 3,
        dependencies: vec![("std.core.Int".to_string(), 4)],
    };
    publish(
        root.path(),
        &[InterfacePublication {
            module: "app.Main".to_string(),
            interface: "module app.Main.".to_string(),
            manifest: Some(manifest.clone()),
        }],
    )
    .unwrap();

    assert_eq!(
        read_interface(root.path(), "app.Main").as_deref(),
        Some("module app.Main.")
    );
    assert_eq!(read_manifest(root.path(), "app.Main"), Some(manifest));
}

#[test]
fn foreign_frontend_evidence_cannot_skip_a_source_check() {
    use terlan_storage::interface_cache as storage;

    let root = tempdir().unwrap();
    let module = "app.Main";
    let identity = current_syntax_contract_identity().unwrap();
    for prefix in ["", "checked-v1:same-version:other-frontend:policy:"] {
        let manifest = storage::Manifest {
            syntax_schema: identity.schema.clone(),
            syntax_algorithm: identity.fingerprint_algorithm.clone(),
            syntax_fingerprint: format!("{prefix}{}", identity.fingerprint),
            source_hash: 1,
            interface_hash: 2,
            interface_doc_hash: 3,
            dependencies: vec![],
        };
        storage::publish(
            root.path(),
            &[storage::Publication {
                module: module.to_owned(),
                interface: b"module app.Main.".to_vec(),
                manifest: Some(manifest),
            }],
        )
        .unwrap();
        assert!(storage::read_manifest(root.path(), module).is_some());
        assert!(read_manifest(root.path(), module).is_none());
    }
}
