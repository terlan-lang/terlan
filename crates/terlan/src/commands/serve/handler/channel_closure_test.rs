//! Captured channel callbacks outlive their producer and use shared actor ownership.

use std::process::ExitCode;
use std::sync::Arc;

use super::{AotChannelCallbackState, AotChannelInvocation};
use crate::commands::serve::handler::websocket_invocation::AotWebSocketCallbackSession;
use crate::commands::serve::handler_cache::AotHandlerRuntime;
use crate::runtime::native_image::managed::{
    ManagedClosureDescriptor, ManagedClosureImageGeneration,
};
use crate::runtime::vm::pure_native::PureNativeExecutionImage;
use crate::runtime::vm::{NativeClosureValue, ReplValue};
use crate::support::test_fs::TestDirectory;
use crate::{CliCommand, CliState};
use terlan_http_native::channel_plan::WebSocketRestoration;
use terlan_http_native::channel_plan::{SseCallbacks, SseEndpointPlan};
use terlan_http_native::channel_plan::{
    WebSocketCallbacks, WebSocketEndpointPlan, WebSocketPairing,
};
use terlan_http_native::sse_session::SseSession;
use terlan_http_native::websocket::session::Session;

#[test]
fn captured_channel_callbacks_preserve_state_wakes_and_recovery() {
    let directory = TestDirectory::new("serve", "channel_closures");
    let source = directory.join("channels.terl");
    std::fs::write(
        &source,
        r#"
module channels.
import std.core.Int.
import std.core.Unit.
import std.vm.Process.
import std.io.File.
import std.service.Context.
import std.core.Result.{Err, Ok}.
import std.core.Option.{None, Some}.
import std.core.{Option, Result}.
type Idle = () -> Unit.
type Event = (String) -> Unit.
type TextCallback = () -> String.
type Matched = (String, String, String) -> {String, String}.
type Restored = (String, String, Int, String, String) -> String.
type Inbound = (Option[{String, Int, String, String}], String) -> Result[{String, Option[String], Option[String]}, String].
type Identity = (String) -> Result[Option[{String, Int}], String].
type RoomIdentity = (Int) -> String.
type Streaming = (String) -> String.
pub room_identity(prefix: String): RoomIdentity -> (sequence: Int) -> prefix + Int.to_string(sequence).
pub identity(prefix: String): Identity -> (target: String) -> Ok(Some({prefix + target, 2})).
checked(value: String): Unit ->
    case value {
        "captured:" -> Unit;
        _ -> let _unexpected = Process.receive_string(); Unit
    }.
pub idle(prefix: String): Idle -> () -> checked(prefix).
pub spawn_55(): Unit -> let message = Process.receive[String](); Unit.
pub child_work(prefix: String): Idle -> () ->
    let child = Process.spawn[String](Process.entry[String](55)); Unit.
pub child_event(prefix: String): Event -> (_value: String) ->
    let status = if { Context.cancelled() -> prefix; _ -> "missing cancellation" };
    let _checked = checked(status);
    let child = Process.spawn[String](Process.entry[String](55)); Unit.
pub terminal_child(prefix: String): Idle -> () ->
    let status = if { Context.cancelled() -> prefix; _ -> "missing cancellation" };
    let _checked = checked(status);
    let child = Process.spawn[String](Process.entry[String](55)); Unit.
pub child_wait(prefix: String): Idle -> () ->
    let status = if { Context.cancelled() -> prefix; _ -> "missing cancellation" };
    let _checked = checked(status);
    let child = Process.spawn[String](Process.entry[String](55));
    Process.sleep(Process.timer(60000)); Unit.
pub event(prefix: String): Event -> (_value: String) -> checked(prefix).
pub waiting(prefix: String): Event ->
    (_value: String) -> let wake = Process.receive_string(); checked(prefix + wake).
pub streaming(prefix: String): Streaming ->
    (frame: String) ->
        let initial = Context.current();
        let _started = Process.sleep(Process.timer(if { frame == "drop" -> 60000; true -> 1 }));
        let present = File.exists(".");
        let first = Process.receive_string();
        let _resumed = Process.sleep(Process.timer(if { first == "drop" -> 60000; true -> 1 }));
        let second = Process.receive_string();
        let _finished = Process.sleep(Process.timer(1));
        let identity = case Context.current() {
            Some(active) -> if { active.actor_id != None -> active.request_id; true -> "missing-actor" };
            None -> "none"
        };
        if { present and initial == Context.current() -> prefix + frame + first + second + identity; true -> "missing" }.
pub text(prefix: String): TextCallback -> () -> prefix.
pub matched(prefix: String): Matched ->
    (room: String, first: String, second: String) ->
        let payload = prefix + room + first + second;
        {payload, payload}.
pub restored(prefix: String): Restored ->
    (room: String, state: String, _role: Int, first: String, second: String) ->
        prefix + room + state + first + second.
pub inbound(prefix: String): Inbound ->
    (context: Option[{String, Int, String, String}], data: String) ->
        case context {
            Some({state, _role, first, second}) -> Ok({prefix + state + data, Some(first), Some(second)});
            None -> Err("peer required")
        }.
"#,
    )
    .unwrap();
    let output = directory.join("build");
    assert_eq!(
        crate::commands::build::run(
            CliCommand {
                verb: Some("build".into()),
                args: vec![source.display().to_string()],
            },
            CliState {
                out_dir: output.clone(),
                ..CliState::default()
            }
        ),
        ExitCode::SUCCESS
    );
    let path = output.join("vm/channels.tvm");
    let image = PureNativeExecutionImage::load(&path).unwrap();
    let mut producer = image.spawn_shard().unwrap();
    let mut make = |name| {
        producer
            .call(name, &[ReplValue::String("captured:".into())])
            .unwrap()
    };
    let idle = make("idle");
    let child_work = make("child_work");
    let child_event = make("child_event");
    let terminal_child = make("terminal_child");
    let child_wait = make("child_wait");
    let event = make("event");
    let waiting = make("waiting");
    let streaming = make("streaming");
    let text = make("text");
    let matched = make("matched");
    let restored = make("restored");
    let inbound = make("inbound");
    let identity = make("identity");
    let room_identity = make("room_identity");
    drop(producer);
    drop(image);
    let runtime = Arc::new(AotHandlerRuntime::load("channels".into(), &path, None).unwrap());
    exercise_channel_work(&runtime, &child_work);
    super::super::protocol_test_support::with_owner(|| {
        exercise_channel_work(&runtime, &child_work)
    });
    super::super::protocol_test_support::with_owner(|| {
        exercise_terminal_child_work(
            &runtime,
            &child_work,
            &child_event,
            &child_wait,
            &terminal_child,
        )
    });
    exercise_sse(&runtime, &idle, &event, &waiting);
    exercise_websocket(&runtime, &idle, &event, &waiting);
    super::super::protocol_test_support::with_owner(|| {
        exercise_streaming(&runtime, &streaming, Some("stream-one"));
        exercise_streaming(&runtime, &streaming, Some("stream-two"));
        exercise_streaming(&runtime, &streaming, None);
    });
    exercise_recovery(
        &runtime,
        event,
        text.clone(),
        matched,
        restored,
        inbound,
        (identity, room_identity),
    );
    reject_invalid_callbacks(runtime, &text, &waiting);
}

