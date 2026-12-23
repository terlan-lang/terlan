use crate::compiler::native_ir::{NativeExpr, NativeFunction, NativeType};

use super::*;

/// Keeps cache/provenance backend identity aligned with every pinned Cranelift crate.
#[test]
fn native_backend_identity_matches_all_cranelift_dependency_pins() {
    let manifest: serde_json::Value = toml::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/Cargo.toml"
    )))
    .expect("parse compiler dependencies");
    let version = DIRECT_AOT_BACKEND
        .strip_prefix("cranelift-")
        .expect("Cranelift backend identity");
    for name in [
        "cranelift-codegen",
        "cranelift-frontend",
        "cranelift-module",
        "cranelift-native",
        "cranelift-object",
    ] {
        assert_eq!(
            manifest["dependencies"][name]["version"],
            format!("={version}"),
            "{name} must match the backend identity"
        );
    }
}

fn module(name: &str, value: i64) -> NativeModule {
    NativeModule {
        name: name.to_string(),
        functions: vec![NativeFunction {
            export_id: value as u64 + 100,
            name: "value".to_string(),
            public: true,
            arity: 0,
            source_module: name.to_string(),
            source_function: "value".to_string(),
            source_arity: 0,
            callable_captures: Vec::new(),
            params: Vec::new(),
            return_type: NativeType::Int,
            body: NativeExpr::Int(value),
        }],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[test]
fn application_abi_invalidates_units_when_a_sibling_export_changes() {
    let original = vec![module("app.First", 1), module("app.Second", 2)];
    let same = vec![module("app.First", 1), module("app.Second", 2)];
    let changed_sibling = vec![module("app.First", 1), module("app.Second", 3)];

    assert_eq!(
        NativeUnitPlan::new(&original).unwrap().abi_fingerprints()[0],
        NativeUnitPlan::new(&same).unwrap().abi_fingerprints()[0]
    );
    assert_ne!(
        NativeUnitPlan::new(&original).unwrap().abi_fingerprints()[0],
        NativeUnitPlan::new(&changed_sibling)
            .unwrap()
            .abi_fingerprints()[0]
    );
}

#[test]
fn body_edits_rebuild_only_the_owner_and_match_clean_objects() {
    for policy in [
        NativeCodegenPolicy::Development,
        NativeCodegenPolicy::IncrementalRelease,
    ] {
        check_body_edit(policy);
    }
}

fn check_body_edit(policy: NativeCodegenPolicy) {
    let root = crate::support::test_fs::TestDirectory::new("native_units", "body_edit");
    let prepare = |modules: &[NativeModule]| {
        prepare_native_object_units(&root, "edit", modules, "host-fixture", policy)
            .unwrap()
            .paths
            .clone()
    };
    let mut modules = vec![module("app.First", 1), module("app.Second", 2)];
    let original = prepare(&modules);
    modules[1].functions[0].body = NativeExpr::Int(3);
    let edited = prepare(&modules);
    assert_eq!(original[0], edited[0]);
    assert_ne!(original[1], edited[1]);
    for (index, path) in edited.iter().enumerate() {
        let clean = NativeUnitPlan::new(&modules)
            .unwrap()
            .emit_module("edit", index, policy)
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), clean);
    }
    modules[1].atoms.push("extra".to_string());
    let renumbered = prepare(&modules);
    assert_ne!(renumbered[0], edited[0]);
    assert_ne!(renumbered[1], edited[1]);
    root.close();
}

#[test]
fn unrelated_managed_literal_is_absent_from_clean_object() {
    let mut modules = vec![module("app.First", 1), module("app.Second", 2)];
    modules[1].functions[0].return_type = NativeType::BytesRef;
    let emit = |modules: &[NativeModule]| {
        NativeUnitPlan::new(modules)
            .unwrap()
            .emit_module("edit", 0, NativeCodegenPolicy::Development)
            .unwrap()
    };
    modules[1].functions[0].body = NativeExpr::ManagedLiteral {
        encoded: vec![1, 2].into(),
    };
    let original = emit(&modules);
    modules[1].functions[0].body = NativeExpr::ManagedLiteral {
        encoded: vec![3, 4].into(),
    };
    assert_eq!(original, emit(&modules));
}

