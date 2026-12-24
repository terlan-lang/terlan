use super::*;

#[test]
fn imported_heads_preserve_literals_fields_and_generic_shadowing() {
    let names = HashMap::from([("Endpoint".into(), "app.Left.Endpoint".into())]);
    let source = CoreType::Arrow {
        params: vec![core_type_from_text(
            "{Endpoint: List[Endpoint], literal: Atom[\"Endpoint\"]}",
        )
        .expect("structured type")],
        return_type: Box::new(CoreType::Named("Endpoint".into())),
    };
    let mut qualified = source.clone();
    qualify_type(&mut qualified, &names, &HashMap::new(), &[]);
    assert_eq!(
        qualified,
        CoreType::Arrow {
            params: vec![core_type_from_text(
                "{Endpoint: List[app.Left.Endpoint], literal: Atom[\"Endpoint\"]}",
            )
            .expect("qualified type")],
            return_type: Box::new(CoreType::Named("app.Left.Endpoint".into())),
        }
    );
    for parameter in ["Endpoint", "+Endpoint", "-Endpoint"] {
        let mut shadowed = source.clone();
        qualify_type(&mut shadowed, &names, &HashMap::new(), &[parameter.into()]);
        assert_eq!(shadowed, source);
    }
}

#[test]
fn selected_transparent_alias_uses_provider_identity_in_core_signatures() {
    let provider = crate::terlan_syntax::parse_module_as_syntax_output(
        "module fixture.Policy.\npub type Continue.\npub type Stop = {Atom[\"stop\"], Int}.\npub type Decision = Continue | Stop.\n",
    )
    .expect("provider syntax");
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        crate::terlan_hir::syntax_module_output_to_interface(&provider),
    )]);
    let consumer = crate::terlan_syntax::parse_module_as_syntax_output(
        "module fixture.Consumer.\nimport fixture.Policy.{Decision as Result}.\npub choose(value: Result): Result -> value.\n",
    )
    .expect("consumer syntax");
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&consumer, &interfaces)
            .module;
    let core = super::super::lower_syntax_module_output_to_core(&consumer, &resolved);
    let choose = core
        .functions
        .iter()
        .find(|function| function.name == "choose")
        .expect("choose function");

    let canonical = CoreType::Named("fixture.Policy.Decision".to_string());
    assert_eq!(choose.params[0].core_ty, Some(canonical.clone()));
    assert_eq!(choose.core_return_type, Some(canonical));
}

#[test]
fn selected_callback_alias_keeps_its_provider_across_name_collisions() {
    use crate::terlan_hir::{
        resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
    };
    use crate::terlan_syntax::parse_module_as_syntax_output;

    let interfaces = [
        "module std.http.Router.\npub type Handler = (String) -> String.\n",
        "module fixture.Commands.\npub type Handler[S] = (S, List[String]) -> Int.\n",
    ]
    .map(|source| {
        let provider = parse_module_as_syntax_output(source).unwrap();
        (
            provider.module_name.clone(),
            syntax_module_output_to_interface(&provider),
        )
    })
    .into_iter()
    .collect();
    let consumer = parse_module_as_syntax_output(
        r#"module fixture.Consumer.
import std.http.Router.Handler.
import fixture.Commands.
pub struct Route { handler: Handler, name: String }.
pub constructor Route {
    (handler: Handler): Route -> Route {handler: handler, name: ""}
}.
pub keep(value: Handler): Handler -> value.
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let core = super::super::lower_syntax_module_output_to_core(&consumer, &resolved);
    let keep = core.functions.iter().find(|f| f.name == "keep").unwrap();
    let callback = CoreType::Named("std.http.Router.Handler".into());
    assert_eq!(keep.params[0].core_ty, Some(callback.clone()));
    let route = core
        .constructors
        .iter()
        .find(|c| c.name == "Route")
        .unwrap();
    assert_eq!(route.params[0].core_ty, Some(callback.clone()));
    assert_eq!(keep.core_return_type, Some(callback));
}

#[test]
fn unrenamed_standard_alias_keeps_structural_core_identity() {
    let provider = crate::terlan_syntax::parse_module_as_syntax_output(
        "module std.core.Option.\npub type None.\npub type Some[T] = {Atom[\"some\"], T}.\npub type Option[T] = None | Some[T].\n",
    )
    .expect("provider syntax");
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        crate::terlan_hir::syntax_module_output_to_interface(&provider),
    )]);
    let consumer = crate::terlan_syntax::parse_module_as_syntax_output(
        "module fixture.Consumer.\nimport std.core.Option.\npub keep(value: Option[String]): Option[String] -> value.\n",
    )
    .expect("consumer syntax");
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&consumer, &interfaces)
            .module;
    let core = super::super::lower_syntax_module_output_to_core(&consumer, &resolved);
    let keep = core
        .functions
        .iter()
        .find(|function| function.name == "keep")
        .expect("keep function");

    let structural = CoreType::Apply {
        constructor: "Option".to_string(),
        args: vec![CoreType::String],
    };
    assert_eq!(keep.params[0].core_ty, Some(structural.clone()));
    assert_eq!(keep.core_return_type, Some(structural));
}

#[test]
fn list_type_heads_keep_their_lexical_owner_across_core_lowering() {
    use crate::terlan_hir::{
        resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
    };
    use crate::terlan_syntax::parse_module_as_syntax_output as parse;

    let boxes = parse("module fixture.Boxes.\npub struct List[T] { value: T }.\n").unwrap();
    let interfaces = HashMap::from([(
        boxes.module_name.clone(),
        syntax_module_output_to_interface(&boxes),
    )]);
    for (header, expected) in [
        (
            "import fixture.Boxes.{List}.\nmodule fixture.Consumer.",
            "fixture.Boxes.List",
        ),
        (
            "module fixture.Local.\npub struct List[T] { value: T }.",
            "fixture.Local.List",
        ),
        ("module fixture.Generic.", "List"),
        ("module fixture.Ordinary.", ""),
    ] {
        let params = if expected == "List" {
            "List[_], T"
        } else {
            "T"
        };
        let syntax = parse(&format!(
            "{header}\npub keep[{params}](x: List[T]): List[T] -> x.\n"
        ))
        .unwrap();
        let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
        let core = super::super::lower_syntax_module_output_to_core(&syntax, &resolved);
        let keep = core.functions.iter().find(|f| f.name == "keep").unwrap();
        let element = CoreType::Named("T".into());
        let target = if expected.is_empty() {
            CoreType::List(Box::new(element))
        } else {
            CoreType::Apply {
                constructor: expected.into(),
                args: vec![element],
            }
        };
        assert_eq!(keep.params[0].core_ty.as_ref(), Some(&target), "{header}");
        assert_eq!(keep.core_return_type.as_ref(), Some(&target), "{header}");
    }
}
