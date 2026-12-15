use super::*;
use terlan_runtime_abi::NativeValue as V;

#[test]
fn channel_factories_are_validated_without_running_request_code() {
    for (factory_name, sse) in [("Sse_factory", true), ("Websocket_factory", false)] {
        let entry = |arity| {
            rec(
                factory_name,
                &[
                    ("path", V::String("/channel/{id:Int}".into())),
                    ("factory", cb(7, arity)),
                    ("middleware", pipeline(vec![], None, 1)),
                    ("response_middleware", pipeline(vec![], None, 2)),
                ],
            )
        };
        let value = rec("Router", &[("entries", V::List(vec![entry(1)]))]);
        let plan = router(&value, admit).unwrap();
        assert!(match plan.routes[0].target {
            RouteTarget::SseFactory(7) => sse,
            RouteTarget::WebSocketFactory(7) => !sse,
            _ => false,
        });
        for arity in [0, 2] {
            let value = rec("Router", &[("entries", V::List(vec![entry(arity)]))]);
            assert!(router(&value, admit).is_err());
        }
    }
}

fn rec(name: &str, fields: &[(&str, V)]) -> V {
    V::Record {
        name: name.into(),
        fields: fields
            .iter()
            .map(|(k, v)| ((*k).into(), v.clone()))
            .collect(),
    }
}
fn tag(name: &str, mut fields: Vec<V>) -> V {
    if matches!(
        (name, fields.len()),
        ("route", 3) | ("sse" | "websocket", 2) | ("fallback", 1)
    ) {
        fields.extend([V::List(vec![]), V::List(vec![])]);
    }
    if matches!(name, "route" | "sse" | "websocket" | "fallback") && fields.len() >= 3 {
        let count = fields.len();
        for (index, arity) in [(count - 2, 1), (count - 1, 2)] {
            let V::List(values) = &fields[index] else {
                continue;
            };
            let stage = (!values.is_empty()).then(|| cb(100 + arity, arity));
            fields[index] = pipeline(values.clone(), stage, arity);
        }
    }
    let (constructor, names): (_, &[&str]) = match name {
        "route" => (
            "Route",
            &[
                "method",
                "path",
                "handler",
                "middleware",
                "response_middleware",
            ],
        ),
        "sse" => (
            "Sse",
            &["path", "endpoint", "middleware", "response_middleware"],
        ),
        "websocket" => (
            "Websocket",
            &["path", "endpoint", "middleware", "response_middleware"],
        ),
        "middleware" => ("Middleware", &["callback"]),
        "response_middleware" => ("Response_middleware", &["callback"]),
        "fallback" => (
            "Fallback",
            &["callback", "middleware", "response_middleware"],
        ),
        "error" => ("Err", &["callback"]),
        "lifecycle" => ("Lifecycle", &["callback"]),
        "shutdown" => ("Shutdown", &["callback"]),
        "overload" => ("Overload", &["policy", "max_pending"]),
        "callbacks" => (
            "Callbacks",
            &["open", "inbound", "writable", "close", "cancellation"],
        ),
        "pairing" => (
            "Pairing",
            &[
                "waiting",
                "first_matched",
                "second_matched",
                "peer_left",
                "inbound",
                "cancellation",
            ],
        ),
        "stateful_pairing" => (
            "Stateful_pairing",
            &[
                "waiting",
                "first_matched",
                "second_matched",
                "peer_left",
                "inbound",
                "cancellation",
            ],
        ),
        "restorable_pairing" => (
            "Restorable_pairing",
            &[
                "waiting",
                "peer_left",
                "identity",
                "room_identity",
                "retention_ms",
                "retained_room_capacity",
                "matched",
                "restored",
                "inbound",
                "cancellation",
            ],
        ),
        _ => (name, &[]),
    };
    V::Record {
        name: constructor.into(),
        fields: names
            .iter()
            .zip(fields)
            .map(|(name, value)| ((*name).into(), value))
            .collect(),
    }
}