fn exercise_channel_work(runtime: &Arc<AotHandlerRuntime>, callback: &ReplValue) {
    use crate::service_foundation::tests::context_fixture;
    let mut first = AotChannelInvocation::new("channel", Arc::clone(runtime), "channels".into())
        .with_context(Some(context_fixture("channel-first")));
    let mut second = AotChannelInvocation::new("channel", Arc::clone(runtime), "channels".into())
        .with_context(Some(context_fixture("channel-second")));
    completed(first.invoke(1, Some(callback), vec![]).unwrap());
    completed(first.invoke(2, Some(callback), vec![]).unwrap());
    completed(second.invoke(1, Some(callback), vec![]).unwrap());
    assert_eq!(runtime.request_process_count("channel-first"), 2);
    assert_eq!(runtime.request_process_count("channel-second"), 1);
    first.finish_work().unwrap();
    assert_eq!(runtime.request_process_count("channel-first"), 0);
    assert_eq!(runtime.request_process_count("channel-second"), 1);
    completed(first.invoke(3, Some(callback), vec![]).unwrap());
    assert_eq!(runtime.request_process_count("channel-first"), 1);
    drop(first);
    assert_eq!(runtime.request_process_count("channel-first"), 0);
    drop(second);
    assert_eq!(runtime.request_process_count("channel-second"), 0);
}

