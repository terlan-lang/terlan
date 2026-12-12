use std::{fs, path::Path};

use crate::commands::artifacts::{fingerprint, DependencyManifest};
use crate::support::test_fs;
use crate::terlan_syntax::cached_canonical_terlan_syntax_contract_identity;
use crate::CliState;

use super::source_roots::{cached_interface_is_current, prepare_source_root_interfaces};
use super::write_build_file;

fn cached_interface(cache: &Path, module: &str) -> Option<String> {
    crate::commands::interface_cache::read_interface(cache, module)
}

#[test]
fn interface_prepass_reuses_only_complete_current_binary_entries() {
    let root = test_fs::temp_dir("build_source_roots", "current_interface_cache");
    let source_root = root.join("src");
    let source_path = source_root.join("app/Dependency.terl");
    let cache_dir = root.join("cache");
    fs::create_dir_all(source_path.parent().expect("source parent"))
        .expect("create source directory");
    let source = "module app.Dependency.\n\npub value(): Int -> 1.\n";
    fs::write(&source_path, source).expect("write source");
    let state = CliState {
        incremental: true,
        cache_dir: Some(cache_dir.clone()),
        ..CliState::default()
    };

    prepare_source_root_interfaces(&source_root, &state).expect("prepare initial interface");
    assert!(!cached_interface_is_current(
        &source_root,
        &source_path,
        source,
        &cache_dir
    ));
    let interface_text = cached_interface(&cache_dir, "app.Dependency").expect("cached interface");
    let (_, interface) =
        crate::terlan_hir::parse_interface_text(&interface_text).expect("parse cached interface");
    let manifest = DependencyManifest {
        module: "app.Dependency".to_string(),
        syntax_contract_identity: cached_canonical_terlan_syntax_contract_identity()
            .expect("current syntax identity"),
        source_hash: fingerprint(source.as_bytes()),
        interface_hash: fingerprint(interface.to_terlan_interface_type_text().as_bytes()),
        interface_doc_hash: fingerprint(interface.to_terlan_interface_doc_text().as_bytes()),
        dependencies: Vec::new(),
    };
    crate::commands::interface_cache::publish(
        &cache_dir,
        &[crate::commands::interface_cache::InterfacePublication {
            module: "app.Dependency".to_string(),
            interface: interface.to_terlan_interface_text(),
            manifest: Some(manifest),
        }],
    )
    .expect("publish binary interface entry");
    assert!(cached_interface_is_current(
        &source_root,
        &source_path,
        source,
        &cache_dir
    ));

    crate::commands::interface_cache::publish(
        &cache_dir,
        &[crate::commands::interface_cache::InterfacePublication {
            module: "app.Dependency".to_string(),
            interface: "poisoned".to_string(),
            manifest: None,
        }],
    )
    .expect("poison interface");
    assert!(!cached_interface_is_current(
        &source_root,
        &source_path,
        source,
        &cache_dir
    ));
    prepare_source_root_interfaces(&source_root, &state).expect("repair poisoned interface");
    assert!(!cached_interface_is_current(
        &source_root,
        &source_path,
        source,
        &cache_dir
    ));

    let changed = "module app.Dependency.\n\npub value(): Int -> 2.\n";
    assert!(!cached_interface_is_current(
        &source_root,
        &source_path,
        changed,
        &cache_dir
    ));
    fs::remove_dir_all(root).expect("remove interface cache fixture");
}

#[test]
fn interface_prepass_failure_preserves_previous_binary_generation() {
    let directory = test_fs::TestDirectory::new("interfaces", "transactional_prepass");
    let root = directory.path().join("src");
    let cache = directory.path().join("cache");
    fs::create_dir_all(root.join("app")).expect("source layout");
    let stable = root.join("app/Alpha.terl");
    let final_module = root.join("app/Zulu.terl");
    fs::write(&stable, "module app.Alpha.\npub value(): Int -> 1.\n").expect("stable source");
    fs::write(&final_module, "module app.Zulu.\npub value(): Int -> 2.\n").expect("final source");
    let state = CliState {
        cache_dir: Some(cache.clone()),
        incremental: true,
        ..CliState::default()
    };
    prepare_source_root_interfaces(&root, &state).expect("initial interface generation");
    let alpha_interface = cached_interface(&cache, "app.Alpha").expect("alpha interface");
    let zulu_interface = cached_interface(&cache, "app.Zulu").expect("zulu interface");

    fs::write(
        &stable,
        "module app.Alpha.\npub value(): String -> \"changed\".\n",
    )
    .expect("changed source");
    fs::write(
        root.join("app/Middle.terl"),
        "module app.Middle.\npub value(): Int -> 3.\n",
    )
    .expect("new source");
    fs::write(&final_module, "module app.Zulu.\npub broken(: Int -> 2.\n").expect("invalid source");

    assert!(prepare_source_root_interfaces(&root, &state).is_err());
    assert_eq!(cached_interface(&cache, "app.Alpha"), Some(alpha_interface));
    assert_eq!(cached_interface(&cache, "app.Zulu"), Some(zulu_interface));
    assert!(cached_interface(&cache, "app.Middle").is_none());
}

#[test]
fn build_output_publication_is_atomic_and_incremental() {
    let root = tempfile::tempdir().expect("atomic output root");
    let target = root.path().join("artifact.bin");
    fs::write(&target, b"previous artifact").expect("seed artifact");

    write_build_file(&target, b"complete replacement", false).expect("replace artifact");
    write_build_file(&target, b"complete replacement", true).expect("reuse artifact");

    assert_eq!(
        fs::read(&target).expect("read artifact"),
        b"complete replacement"
    );
    assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 1);
}

#[test]
fn build_output_publication_failures_leave_no_partial_artifact() {
    let root = tempfile::tempdir().expect("failed output root");
    let target = root.path().join("artifact.bin");
    fs::create_dir(&target).expect("destination blocker");

    assert!(write_build_file(&target, b"partial artifact", false).is_err());
    assert!(target.is_dir());
    assert_eq!(fs::read_dir(root.path()).expect("read root").count(), 1);

    let missing_parent = root.path().join("missing/artifact.bin");
    assert!(write_build_file(&missing_parent, b"artifact", false).is_err());
    assert!(write_build_file(Path::new(""), b"artifact", false).is_err());
}
