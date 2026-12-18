use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Log {
    events: Mutex<Vec<Value>>,
    reject: &'static str,
}

// Inspect exact constructor names and field order before comparing the
// resulting events to the public tagged tuples in Router.terl.
fn public_event(value: Value) -> Value {
    let Value::Record { name, fields } = value else {
        return value;
    };
    let (tag, keys): (&str, &[&str]) = match name.as_str() {
        "Worker_start" => ("worker_start", &["process"]),
        "Channel_bind" => ("channel_bind", &["process", "stream"]),
        "Channel_unbind" => ("channel_unbind", &["process", "stream", "reason"]),
        "Request_start" => ("request_start", &["process", "method", "path"]),
        "Request_end" => ("request_end", &["process", "method", "path", "outcome"]),
        "Response" => ("response", &["status"]),
        "Err" => ("error", &["message"]),
        "Shutdown_handoff" => ("shutdown_handoff", &["mode", "active_handlers"]),
        _ => panic!("unexpected constructor {name}"),
    };
    assert!(fields
        .iter()
        .map(|(key, _)| key.as_str())
        .eq(keys.iter().copied()));
    let mut values = vec![atom(tag)];
    values.extend(fields.into_iter().map(|(_, value)| public_event(value)));
    Value::Tuple(values)
}

impl Observer for Log {
    fn invoke(&self, event: Value) -> Result<Decision, ServiceError> {
        let event = public_event(event);
        let Value::Tuple(fields) = &event else {
            panic!("missing event tag")
        };
        let reject = fields[0] == atom(self.reject);
        self.events.lock().unwrap().push(event);
        Ok(if reject {
            Decision::Reject("refused".into())
        } else {
            Decision::Allow
        })
    }
}

#[test]
fn policy_decisions_have_closed_shapes() {
    assert_eq!(decision(&atom("lifecycle_allow")).unwrap(), Decision::Allow);
    assert_eq!(
        decision(&Value::Record {
            name: "Lifecycle_allow".into(),
            fields: vec![]
        })
        .unwrap(),
        Decision::Allow
    );
    assert_eq!(
        decision(&variant("Reject", [("reason", "reason".into())])).unwrap(),
        Decision::Reject("reason".into())
    );
    for value in [
        Value::Bool(true),
        atom("reject"),
        variant("Reject", [("reason", Value::Int(3))]),
        variant("Reject", [("unrelated", "reason".into())]),
        variant("Reject", []),
        (atom("reject"), 3_i64).into(),
        (atom("allow"), "reason").into(),
    ] {
        let error = decision(&value).unwrap_err();
        assert_eq!(error.code(), "serve.lifecycle");
        assert_eq!(
            error.to_string(),
            "error[serve.lifecycle]: expected LifecycleAllow or {reject, String}"
        );
    }
}

#[test]
fn rejected_transitions_never_acquire_the_rejected_resource() {
    for (reject, count) in [
        ("worker_start", 1),
        ("channel_bind", 2),
        ("request_start", 4),
    ] {
        let log = Arc::new(Log {
            reject,
            ..Log::default()
        });
        let result =
            Channel::bind(log.clone(), 42, 7).and_then(|binding| binding.start("POST", "/"));
        let error = result.err().expect("transition must be rejected");
        assert_eq!(error.code(), "serve.lifecycle.rejected");
        assert_eq!(
            error.to_string(),
            "error[serve.lifecycle.rejected]: refused"
        );
        let events = log.events.lock().unwrap();
        assert_eq!(events.len(), count);
        if count == 4 {
            assert_eq!(
                events[3],
                (atom("channel_unbind"), 42_i64, 7_i64, atom("killed")).into()
            );
        }
    }
}

#[test]
fn callback_failure_keeps_its_own_code_instead_of_becoming_a_rejection() {
    struct FailingObserver;
    impl Observer for FailingObserver {
        fn invoke(&self, _: Value) -> Result<Decision, ServiceError> {
            Err("error[serve.callback]: no active generation".into())
        }
    }

    let error = Channel::bind(Arc::new(FailingObserver), 42, 7)
        .err()
        .expect("worker startup must fail");
    assert_eq!(error.code(), "serve.callback");
    assert_eq!(
        error.to_string(),
        "error[serve.callback]: no active generation"
    );
}

#[test]
fn shutdown_reports_live_handlers_before_the_final_unbind() {
    let log = Arc::new(Log::default());
    let channel = Channel::bind(log.clone(), 42, 7).unwrap();
    let first = channel.start("GET", "/health").unwrap();
    let second = channel.start("GET", "/error").unwrap();
    handoff(&*log, ShutdownMode::Drain, 1);
    channel.finish(&Ok(()));
    drop(channel);
    let response = http::Response::builder().status(500).body(()).unwrap();
    first.finish(&response);
    second.finish(&crate::request_pipeline::error_response(
        http::StatusCode::INTERNAL_SERVER_ERROR,
        "handler failed".into(),
    ));
    assert_eq!(
        *log.events.lock().unwrap(),
        vec![
            Value::from((atom("worker_start"), 42_i64)),
            (atom("channel_bind"), 42_i64, 7_i64).into(),
            (atom("request_start"), 42_i64, "GET", "/health").into(),
            (atom("request_start"), 42_i64, "GET", "/error").into(),
            (atom("shutdown_handoff"), atom("drain"), 1_i64).into(),
            (
                atom("request_end"),
                42_i64,
                "GET",
                "/health",
                Value::from((atom("response"), 500_i64))
            )
                .into(),
            (
                atom("request_end"),
                42_i64,
                "GET",
                "/error",
                Value::from((atom("error"), "handler failed"))
            )
                .into(),
            (atom("channel_unbind"), 42_i64, 7_i64, atom("normal")).into(),
        ]
    );
}

#[test]
fn cancellation_and_observer_failure_do_not_skip_release() {
    let log = Arc::new(Log {
        reject: "request_end",
        ..Log::default()
    });
    let channel = Channel::bind(log.clone(), 42, 7).unwrap();
    let request = channel.start("GET", "/").unwrap();
    handoff(&*log, ShutdownMode::Immediate, 1);
    channel.finish(&Err("disconnected".into()));
    drop(channel);
    drop(request);
    let events = log.events.lock().unwrap();
    assert_eq!(events.len(), 6);
    assert_eq!(
        events[3],
        (atom("shutdown_handoff"), atom("immediate"), 1_i64).into()
    );
    assert_eq!(
        events[4],
        (
            atom("request_end"),
            42_i64,
            "GET",
            "/",
            Value::from((atom("error"), "request cancelled"))
        )
            .into()
    );
    assert_eq!(
        events[5],
        (
            atom("channel_unbind"),
            42_i64,
            7_i64,
            Value::from((atom("error"), "disconnected"))
        )
            .into()
    );
}