fn exercise_terminal_child_work(
    runtime: &Arc<AotHandlerRuntime>,
    idle: &ReplValue,
    event: &ReplValue,
    waiting: &ReplValue,
    terminal: &ReplValue,
) {
    use crate::service_foundation::tests::context_fixture;
    for cancel in [false, true] {
        let plan = SseEndpointPlan::new(2, 128)
            .unwrap()
            .with_callbacks(SseCallbacks {
                open: idle.clone(),
                event_ready: event.clone(),
                keep_alive: idle.clone(),
                drain: terminal.clone(),
                cancellation: event.clone(),
            })
            .unwrap();
        let mut session = crate::commands::serve::handler::sse_invocation::open_with_context(
            Arc::clone(runtime),
            "channels".into(),
            SseSession::open(plan),
            Some(context_fixture("sse-work")),
        )
        .unwrap();
        completed(session.keep_alive().unwrap());
        assert_eq!(runtime.request_process_count("sse-work"), 2);
        completed(
            if cancel {
                session.cancel("disconnect".into())
            } else {
                session.drain()
            }
            .unwrap(),
        );
        assert_eq!(runtime.request_process_count("sse-work"), 0);
    }
    for mode in 0..3 {
        let plan = WebSocketEndpointPlan::new(2, 128)
            .unwrap()
            .with_callbacks(WebSocketCallbacks {
                open: idle.clone(),
                inbound: event.clone(),
                writable: idle.clone(),
                close: if mode == 2 {
                    waiting.clone()
                } else {
                    terminal.clone()
                },
                cancellation: event.clone(),
            })
            .unwrap();
        let mut session = crate::commands::serve::handler::websocket_invocation::open_with_context(
            Arc::clone(runtime),
            "channels".into(),
            Session::open(plan),
            Some(context_fixture("socket-work")),
        )
        .unwrap();
        completed(session.writable().unwrap());
        assert_eq!(runtime.request_process_count("socket-work"), 2);
        if mode == 0 {
            completed(session.cancel("disconnect".into()).unwrap());
        } else if mode == 2 {
            super::super::protocol_test_support::cancel_after_pending(session.close_suspendable());
        } else {
            super::super::protocol_test_support::complete(session.close_suspendable()).unwrap();
        }
        assert_eq!(runtime.request_process_count("socket-work"), 0);
    }
}

