//! Interprocedural scalar replacement for private projection-only helpers.

use std::collections::HashSet;

use crate::terlan_typeck::{
    visit_core_expr_children_mut, CoreExpr, CoreFunction, CoreLetBinding, CoreModule, CorePattern,
};

use super::native_type;

/// Rewrites eligible private helpers and removes their now-unreachable ABI.
#[cfg(test)]
pub(super) fn specialize_projection_callees(cores: &mut [CoreModule]) -> Result<(), String> {
    let mut budget = super::specialization_budget::SpecializationBudget::default();
    specialize_projection_callees_with_budget(cores, &mut budget)
}

/// Rewrites eligible projection helpers under one application-wide budget.
pub(super) fn specialize_projection_callees_with_budget(
    cores: &mut [CoreModule],
    budget: &mut super::specialization_budget::SpecializationBudget,
) -> Result<(), String> {
    let external = super::application::dynamic_targets::QualifiedReferences::collect(cores);
    // Later helpers can themselves contain previously expanded calls.
    let mut ordinal = 0_u64;
    for core in cores {
        let mut candidates = core
            .functions
            .iter()
            .map(|function| projection_callee(function, &core.module).map(Box::new))
            .collect::<Vec<_>>();
        if candidates.iter().all(Option::is_none) {
            continue;
        }
        // Only rewritten callers can change eligibility or introduce new uses.
        // Keep the original declaration order for budgeting and fresh locals.
        let mut uses = core
            .functions
            .iter()
            .map(ProjectionUses::collect)
            .collect::<Vec<_>>();
        loop {
            let mut applied = false;
            for candidate in candidates.iter().flatten() {
                if external.contains(&candidate.qualified_function, candidate.arity)
                    || uses.iter().any(|usage| usage.escapes(candidate))
                {
                    continue;
                }
                // Stage only callers. A failed substitution or budget check
                // must leave the original module and all its callers intact.
                let mut rewritten = Vec::new();
                let mut call_count = 0_usize;
                let mut valid = true;
                for (index, original) in core.functions.iter().enumerate() {
                    if !uses[index].calls(candidate) {
                        continue;
                    }
                    let mut function = original.clone();
                    let before = call_count;
                    for clause in &mut function.clauses {
                        if let Some(guard) = &mut clause.guard {
                            if let Some(expr) = &mut guard.core_expr {
                                valid &=
                                    rewrite_calls(expr, candidate, &mut ordinal, &mut call_count);
                            }
                        }
                        if let Some(expr) = &mut clause.body.core_expr {
                            valid &= rewrite_calls(expr, candidate, &mut ordinal, &mut call_count);
                        }
                    }
                    // A cloned receiver can call a private helper in its source
                    // module. Moving that call into a different declaration
                    // would change its access at application admission.
                    if call_count != before
                        && candidate.call_origin.as_deref().is_some_and(|origin| {
                            function
                                .source
                                .as_ref()
                                .map_or(core.module.as_str(), |s| s.module.as_str())
                                != origin
                        })
                    {
                        valid = false;
                        break;
                    }
                    if !valid {
                        break;
                    }
                    let updated = ProjectionUses::collect(&function);
                    if updated.calls(candidate) {
                        valid = false;
                        break;
                    }
                    rewritten.push((index, function, updated));
                }
                if !valid || call_count == 0 {
                    continue;
                }
                budget.reserve(
                    super::specialization_budget::SpecializationKind::Projection,
                    &core.module,
                    call_count,
                )?;
                let removed = (candidate.function.clone(), candidate.arity);
                for (index, function, updated) in rewritten {
                    candidates[index] = projection_callee(&function, &core.module).map(Box::new);
                    uses[index] = updated;
                    core.functions[index] = function;
                }
                for index in (0..core.functions.len()).rev() {
                    let function = &core.functions[index];
                    if function.name == removed.0 && function.arity == removed.1 {
                        core.functions.remove(index);
                        candidates.remove(index);
                        uses.remove(index);
                    }
                }
                applied = true;
                break;
            }
            if !applied {
                break;
            }
        }
    }
    Ok(())
}

/// One private helper proven removable after call-site rewriting.
#[derive(Clone)]
struct ProjectionCallee {
    /// Source function name used by local CoreIR calls.
    function: String,
    /// Closed-application identity used after call normalization.
    qualified_function: String,
    /// Original function arity, currently fixed to one managed parameter.
    arity: usize,
    /// Managed parameter name projected by the helper body.
    parameter: String,
    /// Source authority required by provider-qualified calls.
    call_origin: Option<String>,
    /// Typed helper body cloned into each supported call site.
    body: CoreExpr,
}

