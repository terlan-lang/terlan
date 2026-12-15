//! Exercise real TLS flow control and count source callbacks, independently of socket reads.
use super::*;
use std::net::TcpStream;
use tungstenite::{client, Message};

type Connection = StreamOwned<ClientConnection, TcpStream>;
const SIZE: usize = 32768;
const FRAMES: usize = 1024;

#[test]
fn stalled_readers_bound_sse_and_websocket_production() {
    // The test application appends one byte per callback. Scope file access to a subprocess.
    if std::env::var("TERLAN_TEST_STREAM_PRESSURE").as_deref() != Ok("1") {
        let name = concat!(
            module_path!(),
            "::stalled_readers_bound_sse_and_websocket_production"
        );
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                name.strip_prefix("terlan::").unwrap(),
                "--nocapture",
            ])
            .env("TERLAN_TEST_STREAM_PRESSURE", "1")
            .env("TERLAN_SERVE_TRUSTED_HOST_CAPABILITIES", "1");
        let output = terlan_process_owner::ProcessControl::new(Duration::from_secs(180))
            .capture_stdout_result(&mut command, 1_048_576, |_| Ok(()))
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        println!("{log}");
        assert!(
            output.outcome.is_ok() && log.contains("1 passed; 0 failed"),
            "{:?}",
            output.outcome
        );
        return;
    }
    let files = crate::support::test_fs::TestDirectory::new("serve", "stream-pressure");
    let sse = files.join("events");
    let ws = files.join("replies");
    let closed = files.join("cancelled");
    let source = r#"module app.Api.
import std.core.Option.
import std.core.Option.Some.
import std.http.{Router, Response, Request, Sse, WebSocket}.
import std.http.Sse.Event.
import std.io.File.
pub idle(): Unit -> Unit.
pub ignore(_text: String): Unit -> Unit.
pub cancel(_text: String): Unit ->
    let _written = File.append_text($CLOSED, "x"); Unit.
pub payload(): String -> "$DATA".
pub produce(): Option[Event] ->
    let _written = File.append_text($EVENTS, "x");
    Some(Sse.data(payload())).
pub reply(frame: String): String ->
    let _written = File.append_text($REPLIES, "x");
    frame + payload().
pub healthy(_request: Request): Response -> Response.text("healthy", 200).
pub router(): Router ->
    Router().overload(Atom["reject"], 1).get("/health", healthy)
        .sse("/events", Sse.endpoint(1, 65536).producer(produce).callbacks(idle, ignore, idle, idle, cancel))
        .websocket("/socket", WebSocket.endpoint(2, 65536).paired_callbacks(
            "waiting", "first", "second", "left", reply, ignore)).
"#
        .replace("$DATA", &"x".repeat(SIZE))
        .replace("$EVENTS", &format!("{sse:?}"))
        .replace("$REPLIES", &format!("{ws:?}"))
        .replace("$CLOSED", &format!("{closed:?}"));
    let location = serde_json::json!({"path":"src/app/Api.terl","line":18,"column":1});
    source_protocol::with_source_manifest_project(
        &source,
        serde_json::json!({
            "handlers":[{"route":"/health","module":"app.Api","method":"GET","function":"healthy","arity":1,"source":location}],
            "sse":[{"route":"/events","module":"app.Api","source":location}],
            "websockets":[{"route":"/socket","module":"app.Api","protocol":"pressure.v1","source":location}]
        }),
        |web| {
            source_protocol::with_source_protocol_connections_policy(
                web.to_owned(),
                30000,
                true,
                |connect| {
                    let healthy = || {
                        let mut peer = connect();
                        peer.write_all(
                            b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                        )
                        .unwrap();
                        let mut response = String::new();
                        peer.read_to_string(&mut response).unwrap();
                        assert!(
                            response.starts_with("HTTP/1.1 200") && response.contains("healthy"),
                            "{response}"
                        );
                    };
                    let limited = || -> Connection {
                        let stream = connect();
                        socket2::SockRef::from(&stream.sock)
                            .set_recv_buffer_size(SIZE)
                            .unwrap();
                        stream
                    };
                    let mut reader = limited();
                    reader
                        .write_all(
                            b"GET /events HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                        )
                        .unwrap();
                    let mut prefix = [0; 512];
                    reader.read_exact(&mut prefix).unwrap();
                    assert!(String::from_utf8_lossy(&prefix).contains("data: "));
                    let count = plateau(&sse, healthy);
                    let mut buffer = vec![0; SIZE];
                    for _ in 0..count + 2 {
                        reader.read_exact(&mut buffer).unwrap();
                        if produced(&sse) > count {
                            break;
                        }
                    }
                    assert!(produced(&sse) > count, "SSE did not resume");
                    drop(reader);
                    healthy();

                    let open = || client("wss://localhost/socket", limited()).unwrap().0;
                    let mut socket = open();
                    assert_eq!(socket.read().unwrap(), Message::text("waiting"));
                    for index in 0..FRAMES {
                        socket.write(Message::text(format!("{index}:"))).unwrap();
                    }
                    socket.flush().unwrap();
                    let count = plateau(&ws, healthy);
                    let payload = "x".repeat(SIZE);
                    for index in 0..count + 2 {
                        assert_eq!(
                            socket.read().unwrap(),
                            Message::text(format!("{index}:{payload}"))
                        );
                    }
                    assert!(produced(&ws) > count, "WebSocket did not resume");
                    drop(socket);
                    healthy();
                    let mut replacement = open();
                    assert_eq!(replacement.read().unwrap(), Message::text("waiting"));
                    replacement.close(None).unwrap();
                    wait_for(|| produced(&closed) == 1, "SSE cancellation");
                },
            );
        },
    );
}

fn produced(path: &Path) -> usize {
    std::fs::metadata(path).map_or(0, |info| info.len() as usize)
}

fn wait_for(mut ready: impl FnMut() -> bool, what: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn plateau(path: &Path, healthy: impl Fn()) -> usize {
    let mut previous = 0;
    let mut quiet = Instant::now();
    wait_for(
        || {
            let count = produced(path);
            assert!(
                count < FRAMES,
                "producer exhausted the test budget without backpressure"
            );
            if previous != count {
                previous = count;
                quiet = Instant::now();
            }
            count > 0 && quiet.elapsed() >= Duration::from_millis(500)
        },
        "source production to pause",
    );
    healthy();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(produced(path), previous);
    println!(
        "{:?} paused at {previous} callbacks while another request completed",
        path.file_name()
    );
    previous
}
