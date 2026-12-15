//! Disjointness must prove every closed alternative impossible before pruning.

use super::type_support::{
    canonical_control_type, canonical_scrutinee_type, control_type_covers, core_expr_type,
    type_excludes_pattern,
};
use crate::compiler::native_ir::constructors::NativeConstructorLayouts;
use crate::terlan_typeck::{CoreExpr, CoreIfClause, CorePattern, CoreTupleTypeElem, CoreType};
use std::collections::HashMap;

fn tagged(tag: &str, value: CoreType) -> CoreType {
    CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.into())),
        CoreTupleTypeElem::Type(value),
    ])
}

fn error_pattern() -> CorePattern {
    CorePattern::Tuple(vec![
        CorePattern::Atom("error".into()),
        CorePattern::Var("reason".into()),
    ])
}

#[test]
fn disjoint_closed_union_is_excluded_but_overlapping_union_is_retained() {
    let option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".into()),
        tagged("some", CoreType::String),
    ]);
    assert!(type_excludes_pattern(&error_pattern(), Some(&option)));
    let result = CoreType::Union(vec![
        tagged("ok", CoreType::Int),
        tagged("error", CoreType::String),
    ]);
    assert!(!type_excludes_pattern(&error_pattern(), Some(&result)));
}

#[test]
fn unknown_nominal_and_dynamic_alternatives_are_not_pruned() {
    for ty in [
        CoreType::Dynamic,
        CoreType::Named("External".into()),
        CoreType::Union(vec![tagged("some", CoreType::Int), CoreType::Dynamic]),
    ] {
        assert!(!type_excludes_pattern(&error_pattern(), Some(&ty)));
    }
    assert!(!type_excludes_pattern(&error_pattern(), None));
}

#[test]
fn tuple_arity_and_aliases_use_the_same_disjointness_proof() {
    let alias = CorePattern::Alias {
        alias: "failure".into(),
        pattern: Box::new(error_pattern()),
    };
    assert!(type_excludes_pattern(&alias, Some(&CoreType::Bool)));
    assert!(type_excludes_pattern(
        &alias,
        Some(&CoreType::Tuple(vec![]))
    ));
    assert!(!type_excludes_pattern(
        &alias,
        Some(&tagged("error", CoreType::Int))
    ));
}

#[test]
fn tuple_fallbacks_are_disjoint_from_concrete_non_product_values() {
    for ty in [
        CoreType::List(Box::new(CoreType::Int)),
        CoreType::Struct {
            name: "Encoding".into(),
            fields: vec![],
        },
        CoreType::Map(vec![]),
        CoreType::Arrow {
            params: vec![CoreType::Int],
            return_type: Box::new(CoreType::Int),
        },
        CoreType::Never,
    ] {
        assert!(type_excludes_pattern(&error_pattern(), Some(&ty)));
    }
}

#[test]
fn singleton_atom_patterns_are_disjoint_from_products_but_not_unknowns() {
    let pattern = CorePattern::Atom("none".into());
    assert!(type_excludes_pattern(
        &pattern,
        Some(&tagged("some", CoreType::Int))
    ));
    assert!(type_excludes_pattern(
        &pattern,
        Some(&CoreType::AtomLiteral("absent".into()))
    ));
    for ty in [
        CoreType::Atom,
        CoreType::Dynamic,
        CoreType::AtomLiteral("none".into()),
    ] {
        assert!(!type_excludes_pattern(&pattern, Some(&ty)));
    }
}

