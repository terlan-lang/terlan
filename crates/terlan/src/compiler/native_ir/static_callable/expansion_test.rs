//! Budget accounting for immediate applications inside lexical bodies.

use super::{normalize_expression, CoreExpr, CorePattern, MAX_STATIC_CALL_EXPANSIONS};
use crate::compiler::native_ir::specialization_budget::SpecializationBudget;

/// A callee probe must never normalize and charge a nested body twice.
#[test]
fn immediate_lambda_bodies_spend_one_expansion_per_application() {
    let depth = 12;
    let mut source = CoreExpr::Var("value".into());
    for _ in 0..depth {
        source = CoreExpr::FunctionCall {
            callee: Box::new(CoreExpr::Lam {
                parameter_types: Vec::new(),
                params: vec![CorePattern::Var("value".into())],
                body: Box::new(source),
            }),
            args: vec![CoreExpr::Int(1)],
        };
    }
    for early in [true, false] {
        let mut input = source.clone();
        let mut budget = SpecializationBudget::default();
        let used = normalize_expression(
            &mut input,
            "app.Nested",
            &mut budget,
            early,
            MAX_STATIC_CALL_EXPANSIONS - depth,
        )
        .unwrap();
        assert_eq!(used, MAX_STATIC_CALL_EXPANSIONS);
        assert_eq!(budget.consumed(), depth);
    }
}
