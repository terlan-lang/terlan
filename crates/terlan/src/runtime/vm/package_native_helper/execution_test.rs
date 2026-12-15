//! Root helper ownership is independent of which exit path returns control.

use super::*;
use crate::runtime::native_image::TvmBoundaryType;

#[test]
fn resident_capabilities_rotate_and_cancel_without_aborting_the_caller() {
    super::super::source_test_support::with_source_image(
        "resident_rotation",
        r#"
module resident_rotation.
import std.time.Clock.
import std.vm.{Message, Process}.
import std.vm.Process.Process.

poll(left: Int, owner: Process[Int]): Unit ->
    if {
        left == 0 -> Process.send[Int](owner, Message.wrap[Int](1));
        _ -> let _now = Clock.monotonic_time_ns(); poll(left - 1, owner)
    }.

pub spawn_71(): Unit ->
    poll(100, Message.unwrap[Process[Int]](Process.receive[Process[Int]]())).

pub spawn_72(): Unit ->
    let owner = Message.unwrap[Process[Int]](Process.receive[Process[Int]]());
    let _now = Clock.monotonic_time_ns();
    Process.send[Int](owner, Message.wrap[Int](2)).

pub race(): Bool ->
    let caller = Process.current[Int]();
    let slow = Process.entry[Process[Int]](71).spawn();
    let fast = Process.entry[Process[Int]](72).spawn();
    _ <- Process.send[Process[Int]](slow, Message.wrap[Process[Int]](caller));
    _ <- Process.send[Process[Int]](fast, Message.wrap[Process[Int]](caller));
    let winner = Message.unwrap[Int](Process.receive[Int]());
    _ <- Process.cancel[Process[Int]](slow);
    _ <- Process.cancel[Process[Int]](fast);
    let _now = Clock.monotonic_time_ns();
    winner == 2.
"#,
        |shard, helpers| {
            assert_eq!(
                execute_call(shard, helpers, "race", &[]).unwrap(),
                ReplValue::Bool(true)
            );
            assert!(shard.debugger_process_snapshots().is_empty());
        },
    );
}