fn pipeline(callbacks: Vec<V>, stage: Option<V>, arity: i64) -> V {
    rec(
        if arity == 1 {
            "RequestPipeline"
        } else {
            "ResponsePipeline"
        },
        &[
            ("callbacks", V::List(callbacks)),
            ("execute", V::List(stage.into_iter().collect())),
        ],
    )
}
fn cb(id: i64, arity: i64) -> V {
    V::Tuple(vec![V::Int(id), V::Int(arity)])
}
fn admit(value: &V, arity: usize) -> Result<i64> {
    match value {
        V::Tuple(fields) => match fields.as_slice() {
            [V::Int(id), V::Int(actual)] if *actual == arity as i64 => Ok(*id),
            _ => Err(error("callback arity")),
        },
        _ => Err(error("callback type")),
    }
}
fn sse() -> V {
    rec(
        "Endpoint",
        &[
            ("max_pending_events", 4i64.into()),
            ("max_event_bytes", 1024i64.into()),
            ("keep_alive_ms", Some(50i64).into()),
            (
                "callbacks",
                V::List(vec![rec(
                    "Callbacks",
                    &[
                        ("open", cb(1, 0)),
                        ("event_ready", cb(2, 1)),
                        ("keep_alive", cb(3, 0)),
                        ("drain", cb(4, 0)),
                        ("cancellation", cb(5, 1)),
                    ],
                )]),
            ),
            ("producers", V::List(vec![])),
            ("response_headers", V::List(vec![])),
        ],
    )
}

#[test]
fn sse_source_headers_are_required_and_validated_before_callback_admission() {
    let pairs = vec![
        ("X-Source".to_string(), "first".to_string()),
        ("x-source".to_string(), "second".to_string()),
    ];
    let plan = sse_endpoint(
        &replace(&sse(), "response_headers", pairs.clone().into()),
        admit,
    )
    .unwrap();
    assert_eq!(plan.response_headers(), pairs);
    let mut missing = sse();
    if let V::Record { fields, .. } = &mut missing {
        fields.retain(|(name, _)| name != "response_headers");
    }
    assert!(sse_endpoint(&missing, admit).is_err());
    for invalid in [
        V::Unit,
        V::List(vec![V::Unit]),
        V::List(vec![V::Tuple(vec!["X-Source".into()])]),
        V::List(vec![V::Tuple(vec![V::Int(1), "value".into()])]),
        V::List(vec![V::Tuple(vec!["X-Source".into(), V::Unit])]),
        vec![("X-Source", "bad\r\nheader")].into(),
        vec![("bad name", "value")].into(),
        vec![("Connection", "keep-alive")].into(),
        vec![("Content-Length", "1")].into(),
        vec![("Content-Type", "text/plain")].into(),
        vec![("Transfer-Encoding", "chunked")].into(),
        vec![("Trailer", "X-Source")].into(),
    ] {
        let value = replace(&sse(), "response_headers", invalid);
        assert!(sse_endpoint(&value, |_, _| -> Result<i64> {
            panic!("headers must be rejected before callback admission")
        })
        .is_err());
    }
}
fn websocket(policy: V) -> V {
    rec(
        "Endpoint",
        &[
            ("max_pending_frames", 3i64.into()),
            ("max_frame_bytes", 512i64.into()),
            ("policies", V::List(vec![policy])),
        ],
    )
}
fn router_value(entries: Vec<V>) -> V {
    rec("Router", &[("entries", V::List(entries))])
}
fn replace(value: &V, key: &str, replacement: V) -> V {
    let V::Record { name, fields } = value else {
        panic!("record")
    };
    V::Record {
        name: name.clone(),
        fields: fields
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    if k == key {
                        replacement.clone()
                    } else {
                        v.clone()
                    },
                )
            })
            .collect(),
    }
}

