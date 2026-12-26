use std::collections::HashMap;

use super::*;

/// Verifies constructor patterns receive the selected `Result` payload.
#[test]
fn result_constructor_binds_only_its_payload_type() {
    let ty = CoreType::Apply {
        constructor: "std.core.Result.Result".to_string(),
        args: vec![CoreType::Int, CoreType::String],
    };
    let pattern = CorePattern::Constructor {
        name: "Ok".to_string(),
        constructor_identity: None,
        args: vec![CorePattern::Var("value".to_string())],
    };
    let mut variables = HashMap::new();

    bind_pattern_types(&pattern, &ty, &mut variables);

    assert_eq!(variables.get("value"), Some(&CoreType::Int));
}

/// Verifies transparent `Result` aliases retain constructor payload types.
#[test]
fn expanded_result_union_binds_only_the_selected_payload_type() {
    let ty = CoreType::Union(vec![
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("ok".to_string())),
            CoreTupleTypeElem::Field {
                name: "value".to_string(),
                ty: CoreType::Int,
            },
        ]),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("error".to_string())),
            CoreTupleTypeElem::Field {
                name: "reason".to_string(),
                ty: CoreType::String,
            },
        ]),
    ]);
    let pattern = CorePattern::Constructor {
        name: "Ok".to_string(),
        constructor_identity: None,
        args: vec![CorePattern::Var("value".to_string())],
    };
    let mut variables = HashMap::new();

    bind_pattern_types(&pattern, &ty, &mut variables);

    assert_eq!(variables.get("value"), Some(&CoreType::Int));
}

/// Imported constructor aliases can add a provider prefix to their physical tag.
#[test]
fn uniquely_prefixed_constructor_tag_binds_its_payload_type() {
    let ty = CoreType::Union(vec![
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("provider_failed".to_string())),
            CoreTupleTypeElem::Type(CoreType::String),
        ]),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("provider_ready".to_string())),
            CoreTupleTypeElem::Type(CoreType::Int),
        ]),
    ]);
    let pattern = CorePattern::Constructor {
        name: "Failed".to_string(),
        constructor_identity: Some("fixture.Event.Failed".to_string()),
        args: vec![CorePattern::Var("failure".to_string())],
    };
    let mut variables = HashMap::new();

    bind_pattern_types(&pattern, &ty, &mut variables);

    assert_eq!(variables.get("failure"), Some(&CoreType::String));
}

/// A short alias must not guess between two providers with the same suffix.
#[test]
fn ambiguous_prefixed_constructor_tags_do_not_bind_payload_type() {
    let ty = CoreType::Union(vec![
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("left_failed".to_string())),
            CoreTupleTypeElem::Type(CoreType::String),
        ]),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("right_failed".to_string())),
            CoreTupleTypeElem::Type(CoreType::Int),
        ]),
    ]);
    let pattern = CorePattern::Constructor {
        name: "Failed".to_string(),
        constructor_identity: Some("fixture.Event.Failed".to_string()),
        args: vec![CorePattern::Var("failure".to_string())],
    };
    let mut variables = HashMap::new();

    bind_pattern_types(&pattern, &ty, &mut variables);

    assert!(!variables.contains_key("failure"));
}

#[test]
fn transparent_generic_tuple_alias_binds_concrete_pattern_fields() {
    let core = crate::compiler::native_ir::source_constructor_test::checked_provider(
        "module app.Envelope. \
         pub type Payload[T] = {Atom[\"payload\"], T}. \
         pub type Envelope[T] = {Atom[\"envelope\"], value: Payload[T]}.",
    );
    let templates = super::super::application_callable_templates(&[core]);
    let ty = CoreType::Apply {
        constructor: "Envelope".to_string(),
        args: vec![CoreType::Int],
    };
    let pattern = CorePattern::Tuple(vec![
        CorePattern::Atom("envelope".to_string()),
        CorePattern::Var("value".to_string()),
    ]);
    let mut variables = HashMap::new();

    bind_pattern_types_with_templates(&pattern, &ty, &mut variables, &templates, "app.Envelope");

    assert_eq!(
        variables.get("value"),
        Some(&CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("payload".to_string())),
            CoreTupleTypeElem::Type(CoreType::Int),
        ]))
    );
}

#[test]
fn pattern_heads_preserve_nested_arguments_and_stop_on_cycles() {
    let named = |name: &str| CoreType::Named(name.into());
    let identity = |arg| CoreType::Apply {
        constructor: "Id".into(),
        args: vec![arg],
    };
    let field = named("private.Token");
    let list = CoreType::List(Box::new(field.clone()));
    let project = |ty: &CoreType| match ty {
        CoreType::Named(name) if name == "View" => Some(named("Items")),
        CoreType::Named(name) if name == "Items" => Some(list.clone()),
        CoreType::Named(name) if name == "Growth" => Some(identity(named("Growth"))),
        CoreType::Named(name) if name == "Cycle" => Some(named("Other")),
        CoreType::Named(name) if name == "Other" => Some(named("Cycle")),
        CoreType::Apply { constructor, args } if constructor == "Id" => Some(args[0].clone()),
        _ => None,
    };
    let mut variables = HashMap::new();
    let pattern = CorePattern::List(vec![CorePattern::Var("item".into())]);
    bind_pattern_types_with_projection(
        &pattern,
        &identity(identity(identity(named("View")))),
        &mut variables,
        "app",
        &project,
    );
    assert_eq!(variables.get("item"), Some(&field));
    assert_eq!(pattern_head(&named("Cycle"), &project), None);
    assert_eq!(pattern_head(&named("Growth"), &project), None);
    assert_eq!(pattern_head(&field, &project), None);
}
