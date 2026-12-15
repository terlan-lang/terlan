//! A single host deadline bounds ingestion and source admission on the VM reactor.
use super::*;
use std::io::BufRead as _;

#[test]
fn detached_source_capability_finishes_after_http_response() {
    if std::env::var("TERLAN_TEST_DETACHED_HOST_IO").as_deref() != Ok("1") {
        let name = concat!(
            module_path!(),
            "::detached_source_capability_finishes_after_http_response"
        );
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                name.strip_prefix("terlan::").unwrap(),
                "--nocapture",
            ])
            .env("TERLAN_TEST_DETACHED_HOST_IO", "1")
            .env("TERLAN_SERVE_TRUSTED_HOST_CAPABILITIES", "1");
        let output = terlan_process_owner::ProcessControl::new(Duration::from_secs(180))
            .capture_stdout_result(&mut command, 1_048_576, |_| Ok(()))
            .unwrap();
        assert!(
            output.outcome.is_ok(),
            "{:?}\n{}",
            output.outcome,
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
        return;
    }
    let files = crate::support::test_fs::TestDirectory::new("serve", "detached-http-io");
    let probe = files.join("probe.txt");
    let detached = files.join("detached.txt");
    let gate = files.join("gate.txt");
    let timer = files.join("timer.txt");
    let failed = files.join("failed-parent.txt");
    let mailbox = files.join("mailbox.txt");
    let resource = files.join("resource.txt");
    let source = r#"module app.Api.
import std.http.{Request, Response, Router}.
import std.core.Result.{Ok, Err}.
import std.io.File.
import std.vm.Process.
import std.vm.Message.
import std.data.Json.
wait_for_release(): Unit ->
    if {
        File.exists($GATE) -> let written = File.write_text($DETACHED, "finished"); Unit;
        _ -> Process.sleep(Process.timer(10)); wait_for_release()
    }.
pub spawn_59(): Unit -> wait_for_release().
pub spawn_60(): Unit ->
    Process.sleep(Process.timer(350));
    let written = File.write_text($TIMER, "elapsed"); Unit.
pub spawn_61(): Unit ->
    let receiver = Process.entry[String](62).spawn();
    receiver.send(Message.wrap[String]("first"));
    Process.sleep(Process.timer(100));
    receiver.send(Message.wrap[String]("second")); Unit.
pub spawn_66(): Unit ->
    let receiver = Process.entry[String](62).spawn();
    receiver.send(Message.wrap[String]("first"));
    receiver.send(Message.wrap[String]("second")); Unit.
pub spawn_62(): Unit ->
    let first = Process.receive[String]().unwrap();
    let values = Json.array();
    values.push(Json.string(first));
    let first_written = File.write_text($MAILBOX, first);
    let second = Process.receive[String]().unwrap();
    Process.sleep(Process.timer(20));
    values.push(Json.string(second));
    let resource_written = File.write_text($RESOURCE, Json.to_string(values));
    let completed = File.write_text($MAILBOX, first + ":" + second); Unit.
pub spawn_63(): Unit ->
    Process.sleep(Process.timer(50));
    let written = File.write_text($FAILED, "survived"); Unit.
pub spawn_64(): Unit ->
    Process.sleep(Process.timer(50));
    let written = File.write_text($FAILED, "timer-parent"); Unit.
pub spawn_65(): Unit ->
    Process.sleep(Process.timer(50));
    let written = File.write_text($FAILED, "capability-parent"); Unit.
pub failed(_request: Request): Response ->
    let independent = Process.entry[String](63).spawn_detached();
    Process.exit_reason(17).fail(); Response.text("unreachable", 200).
pub failed_timer(_request: Request): Response ->
    Process.sleep(Process.timer(5));
    let independent = Process.entry[String](64).spawn_detached();
    Process.exit_reason(18).fail(); Response.text("unreachable", 200).
pub failed_capability(_request: Request): Response ->
    let present = File.exists($PROBE);
    let independent = Process.entry[String](65).spawn_detached();
    if { present -> Process.exit_reason(19).fail(); _ -> Unit };
    Response.text("unreachable", 200).
pub mailbox(_request: Request): Response ->
    let independent = Process.entry[String](61).spawn_detached(); Response.text("accepted", 202).
