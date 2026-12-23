//! Preserve lexical bindings while classifying calls before body checking.
use super::super::control_flow::{case_match_type, case_scope};
use super::super::guard_scope;
use super::*;

pub(super) fn collect(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    calls: &mut HashMap<usize, CallResolution>,
) -> bool {
    if expr.kind == SyntaxExprKind::BinaryOp && expr.operator.as_deref() == Some("and") {
        if let [left, right] = expr.children.as_slice() {
            collect_pure_calls(left, locals, ctx, subst, calls);
            let scoped = guard_scope(left, locals, ctx, subst);
            collect_pure_calls(right, &scoped, ctx, subst, calls);
            return true;
        }
    }
    if expr.kind == SyntaxExprKind::If {
        for clause in &expr.clauses {
            let mut scoped = std::borrow::Cow::Borrowed(locals);
            if let Some(guard) = clause.guard.as_deref() {
                collect_pure_calls(guard, locals, ctx, subst, calls);
                scoped = guard_scope(guard, locals, ctx, subst);
            }
            collect_pure_calls(&clause.body, &scoped, ctx, subst, calls);
        }
        return true;
    }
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
        let mut scope = case_scope(expr, index, &matched, locals, ctx, &trial);
        if scope.pattern_error.is_some() {
            // The checker reports invalid patterns. They cannot prove purity.
            continue;
        }
        if let Some(guard) = clause.guard.as_deref() {
            collect_pure_calls(guard, &scope.locals, ctx, &scope.subst, calls);
            refine_by_syntax_guard(guard, &mut scope.locals, ctx.aliases, &scope.subst);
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
    calls: &mut HashMap<usize, CallResolution>,
) -> bool {
    if expr.kind != SyntaxExprKind::Let
        || expr.patterns.is_empty()
        || expr.children.len() != expr.patterns.len() + 1
    {
        return false;
    }

    let mut proven = ctx
        .effectful_calls
        .conditional_function_values
        .cloned()
        .unwrap_or_default();
    let mut scoped = locals.clone();
    let mut trial_subst = subst.clone();
    for (index, (pattern, value)) in expr.patterns.iter().zip(expr.children.iter()).enumerate() {
        let mut inner = *ctx;
        inner.effectful_calls.conditional_function_values = Some(&proven);
        collect_pure_calls(value, &scoped, &inner, &trial_subst, calls);
        let mut errors = Vec::new();
        let value_type = infer_syntax_expr(value, &scoped, ctx, &mut trial_subst, &mut errors);
        let binding_type = apply_subst(&value_type, &trial_subst);
        if pattern.kind == crate::terlan_syntax::SyntaxPatternKind::Var {
            if let Some(name) = pattern.text.as_ref() {
                let known = errors.is_empty()
                    && matches!(
                        expand_type_aliases(&binding_type, ctx.aliases),
                        Type::Function { .. } | Type::Callable { .. }
                    )
                    && callback_is_proven_pure(
                        Some(value),
                        &binding_type,
                        &scoped,
                        &inner,
                        &trial_subst,
                    );
                if known {
                    proven.insert(name.clone());
                } else {
                    proven.remove(name);
                }
            }
        }
        let _ = check_syntax_pattern(
            pattern,
            &binding_type,
            ctx.aliases,
            Some(ctx),
            &mut scoped,
            &mut trial_subst,
        );
        if let Some(guard) = expr.let_guards.get(index).and_then(Option::as_deref) {
            let mut inner = *ctx;
            inner.effectful_calls.conditional_function_values = Some(&proven);
            collect_pure_calls(guard, &scoped, &inner, &trial_subst, calls);
            refine_by_syntax_guard(guard, &mut scoped, ctx.aliases, &trial_subst);
        }
    }

    let mut inner = *ctx;
    inner.effectful_calls.conditional_function_values = Some(&proven);
    collect_pure_calls(
        &expr.children[expr.patterns.len()],
        &scoped,
        &inner,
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

/// Only an invocation evaluates a closure body. Use the same inferred
/// parameter types as ordinary checking and bind each clause independently.
pub(super) fn lambda_is_pure(
    callback: &SyntaxExprOutput,
    contract: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let ty = super::super::infer_syntax_expr_in_context(
        callback,
        Some(contract),
        locals,
        ctx,
        &mut trial,
        &mut errors,
    );
    let (Type::Function { params, .. } | Type::Callable { params, .. }) = ty else {
        return false;
    };
    errors.is_empty()
        && callback.clauses.iter().all(|clause| {
            let mut scoped = locals.clone();
            let mut clause_subst = trial.clone();
            if clause.patterns.len() != params.len()
                || clause
                    .patterns
                    .iter()
                    .zip(&params)
                    .any(|(pattern, parameter)| {
                        check_syntax_pattern(
                            pattern,
                            parameter,
                            ctx.aliases,
                            Some(ctx),
                            &mut scoped,
                            &mut clause_subst,
                        )
                        .is_err()
                    })
            {
                return false;
            }
            let mut resolutions = HashMap::new();
            clause
                .guard
                .as_deref()
                .into_iter()
                .chain(std::iter::once(clause.body.as_ref()))
                .all(|expr| {
                    collect_pure_calls(expr, &scoped, ctx, &clause_subst, &mut resolutions);
                    let facts = EffectfulCallFacts {
                        call_resolutions: Some(&resolutions),
                        ..ctx.effectful_calls
                    };
                    first_impure_expr(expr, ctx.templates, &facts).is_none()
                })
        })
}
