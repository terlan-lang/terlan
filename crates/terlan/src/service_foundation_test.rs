use super::*;

pub(crate) fn context_fixture(id: &str) -> RequestContext {
    let mut context = next_request_context(
        RequestContextDescriptor {
            service: "context-test",
            route: "/work",
            module: "app.Api",
            function: "work",
            release_id: "release-test",
            source_file: "src/app/Api.terl",
            source_line: 1,
        },
        Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
    );
    context.request_id = id.to_owned();
    context.deadline_ns = Some(12345);
    context
}

#[test]
fn interleaved_context_futures_restore_the_caller_after_every_poll() {
    use std::task::{Context, Poll, Waker};
    let outer_work = RequestWorkScope::default();
    let _outer = RequestContextScope::enter_with_work(
        Some(context_fixture("outer")),
        Some(outer_work.clone()),
    );
    let make = |id: &'static str| {
        let mut polls = 0;
        let work = RequestWorkScope::default();
        with_request_context_and_work(
            Some(context_fixture(id)),
            Some(work.clone()),
            std::future::poll_fn(move |_| {
                assert_eq!(current_request_context().unwrap().request_id, id);
                assert_eq!(current_request_work(), Some(work.clone()));
                polls += 1;
                if polls == 1 {
                    Poll::Pending
                } else {
                    Poll::Ready(id)
                }
            }),
        )
    };
    let mut first = std::pin::pin!(make("first"));
    let mut second = std::pin::pin!(make("second"));
    let mut cx = Context::from_waker(Waker::noop());
    use std::future::Future;
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert_eq!(current_request_context().unwrap().request_id, "outer");
    assert_eq!(current_request_work(), Some(outer_work.clone()));
    assert!(second.as_mut().poll(&mut cx).is_pending());
    assert_eq!(current_request_context().unwrap().request_id, "outer");
    assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready("first"));
    assert_eq!(second.as_mut().poll(&mut cx), Poll::Ready("second"));
    assert_eq!(current_request_context().unwrap().request_id, "outer");
    let mut absent = std::pin::pin!(with_request_context(None, async {
        assert!(current_request_context().is_none());
        assert!(current_request_work().is_none());
    }));
    assert!(absent.as_mut().poll(&mut cx).is_ready());
    assert_eq!(current_request_context().unwrap().request_id, "outer");
    assert_eq!(current_request_work(), Some(outer_work));
}

#[test]
fn malformed_traceparent_is_absent_and_scope_restores() {
    let context = next_request_context(
        RequestContextDescriptor {
            service: "registry",
            route: "/packages/:name",
            module: "Registry",
            function: "show",
            release_id: "release-1",
            source_file: "src/Registry.terl",
            source_line: 12,
        },
        Some("malformed"),
    );
    assert!(context.trace.is_none());
    {
        let _scope = RequestContextScope::enter(context);
        assert!(REQUEST_CONTEXT.with(|current| current.borrow().is_some()));
    }
    assert!(REQUEST_CONTEXT.with(|current| current.borrow().is_none()));
}

#[test]
fn context_wrapper_keeps_large_handler_state_out_of_protocol_poll_frames() {
    use std::future::{poll_fn, Future};
    use std::task::{Context, Poll, Waker};
    let payload = [7_u8; 64 * 1024];
    let handler = poll_fn(move |_| {
        std::hint::black_box(&payload);
        assert_eq!(
            current_request_context().unwrap().request_id,
            "large-handler"
        );
        Poll::Ready(payload[0])
    });
    assert!(std::mem::size_of_val(&handler) >= 64 * 1024);
    let wrapped = with_request_context(Some(context_fixture("large-handler")), handler);
    assert!(
        std::mem::size_of_val(&wrapped) < 4096,
        "request wrappers must not embed large handler futures in every protocol layer"
    );
    let mut wrapped = std::pin::pin!(wrapped);
    assert_eq!(
        wrapped
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(7)
    );
    assert!(current_request_context().is_none());
}
