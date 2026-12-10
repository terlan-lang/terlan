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