#[test]
fn mutual_tail_peer_changes_invalidate_embedded_bodies_only() {
    let tail = |function| NativeExpr::TailCall {
        function,
        args: vec![],
        yield_continuation_id: None,
    };
    let peer = |value| NativeExpr::If {
        clauses: vec![
            (NativeExpr::Bool(true), tail(0)),
            (NativeExpr::Bool(true), NativeExpr::Int(value)),
        ],
    };
    let mut modules = vec![
        module("app.First", 1),
        module("app.Second", 2),
        module("app.Other", 3),
    ];
    modules[0].functions[0].body = tail(1);
    modules[1].functions[0].body = peer(42);
    let before = NativeUnitPlan::new(&modules).unwrap().abi_fingerprints();
    modules[1].functions[0].body = peer(43);
    let after = NativeUnitPlan::new(&modules).unwrap().abi_fingerprints();
    assert_ne!(before[0], after[0]);
    assert_eq!(before[2], after[2]);
}

/// Application metadata is an object input even when the NativeIR is identical.
#[test]
fn module_cache_separates_application_identity_and_reuses_matching_objects() -> Result<(), String> {
    let root = crate::support::test_fs::TestDirectory::new("native_units", "application_identity");
    let natives = vec![module("fixture.Value", 1)];
    let policy = NativeCodegenPolicy::Development;
    let prepare = |application| {
        prepare_native_object_units(&root, application, &natives, "host-fixture", policy)
            .map_err(|error| format!("{error:?}"))
    };
    let first = prepare("first_application")?;
    let first_paths = first.paths.clone();
    let first_bytes = fs::read(&first_paths[0]).map_err(|error| error.to_string())?;
    drop(first);
    let renamed = prepare("renamed_application")?;
    assert_ne!(first_paths, renamed.paths);
    let expected = NativeUnitPlan::new(&natives)
        .unwrap()
        .emit_module("renamed_application", 0, policy)
        .map_err(|error| error.to_string())?;
    let renamed_bytes = fs::read(&renamed.paths[0]).map_err(|error| error.to_string())?;
    assert_eq!(renamed_bytes, expected);
    // ELF records the object name as a file symbol. Other formats may omit it.
    if cfg!(target_os = "linux") {
        assert_ne!(first_bytes, renamed_bytes);
    }
    let modified = fs::metadata(&renamed.paths[0])
        .and_then(|metadata| metadata.modified())
        .map_err(|error| error.to_string())?;
    let renamed_paths = renamed.paths.clone();
    drop(renamed);
    let warm = prepare("renamed_application")?;
    assert_eq!(warm.paths, renamed_paths);
    assert_eq!(
        fs::metadata(&renamed_paths[0])
            .and_then(|metadata| metadata.modified())
            .map_err(|error| error.to_string())?,
        modified
    );
    drop(warm);
    root.close();
    Ok(())
}

#[test]
fn optimized_objects_are_separate_from_development_and_serve_objects() {
    let root = crate::support::test_fs::TestDirectory::new("native_units", "release_policy");
    let modules = vec![module("app.First", 1), module("app.Second", 2)];
    let prepare = |policy| {
        let units =
            prepare_native_object_units(&root, "policies", &modules, "host-fixture", policy)
                .unwrap();
        assert!(!units
            .plan
            .emit_dispatch("policies", policy)
            .unwrap()
            .is_empty());
        units.paths.clone()
    };
    let optimized = prepare(NativeCodegenPolicy::Release.for_build(true));
    for policy in [NativeCodegenPolicy::Development, NativeCodegenPolicy::Serve] {
        assert!(prepare(policy).iter().all(|path| !optimized.contains(path)));
    }
    assert_eq!(optimized, prepare(NativeCodegenPolicy::IncrementalRelease));
    root.close();
}

