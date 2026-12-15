use super::*;

#[test]
fn source_request_round_trip_retains_metadata_without_actor_impersonation() {
    for supplied in [false, true] {
        let mut original = request();
        if !supplied {
            original.context = None;
        }
        let descriptor = request_descriptor(original, Projection::Complete);
        let admitted = request_from_descriptor(descriptor.clone(), "test").unwrap();
        assert_eq!(
            request_descriptor(admitted, Projection::Complete),
            descriptor
        );
    }
    let mut original = request();
    original.context.as_mut().unwrap().actor_id = Some("fixture-actor".into());
    let admitted = request_from_descriptor(
        request_descriptor(original, Projection::Complete),
        "test-host",
    )
    .unwrap();
    let context = admitted.context.unwrap();
    assert_eq!(context.service, "test-host");
    assert!(context.actor_id.is_none());
}

#[test]
fn source_request_rejects_malformed_pairs_context_and_duplicate_fields() {
    let mut bad = request();
    bad.context.as_mut().unwrap().deadline_ns = Some(-1);
    assert!(
        request_from_descriptor(request_descriptor(bad, Projection::Complete), "test").is_err()
    );
    let mut bad = request();
    bad.context
        .as_mut()
        .unwrap()
        .trace
        .as_mut()
        .unwrap()
        .trace_id = "invalid".into();
    assert!(
        request_from_descriptor(request_descriptor(bad, Projection::Complete), "test").is_err()
    );
    for duplicate in [false, true] {
        let NativeValue::Record { name, mut fields } =
            request_descriptor(request(), Projection::Complete)
        else {
            panic!("record");
        };
        if duplicate {
            fields[1] = fields[0].clone();
        } else {
            fields
                .iter_mut()
                .find(|(name, _)| name == "params")
                .unwrap()
                .1 = NativeValue::List(vec![NativeValue::Tuple(vec!["one".into()])]);
        }
        assert!(request_from_descriptor(NativeValue::Record { name, fields }, "test").is_err());
    }
}

fn request() -> RequestParts {
    RequestParts {
        method: "POST".into(),
        path: "/items".into(),
        body: "body".into(),
        body_file_path: "/tmp/body".into(),
        query_string: "key=value".into(),
        params: vec![("id".into(), "42".into())],
        headers: vec![("x-test".into(), "header".into())],
        cookies: vec!["session=cookie".into()],
        context: Some(context("request-1")),
    }
}

fn context(id: &str) -> terlan_service_foundation::RequestContext {
    terlan_service_foundation::RequestContext {
        deadline_ns: Some(123_000_000),
        service: "test".into(),
        request_id: id.into(),
        connection_id: "connection-1".into(),
        route_id: "/items/:id".into(),
        handler_id: "items.show".into(),
        release_id: "release-1".into(),
        actor_id: None,
        source: terlan_service_foundation::SourceIdentity {
            module: "items".into(),
            function: "show".into(),
            file: "items.terl".into(),
            line: 42,
        },
        trace: Some(terlan_service_foundation::TraceContext {
            version: 0,
            trace_id: "11111111111111111111111111111111".into(),
            parent_span_id: "2222222222222222".into(),
            sampled: true,
        }),
    }
}

#[test]
fn request_context_is_an_owned_projected_snapshot() {
    let first = crate::Request::new("").with_context(context("first"));
    let second = crate::Request::new("").with_context(context("second"));
    assert_eq!(
        first.clone().into_parts().context.unwrap().request_id,
        "first"
    );
    assert_eq!(
        second.clone().into_parts().context.unwrap().request_id,
        "second"
    );
    assert!(crate::Request::new("").into_parts().context.is_none());
    let NativeValue::Record {
        fields: context_fields,
        ..
    } = context_descriptor(context("deadline"))
    else {
        panic!("context")
    };
    assert_eq!(context_fields[8].0, "deadline");
    let monotonic_ns = 123_000_000_i64;
    assert_eq!(
        context_fields[8].1,
        NativeValue::from(Some(native_record!(Deadline, { monotonic_ns })))
    );
    let NativeValue::Record { fields, .. } =
        request_descriptor(first.into_parts(), Projection::Complete)
    else {
        panic!("request")
    };
    assert_eq!(
        fields[8].1,
        NativeValue::from(Some(context_descriptor(context("first"))))
    );
    let NativeValue::Record { fields, .. } =
        request_descriptor(second.into_parts(), Projection::empty())
    else {
        panic!("request")
    };
    assert_eq!(fields[8].1, NativeValue::from(None::<NativeValue>));
}

