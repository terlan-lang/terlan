//! Receiver resolution across local, qualified, intrinsic and command calls.

use std::collections::HashMap;

use super::super::super::overloads::RECEIVER_TYPE_EVIDENCE;
use super::super::{resolve_expr, FunctionResults, ReceiverTarget, ResultIndex, Signature};
use crate::terlan_typeck::{CoreExpr, CoreType};

#[test]
fn unresolved_receiver_call_uses_checked_receiver_type() {
    let mut expression = CoreExpr::RemoteCall {
        type_args: Vec::new(),
        module: "__receiver__".to_string(),
        function: "join".to_string(),
        args: vec![
            CoreExpr::Var("parent".to_string()),
            CoreExpr::Var("target".to_string()),
        ],
    };
    let variables = HashMap::from([
        (
            "parent".to_string(),
            CoreType::Named("std.io.Path.Path".to_string()),
        ),
        ("target".to_string(), CoreType::String),
    ]);
    let targets = HashMap::from([(
        ("join".to_string(), 2),
        vec![
            ReceiverTarget {
                module: "std.core.String".to_string(),
                function: "join".to_string(),
                receiver: CoreType::List(Box::new(CoreType::String)),
                receiver_storage: None,
                result: None,
                public: true,
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
            },
            ReceiverTarget {
                module: "std.io.Path".to_string(),
                function: "join".to_string(),
                receiver: CoreType::Named("std.io.Path.Path".to_string()),
                receiver_storage: None,
                result: None,
                public: true,
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
            },
        ],
    )]);

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve typed receiver call");

    assert!(matches!(
        expression,
        CoreExpr::Call { function, .. } if function == "std.io.Path.join"
    ));
}

#[test]
fn constructor_let_binding_retains_its_receiver_type() {
    let optional_int = CoreType::Apply {
        constructor: "std.core.Option.Option".to_string(),
        args: vec![CoreType::Int],
    };
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Constructor {
                name: "Some".to_string(),
                constructor_identity: Some("std.core.Option.Some".to_string()),
                args: vec![crate::terlan_typeck::CorePattern::Var(
                    "projected".to_string(),
                )],
            },
            value: CoreExpr::Var("optional_projected".to_string()),
        }],
        body: Box::new(CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "__receiver__".to_string(),
            function: "checked_sub".to_string(),
            args: vec![
                CoreExpr::Var("projected".to_string()),
                CoreExpr::Var("current".to_string()),
            ],
        }),
    };
    let variables = HashMap::from([
        ("optional_projected".to_string(), optional_int.clone()),
        ("current".to_string(), CoreType::Int),
    ]);
    let targets = HashMap::from([(
        ("checked_sub".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.core.Int".to_string(),
            function: "checked_sub".to_string(),
            receiver: CoreType::Int,
            receiver_storage: None,
            result: Some(optional_int),
            public: true,
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
        }],
    )]);

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve receiver from constructor let binding");

    assert!(matches!(
        expression,
        CoreExpr::Let { body, .. }
            if matches!(body.as_ref(), CoreExpr::Call { function, .. }
                if function == "std.core.Int.checked_sub")
    ));
}