/// Object symbol names can be prefixed by the target ABI. Match imports
/// against the definitions emitted by the same backend.
fn native_symbols(bytes: &[u8], imports: bool) -> Vec<String> {
    use object::{Object, ObjectSymbol};
    let object = object::File::parse(bytes).unwrap();
    let mut symbols = object
        .symbols()
        .filter(|symbol| symbol.is_undefined() == imports)
        .filter_map(|symbol| symbol.name().ok())
        .filter(|name| name.trim_start_matches('_').starts_with("terlan_native_"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    symbols.sort();
    symbols
}

#[test]
fn module_imports_follow_calls_and_completion_targets_at_application_indices() {
    let mut modules = vec![
        module("app.Entry", 1),
        module("app.Unused", 2),
        module("app.Callee", 3),
        module("$terlan.continuations.0", 4),
    ];
    modules[3].functions[0].arity = 1;
    modules[3].functions[0].params.push(NativeType::Int);
    modules[3].functions[0].body = NativeExpr::Param(0);
    modules[0].functions[0].body = NativeExpr::Let {
        bindings: vec![NativeExpr::Call {
            function: 2,
            args: vec![],
        }],
        body: Box::new(NativeExpr::CallThen {
            failure: None,
            function: 2,
            args: vec![],
            resumes: vec![],
            completion_continuation_id: 12,
            completion_function: Some(3),
            values: vec![],
        }),
    };
    let plan = NativeUnitPlan::new(&modules).unwrap();
    for policy in [
        NativeCodegenPolicy::Development,
        NativeCodegenPolicy::IncrementalRelease,
    ] {
        let objects = (0..modules.len())
            .map(|i| plan.emit_module("calls", i, policy).unwrap())
            .collect::<Vec<_>>();
        let definitions = objects
            .iter()
            .map(|bytes| {
                let names = native_symbols(bytes, false);
                assert_eq!(names.len(), 1);
                names[0].clone()
            })
            .collect::<Vec<_>>();
        let mut expected = definitions[2..].to_vec();
        expected.sort();
        assert_eq!(native_symbols(&objects[0], true), expected);
        for leaf in &objects[1..] {
            assert!(native_symbols(leaf, true).is_empty());
        }
        let dispatch = plan.emit_dispatch("calls", policy).unwrap();
        let mut visible = definitions[..3].to_vec();
        visible.sort();
        assert_eq!(native_symbols(&dispatch, true), visible);
    }
}

/// Metadata can be owned by a different module from the emitting body.
/// Moving or duplicating entries must preserve both object bytes and keys.
#[test]
fn native_units_share_canonical_atoms_and_layouts_across_modules() {
    use crate::runtime::native_image::managed::{
        encode_aggregate_layout, ManagedAggregateDescriptor, ManagedFieldType,
    };
    use std::sync::Arc;

    let descriptor = Arc::new(
        ManagedAggregateDescriptor::record(
            "app.Status",
            vec![("state".to_string(), ManagedFieldType::Atom)],
        )
        .unwrap(),
    );
    let layout: Arc<[u8]> = encode_aggregate_layout(&descriptor).unwrap().into();
    let mut modules = vec![module("app.Consumer", 1), module("app.Provider", 2)];
    modules[0].functions[0].return_type =
        NativeType::ManagedRef(descriptor.managed().semantic_id());
    modules[0].functions[0].body = NativeExpr::Construct {
        descriptor,
        encoded_layout: layout.clone(),
        fields: vec![NativeExpr::AtomLiteral("ready".into())],
    };
    modules[1].atoms = vec!["idle".into(), "ready".into()];
    modules[1].managed_layouts.push(layout.clone());
    let emit = |modules: &[NativeModule]| {
        let plan = NativeUnitPlan::new(modules).unwrap();
        plan.emit_module("status", 0, NativeCodegenPolicy::Development)
            .map(|object| (plan.abi_fingerprints(), object))
    };
    let original = emit(&modules).unwrap();
    modules[0].atoms = vec!["ready".into()];
    modules[0].managed_layouts.push(layout);
    assert_eq!(emit(&modules).unwrap(), original);
    modules[1].atoms.pop();
    modules[1].managed_layouts.clear();
    assert_eq!(emit(&modules).unwrap(), original);
    modules[1].atoms.clear();
    let renumbered = emit(&modules).unwrap();
    assert_ne!(renumbered.0, original.0);
    assert_ne!(renumbered.1, original.1);
    modules[0].atoms.clear();
    assert!(emit(&modules)
        .unwrap_err()
        .to_string()
        .contains("cranelift.atom_literal"));
    modules[0].atoms.push("ready".into());
    modules[0].managed_layouts.clear();
    assert!(emit(&modules)
        .unwrap_err()
        .to_string()
        .contains("cranelift.managed_layout_metadata"));
}
