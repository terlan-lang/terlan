use super::*;
use crate::terlan_typeck::{CoreMapTypeField, CoreStructTypeField, CoreTupleTypeElem};

fn field(name: &str, ty: CoreType) -> CoreStructTypeField {
    CoreStructTypeField {
        name: name.into(),
        ty,
        is_private: false,
    }
}

#[test]
fn binding_string_alias_uses_the_ordinary_string_type() {
    assert_eq!(
        binding_type("std.js.String.JsString"),
        Some(CoreType::String)
    );
    assert_eq!(
        binding_type("fixture.JsString"),
        Some(CoreType::Named("fixture.JsString".into()))
    );
}

#[test]
fn conditional_record_keys_match_quoted_and_unquoted_field_names() {
    let quoted = CoreType::Map(vec![CoreMapTypeField {
        key: "\"field-name\"".into(),
        operator: ":".into(),
        readonly: false,
        value: CoreType::Bool,
    }]);
    let record = |name| CoreType::Struct {
        name: "fixture.Record".into(),
        fields: std::sync::Arc::from([field(name, CoreType::Bool)]),
    };
    let shared = CoreType::Union(vec![quoted.clone(), record("field-name")]);
    let disjoint = CoreType::Union(vec![quoted, record("other")]);
    assert!(!core_record_keys(&shared).unwrap().is_empty());
    assert!(core_record_keys(&disjoint).unwrap().is_empty());
}

#[test]
fn restored_record_arguments_keep_nested_applications() {
    let mut templates = CallableTemplates::default();
    let record = |ty| CoreType::Struct {
        name: "app.Batch".into(),
        fields: std::sync::Arc::from([field("items", CoreType::List(Box::new(ty)))]),
    };
    templates.nominal_types.insert(
        "app.Batch".into(),
        NominalTypeTemplate {
            module: "app".into(),
            params: vec!["T".into()],
            transparent: true,
            body: record(CoreType::Named("T".into())),
        },
    );
    let applied = |ty| CoreType::Apply {
        constructor: "app.Batch".into(),
        args: vec![ty],
    };
    let expanded = CoreType::List(Box::new(record(record(CoreType::Int))));
    let expected = CoreType::List(Box::new(applied(applied(CoreType::Int))));
    assert_eq!(templates.nominal_inferred_type(expanded, "app"), expected);
}

#[test]
fn nominal_field_projection_substitutes_generic_arguments() {
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "app.Batch".into(),
        NominalTypeTemplate {
            module: "app".into(),
            params: vec!["State".into()],
            transparent: true,
            body: CoreType::Struct {
                name: "app.Batch".into(),
                fields: std::sync::Arc::from([field(
                    "state",
                    CoreType::Apply {
                        constructor: "app.State".into(),
                        args: vec![CoreType::Named("State".into())],
                    },
                )]),
            },
        },
    );
    assert_eq!(
        templates.field_type(
            &CoreType::Apply {
                constructor: "Batch".into(),
                args: vec![CoreType::Int],
            },
            "state",
            "app",
        ),
        Some(CoreType::Apply {
            constructor: "app.State".into(),
            args: vec![CoreType::Int],
        })
    );
}

#[test]
fn nominal_field_projection_handles_concrete_and_invalid_types() {
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "app.Execution".into(),
        NominalTypeTemplate {
            module: "app".into(),
            params: vec![],
            transparent: true,
            body: CoreType::Struct {
                name: "app.Execution".into(),
                fields: std::sync::Arc::from([field("sequence", CoreType::Int)]),
            },
        },
    );
    templates.nominal_types.insert(
        "app.Cycle".into(),
        NominalTypeTemplate {
            module: "app".into(),
            params: vec![],
            transparent: true,
            body: CoreType::Named("Cycle".into()),
        },
    );
    assert_eq!(
        templates.field_type(&CoreType::Named("app.Execution".into()), "sequence", "app"),
        Some(CoreType::Int)
    );
    for ty in [
        CoreType::Int,
        CoreType::Named("Missing".into()),
        CoreType::Named("Cycle".into()),
        CoreType::Apply {
            constructor: "app.Execution".into(),
            args: vec![CoreType::Int],
        },
    ] {
        assert_eq!(templates.field_type(&ty, "sequence", "app"), None);
    }
}

