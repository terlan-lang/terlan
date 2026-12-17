use super::*;
use terlan_runtime_abi::NativeValue as Value;

fn matched(router: &Router<Value>, method: RouteMethod, path: &str) -> RouteDispatch<Value> {
    let RouterOutcome::Matched(route) = router.dispatch(method, path).unwrap() else {
        panic!("no route for {path}")
    };
    *route
}

#[test]
fn request_dispatch_matches_transport_selection_before_router_fallback() {
    let declarations = [
        (RouteMethod::Get, "/api/current", "exact"),
        (RouteMethod::Head, "/api/*", "head"),
        (RouteMethod::Get, "/item/{id:Int}", "typed"),
        (RouteMethod::Get, "/files/*", "files"),
        (RouteMethod::Post, "/submit", "post"),
    ];
    let mut router = Router::new().fallback(Value::from("fallback"));
    for (method, path, handler) in declarations {
        router = router.route(method, path, Value::from(handler)).unwrap();
    }
    for (method, path) in [
        (RouteMethod::Head, "/api/current"),
        (RouteMethod::Head, "/item/42"),
        (RouteMethod::Head, "/files/a%252Fb"),
        (RouteMethod::Get, "/api/current"),
        (RouteMethod::Post, "/submit"),
        (RouteMethod::Head, "/submit"),
        (RouteMethod::Options, "/item/42"),
        (RouteMethod::Head, "/missing"),
        (RouteMethod::Head, "/item/not-an-int"),
    ] {
        let expected = select_route(&declarations, method.as_str(), path, |(method, path, _)| {
            (method.as_str(), path)
        });
        let RouterOutcome::Matched(actual) = router.dispatch_request(method, path).unwrap() else {
            panic!("router has a fallback");
        };
        if let Some(expected) = expected {
            assert_eq!(actual.method, expected.route.0);
            assert_eq!(actual.route_pattern, expected.route.1);
            assert_eq!(actual.target, RouteTarget::Handler(expected.route.2.into()));
            assert_eq!(actual.route_params, expected.params);
        } else {
            assert_eq!(actual.method, method);
            assert_eq!(actual.target, RouteTarget::Handler("fallback".into()));
            assert!(actual.route_params.is_empty());
        }
    }
    // Manifest-bound dispatch must still reject implicit method substitution.
    assert_eq!(
        matched(&router, RouteMethod::Head, "/item/42").target,
        RouteTarget::Handler("fallback".into())
    );
    let no_fallback = Router::new().get("/item", Value::from("get")).unwrap();
    assert_eq!(
        no_fallback.dispatch(RouteMethod::Head, "/item").unwrap(),
        RouterOutcome::NotFound
    );
    assert_eq!(
        no_fallback
            .dispatch_request(RouteMethod::Head, "/missing")
            .unwrap(),
        RouterOutcome::NotFound
    );
}

#[test]
fn deployment_routes_preserve_handler_and_channel_targets() {
    use crate::source_descriptor::{
        Route as SourceRoute, RouteTarget as SourceTarget, Router as SourceRouter,
    };
    let sse = SseEndpointPlan::<Value>::new(4, 1024)
        .unwrap()
        .with_keep_alive_ms(250)
        .unwrap();
    let websocket = WebSocketEndpointPlan::<Value>::new(8, 2048).unwrap();
    let routes = [
        ("/health", SourceTarget::Handler("health".into())),
        ("/assets/app.js", SourceTarget::Handler("asset".into())),
        ("/events", SourceTarget::Sse(sse.clone())),
        ("/socket", SourceTarget::WebSocket(websocket.clone())),
    ]
    .into_iter()
    .map(|(path, target)| SourceRoute {
        method: "GET".into(),
        path: path.into(),
        target,
        middleware: vec!["authorize".into()],
        response_middleware: vec!["secure".into()],
    })
    .collect();
    let router = SourceRouter {
        routes,
        ..SourceRouter::default()
    }
    .into_routing_table()
    .unwrap();
    for (path, target) in [
        ("/health", RouteTarget::Handler("health".into())),
        ("/assets/app.js", RouteTarget::Handler("asset".into())),
        ("/events", RouteTarget::SseEndpoint(sse)),
        ("/socket", RouteTarget::WebSocketEndpoint(websocket)),
    ] {
        let route = matched(&router, RouteMethod::Get, path);
        assert_eq!(route.target, target);
        assert_eq!(route.middleware, vec![Value::from("authorize")]);
        assert_eq!(route.response_middleware, vec![Value::from("secure")]);
        assert_eq!(
            router.dispatch(RouteMethod::Post, path).unwrap(),
            RouterOutcome::NotFound,
            "channel admission must not invent methods"
        );
    }
    assert_eq!(
        router.dispatch(RouteMethod::Get, "/missing").unwrap(),
        RouterOutcome::NotFound
    );
}

