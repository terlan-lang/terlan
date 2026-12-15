//! HTTP completion owns children left by every callback in its pipeline.
use super::protocol_test_support::{complete, with_owner};
use super::*;
use crate::commands::serve::handler_cache::handler_cache_test_support::compile_native_handler_fixture;
use crate::service_foundation::tests::context_fixture;
use std::future::Future;
use std::task::{Context, Waker};

const SOURCE: &str = r#"module app.RequestLifetime.
import std.http.{Request, Response, Router}.
import std.http.Router.{Continue, Respond, MiddlewareResult}.
import std.http.Error.HttpError.
import std.vm.Process.
pub spawn_58(): Unit -> let message = Process.receive[String](); Unit.
child(): Unit -> let child = Process.spawn[String](Process.entry[String](58)); Unit.
pub gate(request: Request): MiddlewareResult ->
    let started = child();
    if { request.path() == "/stop" -> Respond(Response.text("stopped", 403)); _ -> Continue }.
pub decorate(_request: Request, response: Response): Response -> let started = child(); response.
pub done(_request: Request): Response -> let started = child(); Response.text("done", 200).
pub method(request: Request): Response -> Response.text(request.method(), 200).
pub slow(_request: Request): Response ->
    let started = child(); Process.sleep(Process.timer(60000)); Response.text("late", 200).
pub detached(_request: Request): Response ->
    let independent = Process.entry[String](58).spawn_detached(); Response.text("detached", 202).
pub detached_slow(_request: Request): Response ->
    let independent = Process.entry[String](58).spawn_detached();
    Process.sleep(Process.timer(60000)); Response.text("late", 200).
pub failed(_request: Request): Response ->
    let started = child();
    Process.exit_reason(19).fail();
    Response.text("unreachable", 200).
pub recover(_error: HttpError): Response -> let started = child(); Response.text("recovered", 503).
pub router(): Router -> Router().use(gate).map_response(decorate).error(recover)
    .get("/done", done).get("/slow", slow).get("/failed", failed).get("/stop", done)
    .get("/detached", detached).get("/detached_slow", detached_slow).get("/method", method).
"#;

fn matched_handler(function: &str) -> MatchedWebPackageHandler {
    MatchedWebPackageHandler {
        handler: WebPackageHandler {
            method: "GET".into(),
            route: format!("/{function}"),
            module: "app.RequestLifetime".into(),
            function: function.into(),
            arity: 1,
            source: None,
        },
        params: vec![],
    }
}