#[test]
fn every_projection_selects_only_its_field_and_preserves_record_shape() {
    let NativeValue::Record {
        fields: complete, ..
    } = request_descriptor(request(), Projection::Complete)
    else {
        panic!()
    };
    let NativeValue::Record { fields: empty, .. } =
        request_descriptor(request(), Projection::empty())
    else {
        panic!()
    };
    assert_eq!(
        complete
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        [
            "method",
            "path",
            "params",
            "body",
            "query_string",
            "headers",
            "cookies",
            "body_file_path",
            "context"
        ]
    );
    for mask in 0..512_u16 {
        let NativeValue::Record { name, fields } =
            request_descriptor(request(), Projection::Fields(mask << 1))
        else {
            panic!()
        };
        assert_eq!(name, "Request");
        for index in 0..9 {
            let expected = if mask & (1 << index) != 0 {
                &complete[index]
            } else {
                &empty[index]
            };
            assert_eq!(&fields[index], expected, "mask {mask} field {index}");
        }
    }
}

#[test]
fn source_tuple_preserves_the_public_pattern_head_order() {
    let NativeValue::Tuple(fields) = source_request_tuple(request()) else {
        panic!()
    };
    assert_eq!(
        fields,
        vec![
            NativeValue::Atom("request".into()),
            "POST".into(),
            "/items".into(),
            string_map(vec![("id".into(), "42".into())]),
            "body".into(),
            "key=value".into(),
            string_map(vec![("key".into(), "value".into())]),
            string_map(vec![("x-test".into(), "header".into())]),
            string_map(vec![("session".into(), "cookie".into())]),
            "/tmp/body".into(),
        ]
    );
}

#[test]
fn legacy_tuple_decodes_query_without_discarding_the_original_text() {
    let mut input = request();
    let raw = "key=first&key=last&empty&space=a+b&bad=%FF&eq=a=b";
    input.query_string = raw.into();
    let NativeValue::Tuple(fields) = source_request_tuple(input) else {
        panic!("request tuple");
    };
    assert_eq!(fields[5], raw.into());
    assert_eq!(
        fields[6],
        NativeValue::Map(vec![
            ("key".into(), "first".into()),
            ("key".into(), "last".into()),
            ("empty".into(), "".into()),
            ("space".into(), "a b".into()),
            ("bad".into(), "\u{fffd}".into()),
            ("eq".into(), "a=b".into()),
        ])
    );
}

#[test]
fn records_preserve_duplicate_cookies_while_tuple_maps_keep_first_values() {
    let groups: Vec<String> = vec![
        "sid=first; empty=; sid=shadowed; SID=upper; empty=later".into(),
        "".into(),
        "sid=later-header".into(),
    ];
    let expected: NativeValue = groups.clone().into();
    let mut input = request();
    input.cookies = groups.clone();
    let NativeValue::Record { fields, .. } = request_descriptor(input, Projection::Complete) else {
        panic!("request record")
    };
    assert_eq!(fields[6].1, expected);
    let mut input = request();
    input.cookies = groups;
    let NativeValue::Tuple(fields) = source_request_tuple(input) else {
        panic!("request tuple")
    };
    assert_eq!(
        fields[8],
        string_map(vec![
            ("sid".into(), "first".into()),
            ("empty".into(), "".into()),
            ("SID".into(), "upper".into()),
        ])
    );
    assert_eq!(first_cookie_map(vec![]), NativeValue::Map(vec![]));
}

#[test]
fn legacy_tuple_never_promotes_later_headers_when_first_is_empty_or_absent() {
    for groups in [
        vec![],
        vec!["".into()],
        vec!["".into(), "sid=later".into()],
        vec!["invalid".into(), "sid=later".into()],
    ] {
        let mut input = request();
        input.cookies = groups;
        let NativeValue::Tuple(fields) = source_request_tuple(input) else {
            panic!("request tuple")
        };
        assert_eq!(fields[8], NativeValue::Map(vec![]));
    }
}

#[test]
fn all_record_metadata_preserves_order_duplicates_and_empty_values() {
    let pairs = vec![
        ("key".into(), "first".into()),
        ("key".into(), "".into()),
        ("KEY".into(), "different".into()),
        ("key".into(), "last".into()),
    ];
    let mut input = request();
    input.params = pairs.clone();
    input.query_string = "key=first&key=&KEY=different&key=last".into();
    input.headers = pairs.clone();
    input.cookies = vec!["key=first; key=; KEY=different; key=last".into()];
    let expected: NativeValue = pairs.into();
    let NativeValue::Record { fields, .. } = request_descriptor(input, Projection::Complete) else {
        panic!("request record")
    };
    assert_eq!(
        fields[6].1,
        vec!["key=first; key=; KEY=different; key=last"].into()
    );
    assert_eq!(fields[4].1, "key=first&key=&KEY=different&key=last".into());
    for index in [2, 5] {
        assert_eq!(fields[index].1, expected);
    }
}

#[test]
fn projection_overflow_fails_closed_including_large_machine_word_indexes() {
    for field in [16, 32, usize::MAX] {
        let mut projection = Projection::empty();
        assert!(!projection.requires(field));
        projection.include(field);
        assert_eq!(projection, Projection::Complete);
        assert!(projection.requires(field));
    }
    let mut projection = Projection::empty();
    projection.include(15);
    assert!(projection.requires(15));
    assert!(!projection.requires(14));
    let mut complete = Projection::Complete;
    complete.include(1);
    complete.include(usize::MAX);
    assert_eq!(complete, Projection::Complete);
}
