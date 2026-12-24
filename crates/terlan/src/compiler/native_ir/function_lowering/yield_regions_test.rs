use crate::{
    terlan_syntax::span::Span,
    terlan_typeck::{
        CoreCaseClause, CoreEffectSet, CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CorePattern,
        CoreType,
    },
};

use super::yield_regions::{
    condition_yield_region, freshen_generated_prefix_names, process_transition_span,
    yield_capture_set, YieldRegion,
};
use super::NativeTransitionOperation;

#[test]
fn nested_intrinsic_transition_preserves_earlier_argument_and_outer_metadata() {
    use crate::terlan_typeck::CorePrimitiveIntrinsic;
    let identity = CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::VmProcessCurrent(CoreType::Int),
        args: vec![],
        return_type: CoreType::Int,
        effects: CoreEffectSet {
            effects: vec!["process".into()],
        },
        span: Span::new(20, 30),
    });
    let earlier = CoreExpr::Call {
        type_args: vec![],
        function: "fixture.recipient".into(),
        args: vec![],
    };
    let call = CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSendInt),
        args: vec![earlier.clone(), identity],
        return_type: CoreType::AtomLiteral("Unit".into()),
        effects: CoreEffectSet {
            effects: vec!["process".into()],
        },
        span: Span::new(1, 35),
    };
    let region = condition_yield_region(&CoreExpr::Intrinsic(call.clone())).unwrap();
    assert_eq!(region.operation, NativeTransitionOperation::Identity);
    assert_eq!(region.source_span, Some(Span::new(20, 30)));
    assert_eq!(region.prefix.len(), 1);
    assert_eq!(region.prefix[0].value, earlier);
    let CorePattern::Var(prefix) = &region.prefix[0].pattern else {
        panic!("captured recipient")
    };
    let mut resumed = call;
    resumed.args = vec![
        CoreExpr::Var(prefix.clone()),
        CoreExpr::Var(region.result.as_ref().unwrap().0.clone()),
    ];
    assert_eq!(region.resume, CoreExpr::Intrinsic(resumed));
    let send = condition_yield_region(&region.resume).unwrap();
    assert_eq!(send.operation, NativeTransitionOperation::Send);
    assert_eq!(send.source_span, Some(Span::new(1, 35)));
}

/// Discarding a result never authorizes removing the call that produced it.
#[test]
fn unused_prefix_call_executes_without_becoming_a_continuation_capture() {
    use super::yield_regions::{lower_yield_region, YieldRegionEnvironment, YieldRegionRequest};
    use super::{CoreLetBinding, NativeExpr, NativeType};
    use std::collections::HashMap;

    let region = YieldRegion {
        prefix: vec![CoreLetBinding {
            pattern: CorePattern::Var("discarded".to_string()),
            value: CoreExpr::Call {
                type_args: Vec::new(),
                function: "effect".to_string(),
                args: Vec::new(),
            },
        }],
        operation: NativeTransitionOperation::Yield,
        arguments: Vec::new(),
        result: None,
        result_core_type: None,
        resume: CoreExpr::Atom("Unit".to_string()),
        source_span: None,
    };
    let lowered = lower_yield_region(
        YieldRegionRequest {
            region: &region,
            param_names: &[],
            required_captures: &[],
            continuation_id: 99,
        },
        YieldRegionEnvironment {
            params: &HashMap::new(),
            param_types: &HashMap::new(),
            param_core_types: &HashMap::new(),
            functions: &HashMap::from([(("effect".to_string(), 0), 3)]),
            function_types: &HashMap::from([(("effect".to_string(), 0), NativeType::Unit)]),
            function_core_types: &HashMap::from([(
                ("effect".to_string(), 0),
                std::sync::Arc::new(CoreType::Named("Unit".to_string())),
            )]),
            constructors: &Default::default(),
        },
    )
    .expect("preserve discarded call before yield");
    assert_eq!(
        lowered.entry,
        NativeExpr::Let {
            bindings: vec![NativeExpr::Call {
                function: 3,
                args: Vec::new()
            }],
            body: Box::new(NativeExpr::Suspend {
                operation: NativeTransitionOperation::Yield,
                arguments: Vec::new(),
                continuation_id: 99,
                values: Vec::new()
            }),
        }
    );
    assert!(lowered.continuation_params.is_empty());
}

