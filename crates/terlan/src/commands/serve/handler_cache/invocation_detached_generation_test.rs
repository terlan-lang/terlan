//! Detached mailbox waits pin their original generation until owner shutdown.
use super::*;
use crate::commands::serve::handler_cache::handler_cache_test_support::compile_native_handler_fixture;
use crate::runtime::vm::protocol_task_executor::{
    start_protocol_tasks_with_topology, VmProtocolTaskFactory,
};
use crate::runtime::vm::scheduler_topology::VmSchedulerTopology;
use std::collections::VecDeque;
use std::net::{TcpListener, TcpStream};
use std::sync::{atomic::Ordering, mpsc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn detached_yield_returns_to_protocol_owner_before_child_completion() {
    yielding_child_shares_protocol_owner(true, true);
}

#[test]
fn request_owned_yield_returns_to_protocol_owner_before_child_completion() {
    yielding_child_shares_protocol_owner(false, true);
}

#[test]
fn detached_computation_uses_compiler_reduction_yields_to_share_protocol_owner() {
    yielding_child_shares_protocol_owner(true, false);
}

#[test]
fn request_owned_computation_uses_compiler_reduction_yields_to_share_protocol_owner() {
    yielding_child_shares_protocol_owner(false, false);
}

fn yielding_child_shares_protocol_owner(detached: bool, explicit_yield: bool) {
    const MODULE: &str = "app.DetachedYield";
    let source = r#"module app.DetachedYield.
import std.vm.Process.
import std.vm.Process.{Process}.
import std.vm.Message.
import std.service.Context.
import std.core.Option.{Some, None}.
pub spin(remaining: Int, total: Int): Int -> if {
    remaining == 0 -> total;
    _ -> Process.yield_now(); spin(remaining - 1, total + 1)
}.
pub spawn_72(): Unit ->
    Process.yield_now(); let count = spin(2048, 0);
    let recipient = Process.receive[Process[String]]().unwrap();
    let identity = case Context.current() { Some(context) -> context.request_id; None -> "none" };
    let status = if { count == 2048 -> "done:"; _ -> "wrong:" };
    recipient.send(Message.wrap[String](status + identity)).
pub start(): Process[Process[String]] -> Process.entry[Process[String]](72).spawn_detached().
pub probe(target: Process[Process[String]]): String ->
    target.send(Message.wrap[Process[String]](Process.current[String]()));
    Process.receive_string().
"#;
    let source = if detached {
        source.to_string()
    } else {
        source.replace(".spawn_detached()", ".spawn()")
    };
    let source = if explicit_yield {
        source
    } else {
        source
            .replace("Process.yield_now();", "")
            .replace("2048", "1000000")
    };
    let fixture = compile_native_handler_fixture(
        "detached_protocol_yield",
        "src/app/DetachedYield.terl",
        "app_DetachedYield",
        &source,
    );
    let runtime =
        AotHandlerRuntime::load_with_shard_count(MODULE.into(), &fixture.image, None, 1).unwrap();
    let generation = Arc::downgrade(&runtime.generation);
    let admitted = Arc::new(Mutex::new(Some(runtime)));
    let (completed, results) = mpsc::channel();
    let (peer_completed, peer_results) = mpsc::channel();
    let (child_completed, child_results) = mpsc::channel();
    let work = RequestWorkScope::default();
    let request_work = work.clone();
    let factory: VmProtocolTaskFactory = Arc::new(move |stream, _route| {
        let runtime = admitted.lock().unwrap().take().unwrap();
        let completed = completed.clone();
        let peer_completed = peer_completed.clone();
        let child_completed = child_completed.clone();
        let request_work = request_work.clone();
        Box::pin(async move {
            let result = {
                let _scope = RequestContextScope::enter_with_work(
                    Some(crate::service_foundation::tests::context_fixture(
                        "yielding-parent",
                    )),
                    Some(request_work),
                );
                runtime.begin_request_invocation(MODULE, "start", vec![])
            };
            let child = match result {
                Ok(AotHandlerInvocationStep::Complete(child)) => child,
                step => return Err(format!("unexpected parent step: {step:?}")),
            };
            let queued = runtime.generation.active_actors[0].load(Ordering::Acquire);
            crate::runtime::vm::protocol_task_executor::spawn_protocol_owner_task(|_| {
                Box::pin(async move {
                    // The child cannot consume its final message until this peer
                    // sends it. Require repeated execution slices before then, so
                    // reaching the later mailbox wait cannot masquerade as CPU fairness.
                    let mut slices = 0;
                    for _ in 0..64 {
                        slices = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                            runtime.generation.identity,
                            |shard| Ok(shard.spawned_resume_count()),
                        )?;
                        if slices >= 8 {
                            break;
                        }
                        let mut yielded = false;
                        std::future::poll_fn(|cx| {
                            if yielded {
                                std::task::Poll::Ready(())
                            } else {
                                yielded = true;
                                cx.waker().wake_by_ref();
                                std::task::Poll::Pending
                            }
                        })
                        .await;
                    }
                    let probe = runtime.begin_request_invocation(MODULE, "probe", vec![child])?;
                    let step = AotHandlerRuntime::advance_suspendable_step(probe)
                        .await
                        .map_err(String::from)?;
                    let AotHandlerInvocationStep::Waiting(waiting) = step else {
                        return Err(format!("peer must wait for the child's reply: {step:?}"));
                    };
                    peer_completed
                        .send(
                            slices >= 8
                                && runtime.generation.active_actors[0].load(Ordering::Acquire) == 2,
                        )
                        .unwrap();
                    let reply = waiting.resume_from_mailbox().await?;
                    let reply = AotHandlerRuntime::advance_suspendable_step(reply)
                        .await
                        .map_err(String::from)?;
                    let expected = if detached {
                        "done:"
                    } else {
                        "done:yielding-parent"
                    };
                    let normal_exit = matches!(reply, AotHandlerInvocationStep::Complete(ReplValue::String(value)) if value == expected);
                    drop(runtime);
                    child_completed.send(normal_exit).unwrap();
                    Ok(())
                })
            })?;
            drop(stream);
            completed.send((true, queued)).unwrap();
            Ok(())
        })
    });
    let mut server = start_protocol_tasks_with_topology(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        factory,
        VmSchedulerTopology::new(1).unwrap(),
    )
    .unwrap();
    drop(TcpStream::connect(server.local_addr()).unwrap());
    let (returned, queued) = results.recv_timeout(Duration::from_secs(5)).unwrap();
    if queued != 1 {
        server.stop().unwrap();
        std::fs::remove_dir_all(fixture.root).unwrap();
        panic!("yielded child must remain queued when its parent returns: {queued}");
    }
    let peer_saw_running_child = peer_results.recv_timeout(Duration::from_secs(5)).unwrap();
    let child_exited_normally = child_results.recv_timeout(Duration::from_secs(6)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while generation.upgrade().is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    let completed_normally = generation.upgrade().is_none();
    // Stop before asserting so a failing regression still releases the owner.
    server.stop().unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
    assert!(returned, "parent must return its result");
    assert!(
        !work.cancelled(),
        "normal child completion must not cancel its request"
    );
    assert!(
        child_exited_normally,
        "yielding child must finish normally, not hit a transition limit"
    );
    assert!(
        peer_saw_running_child,
        "peer must run before the yielding child finishes"
    );
    assert!(
        completed_normally,
        "repeated yields must complete without shutdown"
    );
    assert_eq!(
        queued, 1,
        "yielded child must remain queued when its parent returns"
    );
    assert!(
        generation.upgrade().is_none(),
        "shutdown releases yielded work"
    );
}

#[test]
fn detached_initial_mailbox_pins_old_generation_across_replacement_and_releases_on_shutdown() {
    const MODULE: &str = "app.DetachedGeneration";
    let source = r#"module app.DetachedGeneration.
import std.vm.Process.
import std.vm.Process.{Process}.
import std.vm.Message.
pub spawn_71(): Unit -> let message = Process.receive[String](); Unit.
pub start(): Process[String] -> Process.entry[String](71).spawn_detached().
pub wake(target: Process[String]): Unit -> target.send(Message.wrap[String]("finish")).
pub value(): Int -> $MARKER.
"#;
    let old = compile_native_handler_fixture(
        "detached_generation_old",
        "src/app/DetachedGeneration.terl",
        "app_DetachedGeneration",
        &source.replace("$MARKER", "11"),
    );
    let replacement = compile_native_handler_fixture(
        "detached_generation_new",
        "src/app/DetachedGeneration.terl",
        "app_DetachedGeneration",
        &source.replace("$MARKER", "22"),
    );
    let old_runtime =
        AotHandlerRuntime::load_with_shard_count(MODULE.into(), &old.image, None, 1).unwrap();
    let new_runtime =
        AotHandlerRuntime::load_with_shard_count(MODULE.into(), &replacement.image, None, 1)
            .unwrap();
    let old_generation = Arc::downgrade(&old_runtime.generation);
    let new_generation = Arc::downgrade(&new_runtime.generation);
    assert_ne!(
        old_runtime.generation.identity,
        new_runtime.generation.identity
    );
    let calls = Arc::new(Mutex::new(VecDeque::from([
        (old_runtime, "start", vec![]),
        (new_runtime, "start", vec![]),
    ])));
    let admitted_calls = Arc::clone(&calls);
    let (completed, results) = mpsc::channel();
    let factory: VmProtocolTaskFactory = Arc::new(move |stream, _route| {
        let call = admitted_calls
            .lock()
            .unwrap()
            .pop_front()
            .expect("one generation per connection");
        let completed = completed.clone();
        Box::pin(async move {
            let (runtime, function, args) = call;
            let invoke = |function, args| {
                runtime
                    .begin_request_invocation(MODULE, function, args)
                    .map_err(String::from)
                    .and_then(|step| match step {
                        AotHandlerInvocationStep::Complete(value) => Ok(value),
                        step => Err(format!("unexpected root suspension: {step:?}")),
                    })
            };
            let result = invoke("value", vec![])
                .and_then(|marker| invoke(function, args).map(|value| (marker, value)));
            // Remove the application's root lease before observing child retention.
            drop(runtime);
            drop(stream);
            completed.send(result).unwrap();
            Ok(())
        })
    });
    let mut server = start_protocol_tasks_with_topology(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        factory,
        VmSchedulerTopology::new(1).unwrap(),
    )
    .unwrap();
    drop(TcpStream::connect(server.local_addr()).unwrap());
    let (marker, child) = results
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(marker, ReplValue::Int(11));
    {
        let generation = old_generation
            .upgrade()
            .expect("initial detached mailbox must retain its generation");
        assert_eq!(generation.active_actors[0].load(Ordering::Acquire), 1);
    }
    drop(TcpStream::connect(server.local_addr()).unwrap());
    let (marker, _replacement_child) = results
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(marker, ReplValue::Int(22));
    assert!(
        new_generation.upgrade().is_some(),
        "replacement owns its own independent mailbox"
    );
    assert!(
        old_generation.upgrade().is_some(),
        "replacement must not retire the old mailbox owner"
    );
    // Invoke the original image, as an existing old-generation connection would.
    let old_sender = AotHandlerRuntime {
        module: MODULE.into(),
        generation: old_generation.upgrade().unwrap(),
        router: None,
        router_startup: None,
        primary_request_projection: None,
        request_projections: Default::default(),
    };
    calls
        .lock()
        .unwrap()
        .push_back((old_sender, "wake", vec![child]));
    drop(TcpStream::connect(server.local_addr()).unwrap());
    let (marker, _) = results
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(
        marker,
        ReplValue::Int(11),
        "old work must still use its original image"
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while old_generation.upgrade().is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        old_generation.upgrade().is_none(),
        "normal child completion must release the old generation"
    );
    assert!(
        new_generation.upgrade().is_some(),
        "old completion must preserve replacement work"
    );
    server.stop().unwrap();
    assert!(
        new_generation.upgrade().is_none(),
        "shutdown must release the detached generation lease"
    );
    std::fs::remove_dir_all(old.root).unwrap();
    std::fs::remove_dir_all(replacement.root).unwrap();
}

#[test]
fn request_owned_children_release_timer_tasks_on_cancellation_and_isolate_failure() {
    const MODULE: &str = "app.RequestChildren";
    let fixture = compile_native_handler_fixture(
        "request_child_host_lifetime",
        "src/app/RequestChildren.terl",
        "app_RequestChildren",
        r#"module app.RequestChildren.
import std.vm.Process.
pub spawn_73(): Unit -> Process.sleep(Process.timer(60000)); Unit.
pub spawn_74(): Unit -> Process.yield_now(); Process.exit_reason(23).fail(); Unit.
pub timer(): Int -> let child = Process.entry[String](73).spawn(); 42.
pub failed(): Int -> let child = Process.entry[String](74).spawn(); 42.
"#,
    );
    for scenario in ["timer", "failed", "child_cancel"] {
        let function = if scenario == "failed" {
            "failed"
        } else {
            "timer"
        };
        let runtime =
            AotHandlerRuntime::load_with_shard_count(MODULE.into(), &fixture.image, None, 1)
                .unwrap();
        let generation = Arc::downgrade(&runtime.generation);
        let admitted = Arc::new(Mutex::new(Some(runtime)));
        let work = RequestWorkScope::default();
        let request_work = work.clone();
        let (completed, results) = mpsc::channel();
        let factory: VmProtocolTaskFactory = Arc::new(move |stream, _route| {
            let runtime = admitted.lock().unwrap().take().unwrap();
            let request_work = request_work.clone();
            let completed = completed.clone();
            Box::pin(async move {
                let result = {
                    let _scope = RequestContextScope::enter_with_work(
                        Some(crate::service_foundation::tests::context_fixture(
                            "request-child",
                        )),
                        Some(request_work),
                    );
                    runtime.begin_request_invocation(MODULE, function, vec![])
                };
                let returned = matches!(
                    result,
                    Ok(AotHandlerInvocationStep::Complete(ReplValue::Int(42)))
                );
                let identity = runtime.generation.identity;
                drop(runtime);
                drop(stream);
                // Admitted after the child: observe after its first owner-task poll.
                crate::runtime::vm::protocol_task_executor::spawn_protocol_owner_task(|_| {
                    Box::pin(async move {
                        if scenario == "child_cancel" {
                            with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                                identity,
                                |shard| {
                                    let owner = shard
                                        .process_snapshots()
                                        .into_iter()
                                        .find(|process| process.parent.is_some())
                                        .ok_or_else(|| "missing spawned timer actor".to_string())?
                                        .pid;
                                    shard.cancel(owner, "cancel only the child".into())
                                },
                            )?;
                        }
                        completed.send(returned).unwrap();
                        Ok(())
                    })
                })?;
                Ok(())
            })
        });
        let mut server = start_protocol_tasks_with_topology(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            factory,
            VmSchedulerTopology::new(1).unwrap(),
        )
        .unwrap();
        drop(TcpStream::connect(server.local_addr()).unwrap());
        assert!(results.recv_timeout(Duration::from_secs(5)).unwrap());
        assert!(
            !work.cancelled(),
            "child admission must preserve its request"
        );
        if scenario == "timer" {
            generation
                .upgrade()
                .expect("long timer retains its generation")
                .cancel_work_detached(&work);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while generation.upgrade().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let released = generation.upgrade().is_none();
        server.stop().unwrap();
        assert!(
            released,
            "{scenario} must release its task without waiting for timer expiry or shutdown"
        );
        assert_eq!(
            work.cancelled(),
            scenario == "timer",
            "child failure or individual cancellation must not cancel its parent's request"
        );
    }
    std::fs::remove_dir_all(fixture.root).unwrap();
}
