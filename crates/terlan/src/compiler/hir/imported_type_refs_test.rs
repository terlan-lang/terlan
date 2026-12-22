use super::*;
use crate::terlan_hir::syntax_module_output_to_interface;
use crate::terlan_syntax::parse_module_as_syntax_output;

#[test]
fn default_keyword_imports_are_qualified_in_aliases_and_signatures() {
    let syntax = parse_module_as_syntax_output(
        "module sample.Consumer. import sample.keywords.Auto. pub type Css = Auto. pub identity(value: Auto): Auto -> value.",
    ).unwrap();
    let interface = syntax_module_output_to_interface(&syntax);
    assert_eq!(interface.type_bodies["Css"], ["sample.keywords.Auto"]);
    assert_eq!(
        interface.functions[&("identity".into(), 1)].return_type,
        "sample.keywords.Auto"
    );
}

#[test]
fn grouped_keyword_imports_keep_their_provider_identity() {
    let syntax = parse_module_as_syntax_output(
        "module sample.Consumer. import sample.keywords.{Auto, Normal}. pub type Css = Auto | Normal.",
    ).unwrap();
    let interface = syntax_module_output_to_interface(&syntax);
    assert_eq!(
        interface.type_bodies["Css"],
        ["sample.keywords.Auto", "sample.keywords.Normal"]
    );
}

#[test]
fn imported_names_inside_atom_literals_are_preserved() {
    let syntax = parse_module_as_syntax_output(
        r#"module sample.Consumer. import sample.keywords.Auto. pub type Label = Atom["Auto"]."#,
    )
    .unwrap();
    let interface = syntax_module_output_to_interface(&syntax);
    assert_eq!(interface.type_bodies["Label"], [r#"Atom["Auto"]"#]);
    let names = HashMap::from([("Auto".into(), "sample.keywords.Auto".into())]);
    assert_eq!(
        qualify_syntax_type_text(r#"Atom["escaped \"Auto\""]"#, &names),
        r#"Atom["escaped \"Auto\""]"#
    );
}

#[test]
fn importing_helper_modules_preserves_prelude_type_heads() {
    let syntax = parse_module_as_syntax_output(
        "module sample.Consumer. import std.core.{Atom, Int}. import std.collections.List. pub type Count = Int. pub identity(values: List[Int]): List[Int] -> values.",
    ).unwrap();
    let interface = syntax_module_output_to_interface(&syntax);
    assert_eq!(interface.type_bodies["Count"], ["Int"]);
    assert_eq!(
        interface.functions[&("identity".into(), 1)].return_type,
        "List[Int]"
    );
}

#[test]
fn declared_generic_binders_shadow_imported_type_heads() {
    let names = HashMap::from([
        ("State".into(), "provider.Fault.State".into()),
        ("Payload".into(), "provider.Payload.Payload".into()),
    ]);
    assert_eq!(
        qualify_syntax_type_text_with_binders("Result[State, Payload]", &names, &["State".into()],),
        "Result[State, provider.Payload.Payload]"
    );

    let syntax = parse_module_as_syntax_output(
        "module sample.Generic. import provider.Fault.{State}. pub struct Box[State] { value: State }. pub identity[State](value: State): State -> value.",
    )
    .expect("parse generic binder fixture");
    let interface = syntax_module_output_to_interface(&syntax);
    assert_eq!(interface.struct_fields["Box"][0].annotation, "State");
    let identity = &interface.functions[&("identity".into(), 1)];
    assert_eq!(identity.params[0].annotation, "State");
    assert_eq!(identity.return_type, "State");
}

#[test]
fn spaced_qualified_type_paths_do_not_duplicate_import_providers() {
    let names = HashMap::from([
        ("handler.".into(), "handler.handler".into()),
        (
            "handler.Values.Message".into(),
            "handler.handler.Values.Message".into(),
        ),
        ("Adapter".into(), "fixture.Adapter".into()),
        (
            "AggregateTransition".into(),
            "fixture.Adapter.AggregateTransition".into(),
        ),
    ]);
    assert_eq!(
        qualify_syntax_type_text(
            "Result [ fixture . Adapter . AggregateTransition [ Int ] , Failure ]",
            &names,
        ),
        "Result [ fixture . Adapter . AggregateTransition [ Int ] , Failure ]"
    );
    assert_eq!(
        qualify_syntax_type_text("handler . Values . Message", &names),
        "handler . Values . Message"
    );
    assert_eq!(
        qualify_syntax_type_text("handler.Values.Message", &names),
        "handler.Values.Message"
    );
}

#[test]
fn nominal_collection_fields_keep_their_provider_across_imports() {
    for (import, owner) in [
        (
            "import std.collections.Map. import std.collections.Set.",
            "std.collections",
        ),
        ("import std.collections.{Map, Set}.", "std.collections"),
        ("import sample.{Map, Set}.", "sample"),
    ] {
        let syntax = parse_module_as_syntax_output(&format!(
            "module example.Flags. {import} pub struct Settings[T] {{ values: Map[String, T], keys: Set[T] }}."
        )).unwrap();
        let interface = syntax_module_output_to_interface(&syntax);
        let fields = &interface.struct_fields["Settings"];
        assert_eq!(
            fields[0].annotation.replace(' ', ""),
            format!("{owner}.Map[String,T]")
        );
        assert_eq!(fields[1].annotation, format!("{owner}.Set[T]"));
    }
}

#[test]
fn primitive_helper_imports_do_not_rename_trait_arguments() {
    for (import, expected) in [
        ("import std.core.Int.", "Int"),
        ("import std.core.{Int, String}.", "Int"),
        ("import custom.Int.", "custom.Int"),
    ] {
        let syntax = parse_module_as_syntax_output(&format!(
            "module demo.Parameters. {import} pub type Codec. pub impl Decode[Int] for Codec {{ (codec: Codec) parse(): Int -> 1. }}."
        )).unwrap();
        let interface = syntax_module_output_to_interface(&syntax);
        assert_eq!(
            interface.trait_conformances[0].trait_ref,
            format!("Decode[{expected}]")
        );
    }
}

#[test]
fn explicit_array_providers_survive_exported_signatures() {
    for import in ["import provider.Array.", "import provider.{Array}."] {
        let syntax = parse_module_as_syntax_output(&format!(
            "module sample.Consumer. {import} pub identity(value: Array[Int]): Array[Int] -> value."
        ))
        .unwrap();
        let interface = syntax_module_output_to_interface(&syntax);
        let signature = &interface.functions[&("identity".into(), 1)];
        assert_eq!(signature.params[0].annotation, "provider.Array[Int]");
        assert_eq!(signature.return_type, "provider.Array[Int]");
    }
}