#[test]
fn unit_expression_alias_and_call_results_share_one_control_join_type() {
    let functions = HashMap::from([(
        ("finish".into(), 0),
        std::sync::Arc::new(CoreType::AtomLiteral("unit".into())),
    )]);
    for expression in [CoreExpr::Atom("Unit".into()), CoreExpr::Var("Unit".into())] {
        let joined = CoreExpr::If {
            clauses: vec![
                CoreIfClause {
                    condition: CoreExpr::Atom("true".into()),
                    body: expression,
                },
                CoreIfClause {
                    condition: CoreExpr::Atom("true".into()),
                    body: CoreExpr::Call {
                        type_args: Vec::new(),
                        function: "finish".into(),
                        args: vec![],
                    },
                },
            ],
        };
        assert_eq!(
            core_expr_type(&joined, &HashMap::new(), &functions),
            Some(CoreType::Named("Unit".into()))
        );
    }
    assert_eq!(
        core_expr_type(&CoreExpr::Atom("none".into()), &HashMap::new(), &functions),
        Some(CoreType::AtomLiteral("none".into()))
    );
}

#[test]
fn product_control_join_preserves_nested_option_identity() {
    let joined = CoreExpr::If {
        clauses: vec![
            CoreIfClause {
                condition: CoreExpr::Var("enabled".into()),
                body: CoreExpr::Tuple(vec![
                    CoreExpr::Int(3),
                    CoreExpr::ConstructorCall {
                        constructor: "Some".into(),
                        constructor_identity: None,
                        type_args: Vec::new(),
                        args: vec![CoreExpr::Int(7)],
                    },
                ]),
            },
            CoreIfClause {
                condition: CoreExpr::Atom("true".into()),
                body: CoreExpr::Tuple(vec![CoreExpr::Int(0), CoreExpr::Atom("none".into())]),
            },
        ],
    };
    assert_eq!(
        core_expr_type(
            &joined,
            &HashMap::from([("enabled".into(), CoreType::Bool)]),
            &HashMap::new(),
        ),
        Some(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::Int),
            CoreTupleTypeElem::Type(CoreType::Union(vec![
                tagged("some", CoreType::Int),
                CoreType::AtomLiteral("none".into()),
            ])),
        ])),
    );
}

#[test]
fn checked_union_recursively_covers_only_its_narrow_runtime_variants() {
    let some = tagged("some", CoreType::Int);
    let option = CoreType::Union(vec![CoreType::AtomLiteral("none".into()), some.clone()]);
    let result = CoreType::Union(vec![
        tagged("ok", option.clone()),
        tagged("error", CoreType::String),
    ]);
    let narrowed = CoreType::Union(vec![
        tagged("ok", some.clone()),
        tagged("error", CoreType::String),
    ]);
    assert!(control_type_covers(&result, &narrowed));
    assert!(!control_type_covers(&narrowed, &result));
    assert!(control_type_covers(&option, &some));
    assert!(control_type_covers(
        &CoreType::List(Box::new(option)),
        &CoreType::List(Box::new(some))
    ));
    assert!(!control_type_covers(&CoreType::Int, &CoreType::String));
}

#[test]
fn checked_control_coverage_recovers_option_inside_applied_result() {
    let payload = CoreType::Named("validation.Payload".to_string());
    let failure = CoreType::Named("validation.Failure".to_string());
    let option = CoreType::Apply {
        constructor: "std.core.Option.Option".to_string(),
        args: vec![payload.clone()],
    };
    let some = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".to_string())),
        CoreTupleTypeElem::Type(payload),
    ]);
    let checked = CoreType::Apply {
        constructor: "std.core.Result.Result".to_string(),
        args: vec![option, failure.clone()],
    };
    let inferred = CoreType::Apply {
        constructor: "std.core.Result.Result".to_string(),
        args: vec![some, failure],
    };

    assert!(control_type_covers(&checked, &inferred));
    assert!(!control_type_covers(&inferred, &checked));
}

#[test]
fn canonical_control_unions_flatten_and_deduplicate_repeated_variants() {
    let some = tagged("some", CoreType::Int);
    let nested = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        CoreType::Union(vec![
            CoreType::AtomLiteral("none".to_string()),
            CoreType::Union(vec![
                CoreType::AtomLiteral("none".to_string()),
                some.clone(),
            ]),
        ]),
    ]);

    assert_eq!(
        canonical_control_type(nested, &NativeConstructorLayouts::new()),
        CoreType::Union(vec![CoreType::AtomLiteral("none".to_string()), some])
    );
}

