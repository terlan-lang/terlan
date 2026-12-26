//! Disjointness must prove every closed alternative impossible before pruning.

use super::core_expr_type;
use super::type_support::{
    canonical_alias_union, canonical_control_type, canonical_scrutinee_type, control_type_covers,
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

#[test]
fn nested_failure_member_reuses_the_declared_error_box_in_either_order() {
    use super::type_support::merge_control_types;
    let failure = CoreType::Union(vec![
        CoreType::AtomLiteral("missing".into()),
        CoreType::String,
    ]);
    let result = CoreType::Union(vec![
        tagged("ok", CoreType::Int),
        tagged("error", failure.clone()),
    ]);
    let direct = tagged("error", CoreType::String);
    for (left, right) in [(direct.clone(), result.clone()), (result.clone(), direct)] {
        assert_eq!(merge_control_types(left, right), Some(result.clone()));
    }
    assert_eq!(merge_control_types(failure, CoreType::Int), None);
}

#[test]
fn nested_result_joins_the_single_success_payload_in_either_order() {
    use super::type_support::merge_control_types;
    let none = CoreType::AtomLiteral("none".into());
    let some = tagged("some", CoreType::Int);
    let error = tagged("error", CoreType::Int);
    let empty = tagged("ok", none.clone());
    let populated = CoreType::Union(vec![error.clone(), tagged("ok", some.clone())]);
    for (left, right) in [(empty.clone(), populated.clone()), (populated, empty)] {
        let Some(CoreType::Union(variants)) = merge_control_types(left, right) else {
            panic!("expected a joined result");
        };
        assert_eq!(variants.len(), 2);
        assert!(variants.contains(&error));
        let expected = tagged("ok", CoreType::Union(vec![none.clone(), some.clone()]));
        assert!(variants.contains(&expected));
    }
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
fn shared_failure_pattern_skips_only_proven_distinct_records() {
    let pattern = CorePattern::Tuple(vec![
        CorePattern::Atom("error".into()),
        CorePattern::Record {
            name: "domain.Failure".into(),
            fields: vec![],
        },
    ]);
    let result = |name: &str| {
        CoreType::Union(vec![
            tagged("ok", CoreType::Int),
            tagged(
                "error",
                CoreType::Struct {
                    name: name.into(),
                    fields: std::sync::Arc::from([]),
                },
            ),
        ])
    };
    assert!(type_excludes_pattern(
        &pattern,
        Some(&result("other.Failure"))
    ));
    for name in ["domain.Failure", "Failure", "Apply(domain.Failure;Int)"] {
        assert!(!type_excludes_pattern(&pattern, Some(&result(name))));
    }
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
            fields: std::sync::Arc::from([]),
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
            Some(CoreType::Named("std.core.Unit.Unit".into()))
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
fn leading_option_joins_as_a_product_inside_a_nested_case_in_both_orders() {
    use super::type_support::merge_control_types;
    let none = CoreType::AtomLiteral("none".into());
    let owner = CoreType::Named("data.Entry".into());
    let entry = tagged("some", owner.clone());
    let option = CoreType::Union(vec![none.clone(), entry.clone()]);
    let history = CoreType::List(Box::new(owner));
    let product = |first: CoreType| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(first),
            CoreTupleTypeElem::Type(history.clone()),
        ])
    };
    let empty = product(none.clone());
    let present = product(entry);
    let joined = product(option);
    let canonical = |ty| canonical_control_type(ty, &NativeConstructorLayouts::new());
    for (a, b) in [
        (empty.clone(), present.clone()),
        (present.clone(), empty.clone()),
    ] {
        let inner = merge_control_types(a.clone(), b.clone()).unwrap();
        assert_eq!(canonical(inner.clone()), joined);
        for (outer, nested) in [(a.clone(), inner.clone()), (inner, b.clone())] {
            assert_eq!(
                canonical(merge_control_types(outer, nested).unwrap()),
                joined
            );
        }
        let left = tagged("some", a);
        let right = CoreType::Union(vec![none.clone(), tagged("some", b)]);
        let result = canonical(merge_control_types(left, right).unwrap());
        assert_eq!(
            result,
            CoreType::Union(vec![none.clone(), tagged("some", joined.clone())])
        );
    }
    let foreign = product(tagged("some", CoreType::Named("other.Entry".into())));
    assert!(merge_control_types(present, foreign).is_none());
    let wrong = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(tagged("some", CoreType::Named("data.Entry".into()))),
        CoreTupleTypeElem::Type(CoreType::List(Box::new(CoreType::String))),
    ]);
    assert!(merge_control_types(empty, wrong).is_none());
}

