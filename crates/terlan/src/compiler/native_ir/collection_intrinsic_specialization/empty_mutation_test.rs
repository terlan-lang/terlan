//! Mutation witnesses must use the correct lexical scope and collection owner.

use super::*;

fn consumer_fixture() -> (CoreExpr, FunctionTypes) {
    let call = CoreExpr::RemoteCall {
        module: "consumer".to_string(),
        function: "choose".to_string(),
        type_args: vec![],
        args: vec![
            CoreExpr::Var("state".to_string()),
            CoreExpr::Var("value".to_string()),
        ],
    };
    let functions = HashMap::from([(
        ("consumer".to_string(), "choose".to_string(), 2),
        FunctionSignature {
            generic_params: vec!["T".to_string()],
            params: vec![
                CoreType::List(Box::new(CoreType::Named("T".to_string()))),
                CoreType::Named("T".to_string()),
            ],
            result: CoreType::Named("T".to_string()),
        },
    )]);
    (call, functions)
}

#[test]
fn generic_consumer_uses_other_operands_and_explicit_arguments() {
    let (mut call, functions) = consumer_fixture();
    let binding = CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: CoreExpr::Var("unknown_producer".to_string()),
    };
    for (variables, expected) in [
        (HashMap::new(), None),
        (
            HashMap::from([("value".to_string(), CoreType::Int)]),
            Some(CoreType::List(Box::new(CoreType::Int))),
        ),
    ] {
        assert_eq!(
            infer_binding_use(&binding, &[], &call, &variables, &functions, "fixture"),
            expected
        );
    }
    let CoreExpr::RemoteCall { type_args, .. } = &mut call else {
        unreachable!()
    };
    type_args.push(CoreType::String);
    assert_eq!(
        infer_binding_use(&binding, &[], &call, &HashMap::new(), &functions, "fixture"),
        Some(CoreType::List(Box::new(CoreType::String)))
    );
    assert_eq!(
        infer_binding_use(
            &binding,
            &[],
            &call,
            &HashMap::from([("value".to_string(), CoreType::Int)]),
            &functions,
            "fixture"
        ),
        None
    );
}

#[test]
fn generic_consumer_respects_case_and_lambda_binding_scope() {
    let (call, functions) = consumer_fixture();
    let binding = CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: CoreExpr::Var("unknown_producer".to_string()),
    };
    let outer = HashMap::from([("value".to_string(), CoreType::String)]);
    for (name, expected) in [
        ("value", Some(CoreType::List(Box::new(CoreType::Int)))),
        ("state", None),
    ] {
        let pattern = CorePattern::Var(name.to_string());
        let expressions = [
            CoreExpr::Lam {
                params: vec![pattern.clone()],
                parameter_types: vec![Some(CoreType::Int)],
                body: Box::new(call.clone()),
            },
            CoreExpr::Case {
                scrutinee: Box::new(CoreExpr::Int(1)),
                clauses: vec![crate::terlan_typeck::CoreCaseClause {
                    binding_success: false,
                    pattern,
                    guard: None,
                    body: call.clone(),
                }],
            },
        ];
        for expression in expressions {
            assert_eq!(
                infer_binding_use(&binding, &[], &expression, &outer, &functions, "fixture"),
                expected
            );
        }
    }
}

fn initializer(kind: CorePrimitiveIntrinsic) -> CoreLetBinding {
    CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: CoreExpr::Intrinsic(CoreIntrinsicCall {
            id: CoreIntrinsicId::Primitive(kind),
            args: vec![],
            return_type: CoreType::Dynamic,
            effects: CoreEffectSet { effects: vec![] },
            span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
        }),
    }
}

#[test]
fn bottom_bindings_are_not_retyped_by_later_consumers_or_mutations() {
    let (call, functions) = consumer_fixture();
    let binding = CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: CoreExpr::List(vec![]),
    };
    let variables = HashMap::from([("value".to_string(), CoreType::Int)]);
    assert_eq!(
        infer_binding_use(&binding, &[], &call, &variables, &functions, "fixture"),
        None
    );
    let later = [CoreLetBinding {
        pattern: CorePattern::Var("read".to_string()),
        value: call,
    }];
    assert_eq!(
        infer_binding_use(
            &binding,
            &later,
            &mutation("push", vec![CoreExpr::Int(7)]),
            &variables,
            &functions,
            "fixture"
        ),
        None
    );
}

fn mutation(method: &str, args: Vec<CoreExpr>) -> CoreExpr {
    CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("state".to_string())),
        method: method.to_string(),
        target: None,
        type_args: Vec::new(),
        args,
        effects: CoreEffectSet {
            effects: vec!["receiver_mutation".to_string()],
        },
    }
}