fn exercise_streaming(
    runtime: &Arc<AotHandlerRuntime>,
    callback: &ReplValue,
    request_id: Option<&str>,
) {
    use super::super::protocol_test_support::{cancel_after_pending, complete};
    use terlan_runtime_abi::{CallbackInvocation, NativeValue};

    let _unrelated = crate::service_foundation::RequestContextScope::enter(
        crate::service_foundation::tests::context_fixture("unrelated-poller"),
    );
    let mut invocation =
        AotChannelInvocation::new("channel", Arc::clone(runtime), "channels".into())
            .with_context(request_id.map(crate::service_foundation::tests::context_fixture));
    for _ in 0..2 {
        cancel_after_pending(invocation.invoke_streaming(
            0,
            Some(callback),
            vec![NativeValue::String("drop".into())],
        ));
        assert!(!invocation.is_waiting());
    }
    for cancel_resume in [true, false] {
        let AotChannelCallbackState::Waiting(first) = complete(invocation.invoke_streaming(
            1,
            Some(callback),
            vec![NativeValue::String("frame:".into())],
        ))
        .unwrap() else {
            panic!("timer and native work must finish before retaining the text wait");
        };
        assert!(
            complete(invocation.invoke_streaming(2, Some(callback), vec![]))
                .unwrap_err()
                .contains("callback_busy")
        );
        if cancel_resume {
            cancel_after_pending(
                invocation.resume_streaming(first.wake(ReplValue::String("drop".into()))),
            );
            assert!(!invocation.is_waiting());
            continue;
        }
        let AotChannelCallbackState::Waiting(second) =
            complete(invocation.resume_streaming(first.wake(ReplValue::String("first:".into()))))
                .unwrap()
        else {
            panic!("resumed callback must retain its second text wait");
        };
        let AotChannelCallbackState::Complete(value) =
            complete(invocation.resume_streaming(second.wake(ReplValue::String("second".into()))))
                .unwrap()
        else {
            panic!("second frame completes the original callback");
        };
        assert_eq!(
            value,
            ReplValue::String(format!(
                "captured:frame:first:second{}",
                request_id.unwrap_or("none")
            ))
        );
    }
    assert_eq!(invocation.completed_events(), &[1]);
    assert_eq!(
        crate::service_foundation::current_request_context()
            .unwrap()
            .request_id,
        "unrelated-poller"
    );
}

fn exercise_sse(
    runtime: &Arc<AotHandlerRuntime>,
    idle: &ReplValue,
    event: &ReplValue,
    waiting: &ReplValue,
) {
    let sse = SseEndpointPlan::new(2, 128)
        .unwrap()
        .with_callbacks(SseCallbacks {
            open: idle.clone(),
            event_ready: waiting.clone(),
            keep_alive: idle.clone(),
            drain: idle.clone(),
            cancellation: event.clone(),
        })
        .unwrap();
    let mut session = crate::commands::serve::handler::sse_invocation::open(
        Arc::clone(runtime),
        "channels".into(),
        SseSession::open(sse.clone()),
    )
    .unwrap();
    let AotChannelCallbackState::Waiting(wait) = session.event_ready("event".into()).unwrap()
    else {
        panic!("captured event must park");
    };
    assert_eq!(
        session.keep_alive().unwrap_err().code(),
        "serve.sse.callback_busy"
    );
    completed(
        session
            .resume(wait.wake(ReplValue::String(String::new())))
            .unwrap(),
    );
    completed(session.keep_alive().unwrap());
    completed(session.drain().unwrap());
    assert!(!session.is_open());
    let mut session = crate::commands::serve::handler::sse_invocation::open(
        Arc::clone(runtime),
        "channels".into(),
        SseSession::open(sse),
    )
    .unwrap();
    assert!(matches!(
        session.event_ready("event".into()).unwrap(),
        AotChannelCallbackState::Waiting(_)
    ));
    completed(session.cancel("disconnect".into()).unwrap());
    assert!(!session.is_waiting());
}