#[test]
fn executed_sse_records_preserve_limits_callback_order_and_optional_keep_alive() {
    let value = sse();
    let plan = sse_endpoint(&value, admit).unwrap();
    assert_eq!(plan.max_pending_events(), 4);
    assert_eq!(plan.max_event_bytes(), 1024);
    assert_eq!(plan.keep_alive_ms(), Some(50));
    assert_eq!(
        sse_endpoint(
            &replace(&value, "keep_alive_ms", Some(i64::MAX).into()),
            admit
        )
        .unwrap()
        .keep_alive_ms(),
        Some(i64::MAX as u64)
    );
    let callbacks = plan.callbacks().unwrap();
    assert_eq!(
        [
            callbacks.open,
            callbacks.event_ready,
            callbacks.keep_alive,
            callbacks.drain,
            callbacks.cancellation
        ],
        [1, 2, 3, 4, 5]
    );
    for none in [None::<i64>.into(), V::Atom("none".into())] {
        let empty = replace(
            &replace(&value, "keep_alive_ms", none),
            "callbacks",
            V::List(vec![]),
        );
        let plan = sse_endpoint(&empty, admit).unwrap();
        assert_eq!(plan.keep_alive_ms(), None);
        assert!(plan.callbacks().is_none());
    }
}

#[test]
fn sse_producer_admission_validates_shape_arity_uniqueness_and_roundtrips() {
    let value = replace(&sse(), "keep_alive_ms", V::Atom("none".into()));
    let V::Record { fields, .. } = &value else {
        panic!("endpoint")
    };
    let V::List(callbacks) = &fields[3].1 else {
        panic!("callbacks")
    };
    let producer = rec("Producer", &[("next", cb(6, 0))]);
    for configured in [vec![], callbacks.clone()] {
        let endpoint = replace(
            &replace(&value, "callbacks", V::List(configured.clone())),
            "producers",
            V::List(vec![producer.clone()]),
        );
        let plan = sse_endpoint(&endpoint, admit).unwrap();
        assert_eq!(plan.producer(), Some(&6));
        assert!(plan.supports_pull_transport());
        assert_eq!(plan.callbacks().is_some(), !configured.is_empty());
        assert_eq!(
            plan.callback(crate::channel_plan::SseEvent::Produce),
            Some(&6)
        );
        let decoded: crate::channel_plan::SseEndpointPlan<i64> =
            serde_json::from_value(serde_json::to_value(&plan).unwrap()).unwrap();
        assert_eq!(plan, decoded);
        assert!(!plan
            .with_keep_alive_ms(10)
            .unwrap()
            .supports_pull_transport());
    }
    for policies in [
        vec![producer.clone(), producer],
        vec![callbacks[0].clone(), callbacks[0].clone()],
        vec![rec("Producer", &[])],
        vec![rec("Producer", &[("next", cb(6, 1))])],
        vec![rec("Producer", &[("next", V::Unit)])],
        vec![rec("Producer", &[("next", cb(6, 0)), ("extra", V::Unit)])],
        vec![rec("Producer", &[("wrong", cb(6, 0))])],
    ] {
        let endpoint = replace(&value, "producers", V::List(policies));
        assert!(sse_endpoint(&endpoint, admit).is_err());
    }
}

#[test]
fn malformed_records_limits_options_and_callback_sets_are_rejected() {
    let value = sse();
    let V::Record { fields, .. } = &value else {
        panic!("record")
    };
    for field in 0..fields.len() {
        let mut missing = fields.clone();
        missing.remove(field);
        assert!(sse_endpoint(
            &V::Record {
                name: "Endpoint".into(),
                fields: missing
            },
            admit
        )
        .is_err());
        let mut duplicate = fields.clone();
        duplicate[field] = fields[(field + 1) % fields.len()].clone();
        assert!(sse_endpoint(
            &V::Record {
                name: "Endpoint".into(),
                fields: duplicate
            },
            admit
        )
        .is_err());
        assert!(sse_endpoint(&replace(&value, &fields[field].0, V::Unit), admit).is_err());
    }
    for limit in [0i64, -1] {
        for key in ["max_pending_events", "max_event_bytes"] {
            assert!(sse_endpoint(&replace(&value, key, limit.into()), admit).is_err());
        }
        assert!(
            sse_endpoint(&replace(&value, "keep_alive_ms", Some(limit).into()), admit).is_err()
        );
    }
    assert!(sse_endpoint(
        &replace(&value, "callbacks", V::List(vec![V::Unit, V::Unit])),
        admit
    )
    .is_err());
    assert!(sse_endpoint(
        &replace(
            &value,
            "keep_alive_ms",
            rec("Some", &[("wrong", 1i64.into())])
        ),
        admit
    )
    .is_err());
    let V::List(callbacks) = &fields[3].1 else {
        panic!("callbacks")
    };
    for (name, arity) in [
        ("open", 0),
        ("event_ready", 1),
        ("keep_alive", 0),
        ("drain", 0),
        ("cancellation", 1),
    ] {
        let invalid = replace(&callbacks[0], name, cb(1, arity + 1));
        assert!(
            sse_endpoint(&replace(&value, "callbacks", V::List(vec![invalid])), admit).is_err()
        );
    }
    assert!(sse_endpoint(&V::Unit, admit).is_err());
}