#[test]
fn option_variant_branch_retains_constructor_binding_receiver_type() {
    use crate::terlan_typeck::{CoreIfClause, CoreLetBinding, CorePattern, CoreTupleTypeElem};

    let optional_int = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".to_string())),
            CoreTupleTypeElem::Field {
                name: "value".to_string(),
                ty: CoreType::Int,
            },
        ]),
    ]);
    let mut expression = CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Constructor {
                name: "Some".to_string(),
                constructor_identity: Some("std.core.Option.Some".to_string()),
                args: vec![CorePattern::Var("projected".to_string())],
            },
            value: CoreExpr::If {
                clauses: vec![
                    CoreIfClause {
                        condition: CoreExpr::Var("needs_abs".to_string()),
                        body: CoreExpr::Call {
                            function: "std.core.Int.checked_abs".to_string(),
                            type_args: Vec::new(),
                            args: vec![CoreExpr::Var("units".to_string())],
                        },
                    },
                    CoreIfClause {
                        condition: CoreExpr::Var("true".to_string()),
                        body: CoreExpr::Tuple(vec![
                            CoreExpr::Atom("some".to_string()),
                            CoreExpr::Int(0),
                        ]),
                    },
                ],
            },
        }],
        body: Box::new(CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "__receiver__".to_string(),
            function: "checked_sub".to_string(),
            args: vec![
                CoreExpr::Var("projected".to_string()),
                CoreExpr::Var("current".to_string()),
            ],
        }),
    };
    let variables = HashMap::from([
        ("needs_abs".to_string(), CoreType::Bool),
        ("units".to_string(), CoreType::Int),
        ("current".to_string(), CoreType::Int),
    ]);
    let targets = HashMap::from([(
        ("checked_sub".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.core.Int".to_string(),
            function: "checked_sub".to_string(),
            receiver: CoreType::Int,
            receiver_storage: None,
            result: Some(optional_int.clone()),
            public: true,
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
        }],
    )]);
    let mut index = ResultIndex::default();
    index.declarations.push(Signature {
        module: "std.core.Int",
        name: "checked_abs",
        arity: 1,
        checked: Some(&optional_int),
        spelling: "",
        parameters: &[],
        concrete: Default::default(),
        parsed: Default::default(),
    });
    let function_results = FunctionResults {
        index: &index,
        local: HashMap::new(),
    };
    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &function_results,
        &targets,
        &HashMap::new(),
    )
    .expect("resolve receiver through option variant branch");

    assert!(matches!(
        expression,
        CoreExpr::Let { body, .. }
            if matches!(body.as_ref(), CoreExpr::Call { function, .. }
                if function == "std.core.Int.checked_sub")
    ));
}