#[test]
fn structural_field_projection_covers_records_products_and_maps() {
    let templates = CallableTemplates::default();
    let product = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::String),
        CoreTupleTypeElem::Field {
            name: "count".into(),
            ty: CoreType::Int,
        },
    ]);
    let record = CoreType::Struct {
        name: "app.Record".into(),
        fields: std::sync::Arc::from([field("enabled", CoreType::Bool)]),
    };
    let map = CoreType::Map(vec![CoreMapTypeField {
        key: "label".into(),
        operator: ":".into(),
        readonly: false,
        value: CoreType::String,
    }]);
    for (ty, name, expected) in [
        (product, "count", Some(CoreType::Int)),
        (record, "enabled", Some(CoreType::Bool)),
        (map, "label", Some(CoreType::String)),
    ] {
        assert_eq!(templates.field_type(&ty, name, "app"), expected);
        assert_eq!(templates.field_type(&ty, "missing", "app"), None);
    }
}

/// The checked argument cannot be recovered by examining the id field.
#[test]
fn whole_record_bindings_keep_unrepresented_generic_arguments() {
    use crate::terlan_typeck::CorePattern;
    let mut templates = CallableTemplates::default();
    templates.nominal_types.insert(
        "fixture.Token".into(),
        NominalTypeTemplate {
            module: "fixture".into(),
            params: vec!["State".into()],
            transparent: true,
            body: CoreType::Struct {
                name: "fixture.Token".into(),
                fields: std::sync::Arc::from([field("id", CoreType::Int)]),
            },
        },
    );
    for state in [CoreType::String, CoreType::Int] {
        let token = CoreType::Apply {
            constructor: "fixture.Token".into(),
            args: vec![state],
        };
        let var = CorePattern::Var("token".into());
        let result = CoreType::Union(vec![
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("ok".into())),
                CoreTupleTypeElem::Field {
                    name: "value".into(),
                    ty: token.clone(),
                },
            ]),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("error".into())),
                CoreTupleTypeElem::Field {
                    name: "reason".into(),
                    ty: CoreType::Int,
                },
            ]),
        ]);
        let ok = CorePattern::Constructor {
            name: "Ok".into(),
            constructor_identity: None,
            args: vec![var.clone()],
        };
        for (pattern, ty) in [(var, token.clone()), (ok, result)] {
            let mut variables = HashMap::new();
            super::super::pattern_types::bind_pattern_types_with_templates(
                &pattern,
                &ty,
                &mut variables,
                &templates,
                "fixture",
            );
            assert_eq!(variables.get("token"), Some(&token));
        }
    }
}

#[test]
fn specialization_keys_share_only_exact_declared_record_views() {
    let name = "demo.Account.Account";
    let record = |ty| CoreType::Struct {
        name: name.into(),
        fields: std::sync::Arc::from([field("balance", ty)]),
    };
    let nested = |ty| CoreType::Apply {
        constructor: "demo.State".into(),
        args: vec![CoreType::Union(vec![
            CoreType::AtomLiteral("idle".into()),
            CoreType::Tuple(vec![CoreTupleTypeElem::Field {
                name: "open".into(),
                ty,
            }]),
        ])],
    };
    let mut templates = CallableTemplates::default();
    let key = |ty, templates: &CallableTemplates| {
        super::super::specialization_contract(nested(ty), templates)
    };
    let anchor = key(CoreType::Named(name.into()), &templates);
    assert_ne!(key(record(CoreType::Int), &templates), anchor);
    templates.nominal_types.insert(
        name.into(),
        NominalTypeTemplate {
            module: "app".into(),
            params: vec![],
            body: record(CoreType::Int),
            transparent: true,
        },
    );
    assert_eq!(key(record(CoreType::Int), &templates), anchor);
    assert_ne!(key(record(CoreType::String), &templates), anchor);
    assert_ne!(
        key(CoreType::Named("other.Account.Account".into()), &templates),
        anchor
    );
    let mut private = record(CoreType::Int);
    if let CoreType::Struct { fields, .. } = &mut private {
        std::sync::Arc::make_mut(fields)[0].is_private = true;
    }
    assert_ne!(key(private, &templates), anchor);
    templates
        .nominal_types
        .get_mut(name)
        .unwrap()
        .params
        .push("T".into());
    assert_ne!(key(record(CoreType::Int), &templates), anchor);
}