#[test]
fn canonical_control_unions_preserve_nested_non_option_variants() {
    let nested = CoreType::Union(vec![
        CoreType::AtomLiteral("thin".to_string()),
        CoreType::Union(vec![
            CoreType::Named("validation.SerializedValue".to_string()),
            tagged("css_parts", CoreType::Named("validation.Color".to_string())),
        ]),
    ]);
    let covering = CoreType::Union(vec![
        CoreType::AtomLiteral("thick".to_string()),
        nested.clone(),
    ]);
    let mut constructors = NativeConstructorLayouts::new();
    super::super::constructors::install_structural_type_layouts([&covering], &mut constructors)
        .expect("install covering union layouts");

    assert_eq!(
        canonical_control_type(nested.clone(), &constructors),
        nested
    );
}

#[test]
fn canonical_scrutinee_preserves_exact_some_variant_identity() {
    let some = tagged("some", CoreType::Int);
    let option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        some.clone(),
    ]);
    let mut constructors = NativeConstructorLayouts::new();
    super::super::constructors::install_structural_type_layouts([&option], &mut constructors)
        .expect("install option layouts");

    assert_eq!(canonical_control_type(some.clone(), &constructors), option);
    assert_eq!(canonical_scrutinee_type(some.clone(), &constructors), some);
}

#[test]
fn structural_record_prefix_recovers_checked_fields_without_guessing_unknown_values() {
    use crate::terlan_typeck::{CoreMapExprField, CoreMapTypeField};
    let record = CoreExpr::Map(vec![
        CoreMapExprField {
            key: "url".into(),
            required: true,
            value: CoreExpr::Var("url".into()),
        },
        CoreMapExprField {
            key: "attempts".into(),
            required: true,
            value: CoreExpr::Int(3),
        },
    ]);
    let variables = HashMap::from([("url".into(), CoreType::String)]);
    assert_eq!(
        core_expr_type(&record, &variables, &HashMap::new()),
        Some(CoreType::Map(vec![
            CoreMapTypeField {
                key: "url".into(),
                operator: ":".into(),
                readonly: false,
                value: CoreType::String
            },
            CoreMapTypeField {
                key: "attempts".into(),
                operator: ":".into(),
                readonly: false,
                value: CoreType::Int
            },
        ]))
    );
    assert_eq!(
        core_expr_type(&record, &HashMap::new(), &HashMap::new()),
        None
    );
}

#[test]
fn nested_case_projects_only_the_exact_instantiated_record() {
    use crate::terlan_typeck::{CoreCaseClause, CoreStructTypeField, CoreTypeDecl, CoreVisibility};
    let page = |ty| CoreType::Apply {
        constructor: "sample.Page".into(),
        args: vec![ty],
    };
    let declaration = CoreTypeDecl {
        name: "Page".into(),
        visibility: CoreVisibility::Public,
        params: vec![],
        body: vec![],
        core_body: Some(CoreType::Struct {
            name: page(CoreType::Int).contract_text(),
            fields: vec![CoreStructTypeField {
                name: "items".into(),
                ty: CoreType::List(Box::new(CoreType::Int)),
                is_private: false,
            }],
        }),
    };
    let mut constructors = NativeConstructorLayouts::new();
    super::super::constructors::install_struct_layouts(
        &[("sample", &[declaration])],
        "sample",
        &mut constructors,
    )
    .unwrap();
    let expr = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::FieldAccess {
            base: Box::new(CoreExpr::Var("page".into())),
            field: "items".into(),
        }),
        clauses: vec![CoreCaseClause {
            pattern: CorePattern::List(vec![CorePattern::Var("item".into())]),
            guard: None,
            body: CoreExpr::Var("item".into()),
        }],
    };
    let infer = |ty| {
        super::type_support::core_expr_type_with_constructors(
            &expr,
            &HashMap::from([("page".into(), page(ty))]),
            &HashMap::new(),
            &constructors,
        )
    };
    assert_eq!(infer(CoreType::Int), Some(CoreType::Int));
    assert_eq!(infer(CoreType::String), None);
}

