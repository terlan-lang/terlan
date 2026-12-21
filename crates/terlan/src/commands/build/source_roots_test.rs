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
        &terlan_storage::interface_cache::CheckedReader::open(&cache_dir).unwrap()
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
        &terlan_storage::interface_cache::CheckedReader::open(&cache_dir).unwrap()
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
        &terlan_storage::interface_cache::CheckedReader::open(&cache_dir).unwrap()
    ));
    prepare_source_root_interfaces(&source_root, &state).expect("repair poisoned interface");
    assert!(!cached_interface_is_current(
        &source_root,
        &source_path,
        source,
        &terlan_storage::interface_cache::CheckedReader::open(&cache_dir).unwrap()
    ));

    let changed = "module app.Dependency.\n\npub value(): Int -> 2.\n";
    assert!(!cached_interface_is_current(
        &source_root,
        &source_path,
        changed,
        &terlan_storage::interface_cache::CheckedReader::open(&cache_dir).unwrap()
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

#[test]
fn incremental_imports_resolve_each_current_inventory_and_edit() {
    use super::build_orchestration::source_root_entry_closure;
    use super::source_roots::SourceRootBuildUnit;
    let temp = tempfile::tempdir().unwrap();
    let root = |name: &str| SourceRootBuildUnit {
        path: temp.path().join(name),
        package_path: None,
    };
    let roots = [root("first"), root("second")];
    for unit in &roots {
        fs::create_dir_all(unit.path.join("app")).unwrap();
    }
    let state = CliState {
        incremental: true,
        cache_dir: Some(temp.path().join("cache")),
        ..CliState::default()
    };
    let entry = roots[0].path.join("app/Main.terl");
    let old = roots[0].path.join("app/One.terl");
    let moved = roots[1].path.join("app/One.terl");
    let new = roots[1].path.join("app/Two.terl");
    let load = || source_root_entry_closure(&roots, "app.Main", Some(&state));
    let imports = |name| format!("module app.Main. import app.{name}. pub value(): Int -> 1.");
    fs::write(&entry, imports("One")).unwrap();
    assert_eq!(load().unwrap(), std::slice::from_ref(&entry));
    fs::write(&old, "module app.One. pub value(): Int -> 1.").unwrap();
    assert_eq!(load().unwrap(), [entry.clone(), old.clone()]);
    fs::copy(&old, &moved).unwrap();
    assert!(load().is_err());
    fs::remove_file(&old).unwrap();
    assert_eq!(load().unwrap(), [entry.clone(), moved.clone()]);
    fs::write(&new, "module app.Two. pub value(): Int -> 2.").unwrap();
    fs::write(&entry, imports("Two")).unwrap();
    assert_eq!(load().unwrap(), [entry.clone(), new.clone()]);
    fs::write(&new, "module app.Two. pub broken(").unwrap();
    assert!(load().unwrap_err().contains("app.Two"));
    fs::write(&entry, imports("One")).unwrap();
    assert_eq!(load().unwrap(), [entry, moved]);
}

#[test]
fn source_summary_cache_keeps_layout_and_source_checks() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("src");
    let file = src.join("app/Data.terl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let cache = temp.path().join("cache");
    let state = CliState {
        incremental: true,
        cache_dir: Some(cache.clone()),
        ..CliState::default()
    };
    let publish = |root: &Path| {
        super::source_roots::prepare_source_interfaces(root, &state, vec![file.clone()])
    };
    fs::write(&file, "module app.Data. pub first(): Int -> 1.").unwrap();
    publish(&src).unwrap();
    assert!(cached_interface(&cache, "app.Data")
        .unwrap()
        .contains("first"));
    assert!(publish(temp.path()).is_err());
    fs::write(&file, "module app.Data. pub other(): Int -> 1.").unwrap();
    publish(&src).unwrap();
    let fresh = cached_interface(&cache, "app.Data").unwrap();
    assert!(fresh.contains("other") && !fresh.contains("first"));
    fs::write(&file, "module app.Data. pub malformed(").unwrap();
    assert!(publish(&src).is_err());
    assert_eq!(cached_interface(&cache, "app.Data").unwrap(), fresh);
}
