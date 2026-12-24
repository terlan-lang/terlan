use super::*;

#[test]
fn lowers_primitive_test_assertions_without_std_runtime_calls() {
    let cases = [
        (
            "assert",
            vec![CoreExpr::Var("condition".to_string())],
            CoreExpr::Var("condition".to_string()),
        ),
        (
            "assert_true",
            vec![CoreExpr::Var("condition".to_string())],
            CoreExpr::Var("condition".to_string()),
        ),
        (
            "assert_false",
            vec![CoreExpr::Var("condition".to_string())],
            CoreExpr::UnaryOp {
                operator: "not".to_string(),
                operand: Box::new(CoreExpr::Var("condition".to_string())),
            },
        ),
        ("fail", Vec::new(), CoreExpr::Atom("false".to_string())),
    ];

    for (function, mut args, expected) in cases {
        assert_eq!(test_assertion_expr(function, &mut args), Some(expected));
        assert!(args.is_empty());
    }
}

#[test]
fn lowers_test_comparison_assertions_without_std_runtime_calls() {
    let mut args = vec![CoreExpr::Int(1), CoreExpr::Int(2)];
    assert_eq!(
        test_assertion_expr("assert_not_equal", &mut args),
        Some(CoreExpr::BinaryOp {
            operator: "!=".to_string(),
            left: Box::new(CoreExpr::Int(1)),
            right: Box::new(CoreExpr::Int(2)),
        })
    );
    assert!(args.is_empty());
}

#[test]
fn leaves_unknown_or_malformed_test_calls_for_admission_diagnostics() {
    let mut args = vec![CoreExpr::Atom("true".to_string())];
    assert_eq!(test_assertion_expr("assert_equal", &mut args), None);
    assert_eq!(args, vec![CoreExpr::Atom("true".to_string())]);
}

#[test]
fn final_normalization_never_guesses_a_receiver_provider_by_name() {
    let mut expression = CoreExpr::RemoteCall {
        module: "__receiver__".to_string(),
        function: "validate".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("portfolio".to_string())],
    };
    normalize_remote_expr(&mut expression, RemoteCallPhase::Final, &|_, _| None);

    assert!(matches!(
        expression,
        CoreExpr::RemoteCall { module, function, .. }
            if module == "__receiver__" && function == "validate"
    ));
}

#[test]
fn final_normalization_never_guesses_a_mutable_receiver_provider_by_name() {
    let mut expression = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("portfolio".to_string())),
        method: "validate".to_string(),
        target: None,
        type_args: Vec::new(),
        args: Vec::new(),
        effects: crate::terlan_typeck::CoreEffectSet {
            effects: Vec::new(),
        },
    };
    normalize_remote_expr(&mut expression, RemoteCallPhase::Final, &|_, _| None);

    assert!(matches!(expression, CoreExpr::MutableReceiverCall { .. }));
}

#[test]
fn receiver_visibility_requires_one_public_import_of_matching_arity() {
    let mut exports = ReceiverExports::default();
    exports.public.extend([
        ("Owner", "choose", 1),
        ("A", "choose", 1),
        ("A", "choose", 1),
        ("B", "choose", 1),
        ("B", "choose", 2),
        ("Other", "unused", 1),
    ]);
    let visible = |paths: &[&str], arity| {
        let imports = paths
            .iter()
            .map(|path| CoreImport {
                module: (*path).to_string(),
                kind: CoreImportKind::Module,
            })
            .collect::<Vec<_>>();
        exports.resolve("Owner", &module_imports(&imports), "choose", arity)
    };
    assert_eq!(visible(&[], 1), None);
    assert!(exports.providers.get().is_none());
    assert_eq!(visible(&["Owner"], 1), None);
    assert_eq!(
        visible(&["A", "A.choose", "Owner"], 1).as_deref(),
        Some("A.choose")
    );
    assert_eq!(visible(&["B.choose", "A"], 1), None);
    assert_eq!(visible(&["A", "B.choose"], 2).as_deref(), Some("B.choose"));
    assert_eq!(visible(&["B.unused"], 1), None);
    let type_only = [CoreImport {
        module: "B".into(),
        kind: CoreImportKind::TypeModule,
    }];
    assert!(module_imports(&type_only).is_empty());
}

#[test]
fn deferred_receivers_do_not_request_imports_until_final_dispatch() {
    let mut expr = CoreExpr::RemoteCall {
        module: "__receiver__".into(),
        function: "keep".into(),
        type_args: vec![CoreType::Bool],
        args: vec![CoreExpr::Atom("true".into())],
    };
    let initial = expr.clone();
    for phase in [
        RemoteCallPhase::Early,
        RemoteCallPhase::BeforeSpecialization,
    ] {
        normalize_remote_expr(&mut expr, phase, &|_, _| panic!("premature dispatch"));
        assert_eq!(expr, initial);
    }
    normalize_remote_expr(&mut expr, RemoteCallPhase::Final, &|name, arity| {
        assert_eq!((name, arity), ("keep", 1));
        Some("app.Values.keep".into())
    });
    assert!(
        matches!(expr,CoreExpr::Call {function,type_args,args} if function=="app.Values.keep" && type_args==[CoreType::Bool] && args.len()==1)
    );
}

#[test]
fn late_primitive_keeps_checked_effects_inside_a_test_assertion() {
    let args = vec![
        CoreExpr::Var("recipient".into()),
        CoreExpr::Var("payload".into()),
    ];
    let expected = crate::terlan_typeck::core_intrinsic_lowering::core_intrinsic_expr_from_parts(
        "std.vm.Process",
        "send_string",
        args.clone(),
        crate::terlan_syntax::span::Span::new(0, 0),
    )
    .unwrap();
    let mut expr = CoreExpr::RemoteCall {
        module: "std.test.Test".into(),
        function: "assert".into(),
        type_args: vec![],
        args: vec![CoreExpr::Call {
            function: "std.vm.Process.send_string".into(),
            args,
            type_args: vec![],
        }],
    };
    normalize_remote_expr(&mut expr, RemoteCallPhase::Final, &|_, _| {
        panic!("unnecessary receiver lookup")
    });
    assert_eq!(expr, expected);
}