#[test]
fn in_process_router_dispatch_runs_source_pipeline_and_releases_request_children() {
    let fixture = compile_native_handler_fixture(
        "http_in_process_dispatch",
        "src/app/RequestLifetime.terl",
        "app_RequestLifetime",
        SOURCE,
    );
    let module = "app.RequestLifetime";
    let vm =
        AotHandlerRuntime::load_with_shard_count(module.into(), &fixture.image, None, 1).unwrap();
    with_owner(|| {
        let router = vm
            .execute_http_router(module, "router", &mut |_| {})
            .unwrap();
        for (method, path, status, body) in [
            ("GET", "/done", 200, "done"),
            ("GET", "/stop", 403, "stopped"),
            ("GET", "/failed", 503, "recovered"),
            ("HEAD", "/method", 200, "HEAD"),
        ] {
            let request = native_http::Request::from_parts(method, path, "")
                .with_context(context_fixture(path));
            let host = RouterResponseRuntime::new(&vm, module, &request, &fixture.root);
            let response = complete(native_http::router_execution::execute_request_suspendable(
                &router,
                RouteMethod::from_name(method).unwrap(),
                path,
                &host,
            ))
            .unwrap()
            .unwrap();
            assert_eq!(response.status, status);
            assert_eq!(response.body.as_bytes().unwrap(), body.as_bytes());
            drop(host);
            assert_eq!(vm.request_process_count(path), 0);
        }

        let request = native_http::Request::from_parts("GET", "/slow", "")
            .with_context(context_fixture("cancel-direct"));
        let host = RouterResponseRuntime::new(&vm, module, &request, &fixture.root);
        let mut future = Box::pin(native_http::router_execution::execute_request_suspendable(
            &router,
            RouteMethod::Get,
            "/slow",
            &host,
        ));
        for _ in 0..64 {
            assert!(future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            if vm.request_process_count("cancel-direct") >= 3 {
                break;
            }
        }
        // The middleware child, handler, and handler child are all request-owned.
        assert!(vm.request_process_count("cancel-direct") >= 3);
        drop(future);
        drop(host);
        assert_eq!(vm.request_process_count("cancel-direct"), 0);
    });
    drop(vm);
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[test]
fn detached_http_work_survives_response_completion_and_abandonment() {
    let fixture = compile_native_handler_fixture(
        "http_detached_lifetime",
        "src/app/RequestLifetime.terl",
        "app_RequestLifetime",
        SOURCE,
    );
    let vm = AotHandlerRuntime::load_with_shard_count(
        "app.RequestLifetime".into(),
        &fixture.image,
        None,
        1,
    )
    .unwrap();
    with_owner(|| {
        let request = native_http::Request::from_parts("GET", "/detached", "")
            .with_context(context_fixture("completed-request"));
        let response = complete(execute_suspendable_router(
            &vm,
            &matched_handler("detached"),
            request,
            &fixture.root,
        ))
        .unwrap();
        assert_eq!(response.status, 202);
        assert_eq!(vm.request_process_count("completed-request"), 0);
        assert_eq!(vm.request_process_count(""), 1);
        let matched = matched_handler("detached_slow");
        let request = native_http::Request::from_parts("GET", "/detached_slow", "")
            .with_context(context_fixture("abandoned-request"));
        let mut future = Box::pin(execute_suspendable_router(
            &vm,
            &matched,
            request,
            &fixture.root,
        ));
        // Generated yields can return Pending before the handler spawns its child.
        for _ in 0..64 {
            assert!(future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            if vm.request_process_count("") == 2 {
                break;
            }
        }
        assert_eq!(vm.request_process_count("abandoned-request"), 2);
        drop(future);
        assert_eq!(vm.request_process_count("abandoned-request"), 0);
        assert_eq!(vm.request_process_count(""), 2);
        drop(vm);
    });
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[test]
fn completed_http_request_releases_handler_and_middleware_children() {
    let fixture = compile_native_handler_fixture(
        "http_request_lifetime",
        "src/app/RequestLifetime.terl",
        "app_RequestLifetime",
        SOURCE,
    );
    let vm = AotHandlerRuntime::load_with_shard_count(
        "app.RequestLifetime".into(),
        &fixture.image,
        None,
        1,
    )
    .unwrap();
    with_owner(|| {
        let mut retained = vec![];
        for routed in [false, true] {
            let request_id = if routed {
                "routed-completion"
            } else {
                "direct-completion"
            };
            let request = native_http::Request::from_parts("GET", "/done", "")
                .with_context(context_fixture(request_id));
            let matched = matched_handler("done");
            let response = if routed {
                complete(execute_suspendable_router(
                    &vm,
                    &matched,
                    request,
                    &fixture.root,
                ))
            } else {
                complete(execute_suspendable_vm_handler_with_package_root_projected(
                    &vm,
                    &matched,
                    request,
                    native_http::RequestFieldProjection::Complete,
                    &fixture.root,
                ))
            }
            .unwrap();
            assert_eq!(response.status, 200);
            assert_eq!(response.body.as_bytes().unwrap(), b"done");
            retained.push((request_id, vm.request_process_count(request_id)));
        }
        assert_eq!(
            retained,
            [("direct-completion", 0), ("routed-completion", 0)]
        );
        for routed in [false, true, false, true] {
            let request = native_http::Request::from_parts("GET", "/done", "")
                .with_context(context_fixture("synchronous"));
            let matched = matched_handler("done");
            let response = if routed {
                execute_vm_router_handler_with_package_root(
                    &vm,
                    &matched,
                    &request,
                    &fixture.root,
                    &mut |_| {},
                )
                .unwrap()
                .unwrap()
            } else {
                execute_vm_handler_with_package_root_projected(
                    &vm,
                    &matched,
                    request,
                    native_http::RequestFieldProjection::Complete,
                    &fixture.root,
                    &mut |_| {},
                )
                .unwrap()
            };
            assert_eq!(response.status, 200);
            assert_eq!(vm.request_process_count("synchronous"), 0);
        }
        let matched = matched_handler("failed");
        let request = native_http::Request::from_parts("GET", "/failed", "")
            .with_context(context_fixture("recovery"));
        let response = complete(execute_suspendable_router(
            &vm,
            &matched,
            request,
            &fixture.root,
        ))
        .unwrap();
        assert_eq!(response.status, 503);
        assert_eq!(response.body.as_bytes().unwrap(), b"recovered");
        assert_eq!(vm.request_process_count("recovery"), 0);
        let request = native_http::Request::from_parts("GET", "/stop", "")
            .with_context(context_fixture("short-circuit"));
        let response = complete(execute_suspendable_router(
            &vm,
            &matched_handler("stop"),
            request,
            &fixture.root,
        ))
        .unwrap();
        assert_eq!(response.status, 403);
        assert_eq!(response.body.as_bytes().unwrap(), b"stopped");
        assert_eq!(vm.request_process_count("short-circuit"), 0);

        for routed in [false, true] {
            let matched_slow = matched_handler("slow");
            let request = native_http::Request::from_parts("GET", "/slow", "")
                .with_context(context_fixture("same-metadata"));
            let mut pending = Box::pin(async {
                if routed {
                    execute_suspendable_router(&vm, &matched_slow, request, &fixture.root).await
                } else {
                    execute_suspendable_vm_handler_with_package_root_projected(
                        &vm,
                        &matched_slow,
                        request,
                        native_http::RequestFieldProjection::Complete,
                        &fixture.root,
                    )
                    .await
                }
            });
            let expected = if routed { 3 } else { 2 };
            for _ in 0..64 {
                assert!(pending
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
                if vm.request_process_count("same-metadata") == expected {
                    break;
                }
            }
            assert_eq!(vm.request_process_count("same-metadata"), expected);
            let request = native_http::Request::from_parts("GET", "/done", "")
                .with_context(context_fixture("same-metadata"));
            let response = complete(execute_suspendable_router(
                &vm,
                &matched_handler("done"),
                request,
                &fixture.root,
            ))
            .unwrap();
            assert_eq!(response.status, 200);
            assert_eq!(
                vm.request_process_count("same-metadata"),
                expected,
                "another request's completion must preserve the parked work"
            );
            drop(pending);
            assert_eq!(
                vm.request_process_count("same-metadata"),
                0,
                "abandonment must also end completed middleware work"
            );
        }
    });
    std::fs::remove_dir_all(fixture.root).unwrap();
}
