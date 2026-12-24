use super::*;

fn linked_nullary(name: &str, result: CoreType) -> LinkedFunctions {
    HashMap::from([(
        name.to_owned(),
        HashMap::from([(
            0,
            CoreType::Arrow {
                params: Vec::new(),
                return_type: Box::new(result),
            },
        )]),
    )])
}

#[test]
fn typed_lambda_js_casts_preserve_parameter_contracts() {
    let lambda = CoreExpr::Lam {
        params: vec![crate::terlan_typeck::CorePattern::Var("value".into())],
        parameter_types: vec![Some(CoreType::Int)],
        body: Box::new(CoreExpr::Int(1)),
    };
    let arrow = |parameter| CoreType::Arrow {
        params: vec![parameter],
        return_type: Box::new(CoreType::Int),
    };
    assert!(cast_can_lower_as_js_identity(
        &lambda,
        &arrow(CoreType::Int)
    ));
    assert!(!cast_can_lower_as_js_identity(
        &lambda,
        &arrow(CoreType::String)
    ));

    let nullable_string = CoreType::Union(vec![
        CoreType::String,
        CoreType::Named("std.js.Null.Null".into()),
    ]);
    let reversed = CoreType::Union(vec![
        CoreType::Named("std.js.Null.Null".into()),
        CoreType::String,
    ]);
    assert!(core_type_is_js_identity_assignable(
        &arrow(nullable_string.clone()),
        &arrow(reversed),
    ));
    assert!(!core_type_is_js_identity_assignable(
        &arrow(CoreType::String),
        &arrow(nullable_string),
    ));
}

#[test]
fn linked_optional_callbacks_widen_returns_without_wrapping_the_function() {
    let reader = |params, result| CoreType::Arrow {
        params,
        return_type: Box::new(result),
    };
    let source = reader(Vec::new(), CoreType::String);
    let environment = HashMap::from([("read".into(), source)]);
    for (params, result, erased) in [
        (Vec::new(), CoreType::String, true),
        (Vec::new(), CoreType::Int, false),
        (vec![CoreType::Int], CoreType::String, false),
    ] {
        let callback = reader(params, CoreType::Union(vec![CoreType::Bool, result]));
        let option = CoreType::Union(vec![
            CoreType::AtomLiteral("none".into()),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
                CoreTupleTypeElem::Type(CoreType::Union(vec![CoreType::Bool, callback])),
            ]),
        ]);
        let present = CoreExpr::Tuple(vec![
            CoreExpr::Atom("some".into()),
            CoreExpr::Var("read".into()),
        ]);
        let mut expression = CoreExpr::Cast {
            expr: Box::new(present.clone()),
            target_type: option,
        };
        prepare_expr(&mut expression, &HashMap::new(), &environment);
        assert_eq!(expression == present, erased);
    }
}

#[test]
fn optional_void_callbacks_erase_only_canonical_unit_alias_casts() {
    let callback = |result| CoreType::Arrow {
        params: vec![CoreType::String],
        return_type: Box::new(result),
    };
    let environment = HashMap::from([("update".into(), callback(CoreType::Named("Unit".into())))]);
    let present = CoreExpr::Tuple(vec![
        CoreExpr::Atom("some".into()),
        CoreExpr::Var("update".into()),
    ]);
    for (result, erased) in [
        (CoreType::Named("std.core.Unit".into()), true),
        (CoreType::Named("std.core.Unit.Unit".into()), true),
        (CoreType::AtomLiteral("unit".into()), true),
        (CoreType::Named("fixture.Unit.Unit".into()), false),
    ] {
        let mut expr = CoreExpr::Cast {
            expr: Box::new(present.clone()),
            target_type: CoreType::Union(vec![
                CoreType::AtomLiteral("none".into()),
                CoreType::Tuple(vec![
                    CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
                    CoreTupleTypeElem::Field {
                        name: "value".into(),
                        ty: callback(result),
                    },
                ]),
            ]),
        };
        prepare_expr(&mut expr, &HashMap::new(), &environment);
        assert_eq!(expr == present, erased);
    }
}