#[test]
fn websocket_policy_variants_preserve_callbacks_and_recovery_values() {
    let regular = tag(
        "callbacks",
        vec![cb(1, 0), cb(2, 1), cb(3, 0), cb(4, 0), cb(5, 1)],
    );
    let plan = websocket_endpoint(&websocket(regular.clone()), admit).unwrap();
    assert_eq!(plan.max_pending_frames(), 3);
    assert_eq!(plan.max_frame_bytes(), 512);
    assert_eq!(plan.callbacks().unwrap().inbound, 2);
    for (name, arity) in [
        ("pairing", 1),
        ("stateful_pairing", 0),
        ("stateful_pairing", 1),
        ("stateful_pairing", 2),
        ("stateful_pairing", 5),
    ] {
        let policy = tag(
            name,
            vec![
                "waiting".into(),
                "first".into(),
                "second".into(),
                "left".into(),
                cb(6, arity),
                cb(7, 1),
            ],
        );
        if name == "pairing" || arity != 2 {
            assert!(websocket_endpoint(&websocket(policy), admit).is_err());
            continue;
        }
        let plan = websocket_endpoint(&websocket(policy), admit).unwrap();
        let pairing = plan.pairing().unwrap();
        assert_eq!(pairing.waiting, "waiting");
        assert_eq!(pairing.first_matched, "first");
        assert_eq!(pairing.second_matched, "second");
        assert_eq!(pairing.peer_left, "left");
        assert_eq!((pairing.inbound, pairing.cancellation), (6, 7));
        assert!(pairing.restoration.is_none());
    }
    let restoration = tag(
        "restorable_pairing",
        vec![
            cb(1, 0),
            cb(2, 0),
            cb(7, 1),
            cb(8, 1),
            1000i64.into(),
            4i64.into(),
            cb(3, 3),
            cb(4, 5),
            cb(5, 2),
            cb(6, 1),
        ],
    );
    let plan = websocket_endpoint(&websocket(restoration.clone()), admit).unwrap();
    let pairing = plan.pairing().unwrap();
    let recovery = pairing.restoration.as_ref().unwrap();
    assert_eq!(
        (
            recovery.waiting,
            recovery.peer_left,
            recovery.matched,
            recovery.restored
        ),
        (1, 2, 3, 4)
    );
    assert_eq!(recovery.identity, 7);
    for arity in [0, 1, 3, 5] {
        assert!(websocket_endpoint(
            &websocket(replace(&restoration, "inbound", cb(5, arity))),
            admit
        )
        .is_err());
    }
    for arity in [0, 2] {
        assert!(websocket_endpoint(
            &websocket(replace(&restoration, "identity", cb(7, arity))),
            admit
        )
        .is_err());
    }
    assert_eq!(recovery.room_identity, 8);
    for arity in [0, 2, 4, 5] {
        assert!(websocket_endpoint(
            &websocket(replace(&restoration, "matched", cb(3, arity))),
            admit
        )
        .is_err());
    }
    for arity in [0, 2] {
        assert!(websocket_endpoint(
            &websocket(replace(&restoration, "room_identity", cb(8, arity))),
            admit
        )
        .is_err());
    }
    assert_eq!(
        (recovery.retention_ms, recovery.retained_room_capacity),
        (1000, 4)
    );
    for policy in [regular, restoration] {
        let V::Record { name, fields } = &policy else {
            panic!("policy")
        };
        for index in 0..fields.len() {
            let mut fields = fields.clone();
            fields[index].1 = V::Unit;
            assert!(websocket_endpoint(
                &websocket(V::Record {
                    name: name.clone(),
                    fields
                }),
                admit
            )
            .is_err());
        }
        let duplicate = replace(
            &websocket(policy.clone()),
            "policies",
            V::List(vec![policy.clone(), policy]),
        );
        assert!(websocket_endpoint(&duplicate, admit).is_err());
    }
    let empty = replace(&websocket(V::Unit), "policies", V::List(vec![]));
    assert!(websocket_endpoint(&empty, admit)
        .unwrap()
        .callbacks()
        .is_none());
    assert!(websocket_endpoint(&websocket(tag("unknown", vec![])), admit).is_err());
}