#[test]
fn script_executor_runs_retained_router_closures_with_captures_and_capabilities() {
    use crate::runtime::vm::native_value::from_native;
    use crate::service_foundation::{
        tests::context_fixture, RequestContextScope, RequestWorkScope,
    };
    use std::{
        borrow::Cow,
        cell::RefCell,
        future::Future,
        task::{Context, Poll, Waker},
    };
    use terlan_http_native::{admitted_response::AdmittedResponse, router_execution::AsyncHost};

    struct Host<'a> {
        runtime: RefCell<(
            &'a mut PureNativeExecutionShard,
            &'a mut VmPackageNativeHelpers,
        )>,
        request: ReplValue,
        callbacks: RefCell<Vec<RequestWorkScope>>,
    }
    impl Drop for Host<'_> {
        fn drop(&mut self) {
            let callbacks = self.callbacks.get_mut();
            for scope in callbacks.iter() {
                scope.cancel();
            }
            let (shard, helpers) = self.runtime.get_mut();
            for scope in callbacks.iter() {
                shard
                    .cancel_work_scope_with_cleanup(scope, |owner| {
                        helpers.close_owner(owner.as_u64())
                    })
                    .unwrap();
            }
        }
    }
    impl AsyncHost for Host<'_> {
        type Value = ReplValue;
        type Response = AdmittedResponse;

        async fn invoke(
            &self,
            callable: ReplValue,
            args: Vec<ReplValue>,
        ) -> Result<ReplValue, String> {
            let scope = RequestWorkScope::default();
            self.callbacks.borrow_mut().push(scope.clone());
            let _context = RequestContextScope::enter_with_work(
                Some(context_fixture("client-request")),
                Some(scope),
            );
            let mut runtime = self.runtime.borrow_mut();
            let (shard, helpers) = &mut *runtime;
            execute_target_call(
                shard,
                helpers,
                &NativeCallTarget::Closure(Cow::Owned(callable)),
                &args,
            )
            .map_err(|error| error.to_string())
        }
        fn arity(&self, callable: &ReplValue) -> Option<usize> {
            match callable {
                ReplValue::Closure(value) => Some(value.descriptor.parameters().len()),
                _ => None,
            }
        }
        fn request(&self, params: &[(String, String)]) -> ReplValue {
            assert!(params.is_empty(), "fixture has no route captures");
            self.request.clone()
        }
        fn scalar(value: terlan_runtime_abi::NativeValue) -> ReplValue {
            from_native(value)
        }
        fn admit(&self, value: ReplValue) -> Result<AdmittedResponse, String> {
            AdmittedResponse::from_source(value, |_, _| panic!("no file authority"))
                .map_err(|error| error.message().to_owned())
        }
    }

    super::super::source_test_support::with_source_image(
        "router_callbacks",
        r#"
module router_callbacks.
import std.core.String.
import std.core.Option.{Some, None}.
import std.http.{Request, Response, Router}.
import std.http.Router.{Continue, Respond}.
import std.vm.Process.
pub spawn_61(): Unit -> let message = Process.receive[String](); Unit.
pub child(): Unit -> let waiting = Process.spawn[String](Process.entry[String](61)); Unit.
pub independent(): Unit -> let waiting = Process.entry[String](61).spawn_detached(); Unit.
pub request(): Request -> Request(path = "/hello", query_string = "name=Ada%20Lovelace").
pub router(prefix: String): Router ->
    Router()
        .use((request: Request) ->
            let started = child();
            if { prefix == "denied" -> Respond(Response.text(prefix, 403)); _ -> Continue })
        .map_response((request: Request, response: Response) ->
            let started = child(); response.with_header("x-captured", prefix))
        .get("/hello", (request: Request) ->
            let started = child();
            let waited = Process.sleep(Process.timer(1));
            case request.query("name") {
                Some(name) -> Response.text(prefix + name);
                None -> Response.text("missing", 400)
            }).
"#,
        |shard, helpers| {
            let unrelated = RequestWorkScope::default();
            {
                let _scope = RequestContextScope::enter_with_work(
                    Some(context_fixture("outside")),
                    Some(unrelated.clone()),
                );
                execute_call(shard, helpers, "child", &[]).unwrap();
                execute_call(shard, helpers, "independent", &[]).unwrap();
            }
            let outside = shard.debugger_process_snapshots();
            assert_eq!(outside.len(), 2);
            let protected: Vec<_> = outside
                .iter()
                .map(|process| {
                    let owner = process.pid.as_u64();
                    (owner, allocate(helpers, owner))
                })
                .collect();
            let request = execute_call(shard, helpers, "request", &[]).unwrap();
            let mut routers = Vec::new();
            for prefix in ["Hello ", "Welcome ", "denied"] {
                // The constructing actor finishes before any callback is invoked.
                let value = execute_call(
                    shard,
                    helpers,
                    "router",
                    &[ReplValue::String(prefix.into())],
                )
                .unwrap();
                let router =
                    terlan_http_native::source_descriptor::router(&value, |callback, arity| {
                        let ReplValue::Closure(closure) = callback else {
                            panic!("expected a managed closure")
                        };
                        assert_eq!(closure.descriptor.parameters().len(), arity);
                        Ok(callback.clone())
                    })
                    .unwrap()
                    .into_routing_table()
                    .unwrap();
                routers.push((prefix, router));
            }
            for _ in 0..2 {
                for (prefix, router) in &routers {
                    let host = Host {
                        runtime: RefCell::new((&mut *shard, &mut *helpers)),
                        request: request.clone(),
                        callbacks: RefCell::new(Vec::new()),
                    };
                    // The synchronous script driver services waits inside each callback.
                    let mut future = Box::pin(
                        terlan_http_native::router_execution::execute_request_suspendable(
                            router,
                            terlan_http_native::routing::RouteMethod::Get,
                            "/hello",
                            &host,
                        ),
                    );
                    let Poll::Ready(response) = future
                        .as_mut()
                        .poll(&mut Context::from_waker(Waker::noop()))
                    else {
                        panic!("script callback driver completes synchronously");
                    };
                    let response = response.unwrap().unwrap();
                    let denied = *prefix == "denied";
                    assert_eq!(response.status, if denied { 403 } else { 200 });
                    let expected = if denied {
                        prefix.to_string()
                    } else {
                        format!("{prefix}Ada Lovelace")
                    };
                    assert_eq!(response.body.as_bytes().unwrap(), expected.as_bytes());
                    assert!(response
                        .headers
                        .contains(&("x-captured".into(), prefix.to_string())));
                    drop(future);
                    // Completed callbacks leave their children alive until the
                    // enclosing request ends, including middleware short-circuits.
                    let allocated: Vec<_> = {
                        let mut runtime = host.runtime.borrow_mut();
                        let (shard, helpers) = &mut *runtime;
                        let children: Vec<_> = shard
                            .debugger_process_snapshots()
                            .into_iter()
                            .filter(|process| {
                                process
                                    .request_context
                                    .as_ref()
                                    .is_some_and(|context| context.request_id == "client-request")
                            })
                            .collect();
                        assert_eq!(children.len(), if denied { 2 } else { 3 });
                        children
                            .into_iter()
                            .map(|process| {
                                let owner = process.pid.as_u64();
                                (owner, allocate(helpers, owner))
                            })
                            .collect()
                    };
                    drop(host);
                    for (owner, (store, checkpoint)) in allocated {
                        assert_revoked_for_owner(helpers, owner, store, checkpoint);
                    }
                    let remaining = shard.debugger_process_snapshots();
                    assert_eq!(remaining.len(), 2);
                    assert!(remaining
                        .iter()
                        .all(|process| outside.iter().any(|original| original.pid == process.pid)));
                    assert!(!unrelated.cancelled());
                }
            }
            for (owner, (store, checkpoint)) in protected {
                assert!(helpers
                    .call(
                        owner,
                        &self::request("std.vm.distributed_state.export_snapshot", vec![store]),
                        &[]
                    )
                    .is_ok());
                assert!(helpers
                    .call(
                        owner,
                        &self::request("std.vm.distributed_storage.restore", vec![checkpoint]),
                        &[]
                    )
                    .is_ok());
                helpers.close_owner(owner);
            }
            shard.cancel_work_scope(&unrelated).unwrap();
            assert_eq!(
                shard.debugger_process_snapshots().len(),
                1,
                "detached work survives unrelated scope cleanup"
            );
        },
    );
}