#[test]
fn checked_empty_list_witnesses_are_identity_casts_only_for_list_targets() {
    let integers = CoreType::List(Box::new(CoreType::Int));
    let empty = CoreExpr::List(Vec::new());
    assert!(cast_can_lower_as_js_identity(&empty, &integers));
    assert!(!cast_can_lower_as_js_identity(&empty, &CoreType::Int));
    assert!(!cast_can_lower_as_js_identity(
        &empty,
        &CoreType::Apply {
            constructor: "std.js.Array.Array".into(),
            args: vec![CoreType::Int],
        }
    ));
    assert!(!cast_can_lower_as_js_identity(
        &CoreExpr::List(vec![CoreExpr::Var("unknown".into())]),
        &integers,
    ));
    assert!(!cast_can_lower_as_js_identity(
        &CoreExpr::Cast {
            expr: Box::new(CoreExpr::Var("values".into())),
            target_type: CoreType::List(Box::new(CoreType::Dynamic)),
        },
        &integers,
    ));
}

#[test]
fn tagged_tuple_widens_to_matching_union_without_a_js_conversion() {
    let some_bool = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
        CoreTupleTypeElem::Field {
            name: "value".into(),
            ty: CoreType::Bool,
        },
    ]);
    let option_bool = CoreType::Union(vec![
        CoreType::AtomLiteral("none".into()),
        some_bool.clone(),
    ]);
    let present = CoreExpr::Tuple(vec![
        CoreExpr::Atom("some".into()),
        CoreExpr::Var("true".into()),
    ]);

    assert!(cast_can_lower_as_js_identity(&present, &option_bool));
    assert!(core_type_is_js_identity_assignable(
        &CoreType::Union(vec![CoreType::AtomLiteral("none".into()), some_bool]),
        &option_bool,
    ));
    assert!(!cast_can_lower_as_js_identity(
        &CoreExpr::Tuple(vec![CoreExpr::Atom("some".into()), CoreExpr::Int(1)]),
        &option_bool,
    ));
    assert!(!cast_can_lower_as_js_identity(
        &CoreExpr::Tuple(vec![
            CoreExpr::Atom("some".into()),
            CoreExpr::Var("unknown".into())
        ]),
        &option_bool,
    ));
}

#[test]
fn linked_list_casts_recover_let_and_list_pattern_binding_types() {
    let coordinate = CoreType::Named("fixture.Coordinate".into());
    let coordinates = CoreType::List(Box::new(coordinate.clone()));
    let functions = linked_nullary("coordinate", coordinate.clone());
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: CorePattern::Var("point".into()),
            value: CoreExpr::Call {
                function: "coordinate".into(),
                type_args: Vec::new(),
                args: Vec::new(),
            },
        }],
        body: Box::new(CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(vec![CoreExpr::Var("point".into())])),
            target_type: coordinates.clone(),
        }),
    };
    assert_eq!(
        prepare_expr(&mut expression, &functions, &HashMap::new()),
        Some(coordinates.clone())
    );
    let CoreExpr::Let { body, .. } = expression else {
        panic!("expected let expression");
    };
    assert!(matches!(*body, CoreExpr::List(_)));

    let mut environment = HashMap::new();
    bind_pattern_type(
        &CorePattern::ListCons {
            head: Box::new(CorePattern::Var("first".into())),
            tail: Box::new(CorePattern::Var("rest".into())),
        },
        &coordinates,
        &mut environment,
    );
    assert_eq!(environment.get("first"), Some(&coordinate));
    assert_eq!(environment.get("rest"), Some(&coordinates));
}

