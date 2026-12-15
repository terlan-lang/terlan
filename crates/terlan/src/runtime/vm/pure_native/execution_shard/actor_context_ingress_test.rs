use super::*;
use crate::runtime::vm::package_native_helper::{execute_call, VmPackageNativeHelpers};
use crate::service_foundation::{tests::context_fixture, RequestContextScope};
use crate::support::test_fs::TestDirectory;
use crate::{CliCommand, CliState};

const SOURCE: &str = r#"module actor_context.
import std.service.Context.
import std.core.Option.{Some, None}.
import std.data.Json.
import std.vm.{Process, Message}.
import std.vm.Process.{Process}.
pub cancellation_status(): Bool -> Context.cancelled().
pub identity(): String -> case Context.current() {
    Some(context) -> context.request_id;
    None -> "none"
}.
pub read(): String ->
    case Context.current() {
        Some(context) -> Json.encode({request: context.request_id, cancelled: Context.cancelled(),
            actor: case context.actor_id { Some(id) -> id; None -> "missing" },
            deadline: case context.deadline { Some(deadline) -> deadline.monotonic_ns; None -> -1 },
            trace: case context.trace { Some(trace) -> trace.trace_id; None -> "missing" }}).to_string();
        None -> "none"
    }.
pub suspended(): String ->
    let before = read();
    Process.yield_now();
    let resumed = read();
    if { before == resumed -> resumed; _ -> "changed" }.
pub spawn_51(): Unit ->
    let message = Process.receive[Process[String]]();
    let parent = Message.unwrap[Process[String]](message);
    Process.yield_now();
    Process.send[String](parent, Message.wrap[String](read()));
    Unit.
pub spawned(): String ->
    let before = read();
    let child = Process.spawn[Process[String]](Process.entry[Process[String]](51));
    let parent = Process.current[String]();
    Process.send[Process[String]](child, Message.wrap[Process[String]](parent));
    let response = Process.receive[String]();
    Json.encode({parent: before, child: Message.unwrap[String](response)}).to_string().
pub spawn_52(): Unit ->
    let child = Process.spawn[String](Process.entry[String](53));
    let message = Process.receive[String]();
    Unit.
pub spawn_53(): Unit ->
    let message = Process.receive[String]();
    Unit.
pub nested_wait(): String ->
    let child = Process.spawn[String](Process.entry[String](52));
    Process.receive_string().
pub spawned_detached(): String ->
    let child = Process.entry[Process[String]](51).spawn_detached();
    Process.send[Process[String]](child, Message.wrap[Process[String]](Process.current[String]()));
    let response = Process.receive[String]();
    Message.unwrap[String](response).
pub detached_wait(): String ->
    let nested = Process.spawn[String](Process.entry[String](52));
    let detached = Process.spawn_detached[String](Process.entry[String](52));
    Process.receive_string().
"#;

fn fixture() -> (TestDirectory, PureNativeExecutionShard) {
    let directory = TestDirectory::new("actor-context", "source");
    let source = directory.join("actor_context.terl");
    std::fs::write(&source, SOURCE).unwrap();
    let output = directory.join("build");
    assert_eq!(
        crate::commands::build::run(
            CliCommand {
                verb: Some("build".into()),
                args: vec![source.display().to_string()]
            },
            CliState {
                out_dir: output.clone(),
                ..CliState::default()
            },
        ),
        std::process::ExitCode::SUCCESS
    );
    let shard = PureNativeExecutionShard::load_image(&output.join("vm/actor_context.tvm")).unwrap();
    (directory, shard)
}

fn text(value: ReplValue) -> String {
    let ReplValue::String(value) = value else {
        panic!("expected string: {value:?}")
    };
    value
}