#[test]
fn qualified_receiver_provider_is_not_reconstructed() {
    let mut expression = CoreExpr::Call {
        function: "app.Price.validate".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("portfolio".to_string())],
    };
    let variables = HashMap::from([(
        "portfolio".to_string(),
        CoreType::Named("app.Portfolio.Portfolio".to_string()),
    )]);
    let target = |module: &str, receiver: &str| ReceiverTarget {
        module: module.to_string(),
        function: "validate".to_string(),
        receiver: CoreType::Named(receiver.to_string()),
        receiver_storage: None,
        result: Some(CoreType::Bool),
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: Vec::new(),
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let targets = HashMap::from([(
        ("validate".to_string(), 1),
        vec![
            target("app.Price", "app.Price.Price"),
            target("app.Portfolio", "app.Portfolio.Portfolio"),
        ],
    )]);

    resolve_expr(
        &mut expression,
        "app.Portfolio",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("preserve checked receiver provider");

    assert!(matches!(expression, CoreExpr::Call { function, .. }
        if function == "app.Price.validate"));
}

#[test]
fn qualified_receiver_family_accepts_matching_specialization() {
    let mut expression = CoreExpr::Call {
        function: "app.Values.display".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("second".to_string())],
    };
    let variables = HashMap::from([(
        "second".to_string(),
        CoreType::Named("app.Values.Second".to_string()),
    )]);
    let target = |receiver: &str| ReceiverTarget {
        module: "app.Values".to_string(),
        function: "display".to_string(),
        receiver: CoreType::Named(receiver.to_string()),
        receiver_storage: None,
        result: Some(CoreType::String),
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: Vec::new(),
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let targets = HashMap::from([(
        ("display".to_string(), 1),
        vec![target("app.Values.First"), target("app.Values.Second")],
    )]);

    resolve_expr(
        &mut expression,
        "app.Caller",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("retain checked receiver overload family");

    assert!(matches!(expression, CoreExpr::Call { function, .. }
        if function == "app.Values.display"));
}

#[test]
fn generic_union_receiver_accepts_its_concrete_tuple_variant() {
    let some = |value| {
        CoreExpr::Tuple(vec![
            CoreExpr::Atom("some".to_string()),
            CoreExpr::Int(value),
        ])
    };
    let mut expression = CoreExpr::RemoteCall {
        type_args: Vec::new(),
        module: "__receiver__".to_string(),
        function: "compare".to_string(),
        args: vec![some(1), some(2), CoreExpr::Var("compare_int".to_string())],
    };
    let targets = HashMap::from([(
        ("compare".to_string(), 3),
        vec![ReceiverTarget {
            module: "std.core.Option".to_string(),
            function: "compare".to_string(),
            receiver: CoreType::Union(vec![
                CoreType::AtomLiteral("none".to_string()),
                CoreType::Tuple(vec![
                    crate::terlan_typeck::CoreTupleTypeElem::Type(CoreType::AtomLiteral(
                        "some".to_string(),
                    )),
                    crate::terlan_typeck::CoreTupleTypeElem::Field {
                        name: "value".to_string(),
                        ty: CoreType::Named("A".to_string()),
                    },
                ]),
            ]),
            receiver_storage: None,
            result: Some(CoreType::Int),
            public: true,
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
            generic_params: vec!["A".to_string()],
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
        }],
    )]);

    resolve_expr(
        &mut expression,
        "app.Support",
        &HashMap::new(),
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve structural union receiver call");

    assert!(matches!(
        expression,
        CoreExpr::Call { function, .. } if function == "std.core.Option.compare"
    ));
}

#[test]
fn intrinsic_receiver_does_not_require_provider_in_application_closure() {
    let iterator = CoreType::Apply {
        constructor: "Iterator".to_string(),
        args: vec![CoreType::Int],
    };
    let variables = HashMap::from([("iterator".to_string(), iterator)]);
    for mut expression in [
        CoreExpr::MutableReceiverCall {
            receiver: Box::new(CoreExpr::Var("iterator".to_string())),
            method: "next".to_string(),
            target: None,
            type_args: Vec::new(),
            args: Vec::new(),
            effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
        },
        CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "__receiver__".to_string(),
            function: "next".to_string(),
            args: vec![CoreExpr::Var("iterator".to_string())],
        },
    ] {
        resolve_expr(
            &mut expression,
            "app.Support",
            &variables,
            &FunctionResults::empty(),
            &HashMap::new(),
            &HashMap::new(),
        )
        .expect("resolve intrinsic receiver without provider module");

        assert!(matches!(
            expression,
            CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                id: crate::terlan_typeck::CoreIntrinsicId::Primitive(
                    crate::terlan_typeck::CorePrimitiveIntrinsic::IteratorNext
                ),
                ..
            })
        ));
    }
}

#[test]
fn declared_mutable_receiver_precedes_intrinsic_fallback() {
    let receiver = CoreType::Apply {
        constructor: "Set".to_string(),
        args: vec![CoreType::String],
    };
    let variables = HashMap::from([
        ("values".to_string(), receiver.clone()),
        ("value".to_string(), CoreType::String),
    ]);
    let targets = HashMap::from([(
        ("add".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.collections.Set".to_string(),
            function: "add".to_string(),
            receiver,
            receiver_storage: None,
            result: None,
            public: true,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: true,
            command: true,
        }],
    )]);
    let mut expression = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("values".to_string())),
        method: "add".to_string(),
        target: None,
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("value".to_string())],
        effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("prefer declared mutable receiver");

    let CoreExpr::Let { bindings, body } = expression else {
        panic!("a command in value position must return Unit");
    };
    assert_eq!(bindings.len(), 1);
    assert!(matches!(
        &bindings[0].value,
        CoreExpr::Call { function, .. } if function == "std.collections.Set.add"
    ));
    assert!(matches!(body.as_ref(), CoreExpr::Atom(name) if name == "Unit"));
}

