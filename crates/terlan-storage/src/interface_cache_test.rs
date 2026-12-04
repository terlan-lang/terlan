use std::fs;

use tempfile::tempdir;

use super::{
    path, publish, read_all_interfaces, read_interface, read_manifest, Manifest, Publication,
};

fn publication(module: &str, interface: &str, source_hash: u64) -> Publication {
    Publication {
        module: module.to_string(),
        interface: interface.as_bytes().to_vec(),
        manifest: Some(Manifest {
            syntax_schema: "syntax-v1".to_string(),
            syntax_algorithm: "sha256".to_string(),
            syntax_fingerprint: "abc".to_string(),
            source_hash,
            interface_hash: 2,
            interface_doc_hash: 3,
            dependencies: vec![("std.core.Int".to_string(), u64::MAX)],
        }),
    }
}

#[test]
fn one_artifact_round_trips() {
    let root = tempdir().unwrap();
    publish(
        root.path(),
        &[publication("app.Main", "module app.Main.", 1)],
    )
    .unwrap();

    assert_eq!(
        read_interface(root.path(), "app.Main").unwrap(),
        b"module app.Main."
    );
    assert_eq!(
        read_manifest(root.path(), "app.Main").unwrap().source_hash,
        1
    );
    assert_eq!(read_all_interfaces(root.path()).len(), 1);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn invalid_batch_preserves_previous_generation() {
    let root = tempdir().unwrap();
    publish(root.path(), &[publication("app.Main", "old", 1)]).unwrap();
    let mut invalid = publication("app.Other", "new", 2);
    invalid.interface = vec![0; 16 * 1024 * 1024 + 1];

    assert!(publish(root.path(), &[publication("app.Main", "new", 3), invalid]).is_err());
    assert_eq!(read_interface(root.path(), "app.Main").unwrap(), b"old");
    assert!(read_interface(root.path(), "app.Other").is_none());
}

#[test]
fn interface_only_updates_preserve_or_invalidate_manifests() {
    let root = tempdir().unwrap();
    publish(root.path(), &[publication("app.Main", "stable", 7)]).unwrap();
    publish(
        root.path(),
        &[Publication {
            module: "app.Main".into(),
            interface: b"stable".to_vec(),
            manifest: None,
        }],
    )
    .unwrap();
    assert_eq!(
        read_manifest(root.path(), "app.Main").unwrap().source_hash,
        7
    );

    publish(
        root.path(),
        &[Publication {
            module: "app.Main".into(),
            interface: b"changed".to_vec(),
            manifest: None,
        }],
    )
    .unwrap();
    assert!(read_manifest(root.path(), "app.Main").is_none());
}

#[test]
fn corrupt_artifact_is_a_cache_miss() {
    let root = tempdir().unwrap();
    fs::write(path(root.path()), b"not sqlite").unwrap();
    assert!(read_interface(root.path(), "app.Main").is_none());
    assert!(read_manifest(root.path(), "app.Main").is_none());
    assert!(read_all_interfaces(root.path()).is_empty());
}
