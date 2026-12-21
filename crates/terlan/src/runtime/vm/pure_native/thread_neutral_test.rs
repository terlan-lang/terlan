use super::PureNativeSuspension;

/// Requires scheduler-migratable state at compile time.
fn assert_thread_neutral<T: Send + Sync + 'static>() {}

/// Prevents parked scheduler state from acquiring thread-bound fields.
#[test]
fn parked_native_continuation_is_send_sync_and_static() {
    assert_thread_neutral::<PureNativeSuspension>();
}

/// Actual entry, fork, suspension and thread handoff retain the admitted table.
#[test]
fn parked_native_continuation_reuses_the_image_metadata_storage() {
    use crate::runtime::vm::actor::VmActorRuntime;
    use crate::runtime::vm::process::VmProcessSource;
    use crate::runtime::vm::pure_native::{
        pure_native_transport_test::typed_mailbox_boundary, PureNativeExecution,
        PureNativeExecutionContext, PureNativeExecutionRuntime,
    };

    let mut actors = VmActorRuntime::default();
    let owner = actors.spawn_root(VmProcessSource::new("typed.Mailbox", "round_trip", 0));
    let mut boundary = typed_mailbox_boundary();
    let table = boundary.artifact.as_ref().unwrap().continuations.clone();
    let fork = boundary.fork_empty().expect("fork image metadata");
    assert!(std::ptr::eq(
        table.get(901).unwrap(),
        fork.artifact
            .as_ref()
            .unwrap()
            .continuations
            .get(901)
            .unwrap(),
    ));
    let mut execution = PureNativeExecutionRuntime::runtime_default().unwrap();
    let mut context = PureNativeExecutionContext::new(owner, &mut execution);
    let PureNativeExecution::Suspended(suspension) = boundary
        .begin_call_for_actor(&mut actors, &mut context, "round_trip", &[])
        .expect("first real transition")
    else {
        panic!("mailbox call must suspend");
    };
    assert!(std::ptr::eq(
        table.get(901).unwrap(),
        boundary
            .call_cache
            .as_ref()
            .unwrap()
            .continuations
            .get(901)
            .unwrap(),
    ));
    let resumed = std::thread::spawn(move || suspension.into_resume_state())
        .join()
        .expect("handoff and consume parked state");
    assert!(std::ptr::eq(
        table.get(901).unwrap(),
        resumed.continuations.get(901).unwrap(),
    ));
    assert_eq!(resumed.owner_id, owner.as_u64());
}

/// A completed external operation starts a fresh interval after scheduler handoff.
#[test]
fn completed_external_transitions_reset_only_uninterrupted_work() {
    use super::TvmTransitionOperation as Op;
    for (operation, expected) in [
        (Op::Capability, 0),
        (Op::Receive, 0),
        (Op::Timer, 0),
        (Op::Yield, 7),
        (Op::Send, 7),
        (Op::Scheduling, 7),
    ] {
        use crate::runtime::vm::actor::VmActorRuntime;
        use crate::runtime::vm::process::VmProcessSource;
        use crate::runtime::vm::pure_native::{
            pure_native_transport_test::typed_mailbox_boundary, PureNativeExecution,
            PureNativeExecutionContext, PureNativeExecutionRuntime,
        };

        let mut actors = VmActorRuntime::default();
        let owner = actors.spawn_root(VmProcessSource::new("typed.Mailbox", "round_trip", 0));
        let mut boundary = typed_mailbox_boundary();
        let mut execution = PureNativeExecutionRuntime::runtime_default().unwrap();
        let mut context = PureNativeExecutionContext::new(owner, &mut execution);
        let PureNativeExecution::Suspended(mut suspension) = boundary
            .begin_call_for_actor(&mut actors, &mut context, "round_trip", &[])
            .expect("first real transition")
        else {
            panic!("mailbox call must suspend");
        };
        suspension.transition.operation = operation.clone();
        suspension.resume.interval.count = 7;
        assert_eq!(suspension.resume_count(), 7);
        let interval = suspension.into_resume_state().interval;
        assert_eq!(interval.count, expected);
        assert_eq!(interval.reset, (expected == 0).then_some(operation));
    }
}

/// Empty mailbox retries do not consume or complete the parked continuation.
#[test]
fn pending_receive_retries_preserve_the_uninterrupted_resume_count() {
    use crate::runtime::vm::actor::VmActorRuntime;
    use crate::runtime::vm::process::VmProcessSource;
    use crate::runtime::vm::pure_native::{
        pure_native_transport_test::typed_mailbox_boundary, PureNativeExecution,
        PureNativeExecutionContext, PureNativeExecutionRuntime,
    };

    let mut actors = VmActorRuntime::default();
    let owner = actors.spawn_root(VmProcessSource::new("typed.Mailbox", "round_trip", 0));
    let peer = actors.spawn_root(VmProcessSource::new("typed.Mailbox", "peer", 0));
    let mut boundary = typed_mailbox_boundary();
    let mut execution = PureNativeExecutionRuntime::runtime_default().unwrap();
    let mut context = PureNativeExecutionContext::new(owner, &mut execution);
    let PureNativeExecution::Suspended(mut send) = boundary
        .begin_call_for_actor(&mut actors, &mut context, "round_trip", &[])
        .unwrap()
    else {
        panic!("expected the initial send");
    };
    // Deliver to another actor so the real receive has no matching message.
    assert_eq!(send.operation(), super::TvmTransitionOperation::Send);
    send.transition.arguments[0] = i64::try_from(peer.as_u64()).unwrap();
    let before = send.resume_count();
    let PureNativeExecution::Suspended(mut waiting) = boundary
        .resume_transition_for_actor(&mut actors, &mut context, *send)
        .unwrap()
    else {
        panic!("expected a receive after the send");
    };
    assert_eq!(waiting.operation(), super::TvmTransitionOperation::Receive);
    assert_eq!(waiting.resume_count(), before + 1);
    let request = waiting.request_id();
    let continuation = waiting.continuation_id();
    for _ in 0..3 {
        let PureNativeExecution::Suspended(retry) = boundary
            .resume_transition_for_actor(&mut actors, &mut context, *waiting)
            .unwrap()
        else {
            panic!("empty mailbox completed a receive");
        };
        assert_eq!(retry.request_id(), request);
        assert_eq!(retry.continuation_id(), continuation);
        assert_eq!(retry.resume_count(), before + 1);
        assert_eq!(actors.pending_native_continuation_count(), 1);
        waiting = retry;
    }
}