#[test]
fn router_groups_preserve_global_and_scoped_middleware_and_channel_targets() {
    let value = router_value(vec![
        tag("middleware", vec![cb(1, 1)]),
        tag("response_middleware", vec![cb(2, 2)]),
        V::Atom("group_start_entry".into()),
        tag("middleware", vec![cb(3, 1)]),
        tag("response_middleware", vec![cb(4, 2)]),
        tag(
            "route",
            vec![
                "GET".into(),
                "/api/users".into(),
                cb(5, 1),
                V::List(vec![cb(3, 1)]),
                V::List(vec![cb(4, 2)]),
            ],
        ),
        tag("fallback", vec![cb(6, 1)]),
        tag("error", vec![cb(7, 1)]),
        V::Atom("group_end_entry".into()),
        tag("sse", vec!["/events".into(), sse()]),
        tag(
            "websocket",
            vec![
                "/socket".into(),
                replace(&websocket(V::Unit), "policies", V::List(vec![])),
            ],
        ),
        tag("fallback", vec![cb(8, 1)]),
    ]);
    let plan = router(&value, admit).unwrap();
    assert_eq!(plan.routes.len(), 3);
    assert_eq!(plan.routes[0].path, "/api/users");
    assert_eq!(plan.routes[0].middleware, [101]);
    assert_eq!(plan.routes[0].response_middleware, [102]);
    assert!(matches!(plan.routes[0].target, RouteTarget::Handler(5)));
    // Path, fallback, and scoped middleware composition are source behavior.
    // Admission must neither invent routes nor prepend callbacks a second time.
    assert!(matches!(plan.routes[1].target, RouteTarget::Sse(_)));
    assert!(matches!(plan.routes[2].target, RouteTarget::WebSocket(_)));
    let fallback = plan.fallback.unwrap();
    assert_eq!(fallback.handler, 8);
    assert!(
        fallback.middleware.is_empty(),
        "root policy is not synthesized"
    );
    assert!(fallback.response_middleware.is_empty());
    assert_eq!(plan.error, None, "group recovery must be lifted by source");
}

#[test]
fn fallback_callbacks_are_explicit_validated_source_values() {
    let fallback = tag(
        "fallback",
        vec![
            cb(1, 1),
            V::List(vec![cb(3, 1), cb(2, 1)]),
            V::List(vec![cb(4, 2)]),
        ],
    );
    let plan = router(
        &router_value(vec![
            tag("middleware", vec![cb(99, 1)]),
            tag("response_middleware", vec![cb(98, 2)]),
            fallback.clone(),
        ]),
        admit,
    )
    .unwrap();
    let admitted = plan.fallback.unwrap();
    assert_eq!(admitted.handler, 1);
    assert_eq!(admitted.middleware, [101]);
    assert_eq!(admitted.response_middleware, [102]);
    for invalid in [
        rec("Fallback", &[("callback", cb(1, 1))]),
        replace(&fallback, "callback", cb(1, 2)),
        replace(&fallback, "middleware", V::Unit),
        replace(&fallback, "middleware", V::List(vec![cb(2, 2)])),
        replace(&fallback, "response_middleware", V::Unit),
        replace(&fallback, "response_middleware", V::List(vec![cb(4, 1)])),
    ] {
        assert!(router(&router_value(vec![invalid]), admit).is_err());
    }
}