#[test]
fn actor_context_source_reads_owner_snapshot_across_suspension_and_child_spawn() {
    let (_directory, mut shard) = fixture();
    let mut helpers = VmPackageNativeHelpers::default();
    assert_eq!(
        text(execute_call(&mut shard, &mut helpers, "read", &[]).unwrap()),
        "none"
    );
    for id in ["first", "second"] {
        let _scope = RequestContextScope::enter(context_fixture(id));
        let value: serde_json::Value = serde_json::from_str(&text(
            execute_call(&mut shard, &mut helpers, "suspended", &[]).unwrap(),
        ))
        .unwrap();
        assert_eq!(value["request"], id);
        assert_eq!(value["deadline"], 12345);
        assert_eq!(value["trace"], "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_ne!(value["actor"], "missing");
        let pair: serde_json::Value = serde_json::from_str(&text(
            execute_call(&mut shard, &mut helpers, "spawned", &[]).unwrap(),
        ))
        .unwrap();
        let parent: serde_json::Value =
            serde_json::from_str(pair["parent"].as_str().unwrap()).unwrap();
        let child: serde_json::Value =
            serde_json::from_str(pair["child"].as_str().unwrap()).unwrap();
        assert_eq!(parent["request"], id);
        assert_eq!(child["request"], id);
        assert_eq!(child["deadline"], parent["deadline"]);
        assert_eq!(child["trace"], parent["trace"]);
        assert_ne!(child["actor"], parent["actor"]);
    }
    assert_eq!(
        text(execute_call(&mut shard, &mut helpers, "read", &[]).unwrap()),
        "none"
    );
}

#[test]
fn actor_context_resume_uses_parked_owner_instead_of_polling_thread_scope() {
    let (_directory, mut shard) = fixture();
    for id in [Some("owner"), None] {
        let (owner, execution) = {
            let _scope = RequestContextScope::enter_optional(id.map(context_fixture));
            shard.begin_call("identity", &[]).unwrap()
        };
        let PureNativeExecution::Suspended(suspension) = execution else {
            panic!("actor lookup must enter the owner boundary");
        };
        let wait = shard.begin_capability_call(owner, &suspension).unwrap();
        assert!(shard.has_native_service(&wait));
        let execution = {
            let _foreign = RequestContextScope::enter(context_fixture("unrelated-poller"));
            shard
                .resume_native_service_call(owner, *suspension, wait)
                .unwrap()
        };
        let PureNativeExecution::Complete(value) = execution else {
            panic!("identity lookup should complete");
        };
        assert_eq!(text(value), id.unwrap_or("none"));
        shard.finish_completed_call(owner).unwrap();
    }
}

#[test]
fn detached_source_work_clears_context_survives_request_cancellation_and_remains_generation_owned()
{
    use crate::runtime::native_image::control::TvmTransitionOperation;
    let (_directory, mut shard) = fixture();
    let mut helpers = VmPackageNativeHelpers::default();
    let detached: serde_json::Value = {
        let _scope = RequestContextScope::enter(context_fixture("origin"));
        serde_json::from_str(&text(
            execute_call(&mut shard, &mut helpers, "spawned_detached", &[]).unwrap(),
        ))
        .unwrap()
    };
    assert_eq!(detached["request"], "");
    assert_eq!(detached["deadline"], -1);
    assert_eq!(detached["trace"], "missing");
    assert_eq!(detached["cancelled"], false);
    assert_ne!(detached["actor"], "missing");
    let (owner, mut execution) = {
        let _scope = RequestContextScope::enter(context_fixture("request-ending"));
        shard.begin_call("detached_wait", &[]).unwrap()
    };
    for _ in 0..10 {
        let PureNativeExecution::Suspended(suspension) = execution else {
            panic!("expected wait")
        };
        if suspension.operation() == TvmTransitionOperation::Receive {
            break;
        }
        execution = shard.resume_call(owner, *suspension).unwrap();
    }
    assert_eq!(shard.actors.processes().live_process_ids().len(), 5);
    shard.cancel_call(owner, "request ended").unwrap();
    shard.cleanup_cancelled_work().unwrap();
    let survivors = shard.actors.processes().live_process_ids();
    assert_eq!(survivors.len(), 2);
    for &pid in &survivors {
        let process = shard.actors.processes().snapshot(pid).unwrap();
        assert!(process.request_context.unwrap().request_id.is_empty());
        assert!(!process.cancellation_requested);
    }
    assert!(
        shard.shutdown().is_err(),
        "detached work must still pin its VM generation"
    );
    for pid in survivors {
        shard.cancel_call(pid, "generation closing").unwrap();
    }
    assert!(shard.actors.processes().live_process_ids().is_empty());
    assert_eq!(shard.execution.pending_continuation_count(), 0);
    assert_eq!(shard.execution.managed_ref().actor_count(), 0);
    shard.shutdown().unwrap();
}

#[test]
fn cancelled_request_source_releases_parked_children_and_native_continuations() {
    use crate::runtime::native_image::control::TvmTransitionOperation;
    let (_directory, mut shard) = fixture();
    let (owner, mut execution) = {
        let _scope = RequestContextScope::enter(context_fixture("nested-cancellation"));
        shard.begin_call("nested_wait", &[]).unwrap()
    };
    for _ in 0..10 {
        let PureNativeExecution::Suspended(suspension) = execution else {
            panic!("request must wait for input");
        };
        if suspension.operation() == TvmTransitionOperation::Receive {
            break;
        }
        execution = shard.resume_call(owner, *suspension).unwrap();
    }
    assert_eq!(shard.actors.processes().live_process_ids().len(), 3);
    assert_eq!(shard.actors.pending_native_continuation_count(), 3);
    shard.cancel_call(owner, "request timeout").unwrap();
    assert!(shard.actors.processes().live_process_ids().is_empty());
    assert_eq!(shard.actors.pending_native_continuation_count(), 0);
    assert_eq!(shard.execution.pending_continuation_count(), 0);
    assert_eq!(shard.execution.managed_ref().actor_count(), 0);
    let mut helpers = VmPackageNativeHelpers::default();
    assert_eq!(
        text(execute_call(&mut shard, &mut helpers, "read", &[]).unwrap()),
        "none"
    );
}

#[test]
fn cancellation_query_observes_live_owner_lifetime_and_allows_terminal_cleanup() {
    use crate::service_foundation::RequestWorkScope;
    let (_directory, mut shard) = fixture();
    let mut helpers = VmPackageNativeHelpers::default();
    assert_eq!(
        execute_call(&mut shard, &mut helpers, "cancellation_status", &[]).unwrap(),
        ReplValue::Bool(false)
    );
    for ended in [false, true] {
        let work = RequestWorkScope::default();
        let cleanup = work.cleanup_scope();
        let (owner, execution) = {
            let _scope = RequestContextScope::enter_with_work(
                Some(context_fixture("owner")),
                Some(cleanup.clone()),
            );
            shard.begin_call("cancellation_status", &[]).unwrap()
        };
        let PureNativeExecution::Suspended(suspension) = execution else {
            panic!("expected native lookup")
        };
        let wait = shard.begin_capability_call(owner, &suspension).unwrap();
        if ended {
            work.cancel();
        }
        let foreign = RequestWorkScope::default();
        foreign.cancel();
        let execution = {
            let _scope = RequestContextScope::enter_with_work(
                Some(context_fixture("poller")),
                Some(foreign),
            );
            shard
                .resume_native_service_call(owner, *suspension, wait)
                .unwrap()
        };
        let PureNativeExecution::Complete(value) = execution else {
            panic!("expected completed lookup")
        };
        assert_eq!(value, ReplValue::Bool(ended));
        shard.finish_completed_call(owner).unwrap();
        assert!(!cleanup.cancelled());
        let _scope =
            RequestContextScope::enter_with_work(Some(context_fixture("owner")), Some(cleanup));
        let pair: serde_json::Value = serde_json::from_str(&text(
            execute_call(&mut shard, &mut helpers, "spawned", &[]).unwrap(),
        ))
        .unwrap();
        for member in ["parent", "child"] {
            let value: serde_json::Value =
                serde_json::from_str(pair[member].as_str().unwrap()).unwrap();
            assert_eq!(value["cancelled"], ended);
            assert_eq!(value["request"], "owner");
        }
        let value: serde_json::Value = serde_json::from_str(&text(
            execute_call(&mut shard, &mut helpers, "suspended", &[]).unwrap(),
        ))
        .unwrap();
        assert_eq!(value["cancelled"], ended);
    }
}