fn exercise_websocket(
    runtime: &Arc<AotHandlerRuntime>,
    idle: &ReplValue,
    event: &ReplValue,
    waiting: &ReplValue,
) {
    let ws = WebSocketEndpointPlan::new(2, 128)
        .unwrap()
        .with_callbacks(WebSocketCallbacks {
            open: idle.clone(),
            inbound: waiting.clone(),
            writable: idle.clone(),
            close: idle.clone(),
            cancellation: event.clone(),
        })
        .unwrap();
    let mut session = crate::commands::serve::handler::websocket_invocation::open(
        Arc::clone(runtime),
        "channels".into(),
        Session::open(ws.clone()),
    )
    .unwrap();
    let AotChannelCallbackState::Waiting(wait) = session.inbound("event".into()).unwrap() else {
        panic!("captured inbound must park");
    };
    assert_eq!(
        session.writable().unwrap_err().code(),
        "serve.websocket.callback_busy"
    );
    completed(
        session
            .resume(wait.wake(ReplValue::String(String::new())))
            .unwrap(),
    );
    completed(session.writable().unwrap());
    super::super::protocol_test_support::complete(session.close_suspendable()).unwrap();
    assert!(!session.is_open());
    let mut session = crate::commands::serve::handler::websocket_invocation::open(
        Arc::clone(runtime),
        "channels".into(),
        Session::open(ws),
    )
    .unwrap();
    assert!(matches!(
        session.inbound("event".into()).unwrap(),
        AotChannelCallbackState::Waiting(_)
    ));
    completed(session.cancel("disconnect".into()).unwrap());
    assert!(!session.is_open());
}

fn exercise_recovery(
    runtime: &Arc<AotHandlerRuntime>,
    event: ReplValue,
    text: ReplValue,
    matched: ReplValue,
    restored: ReplValue,
    inbound: ReplValue,
    identities: (ReplValue, ReplValue),
) {
    let paired = WebSocketEndpointPlan::new(2, 128)
        .unwrap()
        .with_pairing(WebSocketPairing {
            waiting: String::new(),
            first_matched: String::new(),
            second_matched: String::new(),
            peer_left: String::new(),
            inbound,
            cancellation: event,
            restoration: Some(WebSocketRestoration {
                waiting: text.clone(),
                peer_left: text.clone(),
                identity: identities.0,
                room_identity: identities.1,
                retention_ms: 1000,
                retained_room_capacity: 4,
                matched,
                restored,
            }),
        })
        .unwrap();
    let mut session = crate::commands::serve::handler::websocket_invocation::open(
        Arc::clone(runtime),
        "channels".into(),
        Session::open(paired.clone()),
    )
    .unwrap();
    assert_eq!(
        super::super::protocol_test_support::complete(session.dispatch_pair_waiting_output())
            .unwrap(),
        "captured:"
    );
    assert_eq!(
        super::super::protocol_test_support::complete(
            session.dispatch_pair_room_identity_output(42)
        )
        .unwrap(),
        "captured:42"
    );
    assert_eq!(
        std::future::Future::poll(
            std::pin::pin!(session.dispatch_pair_identity_output("target".into())),
            &mut std::task::Context::from_waker(std::task::Waker::noop())
        )
        .map(|result| result.unwrap()),
        std::task::Poll::Ready(Some(("captured:target".into(), 2)))
    );
    assert_eq!(
        super::super::protocol_test_support::complete(session.dispatch_pair_peer_left_output())
            .unwrap(),
        "captured:"
    );
    assert_eq!(
        super::super::protocol_test_support::complete(session.dispatch_pair_matched_output(
            "room".into(),
            "first".into(),
            "second".into()
        ))
        .unwrap(),
        (
            "captured:roomfirstsecond".into(),
            "captured:roomfirstsecond".into()
        )
    );
    assert_eq!(
        super::super::protocol_test_support::complete(session.dispatch_pair_restored_output(
            "room".into(),
            "state".into(),
            2,
            "first".into(),
            "second".into()
        ))
        .unwrap(),
        "captured:roomstatefirstsecond"
    );
    session.enqueue_inbound("data".into()).unwrap();
    let (_, value) =
        super::super::protocol_test_support::complete(session.dispatch_next_paired_inbound_output(
            Some(("state".into(), 1, "first".into(), "second".into())),
        ))
        .unwrap();
    assert_eq!(
        terlan_http_native::source_descriptor::paired_callback_transition(value.unwrap()).unwrap(),
        (
            "captured:statedata".into(),
            Some("first".into()),
            Some("second".into())
        )
    );
    exercise_package_hub(&paired, &mut session);
    completed(session.cancel("disconnect".into()).unwrap());
}