#[test]
fn router_error_selection_is_explicit_and_scoped_errors_remain_validated() {
    let group = vec![
        V::Atom("group_start_entry".into()),
        tag("error", vec![cb(7, 1)]),
        V::Atom("group_end_entry".into()),
    ];
    for callback in [3, 7, 9] {
        let mut entries = group.clone();
        entries.push(tag("error", vec![cb(callback, 1)]));
        assert_eq!(
            router(&router_value(entries), admit).unwrap().error,
            Some(callback)
        );
    }
    let mut duplicate = group.clone();
    duplicate.extend([tag("error", vec![cb(7, 1)]), tag("error", vec![cb(9, 1)])]);
    assert!(router(&router_value(duplicate), admit).is_err());
    for invalid in [cb(7, 2), V::Unit] {
        let mut entries = group.clone();
        entries[1] = tag("error", vec![invalid]);
        assert!(router(&router_value(entries), admit).is_err());
    }
    let mut duplicate = group;
    duplicate.insert(2, tag("error", vec![cb(8, 1)]));
    assert!(router(&router_value(duplicate), admit).is_err());
}

#[test]
fn invalid_router_shapes_scopes_and_duplicate_singletons_fail_closed() {
    for entries in [
        vec![V::Atom("group_end_entry".into())],
        vec![V::Atom("group_start_entry".into())],
        vec![tag("route", vec![])],
        vec![V::Tuple(vec![])],
        vec![V::Unit],
        vec![tag("unknown", vec![])],
        vec![tag(
            "overload",
            vec![V::Atom("unknown".into()), 1i64.into()],
        )],
        vec![tag("overload", vec![V::Atom("queue".into()), 0i64.into()])],
    ] {
        assert!(router(&router_value(entries), admit).is_err());
    }
    for tag_name in ["fallback", "error", "lifecycle"] {
        let entry = tag(tag_name, vec![cb(1, 1)]);
        assert!(router(&router_value(vec![entry.clone(), entry]), admit).is_err());
    }
    let overload = tag("overload", vec![V::Atom("reject".into()), 3i64.into()]);
    let plan = router(
        &router_value(vec![overload.clone(), tag("lifecycle", vec![cb(9, 1)])]),
        admit,
    )
    .unwrap();
    assert_eq!(plan.overload, Some(("reject".into(), 3)));
    assert_eq!(plan.lifecycle, Some(9));
    assert!(router(
        &router_value(vec![overload.clone(), overload.clone()]),
        admit
    )
    .is_err());
    assert!(router(
        &router_value(vec![
            V::Atom("group_start_entry".into()),
            overload,
            V::Atom("group_end_entry".into())
        ]),
        admit
    )
    .is_err());
    let nested = vec![V::Atom("group_start_entry".into()); 64];
    assert!(router(&router_value(nested), admit).is_err());
}

