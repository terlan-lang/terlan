//! Request cancellation reaches idle work retained by another execution owner.
use super::invocation_test::runtime_with_shards;
use super::*;
use crate::service_foundation::tests::context_fixture;

fn nested(runtime: &AotHandlerRuntime) -> AotHandlerInvocation {
    match runtime
        .begin_request_invocation("app.AsyncHandler", "nested_wait", vec![])
        .unwrap()
    {
        AotHandlerInvocationStep::Waiting(invocation) => invocation,
        other => panic!("expected parked nested request: {other:?}"),
    }
}

#[test]
fn migrated_request_cancellation_releases_idle_child_on_original_owner() {
    let (root, runtime) = runtime_with_shards(Some(2));
    for abandon in [false, true] {
        let parent = {
            let _context = RequestContextScope::enter(context_fixture("same-metadata"));
            nested(&runtime)
        };
        let work = parent.work.clone().expect("host request lifetime");
        let source = parent.route.scheduler().index();
        let parent = parent.migrate_to_scheduler(1 - source).unwrap();
        assert_eq!(runtime.request_process_count("same-metadata"), 2);
        let unrelated = {
            let _context = RequestContextScope::enter(context_fixture("same-metadata"));
            nested(&runtime)
        };
        assert_ne!(unrelated.work.as_ref(), Some(&work));
        assert_eq!(runtime.request_process_count("same-metadata"), 4);
        if abandon {
            drop(parent);
        } else {
            parent.cancel("request timeout".into()).unwrap();
        }
        // Snapshot commands follow cancellation on each owner's FIFO. No timer,
        // message, native wake or child activity is needed for remote cleanup.
        assert_eq!(runtime.request_process_count("same-metadata"), 2);
        assert!(work.cancelled());
        assert!(!unrelated.work.as_ref().unwrap().cancelled());
        unrelated.cancel("finished".into()).unwrap();
        assert_eq!(runtime.request_process_count("same-metadata"), 0);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn abandoned_protocol_timer_and_capability_notify_dedicated_child_work() {
    use crate::runtime::vm::protocol_task_executor::{
        next_protocol_task_route, with_protocol_task_for_test,
    };
    use crate::runtime::vm::scheduler_topology::VmSchedulerId;
    let (root, runtime) = runtime_with_shards(Some(2));
    for timer in [false, true] {
        let protocol = next_protocol_task_route(VmSchedulerId::primary()).unwrap();
        let pending = with_protocol_task_for_test(protocol, || {
            let _context = RequestContextScope::enter(context_fixture("protocol-request"));
            runtime
                .begin_request_invocation(
                    "app.AsyncHandler",
                    if timer {
                        "long_timer_then_true"
                    } else {
                        "file_exists"
                    },
                    if timer {
                        vec![]
                    } else {
                        vec![ReplValue::String(".".into())]
                    },
                )
                .unwrap()
        });
        let work = match &pending {
            AotHandlerInvocationStep::TimerWaiting(invocation) if timer => {
                invocation.work.clone().unwrap()
            }
            AotHandlerInvocationStep::CapabilityWaiting(invocation) if !timer => {
                invocation.work.clone().unwrap()
            }
            other => panic!("expected protocol suspension: {other:?}"),
        };
        let branch = {
            let _context = RequestContextScope::enter_with_work(
                Some(context_fixture("protocol-request")),
                Some(work.clone()),
            );
            nested(&runtime)
        };
        assert_eq!(runtime.request_process_count("protocol-request"), 2);
        with_protocol_task_for_test(protocol, || {
            assert_eq!(runtime.request_process_count("protocol-request"), 3);
            drop(pending);
            assert_eq!(runtime.request_process_count("protocol-request"), 0);
        });
        assert!(work.cancelled());
        drop(branch);
    }
    std::fs::remove_dir_all(root).unwrap();
}