#[test]
fn trait_output_survives_a_present_option_input() {
    use crate::{
        terlan_hir::resolve_syntax_module_output, terlan_syntax::parse_module_as_syntax_output,
        terlan_typeck::lower_syntax_module_output_to_core,
    };
    let syntax = parse_module_as_syntax_output(
        "module narrow.
pub forward[P, A, F](reader: P, input: A): F -> reader.read(input).
",
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&syntax).module;
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let function = &mut core.functions[0];
    let named = |name: &str| CoreType::Named(name.into());
    let source = |args| CoreType::Apply {
        constructor: "app.Source".into(),
        args,
    };
    function.generic_bounds = vec![source(vec![named("P"), named("A"), named("F")])];
    let reader = named("app.Reader");
    let option = CoreType::Apply {
        constructor: "std.core.Option".into(),
        args: vec![CoreType::Int],
    };
    let provider = |failure: CoreType| nominal_parameters::GenericConformance {
        receiver_position: Some(0),
        declared: source(vec![reader.clone(), option.clone(), failure.clone()]),
        generic_params: vec![],
        instance: source(vec![reader.clone(), option.clone(), failure]),
    };
    let inputs = |payload| {
        HashMap::from([
            ("P".into(), reader.clone()),
            (
                "A".into(),
                CoreType::Tuple(vec![
                    CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
                    CoreTupleTypeElem::Type(payload),
                ]),
            ),
        ])
    };
    let mut templates = CallableTemplates::default();
    templates
        .conformances
        .insert("app.Source".into(), vec![provider(CoreType::String)]);
    let mut values = inputs(CoreType::Int);
    templates.refine_generic_bounds(function, &mut values);
    assert_eq!(values["F"], CoreType::String);
    assert_eq!(values["A"], option);
    let mut wrong = inputs(CoreType::Bool);
    templates.refine_generic_bounds(function, &mut wrong);
    assert_eq!(wrong, inputs(CoreType::Bool));
    templates
        .conformances
        .get_mut("app.Source")
        .unwrap()
        .push(provider(CoreType::Int));
    let mut ambiguous = inputs(CoreType::Int);
    templates.refine_generic_bounds(function, &mut ambiguous);
    assert_eq!(ambiguous, inputs(CoreType::Int));
}

