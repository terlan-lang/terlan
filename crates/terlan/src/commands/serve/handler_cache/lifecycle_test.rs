use super::*;
use crate::commands::serve::handler_cache::handler_cache_test_support::compile_native_handler_fixture;
use terlan_http_native::lifecycle::ShutdownMode;

#[test]
fn configured_router_lifecycle_retains_captures_and_checks_tagged_events() {
    let fixture = compile_native_handler_fixture(
        "source_router_lifecycle",
        "src/app/Observed.terl",
        "app_Observed",
        r#"module app.Observed.
import std.core.String.
import std.http.{Request, Response, Router}.
import std.http.Router.{LifecycleAllow, LifecycleDecision, LifecycleEvent, LifecycleReject}.

policy(event: LifecycleEvent, reason: String): LifecycleDecision ->
    case event {
        {Atom["worker_start"], 7} -> LifecycleAllow;
        {Atom["channel_bind"], 7, 42} -> LifecycleAllow;
        {Atom["request_start"], 7, "GET", "/allowed"} -> LifecycleAllow;
        {Atom["request_start"], 7, "GET", "/blocked"} -> LifecycleReject(reason);
        {Atom["request_end"], 7, "GET", "/allowed", {Atom["response"], 200}} -> LifecycleAllow;
        {Atom["channel_unbind"], 7, 42, Atom["normal"]} -> LifecycleAllow;
        {Atom["shutdown_handoff"], Atom["drain"], 1} -> LifecycleAllow;
        _ -> LifecycleReject("unexpected event")
    }.

health(_request: Request): Response -> Response.text("ok").
pub router(): Router ->
    let reason = "denied";
    Router().get("/allowed", health).get("/blocked", health)
        .lifecycle((event: LifecycleEvent) -> policy(event, reason)).
"#,
    );
    let runtime = Arc::new(
        AotHandlerRuntime::load_with_shard_count("app.Observed".into(), &fixture.image, None, 1)
            .unwrap(),
    );
    assert!(runtime
        .initialize_router()
        .unwrap()
        .unwrap()
        .lifecycle_callback()
        .is_some());
    let channel = Channel::bind(runtime.clone(), 7, 42).unwrap();
    let error = channel.start("GET", "/blocked").err().unwrap();
    assert_eq!(error.code(), "serve.lifecycle.rejected");
    assert_eq!(error.to_string(), "error[serve.lifecycle.rejected]: denied");
    let request = channel.start("GET", "/allowed").unwrap();
    source::handoff(&*runtime, ShutdownMode::Drain, 1);
    request.finish(&http::Response::new(()));
    channel.finish(&Ok(()));
    drop(channel);
    drop(runtime);
    std::fs::remove_dir_all(fixture.root).unwrap();
}