#[test]
fn different_variant_tags_remain_correlated_when_joining_products() {
    use super::type_support::merge_control_types;
    let left = tagged("left", CoreType::Int);
    let right = tagged("right", CoreType::String);
    assert_eq!(
        merge_control_types(left.clone(), right.clone()),
        Some(CoreType::Union(vec![left, right]))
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

    let exact = CoreType::List(Box::new(some.clone()));
    assert_eq!(canonical_control_type(exact.clone(), &constructors), exact);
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
            fields: std::sync::Arc::from([CoreStructTypeField {
                name: "items".into(),
                ty: CoreType::List(Box::new(CoreType::Int)),
                is_private: false,
            }]),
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
            binding_success: false,
            pattern: CorePattern::List(vec![CorePattern::Var("item".into())]),
            guard: None,
            body: CoreExpr::Var("item".into()),
        }],
    };
    let infer = |ty| {
        super::core_expr_type_with_constructors(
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
    let labeled = |ty| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("entry_probe".into())),
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty,
            },
        ])
    };
    let named = vec![labeled(CoreType::Int), empty.clone()];
    let union = CoreType::Union(named.clone());
    let named_target = native_type(Some(&union), &union.contract_text()).expect("named union");
    assert_eq!(infer(named), Some(named_target));
    assert_eq!(infer(vec![labeled(CoreType::Bool), empty.clone()]), None);
    assert_eq!(
        infer(vec![
            labeled(CoreType::Int),
            alternative.clone(),
            empty.clone()
        ]),
        None
    );
    assert_eq!(infer(vec![entry, alternative, empty]), None);
}

#[test]
fn prepend_preserves_the_checked_list_tail_across_a_binding() {
    let list = CoreType::List(Box::new(CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::Named("AccountNumber".into())),
        CoreTupleTypeElem::Type(CoreType::Named("StatementAmount".into())),
    ])));
    let expr = CoreExpr::ListCons {
        head: Box::new(CoreExpr::Tuple(vec![
            CoreExpr::Var("account".into()),
            CoreExpr::Var("amount".into()),
        ])),
        tail: Box::new(CoreExpr::Var("costs".into())),
    };
    let mut types = HashMap::from([("costs".into(), list.clone())]);
    assert_eq!(core_expr_type(&expr, &types, &HashMap::new()), Some(list));
    types.insert("costs".into(), CoreType::Int);
    assert_eq!(core_expr_type(&expr, &types, &HashMap::new()), None);
}

#[test]
fn optional_tuple_scrutinee_uses_the_same_discriminants_in_both_branch_orders() {
    let payload = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::Float),
        CoreTupleTypeElem::Type(CoreType::List(Box::new(CoreType::Float))),
    ]);
    let some = tagged("some", payload);
    let none = CoreType::AtomLiteral("none".into());
    let constructors = NativeConstructorLayouts::new();
    let canonical = CoreType::Union(vec![none.clone(), some.clone()]);
    for ty in [canonical.clone(), CoreType::Union(vec![some, none.clone()])] {
        assert_eq!(
            canonical_scrutinee_type(ty.clone(), &constructors),
            canonical
        );
        assert_eq!(canonical_control_type(ty, &constructors), canonical);
    }
    let other = CoreType::Union(vec![tagged("present", CoreType::Float), none]);
    assert_eq!(
        canonical_scrutinee_type(other.clone(), &constructors),
        other
    );
}

