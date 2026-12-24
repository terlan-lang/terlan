use super::*;

/// A cached local provider must retain its canonical standard-library atom tags.
#[test]
fn scoped_loading_follows_cached_constructor_providers_to_atom_dependencies() {
    let root = tempfile::tempdir().unwrap();
    let sources = root.path().join("std/fixture");
    let cache = root.path().join(".terlan");
    std::fs::create_dir_all(&sources).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    let tags = include_str!("../../../../tests/fixtures/constructor-atom-alias/Tags.terl")
        .replace("fixture.Tags", "std.fixture.Tags");
    std::fs::write(sources.join("Tags.terl"), tags).unwrap();
    let provider = include_str!("../../../../tests/fixtures/constructor-atom-alias/State.terl")
        .replace("fixture.Tags", "std.fixture.Tags");
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(&provider).unwrap();
    let interface = crate::terlan_hir::syntax_module_output_to_interface(&syntax);
    crate::commands::interface_cache::publish_fixture(
        cache.join("fixture.State.typi"),
        interface.to_terlan_interface_text(),
    )
    .unwrap();
    crate::commands::interface_cache::publish_fixture(
        cache.join("unrelated.State.typi"),
        interface
            .to_terlan_interface_text()
            .replace("fixture.State", "unrelated.State"),
    )
    .unwrap();
    let consumer = crate::terlan_syntax::parse_module_as_syntax_output(include_str!(
        "../../../../tests/fixtures/constructor-atom-alias/StateTest.terl"
    ))
    .unwrap();
    let active = root.path().join("std/tests/StateTest.terl");
    let interfaces =
        load_external_interfaces_for_module(&active.to_string_lossy(), Some(&cache), &consumer);
    assert!(
        interfaces.contains_key("std.fixture.Tags"),
        "the constructor provider's canonical atom dependency was omitted"
    );
    assert!(interfaces.contains_key("fixture.State"));
    assert!(!interfaces.contains_key("unrelated.State"));
    assert!(!interfaces.contains_key("std.db.Postgres"));
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&consumer, &interfaces)
            .module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&consumer, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Cache sidecars cannot change the dependency closure of reviewed interfaces.
#[test]
fn shipped_interface_dependencies_ignore_missing_stale_and_corrupt_sidecars() {
    for persistent in [false, true] {
        verify_shipped_dependencies(persistent);
    }
}

fn verify_shipped_dependencies(persistent: bool) {
    let root = tempfile::tempdir().unwrap();
    let cache = persistent
        .then(|| super::super::source_artifacts::open(&root.path().join("cache")).unwrap());
    let sources = root.path().join("std/fixture");
    std::fs::create_dir_all(&sources).unwrap();
    let entry = sources.join("Entry.terl");
    std::fs::write(
        &entry,
        "module std.fixture.Entry.\npub value(input: std.fixture.Value): std.fixture.Value -> input.\n",
    )
    .unwrap();
    for name in ["Value", "Other"] {
        std::fs::write(
            sources.join(format!("{name}.terl")),
            format!("module std.fixture.{name}.\npub opaque type {name}.\n"),
        )
        .unwrap();
    }
    let active = root.path().join("std/caller.terl");
    for sidecar in [None, Some("corrupt"), Some("deps=1\nstd.fixture.Other=0\n")] {
        if let Some(text) = sidecar {
            std::fs::write(entry.with_extension("typi.deps"), text).unwrap();
        }
        let mut interfaces = HashMap::new();
        load_required_standard_interfaces(
            &active.to_string_lossy(),
            BTreeSet::from(["std.fixture.Entry".into()]),
            &mut interfaces,
            cache.as_ref(),
        );
        assert!(interfaces.contains_key("std.fixture.Value"));
        assert!(!interfaces.contains_key("std.fixture.Other"));
    }
    // Reusing the same path after an API edit must follow the new bytes.
    std::fs::write(
        &entry,
        "module std.fixture.Entry.\npub value(input: std.fixture.Other): std.fixture.Other -> input.\n",
    )
    .unwrap();
    let mut interfaces = HashMap::new();
    load_required_standard_interfaces(
        &active.to_string_lossy(),
        BTreeSet::from(["std.fixture.Entry".into()]),
        &mut interfaces,
        cache.as_ref(),
    );
    assert!(interfaces.contains_key("std.fixture.Other"));
    assert!(!interfaces.contains_key("std.fixture.Value"));
    std::fs::write(&entry, "invalid interface").unwrap();
    let mut interfaces = HashMap::new();
    load_required_standard_interfaces(
        &active.to_string_lossy(),
        BTreeSet::from(["std.fixture.Entry".into()]),
        &mut interfaces,
        cache.as_ref(),
    );
    assert!(!interfaces.contains_key("std.fixture.Entry"));
}

