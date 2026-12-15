use super::{validate_transition_arguments, waits_for_external_wake, TvmTransitionOperation};

#[test]
fn lifecycle_teardown_transitions_require_one_positive_identity() {
    for operation in [
        TvmTransitionOperation::Unlink,
        TvmTransitionOperation::Demonitor,
        TvmTransitionOperation::ResourceRelease,
    ] {
        assert!(validate_transition_arguments(&operation, &[1]).is_ok());
        assert!(validate_transition_arguments(&operation, &[]).is_err());
        assert!(validate_transition_arguments(&operation, &[0]).is_err());
        assert!(validate_transition_arguments(&operation, &[1, 2]).is_err());
    }
}

#[test]
fn only_external_waits_park_repeated_resident_continuations() {
    for operation in [
        TvmTransitionOperation::Receive,
        TvmTransitionOperation::Timer,
        TvmTransitionOperation::Capability,
    ] {
        assert!(waits_for_external_wake(&operation), "{operation:?}");
    }
    for operation in [
        TvmTransitionOperation::Debug,
        TvmTransitionOperation::Identity,
        TvmTransitionOperation::Yield,
        TvmTransitionOperation::Send,
        TvmTransitionOperation::Spawn,
        TvmTransitionOperation::SpawnDetached,
        TvmTransitionOperation::Link,
        TvmTransitionOperation::Unlink,
        TvmTransitionOperation::Monitor,
        TvmTransitionOperation::Demonitor,
        TvmTransitionOperation::Resource,
        TvmTransitionOperation::ResourceRelease,
        TvmTransitionOperation::Cancellation,
        TvmTransitionOperation::Failure,
        TvmTransitionOperation::FailureTyped,
        TvmTransitionOperation::Scheduling,
        TvmTransitionOperation::Supervision,
    ] {
        assert!(!waits_for_external_wake(&operation), "{operation:?}");
    }
}

#[test]
fn resume_budget_reports_the_progress_boundary_only_after_the_last_allowed_resume() {
    let yield_op = TvmTransitionOperation::Yield;
    assert_eq!(super::reply::next_resume_count(1, 2, 41, &yield_op), Ok(2));
    let failure = super::reply::next_resume_count(2, 2, 42, &yield_op).unwrap_err();
    for text in [
        "error[pure_native_resume_budget]",
        "2 continuation resumes at 42 while executing Yield",
        "carry the accumulator",
        "completed capability, timer or receive",
        "Yield and pending retries do not reset",
    ] {
        assert!(failure.contains(text), "{failure}");
    }
}
