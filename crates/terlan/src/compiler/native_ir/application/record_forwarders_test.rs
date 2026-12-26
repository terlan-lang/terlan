//! Resolution shares the original terminal and leaves unproven edges alone.
use super::{resolve_forwarders, rewrite, CoreExpr, DirectForwarder, RecordForwarder};
use std::collections::HashMap;

#[test]
fn forwarding_graph_shares_terminals_and_excludes_unseeded_paths() {
    let mut declarations = HashMap::new();
    let mut insert = |module: &str, name: &str, arity, value| {
        declarations.insert((module.to_owned(), name.to_owned(), arity), value);
    };
    insert(
        "app.Values",
        "wrap",
        1,
        DirectForwarder::Record(RecordForwarder {
            record: "app.Values.Boxed".into(),
            fields: vec![("item".into(), true)],
            result: None,
        }),
    );
    insert("app.Other", "wrap", 1, DirectForwarder::Identity);
    let call = |name: &str| DirectForwarder::Call(name.to_owned());
    insert("app.Main", "wrap", 1, call("app.Values.wrap"));
    insert("app.Main", "wrap", 2, call("app.Values.wrap"));
    insert("app.Main", "missing", 1, call("absent"));
    insert("app.Main", "first", 1, call("second"));
    insert("app.Main", "second", 1, call("first"));
    insert("app.Main", "blocked", 1, call("second"));
    let mut tail = "wrap".to_owned();
    for i in 0..384 {
        let name = format!("relay{i}");
        insert("app.Main", &name, 1, call(&tail));
        tail = name;
    }
    insert("app.Main", "shared", 1, call(&tail));
    let resolved = resolve_forwarders(&declarations);
    assert_eq!(resolved.len(), 388);
    let terminal = resolved[&("app.Values", "wrap", 1)];
    for name in ["wrap", "relay0", "relay383", "shared"] {
        assert!(std::ptr::eq(terminal, resolved[&("app.Main", name, 1)]));
    }
    for (name, arity) in [
        ("wrap", 2),
        ("missing", 1),
        ("first", 1),
        ("second", 1),
        ("blocked", 1),
    ] {
        assert!(!resolved.contains_key(&("app.Main", name, arity)));
    }
    let apply = |name: &str, arg| CoreExpr::Call {
        function: name.into(),
        type_args: vec![],
        args: vec![arg],
    };
    let input = CoreExpr::Var("payload".into());
    let mut body = apply("shared", apply("app.Other.wrap", input.clone()));
    rewrite(&mut body, "app.Main", &resolved);
    let CoreExpr::RecordConstruct { name, fields } = body else {
        panic!("expected a record")
    };
    assert_eq!(name, "app.Values.Boxed");
    assert_eq!(fields[0].value, input);
}