#[test]
fn dispatch_uses_shared_precedence_independent_of_registration_order() {
    let declarations = ["/api/*", "/api/:id", "/api/status", "/api/nested/*", "*"];
    for reverse in [false, true] {
        let mut paths = declarations.to_vec();
        if reverse {
            paths.reverse();
        }
        let mut router = Router::new().fallback("fallback".into());
        for path in paths {
            router = router.get(path, path.into()).unwrap();
        }
        for (path, pattern) in [
            ("/api/status", "/api/status"),
            ("/api/item", "/api/:id"),
            ("/api", "/api/*"),
            ("/api/deep/path", "/api/*"),
            ("/api/nested/path", "/api/nested/*"),
            ("/api2/path", "*"),
        ] {
            let route = matched(&router, RouteMethod::Get, path);
            assert_eq!(route.route_pattern, pattern);
            assert_eq!(route.target, RouteTarget::Handler(pattern.into()));
        }
        assert_eq!(
            matched(&router, RouteMethod::Post, "/api/status").target,
            RouteTarget::Handler("fallback".into())
        );
    }
}

#[test]
fn typed_captures_suffixes_and_wildcards_decode_once() {
    let router = Router::new()
        .get("/int/{id:Int}", "int".into())
        .unwrap()
        .get("/bool/{flag:Bool}", "bool".into())
        .unwrap()
        .get("/text/{value:String}", "text".into())
        .unwrap()
        .get("/file/:name.json", "file".into())
        .unwrap()
        .get("/rest/*", "rest".into())
        .unwrap();
    for (path, name, value) in [
        ("/int/%34%32", "id", "42"),
        ("/int/-9223372036854775808", "id", "-9223372036854775808"),
        ("/bool/true", "flag", "true"),
        ("/bool/%66alse", "flag", "false"),
        ("/text/caf%C3%A9", "value", "caf\u{e9}"),
        ("/file/a%252Fb+c.json", "name", "a%2Fb+c"),
        ("/rest/a%2Fb/c", "*", "a/b/c"),
        ("/rest", "*", ""),
    ] {
        assert_eq!(
            matched(&router, RouteMethod::Get, path).route_params,
            vec![(name.into(), value.into())],
            "{path}"
        );
    }
    for path in [
        "/int/NaN",
        "/int/9223372036854775808",
        "/bool/TRUE",
        "/bool/1",
        "/text/%FF",
        "/file/.json",
        "/file/a.xml",
        "/rest/%FF",
    ] {
        assert_eq!(
            router.dispatch(RouteMethod::Get, path).unwrap(),
            RouterOutcome::NotFound,
            "{path}"
        );
    }
}

#[test]
fn admission_rejects_ambiguous_and_malformed_routes_without_mutating_snapshots() {
    let router = Router::<Value>::new()
        .get("/users/:id", "first".into())
        .unwrap();
    for path in ["/users/:name", "/users/{name:String}", "/users/{id:Int}"] {
        assert!(router.clone().get(path, "second".into()).is_err());
    }
    for path in [
        "relative",
        "/users/{id}",
        "/users/{id:Float}",
        "/users/:Id",
        "/users/:id:x",
        "/users/*/tail",
        "/../private",
        "/users//tail",
    ] {
        assert!(
            Router::<Value>::new().get(path, "bad".into()).is_err(),
            "{path}"
        );
    }
    let extended = router
        .clone()
        .route(RouteMethod::Post, "/users/:id", "post".into())
        .unwrap();
    assert_eq!(
        router.dispatch(RouteMethod::Post, "/users/1").unwrap(),
        RouterOutcome::NotFound
    );
    assert_eq!(
        matched(&extended, RouteMethod::Post, "/users/1").target,
        RouteTarget::Handler("post".into())
    );
    for path in ["*", "relative", "/../secret", "/users//1"] {
        assert!(router.dispatch(RouteMethod::Get, path).is_err(), "{path}");
    }
    assert!(Router::<Value>::new()
        .get("*", "one".into())
        .unwrap()
        .get("/*", "two".into())
        .is_err());
}

