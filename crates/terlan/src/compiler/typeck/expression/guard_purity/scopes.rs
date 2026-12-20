//! Preserve lexical bindings while classifying calls before body checking.
use super::super::control_flow::{case_match_type, case_scope};
use super::*;

pub(super) fn collect(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    calls: &mut Vec<usize>,
) -> bool {
    if expr.kind != SyntaxExprKind::Case {
        return collect_let(expr, locals, ctx, subst, calls);
    }
    let Some(scrutinee) = expr.children.first() else {
        return true;
    };
    collect_pure_calls(scrutinee, locals, ctx, subst, calls);
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let ty = infer_syntax_expr(scrutinee, locals, ctx, &mut trial, &mut errors);
    if !errors.is_empty() {
        return true;
    }
    let matched = case_match_type(expr, ty, ctx, &trial);
    for (index, clause) in expr.clauses.iter().enumerate() {
        let scope = case_scope(expr, index, &matched, locals, ctx, &trial);
        if scope.pattern_error.is_some() {
            // The checker reports invalid patterns. They cannot prove purity.
            continue;
        }
        if let Some(guard) = clause.guard.as_deref() {
            collect_pure_calls(guard, &scope.locals, ctx, &scope.subst, calls);
        }
        collect_pure_calls(&clause.body, &scope.locals, ctx, &scope.subst, calls);
    }
    true
}

/// Collects receiver purity evidence with the lexical bindings introduced by a let.
///
/// Purity runs before ordinary body checking, so it must reproduce the let
/// environment instead of treating bound values as `Dynamic`. Otherwise an
/// unrelated impure method with the same name can taint a concrete pure call.
fn collect_let(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    calls: &mut Vec<usize>,
) -> bool {
    if expr.kind != SyntaxExprKind::Let
        || expr.patterns.is_empty()
        || expr.children.len() != expr.patterns.len() + 1
    {
        return false;
    }

    let mut scoped = locals.clone();
    let mut trial_subst = subst.clone();
    for (index, (pattern, value)) in expr.patterns.iter().zip(expr.children.iter()).enumerate() {
        collect_pure_calls(value, &scoped, ctx, &trial_subst, calls);
        let mut errors = Vec::new();
        let value_type = infer_syntax_expr(value, &scoped, ctx, &mut trial_subst, &mut errors);
        let binding_type = apply_subst(&value_type, &trial_subst);
        let _ = check_syntax_pattern(
            pattern,
            &binding_type,
            ctx.aliases,
            Some(ctx),
            &mut scoped,
            &mut trial_subst,
        );
        if let Some(guard) = expr.let_guards.get(index).and_then(Option::as_deref) {
            collect_pure_calls(guard, &scoped, ctx, &trial_subst, calls);
            refine_by_syntax_guard(guard, &mut scoped, ctx.aliases, &mut trial_subst);
        }
    }

    collect_pure_calls(
        &expr.children[expr.patterns.len()],
        &scoped,
        ctx,
        &trial_subst,
        calls,
    );
    for clause in &expr.clauses {
        if let Some(guard) = clause.guard.as_deref() {
            collect_pure_calls(guard, locals, ctx, subst, calls);
        }
        collect_pure_calls(&clause.body, locals, ctx, subst, calls);
    }
    true
}
