use super::*;
use crate::support::test_fs::TestDirectory;
use crate::terlan_syntax::parse_module_as_syntax_output;

fn generate(paths: &[&Path], out: &Path) -> ExitCode {
    run(
        &paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        &CliState {
            out_dir: out.to_owned(),
            ..CliState::default()
        },
    )
}

fn cached_interface(out: &Path, module: &str) -> Option<String> {
    crate::commands::interface_cache::read_interface(out, module)
}

fn cached_manifest(out: &Path, module: &str) -> Option<DependencyManifest> {
    crate::commands::interface_cache::read_manifest(out, module)
}

#[test]
fn interface_generation_publishes_one_transactional_bundle() {
    let dir = TestDirectory::new("interfaces", "transactional_bundle");
    let source = dir.path().join("api.terl");
    let out = dir.path().join("out");
    fs::write(
        &source,
        "module api. pub struct Leaf includes Middle { leaf: String }. pub struct Middle includes Base { middle: Bool }. pub struct Base { code: Int }.",
    )
    .unwrap();

    assert_eq!(generate(&[&source], &out), ExitCode::SUCCESS);
    assert!(out
        .join(terlan_storage::interface_cache::FILE_NAME)
        .is_file());
    let admitted = cached_interface(&out, "api").unwrap();
    let syntax = parse_module_as_syntax_output(&admitted).unwrap();
    let interface = crate::terlan_hir::syntax_module_output_to_interface(&syntax);
    assert_eq!(
        interface.struct_fields["Leaf"]
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["code", "middle", "leaf"]
    );

    fs::write(
        &source,
        "module api. pub struct A includes B { a: Int }. pub struct B includes A { b: Int }.",
    )
    .unwrap();
    assert_ne!(generate(&[&source], &out), ExitCode::SUCCESS);
    assert_eq!(cached_interface(&out, "api").unwrap(), admitted);
}

#[test]
fn interface_generation_validates_complete_batch_before_publication() {
    let dir = TestDirectory::new("interfaces", "batch_validation");
    let good = dir.path().join("good.terl");
    let bad = dir.path().join("bad.terl");
    let out = dir.path().join("out");
    fs::write(&good, "module good. pub value(): Int -> 7.").unwrap();
    fs::write(&bad, "module bad. pub broken(: Int -> 0.").unwrap();

    assert_ne!(generate(&[&good, &bad], &out), ExitCode::SUCCESS);
    assert!(cached_interface(&out, "good").is_none());
    assert!(cached_interface(&out, "bad").is_none());

    fs::write(&bad, "module bad. pub value(): Int -> 8.").unwrap();
    assert_eq!(generate(&[&good, &bad], &out), ExitCode::SUCCESS);
    assert!(cached_interface(&out, "good").is_some());
    assert!(cached_interface(&out, "bad").is_some());
}

#[test]
fn interface_generation_is_argument_order_independent() {
    let dir = TestDirectory::new("interfaces", "argument_order");
    let base = dir.path().join("base.terl");
    let client = dir.path().join("client.terl");
    fs::write(&base, "module base. pub struct Base { code: Int }.").unwrap();
    fs::write(
        &client,
        "module client. import base.{Base}. pub code(value: Base): Int -> value.code.",
    )
    .unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");

    assert_eq!(generate(&[&client, &base], &first), ExitCode::SUCCESS);
    assert_eq!(generate(&[&base, &client], &second), ExitCode::SUCCESS);
    for module in ["base", "client"] {
        assert_eq!(
            cached_interface(&first, module),
            cached_interface(&second, module)
        );
        assert_eq!(
            cached_manifest(&first, module),
            cached_manifest(&second, module)
        );
    }
    let client_text = cached_interface(&first, "client").unwrap();
    assert!(client_text.contains("\nimport base.{*}.\n"));
}

#[test]
fn interface_retains_included_public_fields_and_private_visibility() {
    let parent = parse_module_as_syntax_output(
        "module base.Errors. pub struct Error { code: Atom, message: String }.",
    )
    .unwrap();
    let interfaces = HashMap::from([(
        "base.Errors".into(),
        syntax_module_output_to_interface(&parent),
    )]);
    let child = parse_module_as_syntax_output(
        "module package.Parser. import base.Errors.Error. pub struct ParseError includes Error { offset: Int, #source: String }.",
    )
    .unwrap();
    let interface = expanded_interface(&child, &interfaces).unwrap();
    let fields = &interface.struct_fields["ParseError"];
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["code", "message", "offset", "source"]
    );
    assert!(fields[3].is_private);
}

#[test]
fn interface_rejects_conflicting_or_unknown_included_fields() {
    for source in [
        "module bad. pub struct Base { code: Atom }. pub struct Child includes Base { code: String }.",
        "module bad. pub struct Child includes Missing { offset: Int }.",
    ] {
        let syntax = parse_module_as_syntax_output(source).unwrap();
        let diagnostics = expanded_interface(&syntax, &HashMap::new()).unwrap_err();
        assert!(!diagnostics.is_empty());
        assert!(diagnostics.iter().all(|diagnostic| matches!(
            diagnostic.severity,
            crate::terlan_typeck::DiagSeverity::Error
        )));
    }
}

