//! Scalar case and sequential binding admission tests.

use super::{core, function_body_mut, lower_scalar_cases, CoreCaseClause, CoreExpr, CorePattern};

/// Verifies malformed, oversized, and excessively nested cases are bounded
/// before NativeIR construction.
#[test]
fn scalar_case_shape_limits_are_enforced() {
    let mut empty = core("module empty_case.\n\npub answer(): Int -> 0.\n");
    *function_body_mut(&mut empty, "answer") = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Int(1)),
        clauses: Vec::new(),
    };
    assert_eq!(
        lower_scalar_cases(&mut empty).unwrap_err(),
        "error[native_ir.case_empty]: scalar case has no clauses"
    );

    let mut wide = core("module wide_case.\n\npub answer(): Int -> 0.\n");
    *function_body_mut(&mut wide, "answer") = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Int(1)),
        clauses: (0..257)
            .map(|value| CoreCaseClause {
                binding_success: false,
                pattern: CorePattern::Int(value),
                guard: None,
                body: CoreExpr::Int(value),
            })
            .collect(),
    };
    assert!(lower_scalar_cases(&mut wide)
        .unwrap_err()
        .starts_with("error[native_ir.case_clause_limit]:"));

    let mut deep = core("module deep_case.\n\npub answer(): Int -> 0.\n");
    let mut body = CoreExpr::Int(0);
    for _ in 0..65 {
        body = CoreExpr::Case {
            scrutinee: Box::new(CoreExpr::Int(1)),
            clauses: vec![CoreCaseClause {
                binding_success: false,
                pattern: CorePattern::Wildcard,
                guard: None,
                body,
            }],
        };
    }
    *function_body_mut(&mut deep, "answer") = body;
    assert!(lower_scalar_cases(&mut deep)
        .unwrap_err()
        .starts_with("error[native_ir.case_depth_limit]:"));
}

/// A chain of structured bindings consumes a single nesting level. The
/// same Core tree with ordinary source case arms remains depth-limited.
#[test]
fn only_binding_success_edges_can_extend_the_chain() {
    let mut module = core("module chain.\npub answer(): Int -> 0.\n");
    let mut expr = CoreExpr::Int(42);
    for _ in 0..67 {
        expr = step(expr);
    }
    *function_body_mut(&mut module, "answer") = expr;
    lower_scalar_cases(&mut module).expect("sequential steps");
    let mut cursor = function_body_mut(&mut module, "answer");
    for _ in 0..67 {
        let CoreExpr::Case { clauses, .. } = cursor else {
            panic!("missing binding")
        };
        assert!(clauses[0].binding_success);
        clauses[0].binding_success = false;
        cursor = &mut clauses[0].body;
    }
    assert_eq!(*cursor, CoreExpr::Int(42));
    assert!(lower_scalar_cases(&mut module)
        .unwrap_err()
        .contains("case_depth_limit"));
}

#[test]
fn binding_chains_cannot_bypass_the_total_traversal_budget() {
    let mut module = core("module chain.\npub answer(): Int -> 0.\n");
    let mut expr = CoreExpr::Int(42);
    for _ in 0..129 {
        expr = step(expr);
    }
    *function_body_mut(&mut module, "answer") = expr;
    assert!(lower_scalar_cases(&mut module)
        .unwrap_err()
        .contains("case_depth_limit"));
}

fn step(body: CoreExpr) -> CoreExpr {
    CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("value".into())),
        clauses: vec![
            CoreCaseClause {
                binding_success: true,
                pattern: CorePattern::Tuple(vec![CorePattern::Var("payload".into())]),
                guard: None,
                body,
            },
            CoreCaseClause {
                binding_success: false,
                pattern: CorePattern::Wildcard,
                guard: None,
                body: CoreExpr::Int(0),
            },
        ],
    }
}

/// A literal binding has the same sequential success edge as a tuple binding.
/// Each scalar test still needs one evaluation and its own failure arm.
#[test]
fn grouped_literals_lower_iteratively_with_structured_steps() {
    let mut module = core("module chain.\npub answer(): Int -> 0.\n");
    let mut expr = step(CoreExpr::Int(42));
    for _ in 0..80 {
        expr = step(expr);
        let CoreExpr::Case { clauses, .. } = &mut expr else {
            unreachable!()
        };
        clauses[0].pattern = CorePattern::Atom("true".into());
    }
    *function_body_mut(&mut module, "answer") = expr;
    lower_scalar_cases(&mut module).expect("mixed sequential steps");
    let mut cursor = function_body_mut(&mut module, "answer");
    for _ in 0..80 {
        let CoreExpr::Let { bindings, body } = cursor else {
            panic!("missing scrutinee")
        };
        assert_eq!(bindings.len(), 1);
        let CoreExpr::If { clauses } = body.as_mut() else {
            panic!("missing condition")
        };
        assert_eq!(clauses.len(), 2);
        assert_eq!(clauses[1].body, CoreExpr::Int(0));
        cursor = &mut clauses[0].body;
    }
    assert_eq!(*cursor, step(CoreExpr::Int(42)));
}

/// Each read and the final cleanup must have a single owner even after
/// both application passes have visited the case-valued bindings.
#[test]
fn sequential_structured_cases_share_their_lexical_suffix() {
    let source = r#"
module case_sequence.
pub type Hit = {Atom["hit"], value: Int}.
pub type Miss = Atom["miss"].
pub type Lookup = Hit | Miss.
@compiler.native {probe.read}
read(): Lookup.
@compiler.native {probe.finish}
finish(): Bool.
pub evaluate(): Bool ->
"#;
    let mut source = source.to_string();
    for index in 0..8 {
        source.push_str(&format!(
            "    let found{index} = case read() {{ Hit(_) -> true; Miss -> false }};\n"
        ));
    }
    source.push_str("    finish().\n");
    let mut module = core(&source);
    let reads = [("read".to_string(), 0)].into_iter().collect();
    let finish = [("finish".to_string(), 0)].into_iter().collect();
    for _ in 0..2 {
        lower_scalar_cases(&mut module).expect("normalize sequential cases");
        let body = function_body_mut(&mut module, "evaluate");
        use super::super::call_composition::suspending_call_count;
        assert_eq!(suspending_call_count(body, &reads), 8);
        assert_eq!(suspending_call_count(body, &finish), 1);
    }
    super::NativeModule::lower_application(&[&module]).expect("lower shared joins");
}