#[test]
fn checked_mutable_receiver_target_bypasses_provider_ambiguity() {
    let receiver = CoreType::Named("app.Container".to_string());
    let variables = HashMap::from([("value".to_string(), receiver.clone())]);
    let candidate = |module: &str| ReceiverTarget {
        module: module.to_string(),
        function: "update".to_string(),
        receiver: receiver.clone(),
        receiver_storage: None,
        result: Some(receiver.clone()),
        public: true,
        generic_params: Vec::new(),
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: true,
        command: false,
    };
    let targets = HashMap::from([(
        ("update".to_string(), 1),
        vec![candidate("provider.First"), candidate("provider.Second")],
    )]);
    let mut expression = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("value".to_string())),
        method: "update".to_string(),
        target: Some(crate::terlan_typeck::CoreCallableIdentity {
            module: "provider.Second".to_string(),
            function: "update".to_string(),
        }),
        type_args: Vec::new(),
        args: Vec::new(),
        effects: crate::terlan_typeck::core_intrinsic_lowering::core_receiver_mutation_effect_set(),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("checked provider resolves without application-wide ambiguity");

    assert!(matches!(
        expression,
        CoreExpr::Call { function, .. } if function == "provider.Second.update"
    ));
}

#[test]
fn resolved_receiver_call_retains_checked_receiver_type() {
    let receiver = CoreType::Named("app.Container".to_string());
    let variables = HashMap::from([("container".to_string(), receiver.clone())]);
    let targets = HashMap::from([(
        ("validate".to_string(), 1),
        vec![
            ReceiverTarget {
                module: "app.Container".to_string(),
                function: "validate".to_string(),
                receiver: receiver.clone(),
                receiver_storage: None,
                result: Some(CoreType::Bool),
                public: true,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
            },
            ReceiverTarget {
                module: "app.Container".to_string(),
                function: "validate".to_string(),
                receiver: CoreType::Named("app.Other".to_string()),
                receiver_storage: None,
                result: Some(CoreType::Bool),
                public: true,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
            },
        ],
    )]);
    let mut expression = CoreExpr::RemoteCall {
        module: "__receiver__".to_string(),
        function: "validate".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("container".to_string())],
    };

    resolve_expr(
        &mut expression,
        "app.Consumer",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve typed receiver");

    assert!(matches!(
        expression,
        CoreExpr::Call {
            function,
            type_args,
            ..
        }
            if function == "app.Container.validate"
                && matches!(
                    type_args.first(),
                    Some(CoreType::Apply { constructor, args })
                        if constructor == RECEIVER_TYPE_EVIDENCE
                            && args == &[receiver]
                )
    ));
}

#[test]
fn singleton_trait_receiver_retains_checked_receiver_type() {
    let receiver = CoreType::List(Box::new(CoreType::Named("app.Html".to_string())));
    let variables = HashMap::from([("fragments".to_string(), receiver.clone())]);
    let targets = HashMap::from([(
        ("join".to_string(), 1),
        vec![ReceiverTarget {
            module: "app.Template".to_string(),
            function: "join".to_string(),
            receiver: receiver.clone(),
            receiver_storage: None,
            result: Some(CoreType::Named("app.Html".to_string())),
            public: true,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
            trait_fallback: true,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
        }],
    )]);
    let mut expression = CoreExpr::RemoteCall {
        module: "__receiver__".to_string(),
        function: "join".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("fragments".to_string())],
    };

    resolve_expr(
        &mut expression,
        "app.Consumer",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve singleton trait receiver");

    assert!(matches!(
        expression,
        CoreExpr::Call { type_args, .. }
            if matches!(
                type_args.first(),
                Some(CoreType::Apply { constructor, args })
                    if constructor == RECEIVER_TYPE_EVIDENCE
                        && args == &[receiver]
            )
    ));
}