#[test]
fn middleware_short_circuit_retains_scope_and_decoded_params() {
    let router = Router::<Value>::new()
        .scoped_target(
            RouteMethod::Get,
            "/items/{id:Int}",
            RouteTarget::Handler("handler".into()),
            vec!["outer".into(), "inner".into(), "unreachable".into()],
            vec!["response".into(), "inner-response".into()],
        )
        .unwrap();
    let response = Value::Record {
        name: "Response".into(),
        fields: vec![],
    };
    let mut invoked = Vec::new();
    let result = router
        .dispatch_with_typed_middleware(RouteMethod::Get, "/items/%34%32", |callback, _| {
            invoked.push(callback.clone());
            Ok(if callback == &Value::from("outer") {
                Value::Atom("continue".into())
            } else {
                Value::Record {
                    name: "Respond".into(),
                    fields: vec![("response".into(), response.clone())],
                }
            })
        })
        .unwrap();
    assert_eq!(invoked, vec![Value::from("outer"), Value::from("inner")]);
    let RouterOutcome::ShortCircuited(result) = result else {
        panic!("short circuit")
    };
    assert_eq!(result.response, response);
    assert_eq!(result.route_params, vec![("id".into(), "42".into())]);
    assert_eq!(
        result.response_middleware,
        vec![Value::from("response"), Value::from("inner-response")]
    );
}

#[test]
fn middleware_uses_closed_source_contract_not_legacy_tuples() {
    let response = Value::Record {
        name: "Response".into(),
        fields: vec![],
    };
    for value in [
        Value::Unit,
        Value::Tuple(vec![Value::Atom("continue".into())]),
        Value::Record {
            name: "Continue".into(),
            fields: vec![("extra".into(), Value::Unit)],
        },
        Value::Record {
            name: "Respond".into(),
            fields: vec![],
        },
        Value::Record {
            name: "Respond".into(),
            fields: vec![("response".into(), Value::Unit)],
        },
        Value::Record {
            name: "Respond".into(),
            fields: vec![
                ("response".into(), response.clone()),
                ("response".into(), response),
            ],
        },
    ] {
        assert!(MiddlewareResult::from_value(value).is_err());
    }
}

#[test]
fn source_table_admission_preserves_root_policy_and_rejects_unsupported_policy() {
    use crate::source_descriptor::{
        Route as SourceRoute, RouteTarget as SourceTarget, Router as SourceRouter,
    };
    let plan = SourceRouter {
        routes: vec![SourceRoute {
            method: "GET".into(),
            path: "/api/*".into(),
            target: SourceTarget::Handler(Value::from("handler")),
            middleware: vec!["outer".into(), "inner".into()],
            response_middleware: vec!["outer-response".into(), "inner-response".into()],
        }],
        fallback: Some(Fallback {
            handler: "fallback".into(),
            middleware: vec!["fallback-request".into()],
            response_middleware: vec!["fallback-response".into()],
        }),
        error: Some("recover".into()),
        lifecycle: Some("observe".into()),
        ..SourceRouter::default()
    };
    let router = plan.into_routing_table().unwrap();
    assert_eq!(router.lifecycle_callback(), Some(&Value::from("observe")));
    let route = matched(&router, RouteMethod::Get, "/api/missing");
    assert_eq!(
        route.middleware,
        vec![Value::from("outer"), Value::from("inner")]
    );
    assert_eq!(
        route.response_middleware,
        vec![Value::from("outer-response"), Value::from("inner-response")]
    );
    assert_eq!(router.error_handler(), Some(&Value::from("recover")));
    let fallback = matched(&router, RouteMethod::Get, "/elsewhere");
    assert_eq!(fallback.target, RouteTarget::Handler("fallback".into()));
    assert_eq!(fallback.middleware, vec![Value::from("fallback-request")]);
    assert_eq!(
        fallback.response_middleware,
        vec![Value::from("fallback-response")]
    );
    for (name, policy) in [
        ("reject", OverloadPolicy::Reject),
        ("queue", OverloadPolicy::Queue),
    ] {
        let plan = SourceRouter::<Value> {
            overload: Some((name.into(), 2)),
            ..SourceRouter::default()
        };
        assert_eq!(
            plan.into_routing_table().unwrap().overload_config(),
            Some(OverloadConfig::new(policy, 2).unwrap())
        );
    }
    for plan in [
        SourceRouter::<Value> {
            overload: Some(("reject".into(), 0)),
            ..SourceRouter::default()
        },
        SourceRouter {
            overload: Some(("spill".into(), 1)),
            ..SourceRouter::default()
        },
    ] {
        assert!(plan.into_routing_table().is_err());
    }
}
