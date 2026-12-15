use super::super::{execute_call, source_test_support::with_source_image};
use crate::runtime::vm::ReplValue;

#[test]
fn source_dispatch_uses_managed_router_and_ends_its_request_lifetime() {
    with_source_image("http_testing_source", SOURCE, |shard, helpers| {
        for entry in ["check", "head", "missing", "identity", "recover"] {
            eprintln!("source dispatch fixture: {entry}");
            assert_eq!(
                execute_call(shard, helpers, entry, &[]).unwrap(),
                ReplValue::Bool(true),
                "{entry}"
            );
            assert!(
                shard.debugger_process_snapshots().is_empty(),
                "request left actors after {entry}"
            );
        }
    });
}

const SOURCE: &str = r#"module http_testing_source.
import std.core.{Option, String}.
import std.core.Option.{Some, None}.
import std.http.{Request, Response, Router, Testing}.
import std.http.Router.{Continue, Respond}.
import std.http.Error.HttpError.
import std.service.Context.
import std.service.Context.{RequestContext, Source}.
import std.vm.Process.
pub spawn_62(): Unit -> let waiting = Process.receive[String](); Unit.
child(): Unit -> let waiting = Process.spawn[String](Process.entry[String](62)); Unit.
routes(prefix: String): Router -> Router()
    .use((request: Request) -> let started = child();
        if { request.path() == "/denied" -> Respond(Response.text("denied", 403)); _ -> Continue })
    .map_response((request: Request, response: Response) -> let started = child(); response.with_header("x-prefix", prefix))
    .get("/hello/:name", (request: Request) -> let started = child();
        Process.sleep(Process.timer(1));
        case request.param("name") {
            Some(name) -> case request.query("suffix") { Some(suffix) -> Response.text(prefix + name + suffix); None -> Response.text("bad query", 400) };
            None -> Response.text("bad route", 400)
        })
    .get("/denied", (request: Request) -> Response.text("unreachable"))
    .get("/method", (request: Request) -> Response.text(request.method())).
matches(value: Option[Response], status: Int, body: String, prefix: String): Bool ->
    case value { Some(response) -> response.status_code() == status and response.body_text() == Some(body) and response.header_values("x-prefix") == [prefix]; None -> false }.
pub check(): Bool ->
    let first = routes("Hello "); let second = routes("Welcome ");
    let request = Request(path = "/hello/Ada", query_string = "suffix=%21", params = [{"name", "wrong"}]);
    matches(Testing.dispatch(first, request), 200, "Hello Ada!", "Hello ") and
    matches(Testing.dispatch(second, request), 200, "Welcome Ada!", "Welcome ") and
    matches(Testing.dispatch(first, Request(path = "/denied")), 403, "denied", "Hello ") and
    Context.current() == None.
pub head(): Bool -> matches(Testing.dispatch(routes("head"), Request(method = "HEAD", path = "/method")), 200, "", "head").
pub missing(): Bool -> Testing.dispatch(routes("unused"), Request(path = "/missing")) == None.
pub identity(): Bool ->
    let context = RequestContext(request_id = "explicit", connection_id = "test", route_id = "/identity", handler_id = "identity", release_id = "test", actor_id = Some("forged"), source = Source(module_name = "test", function_name = "identity", file = "test.terl", line = 1), trace = None);
    let router = Router().get("/identity", (request: Request) ->
        case {Context.current(), request.context()} {
            {Some(current), Some(snapshot)} -> Response.text(if {current.request_id == "explicit" and snapshot.request_id == "explicit" and current.actor_id != Some("forged") and current.actor_id != None and snapshot.actor_id == None -> "ok"; _ -> "wrong"});
            _ -> Response.text("missing")
        });
    case Testing.dispatch(router, Request(path = "/identity").with_context(context)) { Some(response) -> response.body_text() == Some("ok") and Context.current() == None; None -> false }.
pub recover(): Bool ->
    let router = Router().error((error: HttpError) -> Response.text("recovered", 503))
        .get("/failure", (request: Request) -> let started = child(); Process.exit_reason(62).fail(); Response.text("unreachable"));
    case Testing.dispatch(router, Request(path = "/failure")) { Some(response) -> response.status_code() == 503 and response.body_text() == Some("recovered"); None -> false }.
"#;