#[test]
fn mutation_types_use_callback_parameters_for_all_collection_kinds() {
    let variables = HashMap::from([
        ("key".to_string(), CoreType::String),
        ("value".to_string(), CoreType::Int),
    ]);
    for (kind, method, args, expected) in [
        (
            CorePrimitiveIntrinsic::ListNew,
            "push",
            vec![CoreExpr::Var("value".to_string())],
            CoreType::List(Box::new(CoreType::Int)),
        ),
        (
            CorePrimitiveIntrinsic::MapNew,
            "put",
            vec![
                CoreExpr::Var("key".to_string()),
                CoreExpr::Var("value".to_string()),
            ],
            CoreType::Apply {
                constructor: "Map".to_string(),
                args: vec![CoreType::String, CoreType::Int],
            },
        ),
        (
            CorePrimitiveIntrinsic::SetNew,
            "add",
            vec![CoreExpr::Var("value".to_string())],
            CoreType::Apply {
                constructor: "Set".to_string(),
                args: vec![CoreType::Int],
            },
        ),
    ] {
        assert_eq!(
            infer_binding_use(
                &initializer(kind),
                &[],
                &mutation(method, args),
                &variables,
                &HashMap::new(),
                "fixture"
            ),
            Some(expected)
        );
    }
}

#[test]
fn mutation_witnesses_follow_operand_shadowing_but_stop_at_receiver_shadowing() {
    let binding = initializer(CorePrimitiveIntrinsic::MapNew);
    let later = vec![CoreLetBinding {
        pattern: CorePattern::Var("key".to_string()),
        value: CoreExpr::Int(3),
    }];
    let body = mutation(
        "put",
        vec![CoreExpr::Var("key".to_string()), CoreExpr::Int(7)],
    );
    let variables = HashMap::from([("key".to_string(), CoreType::String)]);
    let expected = CoreType::Apply {
        constructor: "Map".to_string(),
        args: vec![CoreType::Int, CoreType::Int],
    };
    assert_eq!(
        infer_binding_use(
            &binding,
            &later,
            &body,
            &variables,
            &HashMap::new(),
            "fixture"
        ),
        Some(expected.clone())
    );
    let nested = CoreExpr::Let {
        bindings: later,
        body: Box::new(body.clone()),
    };
    assert_eq!(
        infer_binding_use(
            &binding,
            &[],
            &nested,
            &variables,
            &HashMap::new(),
            "fixture"
        ),
        Some(expected)
    );
    let shadow = vec![CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: CoreExpr::Int(0),
    }];
    assert_eq!(
        infer_binding_use(
            &binding,
            &shadow,
            &body,
            &variables,
            &HashMap::new(),
            "fixture"
        ),
        None
    );
}

#[test]
fn similarly_named_custom_mutators_cannot_retype_an_initializer() {
    let binding = CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: CoreExpr::Cast {
            expr: Box::new(CoreExpr::ConstructorCall {
                type_args: Vec::new(),
                constructor: "Store".to_string(),
                constructor_identity: Some("fixture.Store".to_string()),
                args: vec![],
            }),
            target_type: CoreType::Named("fixture.Store".to_string()),
        },
    };
    for (method, args) in [
        ("put", vec![CoreExpr::Int(1), CoreExpr::Int(2)]),
        ("add", vec![CoreExpr::Int(1)]),
        ("push", vec![CoreExpr::Int(1)]),
    ] {
        assert_eq!(
            infer_binding_use(
                &binding,
                &[],
                &mutation(method, args),
                &HashMap::new(),
                &HashMap::new(),
                "fixture"
            ),
            None
        );
    }
}

#[test]
fn record_witness_can_follow_a_list_beyond_the_last_direct_use() {
    let binding = CoreLetBinding {
        pattern: CorePattern::Var("row".into()),
        value: CoreExpr::Map(vec![]),
    };
    let later = [
        CoreLetBinding {
            pattern: CorePattern::Var("state".into()),
            value: CoreExpr::List(vec![CoreExpr::Var("row".into())]),
        },
        CoreLetBinding {
            pattern: CorePattern::Var("value".into()),
            value: CoreExpr::Int(5),
        },
    ];
    let (call, mut functions) = consumer_fixture();
    let record = CoreType::Map(vec![]);
    let signature = functions.values_mut().next().unwrap();
    signature.generic_params.clear();
    signature.params = vec![CoreType::List(Box::new(record.clone())), CoreType::Int];
    signature.result = CoreType::Int;
    assert_eq!(
        infer_binding_use(
            &binding,
            &later,
            &call,
            &HashMap::new(),
            &functions,
            "fixture"
        ),
        Some(record)
    );
}

#[test]
fn last_use_in_an_initializer_sees_preceding_operand_bindings() {
    let binding = CoreLetBinding {
        pattern: CorePattern::Var("state".into()),
        value: CoreExpr::Var("unknown_producer".into()),
    };
    let (call, functions) = consumer_fixture();
    let later = [
        CoreLetBinding {
            pattern: CorePattern::Var("value".into()),
            value: CoreExpr::Int(5),
        },
        CoreLetBinding {
            pattern: CorePattern::Var("result".into()),
            value: call,
        },
    ];
    assert_eq!(
        infer_binding_use(
            &binding,
            &later,
            &CoreExpr::Var("result".into()),
            &HashMap::new(),
            &functions,
            "fixture"
        ),
        Some(CoreType::List(Box::new(CoreType::Int)))
    );
}
