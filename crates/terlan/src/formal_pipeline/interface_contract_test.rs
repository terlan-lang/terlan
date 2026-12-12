use super::*;

fn syntax(source: &str) -> SyntaxModuleOutput {
    crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap()
}

#[test]
fn interface_expansion_preserves_ordinary_declarations() {
    let module = syntax(
        "module fixture.Ordinary.\n\
         pub struct Item { count: Int }.\n\
         pub identity(value: Item): Item -> value.\n",
    );
    let original = syntax_module_output_to_interface(&module);
    let mut interfaces = HashMap::from([(module.module_name.clone(), original.clone())]);
    expand_interface_graph(&[module], &mut interfaces);
    assert_eq!(
        original.to_terlan_interface_text(),
        interfaces["fixture.Ordinary"].to_terlan_interface_text()
    );
}

#[test]
fn interface_expansion_resolves_imported_inheritance_to_fixed_point() {
    // Consumers precede providers so a single forward pass cannot flatten Child.
    let modules = [
        syntax("module fixture.Child.\nimport fixture.Parent.{Parent}.\npub struct Child includes Parent { extra: Int }.\n"),
        syntax("module fixture.Parent.\nimport fixture.Base.{Base}.\npub struct Parent includes Base { middle: Int }.\n"),
        syntax("module fixture.Base.\npub struct Base { first: Int }.\n"),
    ];
    let mut interfaces = modules
        .iter()
        .map(|module| {
            (
                module.module_name.clone(),
                syntax_module_output_to_interface(module),
            )
        })
        .collect();
    expand_interface_graph(&modules, &mut interfaces);
    let fields = &interfaces["fixture.Child"].struct_fields["Child"];
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["first", "middle", "extra"]
    );
}