/// Constructs one native operation intrinsic with the requested source span.
fn native_operation(span: Span) -> CoreExpr {
    CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::NativeOperation {
            operation: "fixture.native.call".to_string(),
            parameter_types: Vec::new(),
        },
        args: Vec::new(),
        return_type: CoreType::AtomLiteral("Unit".to_string()),
        effects: CoreEffectSet {
            effects: vec!["native-package".to_string()],
        },
        span,
    })
}

/// Sentinel spans from generated native package calls must not enter debug metadata.
#[test]
fn generated_native_operation_omits_empty_source_span() {
    assert_eq!(
        process_transition_span(&native_operation(Span::new(0, 0))),
        None
    );
}

/// Source-backed native transitions retain their exact expression span.
#[test]
fn source_native_operation_retains_nonempty_span() {
    assert_eq!(
        process_transition_span(&native_operation(Span::new(7, 19))),
        Some(Span::new(7, 19))
    );
}

/// A capability used as a structured-case scrutinee resumes into that exact case.
#[test]
fn case_scrutinee_transition_becomes_one_ordered_yield_region() {
    let clauses = vec![CoreCaseClause {
        binding_success: false,
        pattern: CorePattern::Wildcard,
        guard: None,
        body: CoreExpr::Atom("true".to_string()),
    }];
    let expression = CoreExpr::Case {
        scrutinee: Box::new(native_operation(Span::new(3, 9))),
        clauses: clauses.clone(),
    };

    let region = condition_yield_region(&expression).expect("case yield region");
    assert_eq!(region.source_span, Some(Span::new(3, 9)));
    assert_eq!(
        region.resume,
        CoreExpr::Case {
            scrutinee: Box::new(CoreExpr::Var("$native_transition_result".to_string())),
            clauses,
        }
    );
}

/// A contextual result cast around a call argument cannot hide an earlier
/// capability suspension from eager-order lowering.
#[test]
fn cast_wrapped_call_argument_transition_becomes_one_ordered_yield_region() {
    let target_type = CoreType::Union(vec![CoreType::Int, CoreType::Atom]);
    let expression = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Call {
            type_args: Vec::new(),
            function: "fixture.parse".to_string(),
            args: vec![native_operation(Span::new(31, 47))],
        }),
        target_type: target_type.clone(),
    };

    let region = condition_yield_region(&expression).expect("cast-wrapped call yield region");
    assert_eq!(region.source_span, Some(Span::new(31, 47)));
    assert_eq!(
        region.resume,
        CoreExpr::Cast {
            expr: Box::new(CoreExpr::Call {
                type_args: Vec::new(),
                function: "fixture.parse".to_string(),
                args: vec![CoreExpr::Var("$native_transition_result".to_string())],
            }),
            target_type,
        }
    );
}

/// A later suspension in one resumed condition must not reuse an eager
/// temporary captured by an earlier suspension.
#[test]
fn eager_operand_binding_avoids_an_existing_generated_capture() {
    let expression = CoreExpr::BinaryOp {
        operator: "==".to_string(),
        left: Box::new(CoreExpr::Var("$native_eager_left_0".to_string())),
        right: Box::new(native_operation(Span::new(11, 17))),
    };

    let region = condition_yield_region(&expression).expect("binary yield region");
    assert!(matches!(
        region.prefix.as_slice(),
        [crate::terlan_typeck::CoreLetBinding {
            pattern: CorePattern::Var(name),
            ..
        }] if name == "$native_eager_left_0_11_17"
    ));
}