pub mailbox_queued(_request: Request): Response ->
    let independent = Process.entry[String](66).spawn_detached(); Response.text("accepted", 202).
pub probe(_request: Request): Response ->
    case File.write_text($PROBE, "available") {
        Ok(_) -> Response.text("available", 200);
        Err(_) -> Response.text("unavailable", 500)
    }.
pub start(_request: Request): Response ->
    let child = Process.entry[String](59).spawn_detached();
    let timed = Process.entry[String](60).spawn_detached();
    Response.text("accepted", 202).
pub router(): Router -> Router().get("/probe", probe).get("/start", start)
    .get("/failed", failed).get("/mailbox", mailbox)
    .get("/failed_timer", failed_timer).get("/failed_capability", failed_capability)
    .get("/mailbox_queued", mailbox_queued).
"#
    .replace("$DETACHED", &format!("{:?}", detached.to_str().unwrap()))
    .replace("$GATE", &format!("{:?}", gate.to_str().unwrap()))
    .replace("$TIMER", &format!("{:?}", timer.to_str().unwrap()))
    .replace("$FAILED", &format!("{:?}", failed.to_str().unwrap()))
    .replace("$MAILBOX", &format!("{:?}", mailbox.to_str().unwrap()))
    .replace("$RESOURCE", &format!("{:?}", resource.to_str().unwrap()))
    .replace("$PROBE", &format!("{:?}", probe.to_str().unwrap()));
    let location = serde_json::json!({"path":"src/app/Api.terl", "line": 1, "column":1});
    source_protocol::with_source_manifest_project(
        &source,
        serde_json::json!({
            "handlers": [
                {"method":"GET", "route":"/probe", "module":"app.Api", "function":"probe", "arity":1, "source":location},
                {"method":"GET", "route":"/start", "module":"app.Api", "function":"start", "arity":1, "source":location},
                {"method":"GET", "route":"/failed", "module":"app.Api", "function":"failed", "arity":1, "source":location},
                {"method":"GET", "route":"/mailbox", "module":"app.Api", "function":"mailbox", "arity":1, "source":location},
                {"method":"GET", "route":"/failed_timer", "module":"app.Api", "function":"failed_timer", "arity":1, "source":location},
                {"method":"GET", "route":"/failed_capability", "module":"app.Api", "function":"failed_capability", "arity":1, "source":location},
                {"method":"GET", "route":"/mailbox_queued", "module":"app.Api", "function":"mailbox_queued", "arity":1, "source":location}
            ]
        }),
        |web| {
            source_protocol::with_trusted_source_protocol_server(web.to_path_buf(), |send| {
                let response =
                    send("GET /probe HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
                assert_eq!(std::fs::read_to_string(&probe).unwrap(), "available");
                let response =
                    send("GET /failed HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                assert!(response.starts_with("HTTP/1.1 500 "), "{response}");
                wait_for_detached_file(&failed, "survived", "failed parent");
                for (route, marker) in [
                    ("failed_timer", "timer-parent"),
                    ("failed_capability", "capability-parent"),
                ] {
                    std::fs::remove_file(&failed).unwrap();
                    let response = send(&format!(
                        "GET /{route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
                    ));
                    assert!(response.starts_with("HTTP/1.1 500 "), "{response}");
                    wait_for_detached_file(&failed, marker, route);
                }
                let response =
                    send("GET /mailbox HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                assert!(response.starts_with("HTTP/1.1 202 "), "{response}");
                wait_for_detached_file(&mailbox, "first:second", "mailbox reactivation");
                assert_eq!(
                    std::fs::read_to_string(&resource).unwrap(),
                    "[\"first\",\"second\"]"
                );
                std::fs::remove_file(&resource).unwrap();
                std::fs::remove_file(&mailbox).unwrap();
                let response = send(
                    "GET /mailbox_queued HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                );
                assert!(response.starts_with("HTTP/1.1 202 "), "{response}");
                wait_for_detached_file(&mailbox, "first:second", "queued mailbox message");
                assert_eq!(
                    std::fs::read_to_string(&resource).unwrap(),
                    "[\"first\",\"second\"]"
                );
                let started = Instant::now();
                let response =
                    send("GET /start HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                assert!(response.starts_with("HTTP/1.1 202 "), "{response}");
                assert!(
                    !detached.exists(),
                    "detached work must wait for the post-response signal"
                );
                std::fs::write(&gate, "released").unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut timer_finished = false;
                while Instant::now() < deadline {
                    if std::fs::read_to_string(&timer).is_ok_and(|value| value == "elapsed") {
                        assert!(
                            started.elapsed() >= Duration::from_millis(300),
                            "detached timer advanced without waiting for wall time"
                        );
                        timer_finished = true;
                    }
                    if timer_finished
                        && std::fs::read_to_string(&detached).is_ok_and(|value| value == "finished")
                    {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                panic!("detached capability did not complete after the HTTP response");
            });
        },
    );
}

fn wait_for_detached_file(path: &std::path::Path, expected: &str, scenario: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if std::fs::read_to_string(path).is_ok_and(|value| value == expected) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "detached work stalled after {scenario}: {:?}",
        std::fs::read_to_string(path)
    );
}

#[test]
fn client_disconnect_cancels_request_children_but_preserves_detached_work() {
    check_client_cancellation(false);
}

#[test]
fn http2_reset_cancels_only_its_request_children_on_a_shared_connection() {
    check_client_cancellation(true);
}

fn check_client_cancellation(http2: bool) {
    let source = r#"module app.Api.
import std.http.{Request, Response, Router}.
import std.vm.Process.
pub spawn_75(): Unit -> Process.sleep(Process.timer(60000)); Unit.
pub slow(request: Request): Response ->
    let owned = Process.entry[String](75).spawn();
    if {
        request.path() == "/detached" ->
            let independent = Process.entry[String](75).spawn_detached(); Unit;
        _ -> Unit
    };
    Process.sleep(Process.timer(60000)); Response.text("late", 200).
pub fast(_request: Request): Response -> Response.text("ready", 200).
pub router(): Router -> Router().get("/slow", slow).get("/detached", slow).get("/fast", fast).
"#;
    let location = serde_json::json!({"path":"src/app/Api.terl", "line":1, "column":1});
    source_protocol::with_source_manifest_project(
        source,
        serde_json::json!({"handlers": [
            {"method":"GET", "route":"/slow", "module":"app.Api", "function":"slow", "arity":1, "source":location},
            {"method":"GET", "route":"/detached", "module":"app.Api", "function":"slow", "arity":1, "source":location},
            {"method":"GET", "route":"/fast", "module":"app.Api", "function":"fast", "arity":1, "source":location}
        ]}),
        |web| {
            let handler = terlan_http_native::manifest::HandlerRoute {
                method: "GET".into(),
                route: "/slow".into(),
                module: "app.Api".into(),
                function: "slow".into(),
                arity: 1,
                source: Some(terlan_http_native::manifest::SourceSpan {
                    path: "src/app/Api.terl".into(),
                    line: 1,
                    column: 1,
                }),
            };
            let runtime = crate::commands::serve::handler_cache::cached_vm_handler_for_manifest(
                web,
                web.parent().unwrap().parent().unwrap(),
                &handler,
            )
            .unwrap();
            let wait_count = |expected| {
                let until = Instant::now() + Duration::from_secs(3);
                while runtime.active_invocation_count() != expected && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(
                    runtime.active_invocation_count(),
                    expected,
                    "disconnect must release owned work before the 60-second deadline"
                );
            };
            if http2 {
                check_http2_cancellation(web, &wait_count);
                return;
            }
            for (route, detached) in [("slow", 0), ("detached", 1)] {
                source_protocol::with_source_protocol_connections_timeout(
                    web.to_path_buf(),
                    60000,
                    |connect| {
                        let mut stream = connect();
                        write!(stream, "GET /{route} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
                        stream.flush().unwrap();
                        // Confirm the handler and its children are admitted before
                        // closing the socket; an early disconnect proves nothing.
                        wait_count(2 + detached);
                        stream.sock.shutdown(std::net::Shutdown::Both).unwrap();
                        drop(stream);
                        wait_count(detached);
                        let mut healthy = connect();
                        healthy.write_all(b"GET /fast HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
                        let mut response = String::new();
                        healthy.read_to_string(&mut response).unwrap();
                        assert!(
                            response.starts_with("HTTP/1.1 200 ") && response.ends_with("ready"),
                            "{response}"
                        );
                        wait_count(detached);
                    },
                );
                // Detached work outlives the request, but never its server owner.
                wait_count(0);
            }
        },
    );
}

fn check_http2_cancellation(web: &Path, wait_count: &dyn Fn(usize)) {
    let (server_config, client_config) = tls_pair();
    let listener =
        crate::runtime::vm::protocol_task_executor::bind_protocol_listener("127.0.0.1", 0).unwrap();
    let mut server = start_protocol_tasks_with_topology(
        listener,
        tls_factory_with_timeout(
            web.to_path_buf(),
            server_config,
            4096,
            Arc::new(WebSocketHub::default()),
            60000,
        ),
        VmSchedulerTopology::new(1).unwrap(),
    )
    .unwrap();
    let tcp = std::net::TcpStream::connect(server.local_addr()).unwrap();
    tcp.set_nonblocking(true).unwrap();
    let connection =
        ClientConnection::new(client_config, ServerName::try_from("localhost").unwrap()).unwrap();
    let io = BlockingTlsIo(StreamOwned::new(connection, tcp));
    let (mut sender, connection) =
        block_on(hyper::client::conn::http2::handshake(ThreadExecutor, io)).unwrap();
    let connection_thread = std::thread::spawn(move || block_on(connection));
    let request = |path| {
        Request::builder()
            .version(http::Version::HTTP_2)
            .method("GET")
            .uri(format!("https://localhost/{path}"))
            .body(Empty::<Bytes>::new())
            .unwrap()
    };
    let first = sender.send_request(request("slow"));
    let second = sender.send_request(request("detached"));
    // Both handlers, their owned children, and one detached child must be live.
    wait_count(5);
    drop(first);
    wait_count(3);
    let response = block_on(sender.send_request(request("fast"))).unwrap();
    assert_eq!(response.version(), http::Version::HTTP_2);
    assert_eq!(response.status(), http::StatusCode::OK);
    assert_eq!(
        block_on(response.into_body().collect()).unwrap().to_bytes(),
        "ready"
    );
    wait_count(3);
    drop(second);
    wait_count(1);
    let response = block_on(sender.send_request(request("fast"))).unwrap();
    assert_eq!(response.status(), http::StatusCode::OK);
    assert_eq!(
        block_on(response.into_body().collect()).unwrap().to_bytes(),
        "ready"
    );
    wait_count(1);
    drop(sender);
    server.stop().unwrap();
    let _ = connection_thread.join();
    wait_count(0);
}

const SOURCE: &str = r#"module app.Api.
import std.core.Option.
import std.core.Option.{None, Some}.
import std.http.{Request, Response, Router, Sse, WebSocket}.
import std.http.Sse.Event.
import std.http.Router.{Continue, MiddlewareResult}.
import std.vm.Process.
import std.vm.Message.
import std.vm.Process.{Process, ActorMessage}.
import std.service.Context.
pub fast(request: Request): Response ->
    case request.context() {
        Some(context) -> case context.deadline {
            Some(deadline) -> if {
                deadline.remaining_ns() > 0 and deadline.remaining_ns() <= 500_000_000 -> Response.text("ready", 200);
                _ -> Response.text("invalid deadline clock", 500)
            };
            None -> Response.text("missing deadline", 500)
        };
        None -> Response.text("missing context", 500)
    }.
pub slow(request: Request): Response ->
    let child = Process.spawn[String](Process.entry[String](54));
    Process.sleep(Process.timer(5000)); Response.text("too late", 200).
sum(remaining: Int, total: Int): Int -> if {
    remaining == 0 -> total;
    _ -> sum(remaining - 1, total + remaining)
}.
pub compute(_request: Request): Response ->
    let total = sum(1000000000, 0);
    Response().json({total: total}).
pub spawn_54(): Unit ->
    let message = Process.receive[String](); Unit.
pub spawn_55(): Unit ->
    let parent = Message.unwrap[Process[Int]](Process.receive[Process[Int]]());
    _ <- Process.sleep(Process.timer(5));
    _ <- Process.send[Int](parent, Message.wrap[Int](20));
    _ <- Process.sleep(Process.timer(5));
    Process.send[Int](parent, Message.wrap[Int](22)).
pub mailbox(request: Request): Response ->
    let child = Process.spawn[Process[Int]](Process.entry[Process[Int]](55));
    _ <- Process.send[Process[Int]](child, Message.wrap[Process[Int]](Process.current[Int]()));
    let first = Message.unwrap[Int](Process.receive[Int]());
    let second = Message.unwrap[Int](Process.receive[Int]());
    if {
        request.query("wait") == Some("true") ->
            let _never = Process.receive[Int](); Response.text("unexpected", 500);
        first + second == 42 -> Response.text("answered", 200);
        _ -> Response.text("wrong reply", 500)
    }.
pub end(): Option[Event] -> None.
pub gate(request: Request): MiddlewareResult ->
    if { request.query("slow") == Some("true") -> Process.sleep(Process.timer(5000)); _ -> Unit };
    Continue.
pub router(): Router -> Router().get("/fast", fast).get("/slow", slow).get("/compute", compute)
    .get("/mailbox", mailbox)
    .use(gate).sse("/events", Sse.endpoint().producer(end))
    .websocket("/socket", WebSocket.endpoint()).
"#;

#[test]
fn request_deadlines_bound_body_handlers_and_channel_admission_without_poisoning_owner() {
    let source = serde_json::json!({"path":"src/app/Api.terl", "line": 10, "column":1});
    source_protocol::with_source_manifest_project(
        SOURCE,
        serde_json::json!({
            "handlers": [
                {"method":"GET", "route":"/fast", "module":"app.Api", "function":"fast", "arity":1, "source":source},
                {"method":"GET", "route":"/slow", "module":"app.Api", "function":"slow", "arity":1, "source":source},
                {"method":"GET", "route":"/mailbox", "module":"app.Api", "function":"mailbox", "arity":1, "source":source},
                {"method":"GET", "route":"/compute", "module":"app.Api", "function":"compute", "arity":1, "source":source}
            ],
            "sse": [{"route":"/events", "module":"app.Api", "source":source}],
            "websockets": [{"route":"/socket", "module":"app.Api", "protocol":"", "source":source}]
        }),
        |web| {
            source_protocol::with_source_protocol_connections_timeout(
                web.to_path_buf(),
                500,
                |connect| {
                    let send = |wire: &str| {
                        let mut stream = connect();
                        stream.write_all(wire.as_bytes()).unwrap();
                        let mut reader = std::io::BufReader::new(stream);
                        let mut headers = String::new();
                        loop {
                            let mut line = String::new();
                            let count = reader.read_line(&mut line).unwrap_or_else(|error| {
                                panic!("{wire}: {error}; response so far: {headers}")
                            });
                            assert_ne!(count, 0, "response headers missing: {headers}");
                            headers.push_str(&line);
                            if line == "\r\n" {
                                break;
                            }
                        }
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse().unwrap())
                            })
                            .unwrap_or_else(|| {
                                panic!("finite response must have a body length: {headers}")
                            });
                        let mut body = vec![0; length];
                        reader.read_exact(&mut body).unwrap();
                        headers + &String::from_utf8(body).unwrap()
                    };
                    let fast = "GET /fast HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
                    let mailbox =
                        "GET /mailbox HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
                    assert!(send(mailbox).ends_with("answered"));
                    for (wire, expected) in [
                ("GET /mailbox?wait=true HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", 504),
                ("GET /fast HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 3\r\n\r\na", 408),
                ("GET /slow HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", 504),
                ("GET /compute HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", 504),
                ("GET /events?slow=true HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", 504),
                ("GET /socket?slow=true HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n", 504),
            ] {
                let start = Instant::now();
                let response = send(wire);
                assert!(response.starts_with(&format!("HTTP/1.1 {expected} ")), "{response}");
                assert!(start.elapsed() < Duration::from_secs(4), "deadline did not interrupt parked work");
                let response = send(fast);
                assert!(response.starts_with("HTTP/1.1 200 ") && response.ends_with("ready"), "{response}");
            }
                },
            );
        },
    );
}
