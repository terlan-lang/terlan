//! Cancellation must settle a runnable that arrives after both owner sweeps.
use super::invocation_test::{runtime_with_shards, wait_for_runnable_counts};
use super::*;
use crate::runtime::vm::fixed_scheduler_telemetry::VmFixedSchedulerEventKind;
use crate::runtime::vm::scheduler::VmSchedulerClass;
use crate::service_foundation::tests::context_fixture;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[test]
fn cancelled_runnable_import_releases_destination_without_resuming() {
    let (root, runtime) = runtime_with_shards(Some(2));
    for shard in &runtime.generation.shards {
        shard.pause_runnable(true).unwrap();
    }
    let generation = Arc::clone(&runtime.generation);
    let work = RequestWorkScope::default();
    let route = generation
        .route_new_actor_on(generation.shards[0].scheduler())
        .unwrap();
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    let execution = std::thread::spawn({
        let generation = Arc::clone(&generation);
        let work = work.clone();
        move || {
            let _context = RequestContextScope::enter_with_work(
                Some(context_fixture("cancelled-transfer")),
                Some(work),
            );
            let step = generation.shards[0].begin(
                route,
                "app.AsyncHandler.stealable".to_string(),
                vec![],
                || {},
            );
            let _ = reply.send(step);
        }
    });
    wait_for_runnable_counts(&runtime, 0, [0, 1, 0]);
    let transfer = generation.shards[0]
        .detach_runnable_to(generation.shards[1].scheduler(), VmSchedulerClass::Normal)
        .unwrap()
        .expect("queued actor transfers");
    let destination = transfer.destination();
    generation.move_actor_reservation(0, 1);
    runtime.cancel_work(&work).unwrap();
    assert_eq!(runtime.request_process_count("cancelled-transfer"), 0);
    generation.shards[1]
        .import_runnable(destination, transfer)
        .unwrap_or_else(|failure| panic!("cancelled import: {}", failure.reason()));
    let step = result.recv_timeout(Duration::from_secs(5));
    if step.is_err() {
        for shard in &generation.shards {
            let _ = shard.shutdown();
        }
    }
    execution.join().unwrap();
    let step = step
        .expect("cancelled import replies while runnable dispatch is paused")
        .unwrap();
    assert!(matches!(&step, OwnedInvocationStep::Cancelled { route, .. } if *route == destination));
    let error = materialize_step(
        Arc::clone(&generation),
        step,
        InvocationOwner::Dedicated,
        Some(work),
    )
    .expect_err("cancelled import cannot produce a response");
    assert!(error.contains("pure_native_cancelled"), "{error}");
    assert!(generation
        .active_actors
        .iter()
        .all(|count| count.load(Ordering::Relaxed) == 0));
    assert!(generation
        .scheduler_control
        .resolve_route(destination.actor_id())
        .is_err());
    assert_eq!(runtime.request_process_count("cancelled-transfer"), 0);
    for index in 0..2 {
        wait_for_runnable_counts(&runtime, index, [0, 0, 0]);
    }
    let events = generation.shards[1].telemetry_trace().unwrap();
    assert!(events
        .iter()
        .any(|event| event.kind == VmFixedSchedulerEventKind::Imported));
    assert!(events
        .iter()
        .any(|event| event.kind == VmFixedSchedulerEventKind::Failed));
    assert!(!events.iter().any(|event| matches!(
        event.kind,
        VmFixedSchedulerEventKind::Resumed | VmFixedSchedulerEventKind::Completed
    )));
    for shard in &generation.shards {
        shard.pause_runnable(false).unwrap();
    }
    assert!(matches!(
        runtime
            .begin_request_invocation("app.AsyncHandler", "stealable", vec![])
            .unwrap(),
        AotHandlerInvocationStep::Complete(ReplValue::Bool(true))
    ));
    std::fs::remove_dir_all(root).unwrap();
}
