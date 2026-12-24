//! Late callback suspension discovery must reach already lowered call sites.

use super::*;
use crate::compiler::native_ir::{
    call_composition::{ComposedContinuationProfile, DynamicTargetProfile},
    NativeDynamicCallResume, NativeType,
};

#[test]
fn synchronous_completion_can_reach_the_first_suspension() {
    use crate::compiler::native_ir::{NativeContinuation, NativeTransitionOperation};
    let continuations = vec![
        NativeContinuation {
            id: 90,
            source_module: "app.Callback".into(),
            source_function: "apply".into(),
            source_arity: 1,
            source_span: None,
            capture_names: Vec::new(),
            params: vec![NativeType::Int, NativeType::Bool],
            return_type: NativeType::Bool,
            body: NativeExpr::Suspend {
                operation: NativeTransitionOperation::Yield,
                arguments: Vec::new(),
                continuation_id: 91,
                values: Vec::new(),
            },
        },
        NativeContinuation {
            id: 91,
            source_module: "app.Callback".into(),
            source_function: "apply".into(),
            source_arity: 1,
            source_span: None,
            capture_names: Vec::new(),
            params: Vec::new(),
            return_type: NativeType::Bool,
            body: NativeExpr::Bool(true),
        },
    ];
    for body in [
        callback(),
        NativeExpr::CallThen {
            failure: None,
            function: 0,
            args: vec![NativeExpr::Int(42)],
            resumes: Vec::new(),
            completion_continuation_id: 90,
            completion_function: None,
            values: vec![NativeExpr::Int(7)],
        },
    ] {
        let profile = ComposedCallProfile::new(&body, &continuations, &HashMap::new())
            .expect("synchronous completion reaches a suspension");
        assert_eq!(profile.entries.as_slice(), [91]);
        assert_eq!(profile.continuations.len(), 2);
        assert!(
            profile
                .continuations
                .iter()
                .find(|entry| entry.id == 90)
                .unwrap()
                .completion_result
        );
        assert!(
            !profile
                .continuations
                .iter()
                .find(|entry| entry.id == 91)
                .unwrap()
                .completion_result
        );
    }
}

fn callback() -> NativeExpr {
    NativeExpr::InvokeClosureThen {
        callee: Box::new(NativeExpr::Param(0)),
        args: vec![NativeExpr::Int(42)],
        parameter_types: vec![NativeType::Int],
        result_type: NativeType::Bool,
        resumes: Vec::new(),
        completion_continuation_id: 90,
        completion_function: None,
        values: vec![NativeExpr::Int(7)],
    }
}

fn profile() -> DynamicCallProfiles {
    HashMap::from([(
        DynamicCallSignature {
            parameters: vec![NativeType::Int],
            result: NativeType::Bool,
        },
        vec![DynamicTargetProfile {
            export_id: 20,
            source: "app.Callback.apply/1".into(),
            profile: ComposedCallProfile {
                entries: std::sync::Arc::new(vec![30]),
                continuations: std::sync::Arc::new(vec![ComposedContinuationProfile {
                    id: 30,
                    source_span: None,
                    params: vec![NativeType::Int, NativeType::Bool],
                    body: NativeExpr::Bool(true),
                    completion_result: false,
                }]),
                tail_entries: std::sync::Arc::default(),
            },
        }],
    )])
}

#[test]
fn late_callback_entries_close_nested_calls_idempotently() {
    let mut body = NativeExpr::Let {
        bindings: vec![callback()],
        body: Box::new(callback()),
    };
    close_call_contracts(&mut body, &CallContracts::new(&HashMap::new(), &profile()));
    let once = body.clone();
    close_call_contracts(&mut body, &CallContracts::new(&HashMap::new(), &profile()));
    assert_eq!(body, once);
    let mut calls = 0;
    walk_native_expr(&body, &mut |expr| {
        if let NativeExpr::InvokeClosureThen {
            resumes, values, ..
        } = expr
        {
            calls += 1;
            assert_eq!(values, &[NativeExpr::Int(7)]);
            assert_eq!(
                resumes,
                &[NativeDynamicCallResume {
                    callee_export_id: 20,
                    callee_continuation_id: 30,
                    callee_capture_count: 2,
                    continuation_id: 90,
                    caller_value_start: 0,
                }]
            );
        }
    });
    assert_eq!(calls, 2);
}

#[test]
fn incompatible_callback_signatures_do_not_gain_resume_entries() {
    for (parameters, result) in [
        (vec![NativeType::Bool], NativeType::Bool),
        (vec![NativeType::Int], NativeType::Int),
        (vec![], NativeType::Bool),
    ] {
        let mut body = callback();
        let NativeExpr::InvokeClosureThen {
            parameter_types,
            result_type,
            ..
        } = &mut body
        else {
            unreachable!();
        };
        *parameter_types = parameters;
        *result_type = result;
        let original = body.clone();
        close_call_contracts(&mut body, &CallContracts::new(&HashMap::new(), &profile()));
        assert_eq!(body, original);
    }
}

#[test]
fn existing_callback_resume_routes_are_preserved() {
    let mut body = callback();
    let NativeExpr::InvokeClosureThen { resumes, .. } = &mut body else {
        unreachable!();
    };
    resumes.push(NativeDynamicCallResume {
        callee_export_id: 20,
        callee_continuation_id: 30,
        callee_capture_count: 2,
        continuation_id: 30,
        caller_value_start: 0,
    });
    let original = body.clone();
    close_call_contracts(&mut body, &CallContracts::new(&HashMap::new(), &profile()));
    assert_eq!(body, original);
}

#[test]
fn shared_entry_contracts_require_a_body_in_the_advertising_callee() {
    let owner = profile().into_values().next().unwrap().remove(0).profile;
    let mut missing = ComposedCallProfile::pure();
    missing.entries = owner.entries.clone();
    let profiles = HashMap::from([(1, owner), (2, missing)]);
    let contracts = CallContracts::new(&profiles, &HashMap::new());
    assert_eq!(std::sync::Arc::strong_count(&profiles[&1].continuations), 1);
    let mut body = NativeExpr::CallThen {
        failure: None,
        function: 2,
        args: Vec::new(),
        resumes: Vec::new(),
        completion_continuation_id: 90,
        completion_function: None,
        values: Vec::new(),
    };
    close_call_contracts(&mut body, &contracts);
    let reason = validate_call_then_contracts_with_destinations(&body, &contracts, &HashMap::new())
        .unwrap_err();
    assert!(reason.contains("advertises continuation 30 without a body"));
}

#[test]
fn closure_keeps_distinct_exports_with_the_same_continuation_id() {
    let mut profiles = profile();
    let targets = profiles.values_mut().next().unwrap();
    let mut other = targets[0].clone();
    other.export_id = 10;
    targets.push(other);
    let contracts = CallContracts::new(&HashMap::new(), &profiles);
    let mut body = callback();
    close_call_contracts(&mut body, &contracts);
    close_call_contracts(&mut body, &contracts);
    let NativeExpr::InvokeClosureThen { resumes, .. } = body else {
        unreachable!()
    };
    assert_eq!(
        resumes
            .iter()
            .map(|entry| (entry.callee_export_id, entry.callee_continuation_id))
            .collect::<Vec<_>>(),
        [(10, 30), (20, 30)]
    );
}