/// Installed compilation must include nominal types referenced by imported helpers.
#[test]
fn scoped_loading_typechecks_table_helpers_with_transitive_iterator_dependency() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(include_str!(
        "../../../../std/test/TableTest.terl"
    ))
    .expect("parse canonical table suite");
    let interfaces = load_external_interfaces_for_module("fixture.terl", None, &module);
    assert!(interfaces.contains_key("std.collections.Iterator"));
    assert!(!interfaces.contains_key("std.db.Postgres"));
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&module, &interfaces)
            .module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&module, &resolved);
    assert!(
        diagnostics.is_empty(),
        "installed table contract: {diagnostics:?}"
    );
}

/// Source-backed standard interfaces retain inherited public struct fields.
#[test]
fn source_backed_interfaces_expand_inherited_struct_fields() {
    let mut interfaces = HashMap::new();
    load_required_standard_interfaces(
        "fixture.terl",
        BTreeSet::from(["std.io.File".into()]),
        &mut interfaces,
        None,
    );

    let fields = &interfaces["std.io.File"].struct_fields["FileError"];
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["code", "message", "path"]
    );
}

/// Embedded interfaces reference embedded or packaged standard providers.
#[test]
fn embedded_catalog_has_valid_complete_dependency_closure() {
    let modules = EMBEDDED_STD_INTERFACES
        .iter()
        .map(|entry| entry.module)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        modules.len(),
        EMBEDDED_STD_INTERFACES.len(),
        "duplicate module identity"
    );
    let available = modules
        .iter()
        .map(|name| name.to_string())
        .collect::<BTreeSet<_>>();
    let provider_available = |name: &str| {
        available.contains(name)
            || crate::commands::source_libraries::imported_std_source_path(
                name,
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"),
            )
            .is_some_and(|path| path.is_file())
    };
    let mut missing = Vec::new();
    for entry in EMBEDDED_STD_INTERFACES {
        if entry.namespace {
            continue;
        }
        let interface = &embedded_providers()[entry.module]
            .load(&mut ProviderScan::new(None))
            .unwrap_or_else(|| panic!("invalid embedded interface {}", entry.module))
            .interface;
        let name = &interface.module;
        assert_eq!(name, entry.module);
        // Bare names in constructor bodies are source-local aliases, not
        // catalog identities. Qualified references must resolve to providers.
        for dependency in interface
            .dependency_modules
            .iter()
            .filter(|name| name.contains('.'))
        {
            // Qualified nominal references can name either a provider module
            // or its exported type. Resolve the longest available provider.
            let mut provider = dependency.as_str();
            while !provider_available(provider) {
                let Some((parent, _)) = provider.rsplit_once('.') else {
                    break;
                };
                provider = parent;
            }
            let namespace_candidate = interface.dependency_modules.iter().any(|candidate| {
                candidate.starts_with(&format!("{dependency}.")) && provider_available(candidate)
            });
            if !provider_available(provider) && !namespace_candidate {
                missing.push(format!(
                    "{} requires unavailable {dependency}",
                    entry.module
                ));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn scoped_loading_admits_imports_without_unrelated_std_modules() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(
        "module scoped_interfaces.\nimport std.core.{String}.\nimport std.data.Json.\npub run(): Json -> Json.string(String.append(\"a\", \"b\")).\n",
    )
    .expect("parse scoped interface fixture");

    let interfaces = load_external_interfaces_for_module("fixture.terl", None, &module);

    assert!(interfaces.contains_key("std.data.Json"));
    assert!(interfaces.contains_key("std.core.String"));
    assert!(!interfaces.contains_key("std.db.Postgres"));
}

/// Verifies script-style module-default imports load their concrete child
/// interfaces instead of stopping at namespace prefixes.
#[test]
fn scoped_loading_expands_module_default_value_and_type_imports() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(
        "module scoped_script_interfaces.\n\
         import std.core.{String}.\n\
         import std.data.Json.\n\
         import std.data.Json.\n\
         pub run(): Json -> Json.string(String.append(\"a\", \"b\")).\n",
    )
    .expect("parse script interface fixture");

    let interfaces = load_external_interfaces_for_module("fixture.terls", None, &module);

    assert!(interfaces.contains_key("std.core.String"));
    assert!(interfaces.contains_key("std.data.Json"));
    assert!(!interfaces.contains_key("std.data"));
}

#[test]
fn scoped_loading_admits_fully_qualified_remote_modules_without_imports() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(
        "module scoped_remote_interfaces.\n\
         pub run(): String -> std.crypto.Hash.sha256(\"abc\").\n",
    )
    .expect("parse fully qualified remote fixture");

    let interfaces = load_external_interfaces_for_module("fixture.terl", None, &module);

    assert!(interfaces.contains_key("std.crypto.Hash"));
    assert!(!interfaces.contains_key("std.db.Postgres"));
}

