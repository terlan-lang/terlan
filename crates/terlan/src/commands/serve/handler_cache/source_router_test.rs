use super::*;
use crate::commands::serve::handler_cache::handler_cache_test_support::{
    compile_native_handler_fixture, compile_native_handler_fixtures,
};
use crate::runtime::vm::ReplValue;
use terlan_http_native::routing::{RouteMethod, RouteTarget, RouterOutcome};

#[path = "source_channel_router_test.rs"]
mod channels;
#[path = "source_pipeline_test.rs"]
mod pipelines;

fn request(path: &str) -> ReplValue {
    crate::commands::serve::handler::request_materialization::vm_request_descriptor_owned(
        terlan_http_native::Request::from_parts("GET", path, "").into_parts(),
        terlan_http_native::RequestFieldProjection::Complete,
    )
}

#[test]
fn computed_router_and_captured_callbacks_execute_from_source() {
    let fixture = compile_native_handler_fixture(
        "source_router_admission",
        "src/app/SourceRouter.terl",
        "app_SourceRouter",
        r#"module app.SourceRouter.
import std.core.Unit.
import std.http.{Router, Response, Sse, WebSocket, Error}.
import std.http.Router.{Continue}.
import std.http.Router.Router.
import std.http.Request.Request.
import std.http.Response.Response.
import std.http.Error.HttpError.

pub idle(): Unit -> Unit.
pub event(_value: String): Unit -> Unit.
pub router(): Router ->
    let part = "computed";
    Router()
        .map_response((_request: Request, response: Response) ->
            response.with_header("X-Source", part))
        .group("/api", (child: Router) ->
            child.use((_request: Request) -> Continue)
                .get("/" + part, (_request: Request) -> Response.text(part, 202))
                .error((error: HttpError) ->
                    if {
                        error.code == Atom["router_execution_failed"] and error.status == 500 -> Response.text(part + ":" + error.message, 503);
                        true -> Response.text("invalid recovery", 500)
                    }))
        .sse("/events", Sse.endpoint_with_keep_alive(4, 1024, 50)
            .callbacks(idle, event, idle, idle, event))
        .websocket("/socket", WebSocket.endpoint(3, 512)
            .callbacks(idle, event, idle, idle, event))
        .fallback((_request: Request) -> Response.text(part + ":missing", 404)).
"#,
    );
    assert!(fixture.router.is_none(), "no static compiler plan");
    let runtime = AotHandlerRuntime::load_with_shard_count(
        "app.SourceRouter".into(),
        &fixture.image,
        None,
        1,
    )
    .unwrap();
    assert!(runtime.has_function("app.SourceRouter", "router", 0));
    let router = runtime
        .execute_http_router("app.SourceRouter", "router", &mut |_| {})
        .unwrap();
    let RouterOutcome::Matched(route) = router.dispatch(RouteMethod::Get, "/api/computed").unwrap()
    else {
        panic!("computed grouped route was not admitted");
    };
    assert_eq!(route.middleware.len(), 1);
    let RouteTarget::Handler(handler) = route.target else {
        panic!("handler")
    };
    assert!(matches!(handler, ReplValue::Closure(_)));
    let response = runtime
        .execute_callable(
            "app.SourceRouter",
            &handler,
            vec![request("/api/computed")],
            &mut |_| {},
        )
        .unwrap();
    let [after] = route.response_middleware.as_slice() else {
        panic!("source-composed response stage");
    };
    let response = runtime
        .execute_callable(
            "app.SourceRouter",
            after,
            vec![request("/api/computed"), response],
            &mut |_| {},
        )
        .unwrap();
    let response =
        crate::commands::serve::handler::decode_owned_response(response, &fixture.root).unwrap();
    assert_eq!(response.status, 202);
    assert_eq!(
        response.body.as_bytes().expect("finite response"),
        b"computed"
    );
    assert_eq!(
        response.headers[2..],
        [("X-Source".into(), "computed".into())]
    );
    let RouterOutcome::Matched(fallback) = router.dispatch(RouteMethod::Post, "/missing").unwrap()
    else {
        panic!("source root fallback");
    };
    let RouteTarget::Handler(handler) = fallback.target else {
        panic!("fallback handler");
    };
    let response = runtime
        .execute_callable(
            "app.SourceRouter",
            &handler,
            vec![request("/missing")],
            &mut |_| {},
        )
        .unwrap();
    let [after] = fallback.response_middleware.as_slice() else {
        panic!("fallback retains response stage");
    };
    let response = runtime
        .execute_callable(
            "app.SourceRouter",
            after,
            vec![request("/missing"), response],
            &mut |_| {},
        )
        .unwrap();
    let response =
        crate::commands::serve::handler::decode_owned_response(response, &fixture.root).unwrap();
    assert_eq!(response.status, 404);
    assert_eq!(
        response.body.as_bytes().expect("finite response"),
        b"computed:missing"
    );
    assert_eq!(
        response.headers[2..],
        [("X-Source".into(), "computed".into())]
    );
    let recovery = router
        .error_handler()
        .expect("source-lifted group recovery");
    let cause = ReplValue::String("failure".into());
    let recovered = runtime
        .execute_callable("app.SourceRouter", recovery, vec![cause], &mut |_| {})
        .unwrap();
    let recovered =
        crate::commands::serve::handler::decode_owned_response(recovered, &fixture.root).unwrap();
    assert_eq!(recovered.status, 503);
    assert_eq!(
        recovered.body.as_bytes().expect("finite response"),
        b"computed:failure"
    );
    let recovered = crate::commands::serve::handler::execute_router_recovery(
        &runtime,
        "app.SourceRouter",
        &router,
        "host failure".into(),
        &mut |_| {},
    )
    .unwrap();
    let recovered =
        crate::commands::serve::handler::decode_owned_response(recovered, &fixture.root).unwrap();
    assert_eq!(recovered.status, 503);
    assert_eq!(
        recovered.body.as_bytes().expect("finite response"),
        b"computed:host failure"
    );
    for path in ["/events", "/socket"] {
        let RouterOutcome::Matched(route) = router.dispatch(RouteMethod::Get, path).unwrap() else {
            panic!("channel route")
        };
        let open = match route.target {
            RouteTarget::SseEndpoint(plan) => {
                assert_eq!(plan.keep_alive_ms(), Some(50));
                assert_eq!(plan.max_pending_events(), 4);
                plan.callbacks().unwrap().open.clone()
            }
            RouteTarget::WebSocketEndpoint(plan) => {
                assert_eq!(plan.max_pending_frames(), 3);
                plan.callbacks().unwrap().open.clone()
            }
            _ => panic!("channel endpoint"),
        };
        assert_eq!(
            runtime
                .execute_callable("app.SourceRouter", &open, vec![], &mut |_| {})
                .unwrap(),
            ReplValue::Unit
        );
    }
    drop(runtime);
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[test]
fn source_router_persisted_generations_reexecute_source_and_keep_captures_isolated() {
    use crate::commands::serve::handler_cache::{
        cached_source_entry, invalidate_vm_handler_cache, source_generation,
    };
    use std::fs;

    const MODULE: &str = "app.RouterGeneration";
    let root = crate::support::test_fs::temp_path("serve", "source_router_generation");
    let web_root = root.join("_build/web");
    let source_path = root.join("src/app/RouterGeneration.terl");
    fs::create_dir_all(source_path.parent().unwrap()).unwrap();
    fs::create_dir_all(&web_root).unwrap();
    let source = |marker: &str| {
        format!(
            r#"module app.RouterGeneration.
import std.http.{{Router, Response}}.
import std.http.Router.Router.
import std.http.Request.Request.
marker(): String -> "{marker}".
pub router(): Router ->
    let value = marker();
    Router().get("/" + value, (_request: Request) -> Response.text(value)).
"#
        )
    };
    let execute = |runtime: &AotHandlerRuntime, marker: &str| {
        let router = runtime
            .execute_http_router(MODULE, "router", &mut |_| {})
            .unwrap();
        let RouterOutcome::Matched(route) = router
            .dispatch(RouteMethod::Get, &format!("/{marker}"))
            .unwrap()
        else {
            panic!("source route missing")
        };
        let RouteTarget::Handler(handler) = route.target else {
            panic!("handler")
        };
        let value = runtime
            .execute_callable(
                MODULE,
                &handler,
                vec![request(&format!("/{marker}"))],
                &mut |_| {},
            )
            .unwrap();
        let response =
            crate::commands::serve::handler::decode_owned_response(value, &root).unwrap();
        assert_eq!(
            response.body.as_bytes().expect("finite response"),
            marker.as_bytes()
        );
    };
    fs::write(&source_path, source("first")).unwrap();
    let first = cached_source_entry(&web_root, &source_path, MODULE).unwrap();
    execute(&first.runtime, "first");
    let metadata_path = source_generation::active_generation_metadata_path(&web_root, MODULE)
        .unwrap()
        .unwrap();
    let metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(metadata_path).unwrap()).unwrap();
    assert!(
        metadata.get("router").is_none(),
        "route plans must not be persisted"
    );
    invalidate_vm_handler_cache();
    let restored = cached_source_entry(&web_root, &source_path, MODULE).unwrap();
    execute(&restored.runtime, "first");
    fs::write(&source_path, source("second")).unwrap();
    invalidate_vm_handler_cache();
    let second = cached_source_entry(&web_root, &source_path, MODULE).unwrap();
    execute(&second.runtime, "second");
    execute(&first.runtime, "first");
    execute(&restored.runtime, "first");
    invalidate_vm_handler_cache();
    drop((first, restored, second));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn source_router_rejects_invalid_executed_policy_before_admission() {
    let variants = [
        (
            "Router().fallback(handle).fallback(handle)",
            "duplicate fallback",
        ),
        (
            "Router().group(\"/api\", (child: Router) -> child.fallback(handle).fallback(handle))",
            "duplicate fallback",
        ),
        (
            "Router().group(\"/api\", (child: Router) -> child.error(recover).error(recover))",
            "duplicate error handler",
        ),
        (
            "Router().group(\"/api\", (child: Router) -> child.error(recover)).error(recover)",
            "duplicate error handler",
        ),
        (
            "Router().group(\"/api\", (child: Router) -> child.group(\"/nested\", (inner: Router) -> inner.error(recover)).error(recover))",
            "duplicate error handler",
        ),
        (
            "Router().sse(\"/events\", Sse.endpoint(1, 8).callbacks(idle, event, idle, idle, event).callbacks(idle, event, idle, idle, event))",
            "SSE callbacks already configured",
        ),
        (
            "Router().websocket(\"/socket\", WebSocket.endpoint(0, 8))",
            "positive Int limit",
        ),
    ];
    let sources = variants
        .iter()
        .enumerate()
        .map(|(index, (expression, _))| {
            let module = format!("app.InvalidRouter{index}");
            let path = format!("src/app/InvalidRouter{index}.terl");
            let source = format!(
                r#"module {module}.
import std.core.Unit.
import std.http.{{Router, Response, Sse, WebSocket}}.
import std.http.Router.Router.
import std.http.Request.Request.
import std.http.Response.Response.
import std.http.Error.HttpError.
pub idle(): Unit -> Unit.
pub event(_value: String): Unit -> Unit.
pub handle(_request: Request): Response -> Response.text("unused").
pub recover(_error: HttpError): Response -> Response.text("recovered").
pub router(): Router -> {expression}.
"#
            );
            (module, path, source)
        })
        .collect::<Vec<_>>();
    let source_refs = sources
        .iter()
        .map(|(_, path, source)| (path.as_str(), source.as_str()))
        .collect::<Vec<_>>();
    let fixture = compile_native_handler_fixtures(
        "invalid_router_policies",
        "app_InvalidRouters",
        &source_refs,
    );
    for ((module, _, _), (_, expected)) in sources.iter().zip(variants) {
        let error =
            AotHandlerRuntime::load_with_shard_count(module.clone(), &fixture.image, None, 1)
                .expect_err("invalid executed router was admitted");
        assert!(error.contains(expected), "{module}: {error}");
    }
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[test]
fn source_group_composes_nested_paths_channels_and_fallbacks_before_admission() {
    let fixture = compile_native_handler_fixture(
        "source_group_composition",
        "src/app/Groups.terl",
        "app_Groups",
        r#"module app.Groups.
import std.http.{Router, Response, Sse, WebSocket}.
import std.http.Router.{Continue}.
import std.http.Router.Router.
import std.http.Request.Request.
import std.http.Response.Response.
pub handle(_request: Request): Response -> Response.text("group").
pub router(): Router ->
    Router()
        .group("/", (root: Router) -> root.get("/", handle))
        .group("/api///", (outer: Router) ->
            outer.use((_request: Request) -> Continue)
                .fallback(handle)
                .group("/nested/", (inner: Router) ->
                    inner.use((_request: Request) -> Continue)
                        .get("/", handle)
                        .sse("///events", Sse.endpoint(2, 512))
                        .websocket("/socket", WebSocket.endpoint(2, 512))
                        .fallback(handle))
                .get("/users", handle))
        .group("/caf\u00e9/", (unicode: Router) -> unicode.get("/menu", handle)).
"#,
    );
    let runtime =
        AotHandlerRuntime::load_with_shard_count("app.Groups".into(), &fixture.image, None, 1)
            .unwrap();
    // Inspect the executed source value itself: native admission must not be
    // responsible for constructing these paths or synthesizing fallback routes.
    let value = runtime
        .generation
        .image
        .spawn_shard()
        .unwrap()
        .call("app.Groups.router", &[])
        .unwrap();
    let ReplValue::Record { fields, .. } = &value else {
        panic!("router")
    };
    let ReplValue::List(entries) = &fields.iter().find(|(key, _)| key == "entries").unwrap().1
    else {
        panic!("entries")
    };
    let paths: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let ReplValue::Record { fields, .. } = entry else {
                return None;
            };
            fields
                .iter()
                .find_map(|(key, value)| match (key.as_str(), value) {
                    ("path", ReplValue::String(path)) => Some(path.as_str()),
                    _ => None,
                })
        })
        .collect();
    assert_eq!(
        &paths[..4],
        &[
            "/",
            "/api/nested",
            "/api/nested/events",
            "/api/nested/socket"
        ]
    );
    assert_eq!(
        paths
            .iter()
            .filter(|path| **path == "/api/nested/*")
            .count(),
        7
    );
    assert_eq!(paths.iter().filter(|path| **path == "/api/*").count(), 7);
    assert_eq!(paths.last(), Some(&"/caf\u{e9}/menu"));
    let plan = source_descriptor::router(&value, |callback, _| Ok(callback.clone())).unwrap();
    assert_eq!(plan.routes.len(), 20);
    for route in &plan.routes {
        let expected = if route.path.starts_with("/api/") {
            1
        } else {
            0
        };
        assert_eq!(route.middleware.len(), expected, "{}", route.path);
    }
    for prefix in ["/api", "/api/nested"] {
        let methods: Vec<_> = plan
            .routes
            .iter()
            .filter(|route| route.path == format!("{prefix}/*"))
            .map(|route| route.method.as_str())
            .collect();
        assert_eq!(
            methods,
            ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
        );
    }
    drop(runtime);
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[test]
fn startup_snapshot_is_isolated_and_cannot_change_routes_or_request_capabilities() {
    use super::super::{session_service, AotHandlerGeneration};
    use std::collections::HashMap;
    use std::sync::Arc;

    let fixture = compile_native_handler_fixture(
        "source_router_startup",
        "src/app/Startup.terl",
        "app_Startup",
        r#"module app.Startup.
import std.collections.Map.
import std.core.Option.{None, Some}.
import std.http.{Router, Request, Response}.
import std.system.Environment.

pub router(): Router -> Router().get("/", (_request: Request) -> Response.text("offline")).
pub configure_router(environment: Map[String, String]): Router ->
    let title = case environment.get("TITLE") { Some(value) -> value; None -> "missing" };
    let path = case environment.get("PATH") { Some(value) -> value; None -> "/" };
    let text = if {
        title == "effect" -> case Environment.get("HOME") { Some(value) -> value; None -> "missing" };
        _ -> title
    };
    Router().get(path, (_request: Request) -> Response.text(text)).
"#,
    );
    let load = |entries: &[(&str, &str)]| {
        let runtime = AotHandlerRuntime {
            module: "app.Startup".into(),
            generation: Arc::new(
                AotHandlerGeneration::load(&fixture.image, session_service::new_session_service())
                    .unwrap(),
            ),
            router: None,
            router_startup: None,
            primary_request_projection: None,
            request_projections: HashMap::new(),
        };
        runtime.admit_router_with_environment(Some(ReplValue::Map(
            entries
                .iter()
                .map(|(key, value)| {
                    (
                        ReplValue::String((*key).into()),
                        ReplValue::String((*value).into()),
                    )
                })
                .collect(),
        )))
    };
    let alpha = load(&[("TITLE", "alpha")]).unwrap();
    let beta = load(&[("TITLE", "beta")]).unwrap();
    for (runtime, expected) in [(&alpha, "alpha"), (&beta, "beta"), (&alpha, "alpha")] {
        let router = runtime
            .execute_http_router("app.Startup", "router", &mut |_| {})
            .unwrap();
        let RouterOutcome::Matched(route) = router.dispatch(RouteMethod::Get, "/").unwrap() else {
            panic!("route missing")
        };
        let RouteTarget::Handler(handler) = route.target else {
            panic!("handler missing")
        };
        let response = runtime
            .execute_callable("app.Startup", &handler, vec![request("/")], &mut |_| {})
            .unwrap();
        let response =
            crate::commands::serve::handler::decode_owned_response(response, &fixture.root)
                .unwrap();
        assert_eq!(response.body.as_bytes().unwrap(), expected.as_bytes());
    }
    let mismatch = load(&[("PATH", "/changed")])
        .err()
        .expect("route drift must fail");
    assert!(mismatch.contains("serve.aot.startup_routes"), "{mismatch}");
    let effect = load(&[("TITLE", "effect")])
        .err()
        .expect("ambient reads must fail");
    assert!(effect.contains("serve.aot.startup_effect"), "{effect}");
    assert!(
        !effect.contains("HOME"),
        "startup errors must not expose values"
    );
}