/// Sequential suspension lowering may carry a generated eager local into the
/// next continuation even when that local is no longer free in its expression.
#[test]
fn generated_yield_prefix_is_alpha_renamed_around_prior_captures() {
    let generated = "$native_eager_left_0_11_17".to_string();
    let region = YieldRegion {
        prefix: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: CorePattern::Var(generated.clone()),
            value: CoreExpr::Int(7),
        }],
        operation: NativeTransitionOperation::Yield,
        arguments: vec![CoreExpr::Var(generated.clone())],
        result: None,
        result_core_type: None,
        resume: CoreExpr::Var(generated.clone()),
        source_span: Some(Span::new(11, 17)),
    };

    let freshened = freshen_generated_prefix_names(&region, std::slice::from_ref(&generated));
    let CorePattern::Var(freshened_name) = &freshened.prefix[0].pattern else {
        panic!("expected generated variable prefix")
    };
    assert_eq!(freshened_name, "$native_eager_left_0_11_17_1");
    assert_eq!(
        freshened.arguments,
        vec![CoreExpr::Var(freshened_name.clone())]
    );
    assert_eq!(freshened.resume, CoreExpr::Var(freshened_name.clone()));
}

/// A lexical scope can have holes after shadowing or dropping dead names.
/// Appending a native local uses physical slots, never the map's entry count.
#[test]
fn yield_prefix_appends_after_the_highest_live_native_slot() {
    use super::yield_regions::{lower_yield_region, YieldRegionEnvironment, YieldRegionRequest};
    use super::{NativeExpr, NativeType};
    use std::collections::HashMap;
    let region = YieldRegion {
        prefix: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: CorePattern::Var("$native_eager_arg_0_0".into()),
            value: CoreExpr::Var("root".into()),
        }],
        operation: NativeTransitionOperation::Yield,
        arguments: Vec::new(),
        result: None,
        result_core_type: None,
        resume: CoreExpr::Var("$native_eager_arg_0_0".into()),
        source_span: None,
    };
    let names = vec!["root".into()];
    let params = HashMap::from([("root".into(), 3)]);
    let types = HashMap::from([("root".into(), NativeType::StringRef)]);
    let cores = HashMap::from([("root".into(), CoreType::String)]);
    let lowered = lower_yield_region(
        YieldRegionRequest {
            region: &region,
            param_names: &names,
            required_captures: &[],
            continuation_id: 99,
        },
        YieldRegionEnvironment {
            params: &params,
            param_types: &types,
            param_core_types: &cores,
            functions: &HashMap::new(),
            function_types: &HashMap::new(),
            function_core_types: &HashMap::new(),
            constructors: &Default::default(),
        },
    )
    .expect("lower sparse native scope");
    assert_eq!(
        lowered.entry,
        NativeExpr::Let {
            bindings: vec![NativeExpr::Param(3)],
            body: Box::new(NativeExpr::Suspend {
                operation: NativeTransitionOperation::Yield,
                arguments: Vec::new(),
                continuation_id: 99,
                values: vec![NativeExpr::Param(4)],
            }),
        }
    );
    assert_eq!(lowered.continuation_params, vec![NativeType::StringRef]);
}

/// A nested process transition must preserve values required by the enclosing
/// composed-call completion, even when its immediate resume only returns the
/// transition result.
#[test]
fn process_yield_retains_downstream_completion_captures() {
    let region = YieldRegion {
        prefix: Vec::new(),
        operation: NativeTransitionOperation::Yield,
        arguments: Vec::new(),
        result: Some((
            "$native_transition_result".to_string(),
            super::NativeType::Int,
        )),
        result_core_type: Some(CoreType::Int),
        resume: CoreExpr::Var("$native_transition_result".to_string()),
        source_span: Some(Span::new(23, 31)),
    };

    assert_eq!(
        yield_capture_set(&region, &["options".to_string()]),
        std::collections::HashSet::from(["options".to_string()])
    );
}

