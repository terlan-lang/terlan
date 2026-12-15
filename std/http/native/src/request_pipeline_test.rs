use super::*;
use std::cell::{Cell, RefCell};
use std::io;
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Waker};

use futures_util::stream;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::Frame;

use crate::callback_test_support::{ready, Executor};
use crate::channel_plan::{WebSocketEndpointPlan, WebSocketEvent};
use crate::request_ingress::RequestBodyFile;
use crate::websocket::callbacks::WebSocketCallbacks;
use crate::websocket::session::Session;

type Socket = WebSocketCallbacks<Executor<WebSocketEvent>>;

struct Sse {
    reasons: Rc<RefCell<Vec<String>>>,
    fail: bool,
}

impl SseCancellation for Sse {
    fn cancel(&mut self, reason: String) -> Result<(), crate::ServiceError> {
        self.reasons.borrow_mut().push(reason);
        if self.fail {
            Err("cleanup error".into())
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
struct App {
    gate: Option<crate::routing::Admission>,
    file: bool,
    route_error: bool,
    suspend_result: RefCell<Option<Result<Option<Response<Bytes>>, String>>>,
    park: bool,
    immediate_error: bool,
    channel: RefCell<Option<Channel<Socket, Sse>>>,
    calls: RefCell<Vec<&'static str>>,
    body: RefCell<Option<String>>,
    upload: RefCell<Option<String>>,
    expire_on_handle: Option<Rc<Cell<bool>>>,
    deadline: Cell<Option<i64>>,
}

impl Application for App {
    type WebSocket = Socket;
    type Sse = Sse;

    fn admission(&self, _: &str, _: &str) -> Result<Option<crate::routing::Admission>, String> {
        Ok(self.gate.clone())
    }

    fn requires_file_body(&self, method: &str, path: &str) -> Result<bool, String> {
        assert_eq!(method, "POST");
        assert!(path == "/handler" || path.is_empty());
        self.calls.borrow_mut().push("route");
        if self.route_error {
            Err("route error".into())
        } else {
            Ok(self.file)
        }
    }

    async fn handle_suspendable(
        &self,
        request: &Request<String>,
    ) -> Result<Option<Response<Bytes>>, String> {
        self.calls.borrow_mut().push("suspendable");
        self.deadline.set(
            request
                .extensions()
                .get::<RequestDeadline>()
                .map(|value| value.0),
        );
        *self.body.borrow_mut() = Some(request.body().clone());
        if let Some(upload) = request.extensions().get::<RequestBodyFile>() {
            assert!(Path::new(upload.path()).exists());
            *self.upload.borrow_mut() = Some(upload.path().to_owned());
        }
        if self.park {
            std::future::pending::<()>().await;
        }
        self.suspend_result.borrow_mut().take().unwrap_or(Ok(None))
    }

    fn handle(
        &self,
        _: Request<String>,
        channel: &mut Option<Channel<Socket, Sse>>,
    ) -> Result<Response<Bytes>, String> {
        self.calls.borrow_mut().push("immediate");
        *channel = self.channel.borrow_mut().take();
        if let Some(expired) = &self.expire_on_handle {
            expired.set(true);
        }
        if self.immediate_error {
            Err("handler error".into())
        } else {
            Ok(Response::new(Bytes::from_static(b"immediate")))
        }
    }
}

fn request(body: &'static [u8]) -> Request<Full<Bytes>> {
    Request::builder()
        .method("POST")
        .uri("/handler?q=1")
        .body(Full::new(Bytes::from_static(body)))
        .unwrap()
}

fn expiration(flag: &Cell<bool>) -> impl Future<Output = ()> + '_ {
    std::future::poll_fn(move |_| {
        if flag.get() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
}

#[test]
fn queue_deadline_releases_waiter_and_cancellation_releases_active_request() {
    use crate::routing::{OverloadConfig, OverloadPolicy, Router};
    let gate = Router::<terlan_runtime_abi::NativeValue>::new()
        .overload(OverloadConfig::new(OverloadPolicy::Queue, 1).unwrap())
        .unwrap()
        .admission();
    let busy = App {
        gate: gate.clone(),
        park: true,
        ..App::default()
    };
    let next = App {
        gate,
        ..App::default()
    };
    let mut cx = Context::from_waker(Waker::noop());
    let mut active = Box::pin(handle(&busy, request(b""), 8, None, None));
    assert!(active.as_mut().poll(&mut cx).is_pending());
    let expired = Cell::new(false);
    let mut queued = Box::pin(handle_until(
        &next,
        request(b""),
        8,
        None,
        None,
        expiration(&expired),
    ));
    assert!(queued.as_mut().poll(&mut cx).is_pending());
    check(
        ready(handle(&next, request(b""), 8, None, None)),
        StatusCode::SERVICE_UNAVAILABLE,
        "Server overloaded",
    );
    expired.set(true);
    check(
        ready(queued),
        StatusCode::GATEWAY_TIMEOUT,
        "Request admission deadline exceeded",
    );
    let mut replacement = Box::pin(handle(&next, request(b""), 8, None, None));
    assert!(replacement.as_mut().poll(&mut cx).is_pending());
    assert!(next.calls.borrow().is_empty());
    drop(active);
    check(ready(replacement), StatusCode::OK, "immediate");
}

#[test]
fn deadline_drops_incomplete_bodies_and_uploads_before_application_execution() {
    use futures_util::StreamExt;
    for file in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let app = App {
            file,
            ..App::default()
        };
        let expired = Cell::new(false);
        let body = StreamBody::new(
            stream::iter([Ok::<_, io::Error>(Frame::data(Bytes::from_static(b"abc")))])
                .chain(stream::pending()),
        );
        let mut future = pin!(handle_until(
            &app,
            request(b"").map(|_| body),
            3,
            Some(root.path()),
            None,
            expiration(&expired)
        ));
        assert!(future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        expired.set(true);
        check(
            ready(future),
            StatusCode::REQUEST_TIMEOUT,
            "Request body deadline exceeded",
        );
        assert_eq!(*app.calls.borrow(), ["route"]);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

#[test]
fn execution_deadline_releases_parked_upload_and_later_requests_still_run() {
    let root = tempfile::tempdir().unwrap();
    let app = App {
        file: true,
        park: true,
        ..App::default()
    };
    let expired = Cell::new(false);
    let mut future = pin!(handle_until(
        &app,
        request(b"abc"),
        3,
        Some(root.path()),
        None,
        expiration(&expired)
    ));
    assert!(future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert!(Path::new(app.upload.borrow().as_ref().unwrap()).exists());
    expired.set(true);
    check(
        ready(future),
        StatusCode::GATEWAY_TIMEOUT,
        "Request execution deadline exceeded",
    );
    assert!(!Path::new(app.upload.borrow().as_ref().unwrap()).exists());
    check(
        ready(handle_until(
            &App::default(),
            request(b""),
            0,
            None,
            None,
            std::future::pending(),
        )),
        StatusCode::OK,
        "immediate",
    );
}

#[test]
fn expired_admission_cancels_channels_before_transport_handoff() {
    let expired = Rc::new(Cell::new(false));
    let reasons = Rc::new(RefCell::new(Vec::new()));
    for channel in [
        Channel::Sse(Sse {
            reasons: Rc::clone(&reasons),
            fail: false,
        }),
        Channel::WebSocket(socket(false)),
    ] {
        expired.set(false);
        let slot = UpgradeSlot::default();
        let app = App {
            channel: RefCell::new(Some(channel)),
            expire_on_handle: Some(Rc::clone(&expired)),
            ..App::default()
        };
        check(
            ready(handle_until(
                &app,
                request(b""),
                0,
                None,
                Some(&slot),
                expiration(&expired),
            )),
            StatusCode::GATEWAY_TIMEOUT,
            "Request execution deadline exceeded",
        );
        assert!(slot.take().is_none());
    }
    assert_eq!(*reasons.borrow(), ["Request execution deadline exceeded"]);
}

#[test]
fn expiration_wins_against_an_already_ready_body() {
    let app = App::default();
    check(
        ready(handle_until(
            &app,
            request(b""),
            0,
            None,
            None,
            std::future::ready(()),
        )),
        StatusCode::REQUEST_TIMEOUT,
        "Request body deadline exceeded",
    );
    assert_eq!(*app.calls.borrow(), ["route"]);
}

#[test]
fn host_deadline_survives_text_and_file_body_ingress() {
    let root = tempfile::tempdir().unwrap();
    for file in [false, true] {
        let app = App {
            file,
            ..App::default()
        };
        let mut input = request(b"abc");
        input.extensions_mut().insert(RequestDeadline(1234));
        check(
            ready(handle_until(
                &app,
                input,
                3,
                Some(root.path()),
                None,
                std::future::pending(),
            )),
            StatusCode::OK,
            "immediate",
        );
        assert_eq!(app.deadline.get(), Some(1234));
    }
}

fn check(response: Response<ResponseBody>, status: StatusCode, expected: &str) {
    assert_eq!(response.status(), status);
    if status != StatusCode::OK {
        assert_eq!(
            response.headers()[http::header::CONTENT_TYPE],
            "text/plain; charset=utf-8"
        );
    }
    let bytes = ready(response.into_body().collect()).unwrap().to_bytes();
    assert_eq!(std::str::from_utf8(&bytes).unwrap(), expected);
}

fn socket(fail: bool) -> Socket {
    let executor = Executor {
        cancel_error: fail,
        ..Executor::default()
    };
    WebSocketCallbacks::open(
        executor,
        Session::open(WebSocketEndpointPlan::new(2, 64).unwrap()),
    )
    .unwrap()
}

#[test]
fn declared_overflow_precedes_route_resolution_and_body_polling() {
    let app = App {
        route_error: true,
        ..App::default()
    };
    let body = StreamBody::new(stream::poll_fn(
        |_| -> std::task::Poll<Option<Result<Frame<Bytes>, io::Error>>> {
            panic!("rejected request must not poll body")
        },
    ));
    let mut oversized = request(b"").map(|_| body);
    oversized
        .headers_mut()
        .insert("content-length", "9".parse().unwrap());
    check(
        ready(handle(&app, oversized, 8, None, None)),
        StatusCode::PAYLOAD_TOO_LARGE,
        "request body exceeds 8 bytes",
    );
    assert!(app.calls.borrow().is_empty());
    let mut request = request(b"12345");
    request
        .headers_mut()
        .insert("content-length", "5".parse().unwrap());
    check(
        ready(handle(&app, request, 4, None, None)),
        StatusCode::PAYLOAD_TOO_LARGE,
        "request body exceeds 4 bytes",
    );
    assert!(app.calls.borrow().is_empty());
}

#[test]
fn route_upload_configuration_and_body_errors_precede_handler_execution() {
    for (app, body, status, message) in [
        (
            App {
                route_error: true,
                ..App::default()
            },
            b"".as_slice(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "route error",
        ),
        (
            App {
                file: true,
                ..App::default()
            },
            b"",
            StatusCode::SERVICE_UNAVAILABLE,
            "TERLAN_SERVE_UPLOAD_ROOT is required for file-backed request bodies",
        ),
        (
            App::default(),
            b"12345",
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body exceeds 4 bytes",
        ),
    ] {
        check(
            ready(handle(&app, request(body), 4, None, None)),
            status,
            message,
        );
        assert_eq!(*app.calls.borrow(), ["route"]);
    }
}

#[test]
fn immediate_and_suspendable_dispatch_preserve_response_and_do_not_double_execute() {
    let app = App::default();
    check(
        ready(handle(&app, request(b"payload"), 7, None, None)),
        StatusCode::OK,
        "immediate",
    );
    assert_eq!(app.body.borrow().as_deref(), Some("payload"));
    assert_eq!(*app.calls.borrow(), ["route", "suspendable", "immediate"]);
    for result in [
        Ok(Some(Response::new(Bytes::from_static(b"suspended")))),
        Err("suspension error".into()),
    ] {
        let failed = result.is_err();
        let app = App {
            suspend_result: RefCell::new(Some(result)),
            ..App::default()
        };
        check(
            ready(handle(&app, request(b""), 0, None, None)),
            if failed {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::OK
            },
            if failed {
                "suspension error"
            } else {
                "suspended"
            },
        );
        assert_eq!(*app.calls.borrow(), ["route", "suspendable"]);
    }
    let app = App {
        immediate_error: true,
        ..App::default()
    };
    check(
        ready(handle(&app, request(b""), 0, None, None)),
        StatusCode::INTERNAL_SERVER_ERROR,
        "handler error",
    );
}

#[test]
fn multipart_spools_only_for_configured_upload_roots_and_exact_media_types() {
    let root = tempfile::tempdir().unwrap();
    for (media, configured, spooled) in [
        ("Multipart/Form-Data; boundary=abc", true, true),
        ("multipart/form-datax; boundary=abc", true, false),
        ("multipart/form-data; boundary=abc", false, false),
        ("application/json", true, false),
    ] {
        let app = App::default();
        let mut input = request(b"\xff\0");
        input
            .headers_mut()
            .insert(http::header::CONTENT_TYPE, media.parse().unwrap());
        let response = ready(handle(
            &app,
            input,
            2,
            configured.then_some(root.path()),
            None,
        ));
        if spooled {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(app.body.borrow().as_deref(), Some(""));
            assert!(!Path::new(app.upload.borrow().as_ref().unwrap()).exists());
        } else {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert!(app.upload.borrow().is_none());
        }
    }
}

#[test]
fn upload_lifetime_ends_on_handler_completion_error_and_cancellation() {
    let root = tempfile::tempdir().unwrap();
    for immediate_error in [false, true] {
        let app = App {
            file: true,
            immediate_error,
            ..App::default()
        };
        let response = ready(handle(&app, request(b"\xff\0"), 2, Some(root.path()), None));
        assert_eq!(
            response.status(),
            if immediate_error {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::OK
            }
        );
        assert_eq!(app.body.borrow().as_deref(), Some(""));
        assert!(!Path::new(app.upload.borrow().as_ref().unwrap()).exists());
    }
    let app = App {
        file: true,
        park: true,
        ..App::default()
    };
    {
        let mut future = pin!(handle(&app, request(b"abc"), 3, Some(root.path()), None));
        assert!(future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert!(Path::new(app.upload.borrow().as_ref().unwrap()).exists());
    }
    assert!(!Path::new(app.upload.borrow().as_ref().unwrap()).exists());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn sse_rejection_or_handler_error_cancels_once_and_preserves_cleanup_failure() {
    for immediate_error in [false, true] {
        for fail in [false, true] {
            let reasons = Rc::new(RefCell::new(Vec::new()));
            let app = App {
                immediate_error,
                channel: RefCell::new(Some(Channel::Sse(Sse {
                    reasons: Rc::clone(&reasons),
                    fail,
                }))),
                ..App::default()
            };
            let reason = if immediate_error {
                "handler error"
            } else {
                "error[serve_http.upgrade_adapter_missing]: maintained async Hyper adapter is required for SSE"
            };
            let expected = if fail {
                format!("{reason}; cancellation failed: cleanup error")
            } else {
                reason.into()
            };
            check(
                ready(handle(&app, request(b""), 0, None, None)),
                if immediate_error {
                    StatusCode::INTERNAL_SERVER_ERROR
                } else {
                    StatusCode::NOT_IMPLEMENTED
                },
                &expected,
            );
            assert_eq!(*reasons.borrow(), [reason]);
        }
    }
}

#[test]
fn websocket_handoff_requires_transport_and_cleans_up_handler_failure() {
    for fail in [false, true] {
        let app = App {
            channel: RefCell::new(Some(Channel::WebSocket(socket(fail)))),
            ..App::default()
        };
        let response = ready(handle(&app, request(b""), 0, None, None));
        assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
        let message = ready(response.into_body().collect()).unwrap().to_bytes();
        assert!(
            std::str::from_utf8(&message)
                .unwrap()
                .contains("cancellation failed")
                == fail
        );
        let app = App {
            immediate_error: true,
            channel: RefCell::new(Some(Channel::WebSocket(socket(fail)))),
            ..App::default()
        };
        check(
            ready(handle(&app, request(b""), 0, None, None)),
            StatusCode::INTERNAL_SERVER_ERROR,
            if fail {
                "handler error; cancellation failed: cancel failed"
            } else {
                "handler error"
            },
        );
    }
    for uri in ["/handler?q=1", "example.com:80"] {
        let slot = UpgradeSlot::default();
        let app = App {
            channel: RefCell::new(Some(Channel::WebSocket(socket(false)))),
            ..App::default()
        };
        let mut request = request(b"");
        *request.uri_mut() = uri.parse().unwrap();
        check(
            ready(handle(&app, request, 0, None, Some(&slot))),
            StatusCode::OK,
            "immediate",
        );
        assert!(slot.take().is_some());
    }
}

struct ChannelApp {
    app: App,
    fail: bool,
}

impl Application for ChannelApp {
    type WebSocket = Socket;
    type Sse = Sse;

    fn requires_file_body(&self, method: &str, path: &str) -> Result<bool, String> {
        self.app.requires_file_body(method, path)
    }

    async fn handle_channel(
        &self,
        request: &Request<String>,
        channel: &mut Option<Channel<Socket, Sse>>,
    ) -> Result<Option<Response<Bytes>>, String> {
        self.app.calls.borrow_mut().push("channel");
        assert_eq!(request.body(), "payload");
        *channel = self.app.channel.borrow_mut().take();
        if self.fail {
            Err("admission failed".into())
        } else {
            Ok(Some(Response::new(Bytes::from_static(b"channel response"))))
        }
    }

    async fn handle_suspendable(
        &self,
        _: &Request<String>,
    ) -> Result<Option<Response<Bytes>>, String> {
        panic!("admitted channel must not enter ordinary handler dispatch")
    }

    fn handle(
        &self,
        _: Request<String>,
        _: &mut Option<Channel<Socket, Sse>>,
    ) -> Result<Response<Bytes>, String> {
        panic!("admitted channel must not enter synchronous dispatch")
    }
}

#[test]
fn async_channel_admission_reuses_handoff_and_never_replays_ordinary_dispatch() {
    let app = ChannelApp {
        app: App::default(),
        fail: false,
    };
    check(
        ready(handle(&app, request(b"payload"), 7, None, None)),
        StatusCode::OK,
        "channel response",
    );
    assert_eq!(*app.app.calls.borrow(), ["route", "channel"]);
    for fail in [false, true] {
        for cleanup_fails in [false, true] {
            let reasons = Rc::new(RefCell::new(Vec::new()));
            let app = ChannelApp {
                app: App {
                    channel: RefCell::new(Some(Channel::Sse(Sse {
                        reasons: Rc::clone(&reasons),
                        fail: cleanup_fails,
                    }))),
                    ..App::default()
                },
                fail,
            };
            let response = ready(handle(&app, request(b"payload"), 7, None, None));
            assert_eq!(
                response.status(),
                if fail {
                    StatusCode::BAD_GATEWAY
                } else {
                    StatusCode::NOT_IMPLEMENTED
                }
            );
            let body = ready(response.into_body().collect()).unwrap().to_bytes();
            let body = std::str::from_utf8(&body).unwrap();
            assert!(
                body.contains(if fail {
                    "admission failed"
                } else {
                    "upgrade_adapter_missing"
                }),
                "{body}"
            );
            assert_eq!(body.contains("cleanup error"), cleanup_fails, "{body}");
            assert_eq!(reasons.borrow().len(), 1);
            assert_eq!(*app.app.calls.borrow(), ["route", "channel"]);
        }
    }
    let app = ChannelApp {
        app: App::default(),
        fail: true,
    };
    check(
        ready(handle(&app, request(b"payload"), 7, None, None)),
        StatusCode::BAD_GATEWAY,
        "admission failed",
    );
}
