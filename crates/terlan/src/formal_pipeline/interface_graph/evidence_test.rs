use super::*;
use crate::commands::interface_cache::{publish, InterfacePublication};

#[test]
fn validates_missing_shadowed_edited_and_removed_providers() {
    let dir = tempfile::tempdir().unwrap();
    let near = dir.path().join("src");
    std::fs::create_dir(&near).unwrap();
    let active = near.join("Use.terl");
    let name = "dep.Provider";
    let mut observed = Inputs::default();
    let mut lookup = SourceLookup::new(&active);
    observed.observe(name, provider(name, &mut lookup).as_ref());
    assert!(observed.providers_match(&active));
    for parent in [dir.path(), near.as_path()] {
        let folder = parent.join("dep");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("Provider.terl");
        std::fs::write(&path, "one").unwrap();
        assert!(!observed.providers_match(&active));
        observed.observe(name, provider(name, &mut lookup).as_ref());
        assert!(observed.providers_match(&active));
    }
    let path = near.join("dep/Provider.terl");
    std::fs::write(&path, "two").unwrap();
    assert!(!observed.providers_match(&active));
    observed.observe(name, provider(name, &mut lookup).as_ref());
    std::fs::remove_file(path).unwrap();
    assert!(!observed.providers_match(&active));
    observed.observe("../outside", None);
    assert!(!observed.providers_match(&active));
}

#[test]
fn warm_graph_requires_current_assets_sidecars_and_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("Use.terl");
    let asset = root.join("page.md");
    std::fs::write(&asset, "before").unwrap();
    let text = "module probe.Use.\nimport markdown \"./page.md\" as Page.\n";
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(text).unwrap();
    let hashes = collect_syntax_dependency_hashes(&syntax, &HashMap::new(), Some(&file), None);
    let previous = HashMap::from([(syntax.module_name.clone(), hashes)]);
    let local = [(file, text.to_owned(), syntax)];
    let open = || crate::formal_pipeline::source_artifacts::open(root).unwrap();
    let check = |manifests: &HashMap<String, Dependencies>, allow| {
        let cache = open();
        Directory {
            local: &local,
            dependencies: &[],
            cache_dir: root,
            cache: Some(&cache),
            identity: ([1; 32], [2; 32]),
        }
        .load(manifests, allow, "test", false)
        .is_some()
    };
    assert!(check(&previous, true));
    assert!(!check(&previous, true));
    assert!(check(&previous, false));
    assert!(check(&HashMap::new(), true));
    assert!(!check(&previous, true));
    std::fs::write(&asset, "after").unwrap();
    assert!(check(&previous, true));
    std::fs::write(&asset, "before").unwrap();
    assert!(!check(&previous, true));
    publish(
        root,
        &[InterfacePublication {
            module: "Extra".into(),
            interface: "module Extra.\n".into(),
            manifest: None,
        }],
    )
    .unwrap();
    assert!(check(&previous, true));
    assert!(!check(&previous, true));
}

#[test]
fn source_identity_frames_paths_and_content_in_inventory_order() {
    let hash = |pairs: &[(&str, &str)]| {
        let mut id = SourceDigest::default();
        for (path, text) in pairs {
            id.record(Path::new(path), text);
        }
        id.finish()
    };
    assert_ne!(hash(&[("a", "bc")]), hash(&[("ab", "c")]));
    assert_ne!(
        hash(&[("a", "b"), ("c", "d")]),
        hash(&[("c", "d"), ("a", "b")])
    );
}