/// A projected capability result must resume before its field is read, while
/// earlier and later eager arguments retain their original evaluation order.
#[test]
fn projected_capability_argument_preserves_eager_order_and_result_contract() {
    use crate::terlan_typeck::{CoreRuntimeCapability, CoreStructTypeField};

    let result_type = CoreType::Struct {
        name: "std.system.Process.Limits".into(),
        fields: [
            "maximum_timeout_ms",
            "maximum_output_bytes",
            "maximum_stdin_bytes",
            "maximum_batch_commands",
            "maximum_batch_concurrency",
            "maximum_framed_exchanges",
            "maximum_framed_responses",
        ]
        .into_iter()
        .map(|name| CoreStructTypeField {
            name: name.into(),
            ty: CoreType::Int,
            is_private: false,
        })
        .collect(),
    };
    let call = |name: &str| CoreExpr::Call {
        type_args: Vec::new(),
        function: name.into(),
        args: Vec::new(),
    };
    for named in [false, true] {
        let capability = CoreExpr::Intrinsic(CoreIntrinsicCall {
            id: CoreIntrinsicId::Runtime(CoreRuntimeCapability::SystemProcessLimits),
            args: Vec::new(),
            return_type: result_type.clone(),
            effects: CoreEffectSet {
                effects: vec!["io".into()],
            },
            span: Span::new(11, 29),
        });
        let projection = |base| {
            if named {
                CoreExpr::RecordAccess {
                    base: Box::new(base),
                    name: "std.system.Process.Limits".into(),
                    field: "maximum_timeout_ms".into(),
                }
            } else {
                CoreExpr::FieldAccess {
                    base: Box::new(base),
                    field: "maximum_timeout_ms".into(),
                }
            }
        };
        let expression = CoreExpr::Call {
            type_args: Vec::new(),
            function: "fixture.configure".into(),
            args: vec![
                call("fixture.before"),
                CoreExpr::BinaryOp {
                    operator: "+".into(),
                    left: Box::new(projection(capability)),
                    right: Box::new(CoreExpr::Int(1)),
                },
                call("fixture.after"),
            ],
        };
        let region = condition_yield_region(&expression).expect("projected capability yield");
        assert_eq!(region.operation, NativeTransitionOperation::Capability);
        assert_eq!(region.arguments.first(), Some(&CoreExpr::Int(33)));
        assert_eq!(region.source_span, Some(Span::new(11, 29)));
        assert_eq!(region.result_core_type, Some(result_type.clone()));
        assert_eq!(
            region.prefix.len(),
            1,
            "only the earlier argument may run first"
        );
        let CorePattern::Var(prefix_name) = &region.prefix[0].pattern else {
            panic!("eager argument must have a named capture")
        };
        assert_eq!(region.prefix[0].value, call("fixture.before"));
        let result_name = region
            .result
            .as_ref()
            .expect("typed capability result")
            .0
            .clone();
        assert_eq!(
            region.resume,
            CoreExpr::Call {
                type_args: Vec::new(),
                function: "fixture.configure".into(),
                args: vec![
                    CoreExpr::Var(prefix_name.clone()),
                    CoreExpr::BinaryOp {
                        operator: "+".into(),
                        left: Box::new(projection(CoreExpr::Var(result_name))),
                        right: Box::new(CoreExpr::Int(1)),
                    },
                    call("fixture.after"),
                ],
            }
        );
    }
}

/// A capability inside a scalar conversion must finish before the outer
/// capability is evaluated. Both operations keep their own source spans.
#[test]
fn nested_intrinsics_resume_the_conversion_before_printing() {
    use crate::terlan_typeck::{CorePrimitiveIntrinsic, CoreRuntimeCapability};

    let count = CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::Runtime(CoreRuntimeCapability::SystemArgumentsCount),
        args: vec![],
        return_type: CoreType::Int,
        effects: CoreEffectSet {
            effects: vec!["io".into()],
        },
        span: Span::new(20, 37),
    });
    let print = |value| {
        CoreExpr::Intrinsic(CoreIntrinsicCall {
            id: CoreIntrinsicId::Runtime(CoreRuntimeCapability::ConsolePrintln),
            args: vec![CoreExpr::Intrinsic(CoreIntrinsicCall {
                id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::IntToString),
                args: vec![value],
                return_type: CoreType::String,
                effects: CoreEffectSet { effects: vec![] },
                span: Span::new(20, 49),
            })],
            return_type: CoreType::Named("Unit".into()),
            effects: CoreEffectSet {
                effects: vec!["io".into()],
            },
            span: Span::new(12, 50),
        })
    };
    let inner = condition_yield_region(&print(count.clone())).expect("count first");
    let direct = condition_yield_region(&count).expect("count transition");
    assert_eq!(inner.operation, direct.operation);
    assert_eq!(inner.arguments, direct.arguments);
    assert_eq!(inner.source_span, Some(Span::new(20, 37)));
    assert_eq!(inner.result_core_type, Some(CoreType::Int));
    assert_eq!(inner.resume, print(direct.resume));
    let outer = condition_yield_region(&inner.resume).expect("print second");
    assert_eq!(outer.source_span, Some(Span::new(12, 50)));
    assert!(outer
        .arguments
        .iter()
        .all(|arg| !super::contains_process_yield(arg)));
    assert!(condition_yield_region(&outer.resume).is_none());
}