#[test]
fn linked_list_casts_widen_known_elements_into_a_union() {
    let name = CoreType::Named("std.js.String.JsString".into());
    let callback = CoreType::Apply {
        constructor: "std.js.Callable.VariadicCallable".into(),
        args: vec![CoreType::Named("std.js.Callable.AnyArguments".into())],
    };
    let target_type = CoreType::List(Box::new(CoreType::Union(vec![
        name.clone(),
        callback.clone(),
        CoreType::Int,
    ])));
    let functions = linked_nullary("name", name);
    let environment = HashMap::from([("configure".into(), callback)]);
    let name = CoreExpr::Call {
        function: "name".into(),
        type_args: Vec::new(),
        args: Vec::new(),
    };
    for (second, compatible) in [
        (CoreExpr::Var("configure".into()), true),
        (CoreExpr::Atom("true".into()), false),
        (CoreExpr::Var("unknown".into()), false),
    ] {
        let mut expression = CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(vec![name.clone(), second])),
            target_type: target_type.clone(),
        };
        prepare_expr(&mut expression, &functions, &environment);
        assert_eq!(matches!(expression, CoreExpr::List(_)), compatible);
    }
}

#[test]
fn linked_lists_keep_named_factories_as_javascript_functions() {
    let result = CoreType::Arrow {
        params: vec![CoreType::String],
        return_type: Box::new(CoreType::Bool),
    };
    let functions = linked_nullary("factory", result.clone());
    for (domain, erased) in [("NeverArguments", true), ("UnknownArguments", false)] {
        let target = CoreType::List(Box::new(CoreType::Union(vec![
            CoreType::String,
            CoreType::Apply {
                constructor: "std.js.Callable.VariadicFunction".into(),
                args: vec![
                    CoreType::Named(format!("std.js.Callable.{domain}")),
                    result.clone(),
                ],
            },
        ])));
        let mut value = CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(vec![
                CoreExpr::Binary("token".into()),
                CoreExpr::Var("factory".into()),
            ])),
            target_type: target,
        };
        prepare_expr(&mut value, &functions, &HashMap::new());
        assert_eq!(matches!(value, CoreExpr::List(_)), erased);
    }
}

#[test]
fn linked_variable_casts_retain_non_identity_conversions() {
    let mut environment = HashMap::new();
    environment.insert("value".into(), CoreType::Int);
    let mut expression = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Var("value".into())),
        target_type: CoreType::String,
    };
    assert_eq!(
        prepare_expr(&mut expression, &HashMap::new(), &environment),
        Some(CoreType::String)
    );
    assert!(matches!(expression, CoreExpr::Cast { .. }));
}

#[test]
fn records_widen_into_union_arms_with_matching_required_fields() {
    let record = |key: &str, operator: &str, value| {
        CoreType::Map(vec![CoreMapTypeField {
            key: key.into(),
            operator: operator.into(),
            readonly: false,
            value,
        }])
    };
    let target = CoreType::Union(vec![
        CoreType::String,
        record(
            "value",
            ":",
            CoreType::Union(vec![CoreType::String, CoreType::Bool]),
        ),
    ]);
    for (source, widened) in [
        (record("value", ":", CoreType::Bool), true),
        (record("value", ":", CoreType::Int), false),
        (record("value", "=>", CoreType::Bool), false),
        (record("other", ":", CoreType::Bool), false),
    ] {
        assert_eq!(
            core_type_is_js_identity_assignable(&source, &target),
            widened
        );
    }
}

#[test]
fn contextual_constructor_tuple_keeps_ordinary_javascript_strings() {
    let source = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::String),
        CoreTupleTypeElem::Type(CoreType::Bool),
    ]);
    let target = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::Named("std.js.String.JsString".into())),
        CoreTupleTypeElem::Type(CoreType::Bool),
    ]);
    assert!(core_type_is_js_identity_assignable(&source, &target));
    assert!(core_type_is_js_identity_assignable(&target, &source));
}

#[test]
fn linked_field_reads_preserve_typed_optional_payloads() {
    let string = CoreType::Named("std.js.String.JsString".into());
    let payload = CoreExpr::Tuple(vec![
        CoreExpr::Atom("some".into()),
        CoreExpr::FieldAccess {
            base: Box::new(CoreExpr::Var("state".into())),
            field: "label".into(),
        },
    ]);
    let target_type = CoreType::Union(vec![
        CoreType::AtomLiteral("none".into()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: string.clone(),
            },
        ]),
    ]);
    for (field_type, erased) in [(string, true), (CoreType::Bool, false)] {
        let environment = HashMap::from([(
            "state".into(),
            CoreType::Map(vec![crate::terlan_typeck::CoreMapTypeField {
                key: "label".into(),
                operator: ":".into(),
                readonly: false,
                value: field_type,
            }]),
        )]);
        let mut expression = CoreExpr::Cast {
            expr: Box::new(payload.clone()),
            target_type: target_type.clone(),
        };
        prepare_expr(&mut expression, &HashMap::new(), &environment);
        assert_eq!(matches!(expression, CoreExpr::Tuple(_)), erased);
    }
}