#[test]
fn scalar_aliases_share_the_inline_union_layout_and_order() {
    let scalar = CoreType::Union(vec![CoreType::Int, CoreType::String, CoreType::Bool]);
    let wrapped = CoreType::Struct {
        name: "Document".into(),
        fields: vec![].into(),
    };
    assert_eq!(
        canonical_alias_union(vec![wrapped.clone(), scalar.clone(), CoreType::Int]),
        vec![wrapped, CoreType::Int, CoreType::String, CoreType::Bool]
    );
    let product = CoreType::List(Box::new(scalar.clone()));
    assert_eq!(
        canonical_alias_union(vec![product.clone(), scalar.clone()]),
        vec![product, scalar]
    );
}

#[test]
fn native_scalar_alias_members_can_be_passed_directly() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module nested_scalar.Input.
struct Document { id: Int }.
type Scalar = Int | Float | String | Bool.
read(value: Document | Scalar): Bool ->
    case value { 4 -> true; "yes" -> true; _ -> false }.
pub check(): Bool ->
    read(4) and read("yes") and not read(Document { id: 4 }).
"#]);
}

#[test]
fn transparent_alias_flattening_stops_at_products_and_boxed_members() {
    let nested = CoreType::Union(vec![
        tagged("detail", CoreType::Int),
        CoreType::AtomLiteral("missing".into()),
    ]);
    let outer = tagged("wrapped", nested.clone());
    assert_eq!(
        canonical_alias_union(vec![outer.clone()]),
        vec![outer.clone()]
    );
    let mixed = vec![nested.clone(), CoreType::String];
    assert_eq!(canonical_alias_union(mixed.clone()), mixed);
    assert_eq!(
        canonical_alias_union(vec![
            nested,
            CoreType::AtomLiteral("missing".into()),
            outer.clone()
        ]),
        vec![
            tagged("detail", CoreType::Int),
            CoreType::AtomLiteral("missing".into()),
            outer
        ]
    );
}

#[test]
fn named_error_and_expanded_result_keep_one_error_discriminant() {
    use super::type_support::merge_control_types;
    let owner = "std.core.Error.Error";
    let layout = CoreType::Struct {
        name: owner.into(),
        fields: std::sync::Arc::from([]),
    };
    let error = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("error".into())),
        CoreTupleTypeElem::Field {
            name: "reason".into(),
            ty: layout.clone(),
        },
    ]);
    let result = CoreType::Union(vec![tagged("ok", CoreType::Int), error]);
    let literal = tagged("error", CoreType::Named(owner.into()));
    for (left, right) in [(literal.clone(), result.clone()), (result.clone(), literal)] {
        assert_eq!(merge_control_types(left, right), Some(result.clone()));
    }
    assert_eq!(
        merge_control_types(CoreType::Named("other.Error".into()), layout),
        None
    );
}

#[test]
fn recursive_record_joins_preserve_the_owner_and_field_contract() {
    use super::type_support::merge_control_types;
    use crate::terlan_typeck::CoreStructTypeField;

    let node = |name: &str, ty: CoreType| CoreType::Struct {
        name: name.into(),
        fields: std::sync::Arc::from([CoreStructTypeField {
            name: "children".into(),
            ty: CoreType::List(Box::new(ty)),
            is_private: false,
        }]),
    };
    let shallow = node("tree.Node", CoreType::Named("tree.Node".into()));
    let expanded = node("tree.Node", node("tree.Node", shallow.clone()));
    for (left, right) in [
        (shallow.clone(), expanded.clone()),
        (expanded, shallow.clone()),
    ] {
        assert_eq!(merge_control_types(left.clone(), right), Some(left));
    }
    for other in [
        node("other.Node", CoreType::Named("tree.Node".into())),
        node("tree.Node", CoreType::Named("other.Node".into())),
        node("tree.Node", CoreType::Int),
    ] {
        assert_eq!(merge_control_types(shallow.clone(), other), None);
    }
}