#[test]
fn record_fields_keep_order_and_identity_across_a_transition() {
    use crate::terlan_typeck::{CoreMapExprField, CoreRecordExprField};
    let values = [
        CoreExpr::Call {
            function: "fixture.first".into(),
            type_args: vec![],
            args: vec![],
        },
        native_operation(Span::new(10, 12)),
        native_operation(Span::new(20, 22)),
    ];
    for record in [
        CoreExpr::RecordConstruct {
            name: "fixture.Envelope".into(),
            fields: values
                .iter()
                .enumerate()
                .map(|(i, value)| CoreRecordExprField {
                    key: format!("f{i}"),
                    required: true,
                    value: value.clone(),
                })
                .collect(),
        },
        CoreExpr::Map(
            values
                .iter()
                .enumerate()
                .map(|(i, value)| CoreMapExprField {
                    key: format!("f{i}"),
                    required: true,
                    value: value.clone(),
                })
                .collect(),
        ),
    ] {
        let region = condition_yield_region(&record).unwrap();
        assert_eq!(region.source_span, Some(Span::new(10, 12)));
        assert_eq!(region.prefix.len(), 1);
        assert_eq!(region.prefix[0].value, values[0]);
        let CorePattern::Var(first) = &region.prefix[0].pattern else {
            panic!("missing first field")
        };
        let received = &region.result.as_ref().unwrap().0;
        let mut expected = record.clone();
        match &mut expected {
            CoreExpr::RecordConstruct { fields, .. } => {
                fields[0].value = CoreExpr::Var(first.clone());
                fields[1].value = CoreExpr::Var(received.clone());
            }
            CoreExpr::Map(fields) => {
                fields[0].value = CoreExpr::Var(first.clone());
                fields[1].value = CoreExpr::Var(received.clone());
            }
            _ => unreachable!(),
        }
        assert_eq!(region.resume, expected);
        let second = condition_yield_region(&region.resume).unwrap();
        assert_eq!(second.source_span, Some(Span::new(20, 22)));
    }
}

#[test]
fn nested_rejected_scrutinees_with_yields_stay_rejected() {
    let clause = |body| CoreCaseClause {
        binding_success: false,
        pattern: CorePattern::Wildcard,
        guard: None,
        body,
    };
    let wrap = |value| CoreExpr::Case {
        scrutinee: Box::new(value),
        clauses: vec![clause(CoreExpr::Int(1))],
    };
    // Direct calls with scalar arguments pass shape admission. Resolution
    // must have eliminated ordinary remote calls before this point.
    let unsupported = CoreExpr::RemoteCall {
        module: "provider.Remote".into(),
        function: "unresolved".into(),
        type_args: vec![],
        args: vec![],
    };
    let direct = CoreExpr::Call {
        function: "resolved".into(),
        type_args: vec![],
        args: vec![],
    };
    for (body, expected) in [
        (unsupported, false),
        (direct, true),
        (CoreExpr::Atom("Unit".into()), true),
    ] {
        let mut expression = CoreExpr::Case {
            scrutinee: Box::new(CoreExpr::Var("flag".into())),
            clauses: vec![
                CoreCaseClause {
                    pattern: CorePattern::Atom("true".into()),
                    ..clause(native_operation(Span::new(8, 12)))
                },
                clause(body),
            ],
        };
        assert!(super::contains_process_yield(&expression));
        assert!(super::structured_case::contains_case(&expression));
        for _ in 0..18 {
            expression = wrap(expression);
        }
        assert_eq!(super::expr_is_native_control(&expression), expected);
    }
}
