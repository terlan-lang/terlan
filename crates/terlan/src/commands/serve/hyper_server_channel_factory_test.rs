//! Request-bound channel closures retain context after admission and suspension.
use super::*;
use tungstenite::{client, HandshakeError, Message};

const SOURCE: &str = r#"module app.Api.
import std.core.Option.{Some, None}.
import std.http.{Request, Response, Router, Sse, WebSocket}.
import std.http.Sse.{Handler as SseHandler}.
import std.http.WebSocket.{Handler as WebSocketHandler}.
import std.http.Router.{Continue, Respond, MiddlewareResult}.
import std.data.Json.
import std.service.Context.
import std.vm.Process.
pub type Feed.
pub type Socket.
pub payload(request: Request, frame: String): String ->
    let ambient_actor = case Context.current() { Some(context) -> context.actor_id; None -> None };
    Process.sleep(Process.timer(600));
    case request.context() {
        Some(context) -> Json.encode({request_id: context.request_id, route: context.route_id,
            id: case request.param("id") { Some(id) -> id; None -> "missing" }, frame: frame,
            expired: case context.deadline { Some(deadline) -> deadline.expired(); None -> false },
            cancelled: Context.cancelled(),
            ambient: case Context.current() {
                Some(active) -> active.request_id == context.request_id and active.route_id == context.route_id
                    and active.deadline == context.deadline and active.actor_id != None and active.actor_id == ambient_actor;
                None -> false
            }}).to_string();
        None -> "missing context"
    }.
pub configure(request: Request): Unit ->
    if { request.query("slow") == Some("true") -> Process.sleep(Process.timer(5000));
         _ -> Process.sleep(Process.timer(1)) }.
pub cancelled(_reason: String): Unit -> Unit.
pub require_context(request: Request, ended: Bool): Unit ->
    let valid = case request.context() {
        Some(context) -> context.request_id != "" and context.route_id != "" and (case Context.current() {
            Some(active) -> active.request_id == context.request_id and active.route_id == context.route_id
                and active.deadline == context.deadline and active.actor_id != None;
            None -> false
        });
        None -> false
    };
    if { valid and Context.cancelled() == ended -> Unit; _ ->
        let _invalid = Sse.response([Sse.data("missing callback context").with_name("bad\nname")]); Unit }.
pub impl SseHandler for Feed {
    (source: Feed) endpoint(request: Request): Sse.Endpoint ->
        configure(request);
        Sse.endpoint().producer(() ->
            if { request.query("empty") == Some("true") -> None;
                 _ -> Some(Sse.data(payload(request, "event"))) })
            .callbacks(() -> require_context(request, false), (_event: String) -> require_context(request, false),
                () -> require_context(request, false), () -> require_context(request, true),
                (_reason: String) -> require_context(request, true)).
}.
pub impl WebSocketHandler for Socket {
    (source: Socket) endpoint(request: Request): WebSocket.Endpoint ->
        configure(request);
        WebSocket.endpoint().paired_callbacks("ready", "first", "second", "left",
            (frame: String) -> payload(request, frame), (_reason: String) -> require_context(request, true)).
}.
pub gate(request: Request): MiddlewareResult ->
    if { request.param("id") == Some("42") -> Respond(Response.text("denied", 403)); _ -> Continue }.
pub router(): Router -> Router().use(gate)
    .sse_with("/events/{id:Int}", Feed)
    .websocket_with("/socket/{id:Int}", Socket).
"#;

#[test]
fn channel_factories_capture_isolated_request_context_and_obey_admission_deadline() {
    let source = serde_json::json!({"path":"src/app/Api.terl", "line": 1, "column":1});
    source_protocol::with_source_manifest_project(
        SOURCE,
        serde_json::json!({
            "sse": [{"module":"app.Api", "route":"/events/{id:Int}", "source":source}],
            "websockets": [{"module":"app.Api", "route":"/socket/{id:Int}", "protocol":"", "source":source}]
        }),
        |web| {
            source_protocol::with_source_protocol_connections_timeout(
                web.to_path_buf(),
                500,
                |connect| {
                    let mut ids = std::collections::BTreeSet::new();
                    let mut check = |payload: &str, id: &str, route: &str, frame: &str| {
                        let value: serde_json::Value = serde_json::from_str(payload).unwrap();
                        assert_eq!(value["id"], id);
                        assert_eq!(value["route"], route);
                        assert_eq!(value["frame"], frame);
                        assert_eq!(
                            value["cancelled"], false,
                            "admission expiry must not cancel an accepted channel"
                        );
                        assert_eq!(
                            value["ambient"], true,
                            "ambient callback identity must survive suspension"
                        );
                        assert_eq!(
                            value["expired"], true,
                            "streaming callback must outlive the admission budget"
                        );
                        let request_id = value["request_id"].as_str().unwrap();
                        assert!(!request_id.is_empty());
                        assert!(
                            ids.insert(request_id.to_owned()),
                            "request identity leaked between connections"
                        );
                    };
                    for id in ["11", "22"] {
                        let mut stream = connect();
                        stream.write_all(format!("GET /events/{id} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
                        let mut wire = String::new();
                        loop {
                            let mut chunk = [0; 1024];
                            let count = stream.read(&mut chunk).unwrap();
                            assert!(count > 0, "stream closed before event: {wire}");
                            wire.push_str(std::str::from_utf8(&chunk[..count]).unwrap());
                            if let Some((_, data)) = wire.split_once("data: ") {
                                if let Some((payload, _)) = data.split_once("\n\n") {
                                    check(payload, id, "/events/{id:Int}", "event");
                                    break;
                                }
                            }
                            assert!(wire.len() < 8192, "unbounded response: {wire}");
                        }
                        assert!(wire.starts_with("HTTP/1.1 200 "), "{wire}");
                        drop(stream);
                        let (mut socket, response) =
                            client(format!("wss://localhost/socket/{id}"), connect()).unwrap();
                        assert_eq!(response.status(), 101);
                        assert_eq!(socket.read().unwrap(), Message::text("ready"));
                        socket.send(Message::text("hello")).unwrap();
                        let frame = socket.read().unwrap();
                        check(frame.to_text().unwrap(), id, "/socket/{id:Int}", "hello");
                        socket.close(None).unwrap();
                        assert_eq!(socket.read().unwrap(), Message::Close(None));
                    }
                    let mut empty = connect();
                    empty.write_all(b"GET /events/3?empty=true HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
                    let mut wire = String::new();
                    empty.read_to_string(&mut wire).unwrap();
                    assert!(
                        wire.starts_with("HTTP/1.1 200 ") && wire.ends_with("0\r\n\r\n"),
                        "open and drain must retain context: {wire}"
                    );
                    for (id, status) in [("42", 403), ("9", 504)] {
                        let mut stream = connect();
                        stream.write_all(format!("GET /events/{id}?slow=true HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
                        let mut wire = String::new();
                        stream.read_to_string(&mut wire).unwrap();
                        assert!(wire.starts_with(&format!("HTTP/1.1 {status} ")), "{wire}");
                        let Err(HandshakeError::Failure(tungstenite::Error::Http(response))) =
                            client(format!("wss://localhost/socket/{id}?slow=true"), connect())
                        else {
                            panic!("rejected or expired factory must not upgrade");
                        };
                        assert_eq!(response.status(), status);
                    }
                },
            );
        },
    );
}