#[test]
fn scoped_route_callbacks_are_source_values_and_validated_for_every_target() {
    let targets = [
        tag("route", vec!["GET".into(), "/api/users".into(), cb(1, 1)]),
        tag("sse", vec!["/api/events".into(), sse()]),
        tag(
            "websocket",
            vec![
                "/api/socket".into(),
                replace(&websocket(V::Unit), "policies", V::List(vec![])),
            ],
        ),
    ];
    for target in targets {
        let decode = |entry| {
            router(
                &router_value(vec![
                    V::Atom("group_start_entry".into()),
                    tag("middleware", vec![cb(99, 1)]),
                    tag("response_middleware", vec![cb(98, 2)]),
                    entry,
                    V::Atom("group_end_entry".into()),
                ]),
                admit,
            )
        };
        let plan = decode(target.clone()).unwrap();
        assert!(
            plan.routes[0].middleware.is_empty(),
            "admission must not infer source policy"
        );
        assert!(plan.routes[0].response_middleware.is_empty());
        let scoped = replace(
            &replace(
                &target,
                "middleware",
                pipeline(vec![cb(4, 1), cb(3, 1)], Some(cb(7, 1)), 1),
            ),
            "response_middleware",
            pipeline(vec![cb(6, 2), cb(5, 2)], Some(cb(8, 2)), 2),
        );
        let plan = decode(scoped.clone()).unwrap();
        assert_eq!(plan.routes[0].middleware, [7]);
        assert_eq!(plan.routes[0].response_middleware, [8]);
        for (key, wrong_arity) in [("middleware", 2), ("response_middleware", 1)] {
            for value in [
                V::Unit,
                V::Tuple(vec![]),
                V::List(vec![cb(1, wrong_arity)]),
                V::List(vec![V::Unit]),
                pipeline(vec![cb(1, wrong_arity)], None, 3 - wrong_arity),
                pipeline(vec![], Some(cb(1, wrong_arity)), 3 - wrong_arity),
                replace(
                    &pipeline(vec![], None, 3 - wrong_arity),
                    "execute",
                    V::List(vec![cb(1, 3 - wrong_arity), cb(2, 3 - wrong_arity)]),
                ),
            ] {
                assert!(decode(replace(&scoped, key, value)).is_err(), "{key}");
            }
        }
    }
    let legacy = rec(
        "Route",
        &[
            ("method", "GET".into()),
            ("path", "/old".into()),
            ("handler", cb(1, 1)),
        ],
    );
    assert!(router(&router_value(vec![legacy]), admit).is_err());
}

#[test]
fn constructor_field_identity_is_checked_independently_of_storage_order() {
    let entry = tag("route", vec!["GET".into(), "/checked".into(), cb(1, 1)]);
    let V::Record { name, fields } = entry else {
        panic!("constructor")
    };
    let mut reversed = fields.clone();
    reversed.reverse();
    let plan = router(
        &router_value(vec![V::Record {
            name: name.clone(),
            fields: reversed,
        }]),
        admit,
    )
    .unwrap();
    assert_eq!(plan.routes[0].method, "GET");
    assert_eq!(plan.routes[0].path, "/checked");
    for index in 0..fields.len() {
        let mut wrong = fields.clone();
        wrong[index].0 = "unknown".into();
        assert!(router(
            &router_value(vec![V::Record {
                name: name.clone(),
                fields: wrong
            }]),
            admit
        )
        .is_err());
        let mut duplicate = fields.clone();
        duplicate[index] = fields[(index + 1) % fields.len()].clone();
        assert!(router(
            &router_value(vec![V::Record {
                name: name.clone(),
                fields: duplicate
            }]),
            admit
        )
        .is_err());
    }
    for invalid in [
        V::Tuple(vec![
            V::Atom("route".into()),
            "GET".into(),
            "/checked".into(),
            cb(1, 1),
        ]),
        rec("Group_end_entry", &[("extra", V::Unit)]),
        rec("Group_start_entry", &[("extra", V::Unit)]),
        rec("Group_start", &[("prefix", "/legacy".into())]),
        V::Atom("group_end".into()),
    ] {
        assert!(router(&router_value(vec![invalid]), admit).is_err());
    }
    let nested = router_value(vec![
        rec("Group_start_entry", &[]),
        rec("Group_start_entry", &[]),
        tag("route", vec!["GET".into(), "/source/path".into(), cb(1, 1)]),
        rec("Group_end_entry", &[]),
        rec("Group_end_entry", &[]),
    ]);
    assert_eq!(
        router(&nested, admit).unwrap().routes[0].path,
        "/source/path"
    );
}

#[test]
fn shutdown_requires_one_zero_argument_callback_on_the_root() {
    let entry = tag("shutdown", vec![cb(7, 0)]);
    let plan = router(&router_value(vec![entry.clone()]), admit).unwrap();
    assert_eq!(plan.shutdown, Some(7));
    for entries in [
        vec![entry.clone(), entry.clone()],
        vec![tag("shutdown", vec![cb(7, 1)])],
        vec![
            V::Atom("group_start_entry".into()),
            entry,
            V::Atom("group_end_entry".into()),
        ],
    ] {
        assert!(router(&router_value(entries), admit).is_err());
    }
}