#[test]
fn list_alternatives_require_a_proof_for_every_possible_input() {
    let list = CoreType::List(Box::new(CoreType::String));
    let qualified = CoreType::Apply {
        constructor: "std.collections.List.List".into(),
        args: vec![CoreType::String],
    };
    for pattern in [
        CorePattern::List(vec![]),
        CorePattern::List(vec![CorePattern::Var("only".into())]),
        CorePattern::ListCons {
            head: Box::new(CorePattern::Var("first".into())),
            tail: Box::new(CorePattern::Wildcard),
        },
    ] {
        for closed in [
            CoreType::Bool,
            CoreType::IntLiteral(5),
            CoreType::String,
            CoreType::Tuple(vec![]),
            CoreType::Union(vec![CoreType::Float, CoreType::Atom]),
        ] {
            assert!(type_excludes_pattern(&pattern, Some(&closed)), "{closed:?}");
        }
        for possible in [
            list.clone(),
            qualified.clone(),
            CoreType::Union(vec![CoreType::Bool, list.clone()]),
            CoreType::Union(vec![CoreType::Bool, CoreType::Dynamic]),
            CoreType::Term,
            CoreType::Deferred,
            CoreType::Named("External".into()),
        ] {
            assert!(
                !type_excludes_pattern(&pattern, Some(&possible)),
                "{possible:?}"
            );
        }
        assert!(!type_excludes_pattern(&pattern, None));
    }
}

#[test]
fn keyed_alternatives_preserve_open_fields_and_runtime_keys() {
    use crate::terlan_typeck::{CoreMapPatternField, CoreMapTypeField};
    let pattern = CorePattern::Map(vec![CoreMapPatternField {
        key: "items".into(),
        required: true,
        value: CorePattern::List(vec![]),
    }]);
    let record = |name: &str, value| {
        CoreType::Map(vec![CoreMapTypeField {
            key: name.into(),
            operator: ":".into(),
            readonly: false,
            value,
        }])
    };
    let list = CoreType::List(Box::new(CoreType::String));
    for input in [
        CoreType::Bool,
        CoreType::IntLiteral(7),
        list.clone(),
        record("other", list.clone()),
        record("items", CoreType::Int),
    ] {
        assert!(type_excludes_pattern(&pattern, Some(&input)), "{input:?}");
    }
    for input in [
        record("items", list.clone()),
        record("items", CoreType::Term),
        record("items", CoreType::Dynamic),
        CoreType::Union(vec![CoreType::Bool, record("items", list.clone())]),
        CoreType::Apply {
            constructor: "std.collections.Map.Map".into(),
            args: vec![CoreType::String, list],
        },
        CoreType::Deferred,
    ] {
        assert!(!type_excludes_pattern(&pattern, Some(&input)), "{input:?}");
    }
}

#[test]
fn stored_slots_share_only_their_own_open_domain() {
    use super::type_support::control_types_equivalent as equivalent;
    use crate::compiler::native_ir::dynamic_return::{scalar_storage, shared_scalar_storage};
    for (own, other) in [
        (CoreType::Term, CoreType::Dynamic),
        (CoreType::Dynamic, CoreType::Term),
    ] {
        let scalar = scalar_storage(&own).unwrap();
        let field = shared_scalar_storage(&scalar).unwrap();
        let different = shared_scalar_storage(&scalar_storage(&other).unwrap()).unwrap();
        assert!(!equivalent(&scalar, &field));
        for (source, stored) in [(&scalar, &field), (&field, &scalar)] {
            let make =
                |value: &CoreType| tagged("selected", CoreType::List(Box::new(value.clone())));
            assert!(equivalent(&make(source), &make(stored)));
            assert!(!equivalent(&make(source), &make(&different)));
            assert!(!equivalent(&make(source), &make(&CoreType::Deferred)));
            assert!(!equivalent(&make(source), &make(&own)));
        }
    }
}

#[test]
fn shared_fields_cover_scalar_producers_in_only_one_direction() {
    use crate::compiler::native_ir::dynamic_return::{scalar_storage, shared_scalar_storage};
    for domain in [CoreType::Term, CoreType::Dynamic] {
        let scalar = scalar_storage(&domain).unwrap();
        let field = shared_scalar_storage(&scalar).unwrap();
        assert!(!control_type_covers(&field, &scalar));
        for wrap in [
            |value| tagged("selected", value),
            |value| tagged("selected", CoreType::List(Box::new(value))),
        ] {
            let local = wrap(scalar.clone());
            let shared = wrap(field.clone());
            assert!(control_type_covers(&shared, &local));
            assert!(!control_type_covers(&local, &shared));
            assert!(!control_type_covers(&shared, &wrap(domain.clone())));
        }
    }
}
