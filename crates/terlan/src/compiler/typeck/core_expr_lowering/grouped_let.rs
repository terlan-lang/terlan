//! Core lowering for ordinary and grouped refutable bindings.

use super::*;

/// Lowers ordinary bindings directly and applies shared fallbacks only to
/// bindings whose patterns can actually fail.
pub(super) fn lower(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Let)
        || expr.patterns.is_empty()
        || expr.children.len() != expr.patterns.len() + 1
    {
        return None;
    }

    let bindings = expr
        .patterns
        .iter()
        .zip(expr.children.iter())
        .enumerate()
        .map(|(index, (pattern, value))| {
            Some((
                CoreLetBinding {
                    pattern: core_pattern_from_syntax(pattern)?,
                    value: core_expr_from_syntax(value)?,
                },
                match expr.let_guards.get(index).and_then(Option::as_deref) {
                    Some(guard) => Some(core_expr_from_syntax(guard)?),
                    None => None,
                },
            ))
        })
        .collect::<Option<Vec<_>>>()?;

    let body = core_expr_from_syntax(expr.children.get(expr.patterns.len())?)?;
    if expr.clauses.is_empty() {
        return ordinary_bindings(bindings, body);
    }

    let fallback_clauses = expr
        .clauses
        .iter()
        .map(core_case_clause_from_syntax)
        .collect::<Option<Vec<_>>>()?;
    bindings
        .into_iter()
        .rev()
        .try_fold(body, |continuation, (binding, guard)| {
            if matches!(
                &binding.pattern,
                CorePattern::Var(_) | CorePattern::Wildcard
            ) && guard.is_none()
            {
                return Some(CoreExpr::Let {
                    bindings: vec![binding],
                    body: Box::new(continuation),
                });
            }
            let mut clauses = Vec::with_capacity(fallback_clauses.len() + 1);
            clauses.push(CoreCaseClause {
                binding_success: true,
                pattern: binding.pattern,
                guard,
                body: continuation,
            });
            clauses.extend(fallback_clauses.iter().cloned());
            Some(CoreExpr::Case {
                scrutinee: Box::new(binding.value),
                clauses,
            })
        })
}

fn ordinary_bindings(
    bindings: Vec<(CoreLetBinding, Option<CoreExpr>)>,
    body: CoreExpr,
) -> Option<CoreExpr> {
    let bindings = bindings
        .into_iter()
        .map(|(binding, guard)| guard.is_none().then_some(binding))
        .collect::<Option<Vec<_>>>()?;
    Some(CoreExpr::Let {
        bindings,
        body: Box::new(body),
    })
}
