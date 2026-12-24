use super::*;
use crate::compiler::native_ir::{NativeCallResume, NativeDynamicCallResume, NativeType};

#[test]
fn yielding_tail_call_preserves_the_resumed_callee_transition_capacity() {
    let body = NativeExpr::TailCall {
        function: 1,
        args: Vec::new(),
        yield_continuation_id: Some(7),
    };
    assert_eq!(suspension_value_count(&body, &[0, 5]), 5);
    let wider_capture = NativeExpr::TailCall {
        function: 1,
        args: vec![NativeExpr::Unit; 7],
        yield_continuation_id: Some(8),
    };
    assert_eq!(suspension_value_count(&wider_capture, &[0, 5]), 7);
}

#[test]
fn call_then_reserves_the_direct_callee_transition_frame() {
    let body = NativeExpr::CallThen {
        failure: None,
        function: 1,
        args: Vec::new(),
        resumes: vec![NativeCallResume {
            callee_continuation_id: 1,
            callee_capture_count: 2,
            continuation_id: 2,
            caller_value_start: 0,
        }],
        completion_continuation_id: 3,
        completion_function: Some(2),
        values: vec![NativeExpr::Unit],
    };

    assert_eq!(suspension_value_count(&body, &[0, 9, 4]), 9 + 1 + 2);
    assert_eq!(
        suspension_value_count(&body, &[0, TVM_COMPLETION_TRANSITION_WORD_CAPACITY, 4]),
        TVM_COMPLETION_TRANSITION_WORD_CAPACITY,
    );
}

#[test]
fn closure_call_then_reserves_the_indirect_transition_frame() {
    let body = NativeExpr::InvokeClosureThen {
        callee: Box::new(NativeExpr::Unit),
        args: Vec::new(),
        parameter_types: Vec::new(),
        result_type: NativeType::Unit,
        resumes: vec![NativeDynamicCallResume {
            callee_export_id: 1,
            callee_continuation_id: 2,
            callee_capture_count: 3,
            continuation_id: 4,
            caller_value_start: 0,
        }],
        completion_continuation_id: 5,
        completion_function: None,
        values: vec![NativeExpr::Unit],
    };

    assert_eq!(
        suspension_value_count(&body, &[]),
        TVM_INDIRECT_TRANSITION_WORD_CAPACITY
    );
}

#[test]
fn empty_resume_profiles_remain_synchronous() {
    let direct = NativeExpr::CallThen {
        failure: None,
        function: 1,
        args: Vec::new(),
        resumes: Vec::new(),
        completion_continuation_id: 3,
        completion_function: Some(2),
        values: vec![NativeExpr::Unit],
    };
    let dynamic = NativeExpr::InvokeClosureThen {
        callee: Box::new(NativeExpr::Unit),
        args: Vec::new(),
        parameter_types: Vec::new(),
        result_type: NativeType::Unit,
        resumes: Vec::new(),
        completion_continuation_id: 5,
        completion_function: Some(2),
        values: vec![NativeExpr::Unit],
    };

    assert!(!is_suspending(&direct, &[false, false, false]));
    assert!(!is_suspending(&dynamic, &[false, false, false]));
    assert!(is_suspending(&direct, &[false, false, true]));
    assert!(is_suspending(&dynamic, &[false, false, true]));
    assert_eq!(suspension_value_count(&direct, &[0, 0, 4]), 4);
    assert_eq!(suspension_value_count(&dynamic, &[0, 0, 4]), 4);
}

#[test]
fn suspension_propagates_once_per_caller_on_long_chains() {
    let count = 20_000;
    let chain = (0..count)
        .map(|i| NativeExpr::TailCall {
            function: i + 1,
            args: vec![NativeExpr::Unit; 3],
            yield_continuation_id: (i + 1 == count).then_some(7),
        })
        .collect::<Vec<_>>();
    let bodies = chain.iter().collect::<Vec<_>>();
    let mut visits = 0;
    let (flags, stable) = solve(&bodies, |body, read| {
        visits += 1;
        suspends_with(body, read)
    });
    assert!(stable && flags.into_iter().all(|flag| flag));
    assert!(visits <= 2 * count);
    let (widths, stable) = solve(&bodies, width_with);
    assert!(stable && widths.into_iter().all(|width| width == 3));
}

#[test]
fn suspension_rounds_match_full_scans_on_cycles_and_diamonds() {
    fn reference<T: Copy + Default + Eq>(
        bodies: &[&NativeExpr],
        evaluate: fn(&NativeExpr, &[T]) -> T,
    ) -> (Vec<T>, bool) {
        let mut values = vec![T::default(); bodies.len()];
        for _ in 0..=bodies.len() {
            let next = bodies
                .iter()
                .map(|body| evaluate(body, &values))
                .collect::<Vec<_>>();
            if next == values {
                return (values, true);
            }
            values = next;
        }
        (values, false)
    }

    for edges in 0..512 {
        for seed in 0..3 {
            let nodes = (0..3)
                .map(|caller| {
                    let mut clauses = Vec::new();
                    for target in 0..3 {
                        if edges & (1 << (caller * 3 + target)) != 0 {
                            clauses.push((
                                NativeExpr::Unit,
                                NativeExpr::TailCall {
                                    function: target,
                                    args: vec![],
                                    yield_continuation_id: None,
                                },
                            ));
                        }
                    }
                    if caller == seed {
                        clauses.push((
                            NativeExpr::Unit,
                            NativeExpr::TailCall {
                                function: 3,
                                args: vec![NativeExpr::Unit; 5],
                                yield_continuation_id: Some(11),
                            },
                        ));
                    }
                    NativeExpr::If { clauses }
                })
                .collect::<Vec<_>>();
            let bodies = nodes.iter().collect::<Vec<_>>();
            assert_eq!(
                solve(&bodies, suspends_with),
                reference(&bodies, is_suspending)
            );
            assert_eq!(
                solve(&bodies, width_with),
                reference(&bodies, suspension_value_count)
            );
        }
    }
}

#[test]
fn width_updates_follow_both_exits_and_retain_the_recursive_round_limit() {
    let mut call = NativeExpr::CallThen {
        function: 0,
        args: vec![],
        resumes: vec![],
        completion_continuation_id: 4,
        completion_function: Some(1),
        failure: Some(crate::compiler::native_ir::model::NativeFailureExit {
            id: 5,
            function: Some(2),
        }),
        values: vec![],
    };
    let exit = |n| NativeExpr::TailCall {
        function: 3,
        args: vec![NativeExpr::Unit; n],
        yield_continuation_id: Some(6),
    };
    let narrow = exit(2);
    let wide = exit(11);
    for exits in [[&narrow, &wide], [&wide, &narrow]] {
        let (widths, stable) = solve(&[&call, exits[0], exits[1]], width_with);
        assert!(stable);
        assert_eq!(widths[0], 11);
    }
    let NativeExpr::CallThen { resumes, .. } = &mut call else {
        unreachable!()
    };
    resumes.push(NativeCallResume {
        callee_continuation_id: 1,
        callee_capture_count: 0,
        continuation_id: 2,
        caller_value_start: 0,
    });
    // The recursive call grows by a protected frame each synchronous round.
    assert_eq!(solve(&[&call], width_with), (vec![8], false));
}