#[test]
fn scoped_loading_admits_shared_entropy_and_encoding_interfaces() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(
        "module scoped_entropy_interfaces. import std.crypto.Entropy. import std.encoding.Base64.
         pub token(): String -> Base64.encode_url_unpadded_bytes(Entropy.bytes(32)).",
    )
    .unwrap();
    let interfaces = load_external_interfaces_for_module("fixture.terl", None, &module);
    assert!(interfaces.contains_key("std.crypto.Entropy"));
    assert!(interfaces.contains_key("std.encoding.Base64"));
}

/// Primary type references must load their provider without an explicit import.
#[test]
fn scoped_loading_admits_primary_types_without_imports() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(
        r#"module scoped_primary_types.
        pub echo(value: std.vm.Bytes): std.vm.Bytes -> value.
        pub literal(): String -> "std.db.Postgres"."#,
    )
    .expect("parse primary type fixture");
    let interfaces = load_external_interfaces_for_module("fixture.terl", None, &module);
    assert!(interfaces.contains_key("std.vm.Bytes"));
    assert!(!interfaces.contains_key("std.db.Postgres"));
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&module, &interfaces)
            .module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&module, &resolved);
    assert!(
        diagnostics.is_empty(),
        "primary type dependency: {diagnostics:?}"
    );
}

