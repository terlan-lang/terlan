use super::*;

#[test]
fn library_lookup_preserves_literal_keyword_namespaces_and_finds_dom_bindings() {
    let root = crate::support::test_fs::temp_path("source_libraries", "namespace_layout");
    for relative in ["std/template/Html.terl", "std/js/dom/Element.terl"] {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    let active = root.join("std/http/Consumer.terl");
    assert_eq!(
        imported_std_source_path("std.template.Html", &active),
        Some(root.join("std/template/Html.terl"))
    );
    assert_eq!(
        imported_std_source_path("std.js.Dom.Element", &active),
        Some(root.join("std/js/dom/Element.terl"))
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn application_sources_resolve_across_manifest_source_roots() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("terlan.toml"), "[package]\nname = \"example\"\nversion = \"0.0.1\"\n[build]\nsource_roots = [\"server\", \"client\"]\n").unwrap();
    let shared = root.path().join("server/example/shared/Messages.terl");
    std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
    std::fs::write(
        &shared,
        "module example.shared.Messages. pub kind(): String -> \"sync\".",
    )
    .unwrap();
    let active = root.path().join("client/example/ui/Protocol.terl");
    assert_eq!(
        imported_std_source_path("example.shared.Messages", &active),
        Some(shared)
    );
}

#[test]
fn application_source_linking_uses_declared_package_dependencies() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    let dependency = root.path().join("helper");
    std::fs::create_dir_all(app.join("src/example")).unwrap();
    std::fs::create_dir_all(dependency.join("src/example/helper")).unwrap();
    std::fs::write(app.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n[dependencies]\nhelper = { path = \"../helper\" }\n",
    ).unwrap();
    std::fs::write(dependency.join("terlan.toml"),
        "[package]\nname = \"helper\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n",
    ).unwrap();
    let provider = dependency.join("src/example/helper/Lifecycle.terl");
    std::fs::write(
        &provider,
        "module example.helper.Lifecycle. pub value(): Int -> 42.",
    )
    .unwrap();
    let active = app.join("src/example/Main.terl");
    assert_eq!(
        imported_std_source_path("example.helper.Lifecycle", &active),
        Some(provider.canonicalize().unwrap())
    );
    assert_eq!(
        imported_std_source_path("undeclared.helper.Lifecycle", &active),
        None
    );
}

#[test]
fn source_lookup_respects_shadowing_and_reloads_manifests_between_graphs() {
    let dir = tempfile::tempdir().unwrap();
    let active = dir.path().join("src/Consumer.terl");
    let manifest = dir.path().join("terlan.toml");
    let select = |folder: &str| {
        std::fs::write(&manifest, format!(
            "[package]\nname = \"example\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"{folder}\"]\n"
        )).unwrap();
    };
    let provider = |folder: &str| dir.path().join(folder).join("example/Provider.terl");
    for folder in ["first", "second", "src"] {
        std::fs::create_dir_all(provider(folder).parent().unwrap()).unwrap();
    }
    select("first");
    let name = "example.Provider";
    let mut lookup = SourceLookup::new(&active);
    assert_eq!(lookup.resolve(name), None);
    std::fs::write(provider("first"), "").unwrap();
    assert_eq!(lookup.resolve(name), Some(provider("first")));
    std::fs::write(provider("src"), "").unwrap();
    assert_eq!(lookup.resolve(name), Some(provider("src")));
    std::fs::remove_file(provider("src")).unwrap();
    assert_eq!(lookup.resolve(name), Some(provider("first")));
    select("second");
    std::fs::write(provider("second"), "").unwrap();
    assert_eq!(
        SourceLookup::new(&active).resolve(name),
        Some(provider("second"))
    );
}