#[test]
fn interface_extraction_rejects_duplicate_public_atom_aliases() {
    let dir = TestDirectory::new("interfaces", "duplicate_atom_aliases");
    let first = dir.path().join("first.terl");
    let second = dir.path().join("second.terl");
    let out = dir.path().join("out");
    fs::write(
        &first,
        r#"module first. pub type FlexEnd = Atom["flex-end"]."#,
    )
    .unwrap();
    fs::write(
        &second,
        r#"module second. pub type FlexEnd = Atom["flex-end"]."#,
    )
    .unwrap();
    assert_ne!(generate(&[&first, &second], &out), ExitCode::SUCCESS);
    assert!(cached_interface(&out, "first").is_none());
    assert!(cached_interface(&out, "second").is_none());
}

fn verify(paths: &[&Path], out: &Path) -> ExitCode {
    let mut args = vec!["--check".to_owned()];
    args.extend(paths.iter().map(|path| path.to_string_lossy().into_owned()));
    run(
        &args,
        &CliState {
            out_dir: out.to_owned(),
            ..CliState::default()
        },
    )
}

#[test]
fn interface_check_rejects_missing_and_corrupt_bundles_without_writing() {
    let dir = TestDirectory::new("interfaces", "check_missing_corrupt");
    let source = dir.path().join("api.terl");
    let out = dir.path().join("out");
    fs::write(&source, "module api. pub value(): Int -> 1.").unwrap();
    assert_ne!(verify(&[&source], &out), ExitCode::SUCCESS);
    assert!(!out.exists());
    let lookup = dir.path().join("read_only_lookup");
    assert_ne!(
        run(
            &["--check".to_owned(), source.to_string_lossy().into_owned()],
            &CliState {
                out_dir: out.clone(),
                cache_dir: Some(lookup.clone()),
                ..CliState::default()
            },
        ),
        ExitCode::SUCCESS
    );
    assert!(!lookup.exists());
    assert!(!out.exists());
    fs::create_dir(&out).unwrap();
    let bundle = out.join(terlan_storage::interface_cache::FILE_NAME);
    fs::write(&bundle, b"corrupt bundle").unwrap();
    assert_ne!(verify(&[&source], &out), ExitCode::SUCCESS);
    assert_eq!(fs::read(&bundle).unwrap(), b"corrupt bundle");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    assert_ne!(verify(&[], &out), ExitCode::SUCCESS);
}

#[test]
fn interface_check_rejects_source_and_dependency_drift_without_repairing() {
    let dir = TestDirectory::new("interfaces", "check_drift");
    let base = dir.path().join("base.terl");
    let client = dir.path().join("client.terl");
    let out = dir.path().join("out");
    let original = "module base. pub struct Base { code: Int }.";
    fs::write(&base, original).unwrap();
    fs::write(
        &client,
        "module client. import base.{Base}. pub echo(value: Base): Base -> value.",
    )
    .unwrap();
    assert_eq!(generate(&[&base, &client], &out), ExitCode::SUCCESS);
    let bundle = out.join(terlan_storage::interface_cache::FILE_NAME);
    let admitted = fs::read(&bundle).unwrap();
    assert_eq!(verify(&[&client, &base], &out), ExitCode::SUCCESS);
    assert_eq!(fs::read(&bundle).unwrap(), admitted);
    fs::write(&base, "module base. pub struct Base { code: String }.").unwrap();
    assert_ne!(verify(&[&client, &base], &out), ExitCode::SUCCESS);
    assert_eq!(fs::read(&bundle).unwrap(), admitted);
    assert_eq!(generate(&[&base], &out), ExitCode::SUCCESS);
    let changed_dependency = fs::read(&bundle).unwrap();
    assert_ne!(verify(&[&client], &out), ExitCode::SUCCESS);
    assert_eq!(fs::read(&bundle).unwrap(), changed_dependency);
    fs::write(&base, original).unwrap();
    assert_eq!(generate(&[&base, &client], &out), ExitCode::SUCCESS);
    let admitted = fs::read(&bundle).unwrap();
    fs::write(
        &client,
        "module client. import base.{Base}. pub echo(value: Base): Base -> (value).",
    )
    .unwrap();
    assert_ne!(verify(&[&client, &base], &out), ExitCode::SUCCESS);
    assert_eq!(fs::read(&bundle).unwrap(), admitted);
}

#[test]
fn interface_check_rejects_missing_manifest_and_changed_interface() {
    let dir = TestDirectory::new("interfaces", "check_manifest");
    let source = dir.path().join("api.terl");
    let out = dir.path().join("out");
    fs::write(&source, "module api. pub value(): Int -> 1.").unwrap();
    assert_eq!(generate(&[&source], &out), ExitCode::SUCCESS);
    let interface = cached_interface(&out, "api").unwrap();
    let manifest = cached_manifest(&out, "api").unwrap();
    for (index, (text, validity)) in [
        (interface, None),
        (
            "module api. pub value(): String.".to_owned(),
            Some(manifest),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.path().join(format!("invalid_{index}"));
        crate::commands::interface_cache::publish(
            &out,
            &[crate::commands::interface_cache::InterfacePublication {
                module: "api".to_owned(),
                interface: text,
                manifest: validity,
            }],
        )
        .unwrap();
        let bundle = out.join(terlan_storage::interface_cache::FILE_NAME);
        let before = fs::read(&bundle).unwrap();
        assert_ne!(verify(&[&source], &out), ExitCode::SUCCESS);
        assert_eq!(fs::read(bundle).unwrap(), before);
    }
}