#[test]
fn expanded_provider_input_recovers_the_result_only_witness() {
    use crate::{
        terlan_hir::resolve_syntax_module_output, terlan_syntax::parse_module_as_syntax_output,
        terlan_typeck::lower_syntax_module_output_to_core,
    };
    let syntax = parse_module_as_syntax_output(
        r#"
module fixture.Present.
pub type Missing = Atom["none"].
pub type Present[T] = {Atom["some"], value: T}.
pub type Input[T] = Missing | Present[T].
pub struct Reader { }.
pub trait Source[P, A, F] {
    (reader: P) read(input: A): F.
}.
pub impl Source[Input[Int], String] for Reader {
    (reader: Reader) read(input: Input[Int]): String -> "ok".
}.
pub forward[P: Source[A, F], A, F](reader: P, input: A): F -> reader.read(input).
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let templates = CallableTemplates::new(std::slice::from_ref(&core));
    let function = core.functions.iter().find(|f| f.name == "forward").unwrap();
    let CoreType::Apply { args, .. } = &templates.conformances["Source"][0].instance else {
        panic!("expected an applied provider");
    };
    assert!(matches!(args[1], CoreType::Union(_)));
    let tuple = |tag: &str, ty| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.into())),
            CoreTupleTypeElem::Type(ty),
        ])
    };
    for (input, matches) in [
        (tuple("some", CoreType::Int), true),
        (CoreType::AtomLiteral("none".into()), true),
        (tuple("some", CoreType::Bool), false),
        (tuple("other", CoreType::Int), false),
    ] {
        let mut values =
            HashMap::from([("P".into(), args[0].clone()), ("A".into(), input.clone())]);
        templates.refine_generic_bounds(function, &mut values);
        if matches {
            assert_eq!(values.get("F"), Some(&CoreType::String));
            assert_eq!(values["A"], args[1]);
        } else {
            assert!(!values.contains_key("F"));
            assert_eq!(values["A"], input);
        }
    }
}

#[test]
fn imported_alias_expands_its_body_in_its_defining_module() {
    let mut templates = CallableTemplates::default();
    for (module, name, body) in [
        ("app", "Tag", CoreType::Int),
        ("provider", "Tag", CoreType::String),
        ("provider", "Public", CoreType::Named("Tag".into())),
    ] {
        templates.nominal_types.insert(
            format!("{module}.{name}"),
            NominalTypeTemplate {
                module: module.into(),
                params: vec![],
                body,
                transparent: true,
            },
        );
    }
    assert_eq!(
        templates.pattern_type(&CoreType::Named("provider.Public".into()), "app"),
        CoreType::String
    );
    assert_eq!(
        templates.pattern_type(&CoreType::Named("Tag".into()), "app"),
        CoreType::Int
    );
}

#[test]
fn concrete_owner_inherits_trait_input_binders_despite_unrelated_aliases() {
    use crate::{
        terlan_hir::resolve_syntax_module_output, terlan_syntax::parse_module_as_syntax_output,
        terlan_typeck::lower_syntax_module_output_to_core,
    };
    let syntax = parse_module_as_syntax_output(
        r#"
module fixture.Machine.
pub struct Reader { }.
pub struct Input[Value] { value: Value }.
pub type Row[T] = Input[T].
pub struct Rejected { }.
pub trait Source[P, A, F] {
    (reader: P) read(input: A): F.
}.
pub impl Source[Row[Basis], Rejected] for Reader {
    (reader: Reader) read(input: Input[Basis]): Rejected -> Rejected().
}.
pub forward[P: Source[A, F], A, F](reader: P, input: A): F -> reader.read(input).
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let other =
        parse_module_as_syntax_output("module fixture.Other.\npub type Basis = Int.\n").unwrap();
    let other =
        lower_syntax_module_output_to_core(&other, &resolve_syntax_module_output(&other).module);
    let modules = [core, other];
    let templates = CallableTemplates::new(&modules);
    let function = modules[0]
        .functions
        .iter()
        .find(|f| f.name == "forward")
        .unwrap();
    let provider = &templates.conformances["Source"][0];
    assert_eq!(provider.generic_params, ["Basis"]);
    let CoreType::Apply { args, .. } = &provider.instance else {
        panic!("expected an applied provider");
    };
    let input = CoreType::Apply {
        constructor: "fixture.Machine.Input".into(),
        args: vec![CoreType::String],
    };
    let mut values = HashMap::from([("P".into(), args[0].clone()), ("A".into(), input.clone())]);
    templates.refine_generic_bounds(function, &mut values);
    assert_eq!(values["F"], args[2]);
    assert_eq!(values["A"], input);
    let mut wrong = HashMap::from([("P".into(), args[0].clone()), ("A".into(), CoreType::Int)]);
    templates.refine_generic_bounds(function, &mut wrong);
    assert!(!wrong.contains_key("F"));
}