/// Accepts both source-local and closed-application call identities.
fn addresses_candidate(function: &str, candidate: &ProjectionCallee) -> bool {
    function == candidate.function || function == candidate.qualified_function
}

/// Recognizes one single-clause private helper that only projects its argument.
fn projection_callee(function: &CoreFunction, module: &str) -> Option<ProjectionCallee> {
    if function.public
        || function.native_operation.is_some()
        || function.arity != 1
        || function.params.len() != 1
        || !native_type(function.params[0].core_ty.as_ref(), &function.params[0].ty)?
            .is_managed_reference()
    {
        return None;
    }
    let [clause] = function.clauses.as_slice() else {
        return None;
    };
    if clause.guard.is_some()
        || !matches!(
            clause.core_patterns.as_slice(),
            [Some(CorePattern::Var(name))] if name == &function.params[0].name
        )
    {
        return None;
    }
    let body = clause.body.core_expr.as_ref()?;
    substitute_projection_parameter(
        body,
        &function.params[0].name,
        &CoreExpr::Var("$native_callee_probe".to_owned()),
        &mut 0,
    )?;
    let origin = function
        .source
        .as_ref()
        .map_or(module, |s| s.module.as_str());
    let calls_origin = origin != module
        && super::application_calls::any_expression(body, &mut |expr| {
            matches!(expr, CoreExpr::Call { function, .. }
            if function.rsplit_once('.').is_some_and(|(provider, _)| provider == origin))
        });
    Some(ProjectionCallee {
        call_origin: calls_origin.then(|| origin.to_owned()),
        function: function.name.clone(),
        qualified_function: format!("{module}.{}", function.name),
        arity: function.arity,
        parameter: function.params[0].name.clone(),
        body: body.clone(),
    })
}

/// Rewrites every direct call while rejecting unresolved references or recursion.
fn rewrite_calls(
    expr: &mut CoreExpr,
    candidate: &ProjectionCallee,
    ordinal: &mut u64,
    call_count: &mut usize,
) -> bool {
    match expr {
        CoreExpr::Call { function, args, .. }
            if addresses_candidate(function, candidate) && args.len() == candidate.arity =>
        {
            let argument = args[0].clone();
            let replacement = match &argument {
                CoreExpr::Var(name) => CoreExpr::Var(name.clone()),
                argument if is_fixed_aggregate_argument(argument) => {
                    let name = format!("$native_callee_sroa_{}", *ordinal);
                    *ordinal = ordinal.saturating_add(1);
                    CoreExpr::Var(name)
                }
                _ => return false,
            };
            let Some(body) = substitute_projection_parameter(
                &candidate.body,
                &candidate.parameter,
                &replacement,
                ordinal,
            ) else {
                return false;
            };
            *call_count = call_count.saturating_add(1);
            *expr = if let CoreExpr::Var(name) = replacement {
                if matches!(argument, CoreExpr::Var(_)) {
                    body
                } else {
                    CoreExpr::Let {
                        bindings: vec![CoreLetBinding {
                            pattern: CorePattern::Var(name),
                            value: argument,
                        }],
                        body: Box::new(body),
                    }
                }
            } else {
                unreachable!("callee replacement always uses one local variable")
            };
            true
        }
        CoreExpr::RemoteFunRef {
            function, arity, ..
        } if addresses_candidate(function, candidate) && *arity == candidate.arity => false,
        _ => {
            let mut valid = true;
            visit_core_expr_children_mut(expr, &mut |child| {
                valid = valid && rewrite_calls(child, candidate, ordinal, call_count);
            });
            valid
        }
    }
}

/// Accepts fixed aggregate values through type-only CoreIR casts.
fn is_fixed_aggregate_argument(expr: &CoreExpr) -> bool {
    match expr {
        CoreExpr::ConstructorCall { .. }
        | CoreExpr::RecordConstruct { .. }
        | CoreExpr::Tuple(_)
        | CoreExpr::Array(_) => true,
        CoreExpr::Cast { expr, .. } => is_fixed_aggregate_argument(expr),
        _ => false,
    }
}

/// A helper used as a value must keep its ABI. Calls can be rewritten, but
/// only for unary helpers and only if no self-reference survives substitution.
#[derive(Default)]
struct ProjectionUses {
    values: HashSet<String>,
    unary: HashSet<String>,
}