/// Linking may reuse a declaration, but every consumer owns a fresh import
/// set. Same-length edits, broken replacements and deletions must be visible.
#[test]
fn linked_summaries_follow_current_source_and_closure() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("std/fixture");
    std::fs::create_dir_all(&directory).unwrap();
    let entry = directory.join("Entry.terl");
    let active = root.path().join("std/caller.terl");
    let mut linked = LinkInterfaces::default();
    let load = |session: &mut LinkInterfaces| {
        let mut interfaces = HashMap::new();
        load_reachable_interfaces(
            &active.to_string_lossy(),
            BTreeSet::from(["std.fixture.Entry".into()]),
            &mut interfaces,
            None,
            Some(session),
            None,
        );
        interfaces
    };
    for name in ["Value", "Other"] {
        std::fs::write(
            directory.join(format!("{name}.terl")),
            format!("module std.fixture.{name}.\npub opaque type {name}.\n"),
        )
        .unwrap();
    }
    let api = "module std.fixture.Entry.\npub value(input: std.fixture.Value): std.fixture.Value -> input.\n";
    std::fs::write(&entry, api).unwrap();
    let mut cold = load(&mut linked);
    assert!(cold.contains_key("std.fixture.Value"));
    cold.get_mut("std.fixture.Entry")
        .unwrap()
        .dependency_modules
        .clear();
    let warm = load(&mut linked);
    assert!(warm.contains_key("std.fixture.Value"));
    assert!(linked
        .lookup("std.fixture.Entry", &entry.to_string_lossy(), api)
        .is_some());
    assert!(linked
        .lookup("std.fixture.Entry", "elsewhere.terl", api)
        .is_none());
    let mut workers = linked.into_workers(2);
    let [first, second] = workers.as_mut_slice() else {
        unreachable!()
    };
    let path = entry.to_string_lossy();
    assert!(first.lookup("std.fixture.Entry", &path, api).is_some());
    assert!(first
        .lookup("std.fixture.Entry", "elsewhere.terl", api)
        .is_none());
    assert!(first.lookup("std.fixture.Entry", &path, "edited").is_none());
    std::fs::write(&entry, api.replace("Value", "Other")).unwrap();
    let changed = load(first);
    assert!(second.lookup("std.fixture.Entry", &path, api).is_some());
    let mut linked = workers.pop().unwrap();
    assert!(changed.contains_key("std.fixture.Other"));
    assert!(!changed.contains_key("std.fixture.Value"));
    for broken in ["invalid", "module std.fixture.Wrong."] {
        std::fs::write(&entry, broken).unwrap();
        assert!(!load(&mut linked).contains_key("std.fixture.Entry"));
    }
    std::fs::remove_file(entry).unwrap();
    assert!(!load(&mut linked).contains_key("std.fixture.Entry"));
}

/// An unchanged including provider must see the current fields of its base.
#[test]
fn linked_struct_includes_expand_against_each_graph() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("std/fixture");
    std::fs::create_dir_all(&directory).unwrap();
    let active = root.path().join("std/caller.terl");
    std::fs::write(directory.join("Child.terl"),"module std.fixture.Child.\nimport std.fixture.Base.{Base}.\npub struct Child includes Base { tail: Int }.\n").unwrap();
    let caller = crate::terlan_syntax::parse_module_as_syntax_output(
        "module std.Caller. import std.fixture.Child.{Child}.",
    )
    .unwrap();
    let cache = root.path().join("cache");
    let mut linked = LinkInterfaces::default();
    for field in ["left", "right", "fresh", "fallback"] {
        if field == "fresh" {
            linked = LinkInterfaces::default();
        }
        if field == "fallback" {
            linked = LinkInterfaces::default();
            std::fs::write(cache.join("source-artifacts.sqlite3"), b"broken store").unwrap();
        }
        std::fs::write(
            directory.join("Base.terl"),
            format!("module std.fixture.Base.\npub struct Base {{ {field}: Int }}.\n"),
        )
        .unwrap();
        let interfaces = load_module_interfaces(
            &active.to_string_lossy(),
            Some(&cache),
            &caller,
            Some(&mut linked),
        );
        let fields = &interfaces["std.fixture.Child"].struct_fields["Child"];
        assert_eq!(
            fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            [field, "tail"]
        );
    }
}

#[test]
fn shared_raw_provider_reexpands_in_each_consumers_graph() {
    let dir = tempfile::tempdir().unwrap();
    let sources = dir.path().join("std/fixture");
    std::fs::create_dir_all(&sources).unwrap();
    let child = sources.join("Child.terl");
    let source = "module std.fixture.Child. import std.fixture.Base.{Base}. pub struct Child includes Base { tail: Int }.";
    std::fs::write(&child, source).unwrap();
    let mut inputs = FrontierInputs::default();
    inputs.capture(&child, source.to_owned());
    let inputs = std::sync::Arc::new(inputs);
    for field in ["left", "right"] {
        std::fs::write(
            sources.join("Base.terl"),
            format!("module std.fixture.Base. pub struct Base {{ {field}: Int }}."),
        )
        .unwrap();
        let mut interfaces = HashMap::new();
        let mut session = LinkInterfaces::default();
        session.with_frontier(&inputs, |worker| {
            assert!(worker
                .raw_provider(&child.to_string_lossy(), source)
                .is_some());
            assert!(worker
                .raw_provider(&child.to_string_lossy(), "edited")
                .is_none());
            load_reachable_interfaces(
                &dir.path().join("std/caller.terl").to_string_lossy(),
                BTreeSet::from(["std.fixture.Child".into()]),
                &mut interfaces,
                None,
                Some(worker),
                None,
            );
        });
        assert_eq!(
            interfaces["std.fixture.Child"].struct_fields["Child"]
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            [field, "tail"]
        );
    }
    inputs.validate().unwrap();
    std::fs::write(&child, "changed").unwrap();
    assert!(inputs.validate().is_err());
}

