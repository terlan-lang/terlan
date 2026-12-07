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
    normalize_remote_expr(
        &mut expression,
        RemoteCallPhase::Final,
        &HashSet::new(),
        &HashMap::new(),
    );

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
    normalize_remote_expr(
        &mut expression,
        RemoteCallPhase::Final,
        &HashSet::new(),
        &HashMap::new(),
    );

    assert!(matches!(expression, CoreExpr::MutableReceiverCall { .. }));
}
