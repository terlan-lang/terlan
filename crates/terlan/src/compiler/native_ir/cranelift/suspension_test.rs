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
