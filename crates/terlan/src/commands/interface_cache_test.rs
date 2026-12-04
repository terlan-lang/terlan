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