#[test]
fn provider_field_expansion_matches_resolution_for_imports_and_diagnostics() {
    use crate::terlan_hir::{
        resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
    };
    use crate::terlan_syntax::parse_module_as_syntax_output as parse;
    use crate::terlan_typeck::{expand_interface_includes, expand_syntax_includes};

    let base = parse("module fixture.Base. pub struct Token { id: Int }. pub struct Base { token: Token }. struct Hidden { secret: Int }. pub struct Extra { n: Int }.").unwrap();
    let interfaces = HashMap::from([(
        base.module_name.clone(),
        syntax_module_output_to_interface(&base),
    )]);
    for (import, parents, valid) in [
        ("fixture.Base.{Base as Parent}", "Parent", true),
        ("fixture.Base.{*}", "Base, Extra", true),
        ("fixture.Base.{Extra}", "Base", true),
        ("fixture.Base", "Base", true),
        ("fixture.Base.{Hidden}", "Hidden", false),
        ("fixture.Base.{Base}", "Missing", false),
        ("fixture.Base.{Base}", "Base, Base", false),
        ("fixture.Base.{Base}", "Child", false),
    ] {
        let source = format!("module fixture.Child. import {import}. pub struct Child includes {parents} {{ extra: Int }}.");
        let syntax = parse(&source).unwrap();
        let full = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces);
        let (expected, errors) = expand_syntax_includes(syntax.clone(), &full.module);
        let (actual, diagnostics) = expand_interface_includes(syntax, &interfaces);
        assert_eq!(actual, expected, "{source}");
        assert_eq!(diagnostics.is_empty(), valid, "{source}: {diagnostics:?}");
        assert_eq!(diagnostics.len(), errors.len());
        for (a, b) in diagnostics.iter().zip(&errors) {
            assert_eq!(
                (a.span, std::mem::discriminant(&a.severity), &a.message),
                (b.span, std::mem::discriminant(&b.severity), &b.message)
            );
        }
        if valid {
            let interface = syntax_module_output_to_interface(&actual);
            let fields = &interface.struct_fields["Child"];
            assert_eq!(fields[0].annotation, "fixture.Base.Token");
            assert_eq!(fields.last().unwrap().name, "extra");
        }
    }
}

#[test]
fn provider_expansion_reaches_fixed_point_with_reverse_ordered_parents() {
    use crate::terlan_syntax::parse_module_as_syntax_output as parse;
    let sources = [
        "module fixture.A. import fixture.B.{B}. pub struct A includes B { leaf: Bool }.",
        "module fixture.B. import fixture.C.{C}. pub struct B includes C { middle: Int }.",
        "module fixture.C. pub struct C { root: String }.",
    ]
    .into_iter()
    .map(|text| {
        let syntax = parse(text).unwrap();
        (syntax.module_name.clone(), syntax)
    })
    .collect::<BTreeMap<_, _>>();
    let mut interfaces = sources
        .iter()
        .map(|(name, syntax)| (name.clone(), syntax_module_output_to_interface(syntax)))
        .collect::<HashMap<_, _>>();
    expand_source_interface_includes(&sources, &mut interfaces);
    let fields = &interfaces["fixture.A"].struct_fields["A"];
    assert_eq!(
        fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["root", "middle", "leaf"]
    );
}