#[test]
fn intrinsic_mutable_receiver_writes_back_without_provider_module() {
    let receiver = CoreType::Apply {
        constructor: "Set".to_string(),
        args: vec![CoreType::String],
    };
    let variables = HashMap::from([
        ("values".to_string(), receiver.clone()),
        ("value".to_string(), CoreType::String),
    ]);
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var("_added".to_string()),
            value: CoreExpr::MutableReceiverCall {
                receiver: Box::new(CoreExpr::Var("values".to_string())),
                method: "add".to_string(),
                target: None,
                type_args: Vec::new(),
                args: vec![CoreExpr::Var("value".to_string())],
                effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
            },
        }],
        body: Box::new(CoreExpr::Var("values".to_string())),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &FunctionResults::empty(),
        &HashMap::new(),
        &HashMap::new(),
    )
    .expect("write back intrinsic mutable receiver");

    let CoreExpr::Let { bindings, .. } = expression else {
        panic!("expected rewritten receiver binding");
    };
    assert_eq!(bindings.len(), 2);
    assert!(matches!(
        &bindings[0],
        crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::Cast { expr, target_type },
        } if name == "values"
            && target_type == &receiver
            && matches!(
                expr.as_ref(),
                CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                    id: crate::terlan_typeck::CoreIntrinsicId::Primitive(
                        crate::terlan_typeck::CorePrimitiveIntrinsic::SetAdd
                    ),
                    ..
                })
            )
    ));
    assert!(matches!(
        &bindings[1],
        crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::Atom(value),
        } if name == "_added" && value == "Unit"
    ));
}

#[test]
fn command_receiver_continuation_keeps_its_nominal_type() {
    let receiver = CoreType::Apply {
        constructor: "std.native.collections.Vector.Vector".to_string(),
        args: vec![CoreType::Int],
    };
    let variables = HashMap::from([("values".to_string(), receiver.clone())]);
    let targets = HashMap::from([(
        ("push".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.native.collections.Vector".to_string(),
            function: "push".to_string(),
            receiver: receiver.clone(),
            receiver_storage: None,
            result: Some(CoreType::Named("Unit".to_string())),
            public: true,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: true,
            command: true,
        }],
    )]);
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var("values".to_string()),
            value: CoreExpr::MutableReceiverCall {
                receiver: Box::new(CoreExpr::Var("values".to_string())),
                method: "push".to_string(),
                target: None,
                type_args: Vec::new(),
                args: vec![CoreExpr::Int(7)],
                effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
            },
        }],
        body: Box::new(CoreExpr::Var("values".to_string())),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("preserve command receiver continuation");

    let CoreExpr::Let { bindings, body } = expression else {
        panic!("expected rewritten receiver binding");
    };
    assert_eq!(bindings.len(), 1);
    assert!(matches!(
        &bindings[0],
        crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::Cast { target_type, .. },
        } if name == "values" && target_type == &receiver
    ));
    assert!(matches!(body.as_ref(), CoreExpr::Var(name) if name == "values"));
}

/// A pattern shadows an outer receiver even before the producer's layout
/// is known. Only a checked payload can supply a receiver in this scope.
#[test]
fn case_receivers_never_inherit_shadowed_outer_types() {
    use crate::terlan_typeck::{CoreCaseClause, CorePattern};
    let outer = HashMap::from([("value".to_owned(), CoreType::Named("outer.Owner".into()))]);
    for (input, expected) in [
        (CoreExpr::Var("unresolved".into()), None),
        (CoreExpr::Binary("known".into()), Some(CoreType::String)),
    ] {
        let expression = CoreExpr::Case {
            scrutinee: Box::new(input),
            clauses: vec![CoreCaseClause {
                binding_success: false,
                pattern: CorePattern::Var("value".into()),
                guard: None,
                body: CoreExpr::Var("value".into()),
            }],
        };
        assert_eq!(
            super::super::infer_core_type(
                &expression,
                &outer,
                &FunctionResults::empty(),
                &HashMap::new(),
                &HashMap::new(),
                "app.Scope",
            ),
            expected
        );
    }
}
