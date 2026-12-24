//! Preserve contextual inputs independently of the enclosing call or initializer.
use super::*;

fn body(expr: &SyntaxExprOutput) -> Option<(usize, usize)> {
    let [clause] = expr.clauses.as_slice() else {
        return None;
    };
    let span = &clause.body.span;
    (span.start < span.end).then_some((span.start, span.end))
}

/// Record only inputs established at the lambda. A later invocation can solve
/// a fresh variable in the source checker, but its normalized spelling is not
/// a declared input. Core resolves it from the original argument instead.
pub(in super::super) fn record(
    expr: &SyntaxExprOutput,
    params: &[Type],
    ctx: &ExprInferContext<'_>,
) {
    ACTIVE.with_borrow_mut(|active| {
        if let (Some(calls), Some((start, end))) = (active, body(expr)) {
            for (index, ty) in params.iter().enumerate() {
                if expr.clauses[0]
                    .parameter_types
                    .get(index)
                    .is_none_or(Option::is_none)
                {
                    if let Some(checked) = checked_type(ty, ctx.current_type_parameters) {
                        calls.merge_result(ResultSite::Lambda(start, end, index), Some(checked));
                    }
                }
            }
        }
    });
}

pub(in super::super) fn fill(expr: &SyntaxExprOutput, parameters: &mut Vec<Option<CoreType>>) {
    ACTIVE.with_borrow(|active| {
        if let (Some(calls), Some((start, end))) = (active, body(expr)) {
            for index in 0..expr.clauses[0].patterns.len() {
                if let Some(Some(ty)) = calls.results.get(&ResultSite::Lambda(start, end, index)) {
                    parameters.resize_with(expr.clauses[0].patterns.len(), || None);
                    parameters[index].get_or_insert_with(|| ty.clone());
                }
            }
        }
    });
}
