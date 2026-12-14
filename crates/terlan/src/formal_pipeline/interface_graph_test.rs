use super::*;

#[test]
fn source_graph_loads_generated_std_parents_before_struct_inclusion() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/typed-css/src/typed_css/Styles.terl");
    let source = std::fs::read_to_string(&path).unwrap();
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(&source).unwrap();
    let graph = SourceInterfaceGraph::collect([(&*path, &syntax)], None, None);
    assert!(graph.interfaces.contains_key("std.css.properties.Width"));
    assert!(graph.interfaces.contains_key("std.css.properties.Height"));
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &graph.interfaces);
    let (_, diagnostics) = crate::terlan_typeck::expand_syntax_includes(syntax, &resolved.module);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn reachable_parent_uses_supplied_ancestor_even_when_disk_differs() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fixture");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(
        path.join("Base.terl"),
        "module fixture.Base.\nimport fixture.Stale.\npub struct Base { stale: Int }.\n",
    )
    .unwrap();
    std::fs::write(
        path.join("Stale.terl"),
        "module fixture.Stale.\npub struct Stale { field: Int }.\n",
    )
    .unwrap();
    std::fs::write(
        path.join("Parent.terl"),
        "module fixture.Parent.\nimport fixture.Base.{Base}.\npub struct Parent includes Base { middle: Int }.\n",
    )
    .unwrap();
    let parse = |source| crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let base = parse(
        "module fixture.Base.\nimport fixture.Root.{Root}.\npub struct Base includes Root { current: Int }.\n",
    );
    let child = parse(
        "module fixture.Child.\nimport fixture.Parent.{Parent}.\npub struct Child includes Parent { extra: Int }.\n",
    );
    std::fs::write(
        path.join("Root.terl"),
        "module fixture.Root.\npub struct Root { first: Int }.\n",
    )
    .unwrap();
    let child_path = path.join("Child.terl");
    let base_path = path.join("Base.terl");
    let inputs = [(child_path.as_path(), &child), (base_path.as_path(), &base)];
    for sources in [inputs, [inputs[1], inputs[0]]] {
        let graph = SourceInterfaceGraph::collect(sources, None, None);
        assert!(!graph.interfaces.contains_key("fixture.Stale"));
        let fields = &graph.interfaces["fixture.Child"].struct_fields["Child"];
        assert_eq!(
            fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            ["first", "current", "middle", "extra"]
        );
    }
}