#[test]
fn exact_some_storage_keeps_its_tag_before_the_payload() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module exact_present.
pub type Some[T] = {Atom["some"], value: T}.
struct Reading { number: Int, }.
wrap(value: Reading): Some[Reading] -> Some(value).
read(value: Some[Reading]): Int -> case value { Some(item) -> item.number }.
flag(value: Some[Bool]): Int -> case value { Some(true) -> 1; Some(false) -> 0 }.
pub check(): Bool ->
    read(wrap(Reading {number: 7})) == 7 and flag(Some(true)) == 1 and flag(Some(false)) == 0.
"#]);
}

#[test]
fn union_arguments_preserve_unnamed_and_renamed_source_fields() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module argument_labels.
type Missing = Atom["probe_missing"].
type Present[T] = {Atom["probe_present"], value: T, offset: Int}.
type Input[T] = Missing | Present[T].
struct Reading { number: Int, }.
bare(value: Reading): {Atom["probe_present"], Reading, Int} -> Present(value, 3).
named(value: Reading): {Atom["probe_present"], reading: Reading, delta: Int} -> Present(value, 4).
read(value: Input[Reading]): Int ->
    case value { Missing -> 0; Present(item, offset) -> item.number + offset }.
pub check(): Bool ->
    let sample = named(Reading {number: 9});
    read(bare(Reading {number: 7})) == 10 and read(sample) == 13.
"#]);
}

#[test]
fn equality_widens_a_local_tagged_product_in_either_order() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module local_comparison.
type None = Atom["none"].
type Some[T] = {Atom["some"], value: T}.
type Option[T] = None | Some[T].
matches(reply: Option[String], expected: String): Bool ->
    let local = Some(expected);
    reply == local and local == reply and (local != reply) == false.
pub check(): Bool ->
    matches(Some("alpha"), "alpha") and matches(None, "alpha") == false
        and matches(Some("beta"), "alpha") == false.
"#]);
}

#[test]
fn local_product_equality_preserves_a_non_option_tag() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module product_comparison.
type Empty = Atom["empty_probe"].
type Entry[T] = {Atom["entry_probe"], value: T, offset: Int}.
type Input[T] = Empty | Entry[T].
matches(reply: Input[String], expected: String, offset: Int): Bool ->
    let local = Entry(expected, offset);
    local == reply and reply == local and (local != reply) == false.
pub check(): Bool ->
    matches(Entry("alpha", 2), "alpha", 2) and matches(Empty, "alpha", 2) == false
        and matches(Entry("alpha", 3), "alpha", 2) == false.
"#]);
}

#[test]
fn projected_tuple_cast_requires_one_matching_tag_and_payload() {
    use crate::compiler::native_ir::expression::{infer_native_type, native_type};
    let entry = tagged("entry_probe", CoreType::Int);
    let alternative = tagged("entry_probe", CoreType::Bool);
    let empty = CoreType::AtomLiteral("empty_probe".into());
    let source = native_type(Some(&entry), &entry.contract_text()).expect("raw tuple");
    let variables = HashMap::from([("local".into(), source)]);
    let infer = |arms| {
        infer_native_type(
            &CoreExpr::Cast {
                expr: Box::new(CoreExpr::Var("local".into())),
                target_type: CoreType::Union(arms),
            },
            &variables,
            &HashMap::new(),
        )
    };
    let valid = vec![entry.clone(), empty.clone()];
    let expected = CoreType::Union(valid.clone());
    let target = native_type(Some(&expected), &expected.contract_text()).expect("union");
    assert_ne!(source, target);
    assert_eq!(infer(valid), Some(target));
    assert_eq!(infer(vec![alternative.clone(), empty.clone()]), None);
    assert_eq!(infer(vec![entry, alternative, empty]), None);
}