impl ProjectionUses {
    fn collect(function: &CoreFunction) -> Self {
        let mut uses = Self::default();
        for clause in &function.clauses {
            let guard = clause.guard.as_ref().and_then(|g| g.core_expr.as_ref());
            for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
                uses.values.extend(super::expression::free_clause_variables(
                    function, clause, expr,
                ));
                super::application::dynamic_targets::walk_expressions(expr, &mut |node| {
                    let name = match node {
                        CoreExpr::Call { function, args, .. } if args.len() == 1 => function,
                        CoreExpr::RemoteFunRef {
                            function, arity: 1, ..
                        } => function,
                        _ => return,
                    };
                    uses.unary.insert(name.clone());
                });
            }
        }
        uses
    }

    fn escapes(&self, candidate: &ProjectionCallee) -> bool {
        self.values.contains(&candidate.function)
            || self.values.contains(&candidate.qualified_function)
    }

    fn calls(&self, candidate: &ProjectionCallee) -> bool {
        self.unary.contains(&candidate.function)
            || self.unary.contains(&candidate.qualified_function)
    }
}

/// Substitute projections and give each copied local a distinct identity.
/// Continuation lowering can hoist a nested let across a suspension, so
/// relying on the original lexical boundary would capture caller locals.
fn substitute_projection_parameter(
    expr: &CoreExpr,
    target: &str,
    replacement: &CoreExpr,
    ordinal: &mut u64,
) -> Option<CoreExpr> {
    let mut body = expr.clone();
    let mut substitution = ProjectionSubstitution {
        target,
        replacement,
        ordinal,
        locals: Vec::new(),
        projected: false,
    };
    substitution.rewrite(&mut body)?;
    substitution.projected.then_some(body)
}

struct ProjectionSubstitution<'a> {
    target: &'a str,
    replacement: &'a CoreExpr,
    ordinal: &'a mut u64,
    locals: Vec<(String, String)>,
    projected: bool,
}

impl ProjectionSubstitution<'_> {
    fn local(&self, name: &str) -> Option<&str> {
        self.locals
            .iter()
            .rev()
            .find(|(old, _)| old == name)
            .map(|(_, fresh)| fresh.as_str())
    }

    /// Reject any use that cannot be rewritten without changing evaluation.
    fn rewrite(&mut self, expr: &mut CoreExpr) -> Option<()> {
        match expr {
            CoreExpr::Var(name) => {
                if name == self.target {
                    return None;
                }
                if let Some(fresh) = self.local(name) {
                    *name = fresh.to_owned();
                }
            }
            CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => {
                let CoreExpr::Var(name) = base.as_mut() else {
                    return None;
                };
                if name == self.target {
                    self.projected = true;
                    **base = self.replacement.clone();
                } else {
                    // An earlier helper expansion may bind an aggregate once.
                    // Its projections follow the renamed local, and cannot
                    // serve as evidence that the outer argument was projected.
                    *name = self.local(name)?.to_owned();
                }
            }
            CoreExpr::Call { function, .. }
                if function == self.target || self.local(function).is_some() =>
            {
                return None
            }
            CoreExpr::ConstructorCall { args, .. }
            | CoreExpr::Call { args, .. }
            | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
                for argument in args {
                    self.rewrite(argument)?;
                }
            }
            CoreExpr::UnaryOp { operand, .. } | CoreExpr::Cast { expr: operand, .. } => {
                self.rewrite(operand)?
            }
            CoreExpr::BinaryOp { left, right, .. } => {
                self.rewrite(left)?;
                self.rewrite(right)?;
            }
            CoreExpr::Let { bindings, body } => {
                let outer = self.locals.len();
                for binding in bindings {
                    // Initializers see only earlier bindings, including when
                    // multiple sequential lets use the same source spelling.
                    self.rewrite(&mut binding.value)?;
                    match &mut binding.pattern {
                        CorePattern::Var(name) if name != self.target => {
                            let fresh = format!("$native_callee_local_{}", self.ordinal);
                            *self.ordinal = self.ordinal.checked_add(1)?;
                            let old = std::mem::replace(name, fresh.clone());
                            self.locals.push((old, fresh));
                        }
                        CorePattern::Wildcard => {}
                        _ => return None,
                    }
                }
                self.rewrite(body)?;
                self.locals.truncate(outer);
            }
            CoreExpr::If { clauses } => {
                for clause in clauses {
                    self.rewrite(&mut clause.condition)?;
                    self.rewrite(&mut clause.body)?;
                }
            }
            CoreExpr::Int(_) | CoreExpr::Float(_) | CoreExpr::Binary(_) | CoreExpr::Atom(_) => {}
            _ => return None,
        }
        Some(())
    }
}