#[test]
fn interface_bundle_snapshot_matches_disk_and_refreshes_on_next_compile() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let publish = |field: &str| {
        let source = format!("module fixture.Base. pub struct Base {{ {field}: Int }}.");
        let syntax = crate::terlan_syntax::parse_module_as_syntax_output(&source).unwrap();
        crate::commands::interface_cache::publish_fixture(
            root.join("fixture.Base.typi"),
            syntax_module_output_to_interface(&syntax).to_terlan_interface_text(),
        )
        .unwrap();
    };
    let snapshot = || {
        let mut inputs = FrontierInputs::default();
        inputs.load_bundle(root);
        std::sync::Arc::new(inputs)
    };
    let consumer = crate::terlan_syntax::parse_module_as_syntax_output(
        "import fixture.Base. module fixture.Caller. pub read(value: Base): Base -> value.",
    )
    .unwrap();
    let read = |session: Option<&mut LinkInterfaces>| {
        let map = load_module_interfaces("unused/Caller.terl", Some(root), &consumer, session);
        map["fixture.Base"].to_terlan_interface_text()
    };
    publish("first");
    let other = crate::terlan_syntax::parse_module_as_syntax_output(
        "module fixture.Other. pub struct Other { label: String }.",
    )
    .unwrap();
    crate::commands::interface_cache::publish_fixture(
        root.join("fixture.Other.typi"),
        syntax_module_output_to_interface(&other).to_terlan_interface_text(),
    )
    .unwrap();
    let prior = snapshot();
    let original = read(None);
    let mut worker = LinkInterfaces::default();
    worker.with_frontier(&prior, |session| {
        assert_eq!(read(Some(session)), original);
        assert_eq!(prior.bundle_copies(), 1);
        publish("second");
        assert_eq!(read(Some(session)), original);
        assert_ne!(read(None), original);
    });
    worker.with_frontier(&snapshot(), |session| {
        assert_eq!(read(Some(session)), read(None));
        assert_ne!(read(Some(session)), original);
    });
}

/// Cached and adjacent rows compete by richness. An actual source declaration
/// still overrides either row, even if its public surface is smaller.
#[test]
fn frontier_selects_only_reachable_rows_with_disk_precedence() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir_all(project.join("fixture")).unwrap();
    let publish = |dir: &Path, name: &str, body: &str| {
        let syntax = crate::terlan_syntax::parse_module_as_syntax_output(&format!(
            "module fixture.{name}. {body}"
        ))
        .unwrap();
        crate::commands::interface_cache::publish_fixture(
            dir.join(format!("fixture.{name}.typi")),
            syntax_module_output_to_interface(&syntax).to_terlan_interface_text(),
        )
        .unwrap();
    };
    for name in ["Tie", "Rich", "Source", "Sibling", "Unused"] {
        publish(
            &cache,
            name,
            "pub first(): Int -> 1. pub second(): Bool -> true.",
        );
    }
    publish(
        &project,
        "Tie",
        "pub adjacent(): Int -> 1. pub other(): Bool -> true.",
    );
    publish(&project, "Rich", "pub poorer(): Int -> 0.");
    std::fs::write(
        project.join("fixture/Source.terl"),
        "module fixture.Source. pub fresh(): Bool -> true.",
    )
    .unwrap();
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(
        "import fixture.Tie. import fixture.Rich. import fixture.Source. module fixture.Reader. pub value(): Int -> 1."
    ).unwrap();
    let path = project.join("Reader.terl");
    let mut inputs = FrontierInputs::default();
    inputs.load_bundle(&cache);
    let inputs = Arc::new(inputs);
    let mut worker = LinkInterfaces::for_directory(std::iter::once("fixture.Sibling".to_owned()));
    let read = |session: &mut LinkInterfaces| {
        load_module_interfaces(
            &path.to_string_lossy(),
            Some(&cache),
            &syntax,
            Some(session),
        )
    };
    let reference = read(&mut worker);
    let actual = worker.with_frontier(&inputs, read);
    assert_eq!(actual, reference);
    for (name, function) in [
        ("Tie", "adjacent"),
        ("Rich", "second"),
        ("Source", "fresh"),
        ("Sibling", "first"),
    ] {
        assert!(actual[&format!("fixture.{name}")]
            .functions
            .contains_key(&(function.to_owned(), 0)));
    }
    assert!(!actual.contains_key("fixture.Unused"));
    assert_eq!(inputs.bundle_copies(), 2);
}
