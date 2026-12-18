//! Shared proof for tuple projection and fixed aggregate scalar replacement.
use super::CoreExpr;

/// Only total, closed index expressions can select a position statically.
pub(crate) fn constant_index(expression: &CoreExpr) -> Option<i64> {
    evaluate(expression, 64)
}

fn evaluate(expression: &CoreExpr, remaining: usize) -> Option<i64> {
    let remaining = remaining.checked_sub(1)?;
    match expression {
        CoreExpr::Int(value) => Some(*value),
        CoreExpr::UnaryOp { operator, operand } if operator == "-" => {
            evaluate(operand, remaining)?.checked_neg()
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            let left = evaluate(left, remaining)?;
            let right = evaluate(right, remaining)?;
            match operator.as_str() {
                "+" => left.checked_add(right),
                "-" => left.checked_sub(right),
                "*" => left.checked_mul(right),
                "div" => left.checked_div(right),
                "rem" => left.checked_rem(right),
                _ => None,
            }
        }
        _ => None,
    }
}