fn request(operation: &str, args: Vec<ReplValue>) -> PureNativeCapabilityRequest {
    PureNativeCapabilityRequest {
        capability: "package-native".into(),
        operation: operation.into(),
        arguments: Vec::new(),
        package_arguments: Some(args),
        result_type: TvmBoundaryType::Unit,
    }
}

fn allocate(helpers: &mut VmPackageNativeHelpers, owner: u64) -> (ReplValue, ReplValue) {
    let store = helpers
        .call(
            owner,
            &request("std.vm.distributed_state.store", vec![]),
            &[],
        )
        .unwrap();
    let state = helpers
        .call(
            owner,
            &request(
                "std.vm.distributed_state.export_snapshot",
                vec![store.clone()],
            ),
            &[],
        )
        .unwrap();
    let checkpoint = helpers
        .call(
            owner,
            &request(
                "std.vm.distributed_storage.checkpoint",
                vec![
                    ReplValue::String("checkpoint".into()),
                    ReplValue::Int(1),
                    state,
                ],
            ),
            &[],
        )
        .unwrap();
    (store, checkpoint)
}

fn assert_revoked(helpers: &mut VmPackageNativeHelpers, store: ReplValue, checkpoint: ReplValue) {
    assert_revoked_for_owner(helpers, 17, store, checkpoint);
}

fn assert_revoked_for_owner(
    helpers: &mut VmPackageNativeHelpers,
    owner: u64,
    store: ReplValue,
    checkpoint: ReplValue,
) {
    assert!(helpers
        .call(
            owner,
            &request("std.vm.distributed_state.export_snapshot", vec![store]),
            &[]
        )
        .is_err());
    assert!(helpers
        .call(
            owner,
            &request("std.vm.distributed_storage.restore", vec![checkpoint]),
            &[]
        )
        .is_err());
}

#[test]
fn root_cleanup_revokes_only_its_owner_on_success_and_error() {
    for fails in [false, true] {
        let mut helpers = VmPackageNativeHelpers::default();
        let (other_store, other_checkpoint) = allocate(&mut helpers, 18);
        let mut allocated = None;
        let result: VmRuntimeResult<()> = (|| {
            let resources = OwnerResources {
                helpers: &mut helpers,
                owner: VmProcessId::from_native_owner(17).unwrap(),
            };
            allocated = Some(allocate(resources.helpers, 17));
            if fails {
                return Err("test root failure after allocating checkpoints".into());
            }
            Ok(())
        })();
        assert_eq!(result.is_err(), fails);
        let (store, checkpoint) = allocated.unwrap();
        assert_revoked(&mut helpers, store, checkpoint);
        assert!(helpers
            .call(
                18,
                &request(
                    "std.vm.distributed_state.export_snapshot",
                    vec![other_store]
                ),
                &[]
            )
            .is_ok());
        assert!(helpers
            .call(
                18,
                &request("std.vm.distributed_storage.restore", vec![other_checkpoint]),
                &[]
            )
            .is_ok());
    }
}

#[test]
fn root_cleanup_revokes_resources_during_unwinding() {
    let mut helpers = VmPackageNativeHelpers::default();
    let (store, checkpoint) = allocate(&mut helpers, 17);
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _resources = OwnerResources {
            helpers: &mut helpers,
            owner: VmProcessId::from_native_owner(17).unwrap(),
        };
        panic!("test root unwind");
    }));
    assert!(unwind.is_err());
    assert_revoked(&mut helpers, store, checkpoint);
}