#[test]
fn linked_tagged_tuple_casts_recover_lexical_payload_types() {
    let handle = CoreType::Named("std.js.Number.JsNumber".into());
    let option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".into()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: handle.clone(),
            },
        ]),
    ]);
    let environment = HashMap::from([("handle".into(), handle)]);
    let mut expression = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Tuple(vec![
            CoreExpr::Atom("some".into()),
            CoreExpr::Var("handle".into()),
        ])),
        target_type: option.clone(),
    };

    assert!(matches!(
        prepare_expr(&mut expression, &HashMap::new(), &environment),
        Some(CoreType::Tuple(_))
    ));
    assert!(matches!(expression, CoreExpr::Tuple(_)));
}

#[test]
fn linked_case_lambda_and_comprehension_scopes_erase_only_identity_casts() {
    let coordinate = CoreType::Named("fixture.Coordinate".into());
    let coordinates = CoreType::List(Box::new(coordinate.clone()));
    let mut environment = HashMap::new();
    environment.insert("pending".into(), coordinates.clone());
    let list_cast = |name: &str| CoreExpr::Cast {
        expr: Box::new(CoreExpr::List(vec![CoreExpr::Var(name.into())])),
        target_type: coordinates.clone(),
    };
    let mut case = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("pending".into())),
        clauses: vec![crate::terlan_typeck::CoreCaseClause {
            binding_success: false,
            pattern: CorePattern::ListCons {
                head: Box::new(CorePattern::Var("point".into())),
                tail: Box::new(CorePattern::Var("rest".into())),
            },
            guard: Some(CoreExpr::Cast {
                expr: Box::new(CoreExpr::Var("point".into())),
                target_type: coordinate.clone(),
            }),
            body: list_cast("point"),
        }],
    };
    assert_eq!(
        prepare_expr(&mut case, &HashMap::new(), &environment),
        Some(coordinates.clone())
    );
    let CoreExpr::Case { clauses, .. } = case else {
        panic!("expected case expression");
    };
    assert!(matches!(clauses[0].guard, Some(CoreExpr::Var(_))));
    assert!(matches!(clauses[0].body, CoreExpr::List(_)));

    let mut lambda = CoreExpr::Lam {
        params: vec![CorePattern::Var("point".into())],
        parameter_types: vec![Some(coordinate.clone())],
        body: Box::new(list_cast("point")),
    };
    assert_eq!(
        prepare_expr(&mut lambda, &HashMap::new(), &HashMap::new()),
        Some(CoreType::Arrow {
            params: vec![coordinate.clone()],
            return_type: Box::new(coordinates.clone()),
        })
    );

    let mut comprehension = CoreExpr::ListComprehension {
        expr: Box::new(CoreExpr::Cast {
            expr: Box::new(CoreExpr::Var("point".into())),
            target_type: coordinate.clone(),
        }),
        generators: vec![crate::terlan_typeck::CoreListComprehensionGenerator {
            pattern: CorePattern::Var("point".into()),
            source: CoreExpr::Var("pending".into()),
        }],
        guards: vec![CoreExpr::Cast {
            expr: Box::new(CoreExpr::Var("point".into())),
            target_type: coordinate.clone(),
        }],
        lift: None,
    };
    assert_eq!(
        prepare_expr(&mut comprehension, &HashMap::new(), &environment,),
        Some(coordinates)
    );
}