fn exercise_package_hub(
    plan: &WebSocketEndpointPlan<ReplValue>,
    session: &mut AotWebSocketCallbackSession,
) {
    use terlan_http_native::websocket::hub::WebSocketHub;

    let hub = Arc::new(WebSocketHub::default());
    let pairing = plan.pairing().unwrap();
    let first = hub
        .join("/ws".into(), "first".into(), 4, pairing, None)
        .unwrap();
    first.outbound.try_recv().unwrap();
    let mut second = hub
        .join("/ws".into(), "second".into(), 4, pairing, None)
        .unwrap();
    super::super::protocol_test_support::complete(second.dispatch_admission(session)).unwrap();
    assert_eq!(
        first.outbound.try_recv().unwrap(),
        "captured:captured:1firstsecond"
    );
    assert_eq!(
        second.outbound.try_recv().unwrap(),
        "captured:captured:1firstsecond"
    );
    session.enqueue_inbound("data".into()).unwrap();
    super::super::protocol_test_support::complete(first.transition(|context| async {
        let (dispatched, output) = session.dispatch_next_paired_inbound_output(context).await?;
        assert!(dispatched);
        Ok(
            terlan_http_native::source_descriptor::paired_callback_transition(output.unwrap())
                .unwrap(),
        )
    }))
    .unwrap();
    assert_eq!(first.outbound.try_recv().unwrap(), "first");
    assert_eq!(second.outbound.try_recv().unwrap(), "second");
    drop(second);
    first.outbound.try_recv().unwrap();
    let mut restored = hub
        .join(
            "/ws".into(),
            "reconnect".into(),
            4,
            pairing,
            Some(("captured:1".into(), 2)),
        )
        .unwrap();
    super::super::protocol_test_support::complete(restored.dispatch_admission(session)).unwrap();
    assert_eq!(
        restored.outbound.try_recv().unwrap(),
        "captured:captured:1captured:datafirstsecond"
    );
}

fn completed(state: AotChannelCallbackState) {
    let AotChannelCallbackState::Complete(value) = state else {
        panic!("callback must complete");
    };
    assert_eq!(value, ReplValue::Unit);
}

fn reject_invalid_callbacks(
    runtime: Arc<AotHandlerRuntime>,
    text: &ReplValue,
    waiting: &ReplValue,
) {
    let ReplValue::Closure(original) = text else {
        panic!("source closure");
    };
    let stale = ReplValue::Closure(Arc::new(NativeClosureValue {
        descriptor: Arc::new(
            ManagedClosureDescriptor::new(
                ManagedClosureImageGeneration::new([99; 32]).unwrap(),
                original.descriptor.callable_id(),
                original.descriptor.parameters().to_vec(),
                original.descriptor.results().to_vec(),
                original.descriptor.captures().to_vec(),
            )
            .unwrap(),
        ),
        captures: original.captures.clone(),
    }));
    let mut invocation =
        AotChannelInvocation::new("channel", Arc::clone(&runtime), "channels".into());
    for value in [stale, ReplValue::Unit, waiting.clone()] {
        let error = invocation.invoke(0, Some(&value), vec![]).unwrap_err();
        assert!(!error.contains("captured:"), "{error}");
        assert!(!invocation.is_waiting());
    }
    let state = invocation
        .invoke(1, Some(waiting), vec![ReplValue::String("event".into())])
        .unwrap();
    assert!(matches!(state, AotChannelCallbackState::Waiting(_)));
    invocation
        .cancel_pending("package terminated callback".into())
        .unwrap();
    assert!(!invocation.is_waiting());
    let AotChannelCallbackState::Complete(value) =
        invocation.invoke(2, Some(text), vec![]).unwrap()
    else {
        panic!("recovered channel");
    };
    assert_eq!(value, ReplValue::String("captured:".into()));
    let mut foreign = AotChannelInvocation::new("channel", runtime, "foreign".into());
    assert!(foreign
        .invoke(0, Some(text), vec![])
        .unwrap_err()
        .contains("different module"));
}