#[test]
fn structural_patterns_retain_each_checked_binding_type() {
    let mut environment = HashMap::new();
    bind_pattern_type(
        &CorePattern::Alias {
            alias: "pair".into(),
            pattern: Box::new(CorePattern::Tuple(vec![
                CorePattern::Var("count".into()),
                CorePattern::Var("label".into()),
            ])),
        },
        &CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::Int),
            CoreTupleTypeElem::Field {
                name: "label".into(),
                ty: CoreType::String,
            },
        ]),
        &mut environment,
    );
    assert!(matches!(environment.get("pair"), Some(CoreType::Tuple(_))));
    assert_eq!(environment.get("count"), Some(&CoreType::Int));
    assert_eq!(environment.get("label"), Some(&CoreType::String));

    bind_pattern_type(
        &CorePattern::List(vec![CorePattern::Var("item".into())]),
        &CoreType::List(Box::new(CoreType::Bool)),
        &mut environment,
    );
    bind_pattern_type(
        &CorePattern::Constructor {
            name: "Some".into(),
            constructor_identity: None,
            args: vec![CorePattern::Var("optional".into())],
        },
        &CoreType::Apply {
            constructor: "Option".into(),
            args: vec![CoreType::Float],
        },
        &mut environment,
    );
    assert_eq!(environment.get("item"), Some(&CoreType::Bool));
    assert_eq!(environment.get("optional"), Some(&CoreType::Float));
    assert_eq!(
        constructor_pattern_payload(
            &CoreType::Apply {
                constructor: "Result".into(),
                args: vec![CoreType::Int, CoreType::String],
            },
            "Err",
        ),
        Some(&CoreType::String)
    );
    assert_eq!(
        common_type(&[Some(CoreType::Int), Some(CoreType::Int)]),
        Some(CoreType::Int)
    );
    assert_eq!(
        common_type(&[Some(CoreType::Int), Some(CoreType::String)]),
        None
    );
    assert_eq!(common_type(&[]), None);
}

#[test]
fn formal_linking_emits_lists_from_let_and_case_pattern_variables() {
    let source = r#"
module js_cast_scope.
make(): Int -> 1.
pub check(pending: List[Int]): List[Int] ->
    case pending {
        [] -> let point = make(); [point];
        [first | _rest] -> [first]
    }.
"#;
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "js_cast_scope.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile scoped JavaScript cast fixture");
    let linked = super::super::source_linking::link_libraries(
        &compiled.core,
        std::path::Path::new("js_cast_scope.terl"),
    )
    .expect("link scoped JavaScript cast fixture");
    let js = super::super::direct_ast::emit_core_module_with_direct_oxc_ast(&linked)
        .expect("emit scoped JavaScript cast fixture");
    assert!(js.contains("function check"), "{js}");
}

#[test]
fn formal_linking_emits_some_lexical_call_arguments() {
    let source = r#"
module js_option_argument.

import std.core.Option.{Option, Some}.

accept(value: Option[Bool]): Bool -> value.is_some().

pub create(value: Bool): Bool -> accept(Some(value)).
"#;
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "js_option_argument.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile Option[Bool] JavaScript argument fixture");
    let linked = super::super::source_linking::link_libraries(
        &compiled.core,
        std::path::Path::new("js_option_argument.terl"),
    )
    .expect("link Option[Bool] JavaScript argument fixture");
    let js = super::super::direct_ast::emit_core_module_with_direct_oxc_ast(&linked)
        .expect("emit Option[Bool] JavaScript argument fixture");

    assert!(js.contains("accept([\"some\", value])"), "{js}");
}

#[test]
fn open_result_widening_cannot_justify_a_narrower_target() {
    for target_type in [CoreType::Dynamic, CoreType::Term] {
        let value = CoreExpr::Var("payload".into());
        assert!(cast_can_lower_as_js_identity(&value, &target_type));
        let widened = CoreExpr::Cast {
            expr: Box::new(value),
            target_type,
        };
        assert!(!cast_can_lower_as_js_identity(&widened, &CoreType::Int));
        assert!(!cast_can_lower_as_js_identity(
            &widened,
            &CoreType::List(Box::new(CoreType::Int))
        ));
    }
}
