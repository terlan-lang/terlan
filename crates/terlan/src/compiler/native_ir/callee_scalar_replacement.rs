//! Interprocedural scalar replacement for private projection-only helpers.

use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreLetBinding, CoreModule, CorePattern};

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
        loop {
            let candidates = core
                .functions
                .iter()
                .filter_map(|function| projection_callee(function, &core.module))
                .collect::<Vec<_>>();
            if candidates.is_empty() {
                break;
            }
            // Rewriting direct calls cannot replace a function stored as a
            // value. Count only free reads so a shadowing variable does not
            // keep an otherwise removable helper alive.
            let mut referenced = std::collections::HashSet::new();
            for function in &core.functions {
                for clause in &function.clauses {
                    let guard = clause.guard.as_ref().and_then(|g| g.core_expr.as_ref());
                    for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
                        referenced.extend(super::expression::free_clause_variables(
                            function, clause, expr,
                        ));
                    }
                }
            }
            let mut applied = false;
            for candidate in candidates {
                if external.contains(&candidate.qualified_function, 1)
                    || referenced.contains(&candidate.function)
                    || referenced.contains(&candidate.qualified_function)
                {
                    continue;
                }
                // Stage only callers. A failed substitution or budget check
                // must leave the original module and all its callers intact.
                let mut rewritten = Vec::new();
                let mut call_count = 0_usize;
                let mut valid = true;
                for (index, original) in core.functions.iter().enumerate() {
                    if !function_uses_callee(original, &candidate) {
                        continue;
                    }
                    let mut function = original.clone();
                    let before = call_count;
                    for clause in &mut function.clauses {
                        if let Some(guard) = &mut clause.guard {
                            if let Some(expr) = &mut guard.core_expr {
                                valid &=
                                    rewrite_calls(expr, &candidate, &mut ordinal, &mut call_count);
                            }
                        }
                        if let Some(expr) = &mut clause.body.core_expr {
                            valid &= rewrite_calls(expr, &candidate, &mut ordinal, &mut call_count);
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
                    if !valid || function_uses_callee(&function, &candidate) {
                        valid = false;
                        break;
                    }
                    rewritten.push((index, function));
                }
                if !valid || call_count == 0 {
                    continue;
                }
                budget.reserve(
                    super::specialization_budget::SpecializationKind::Projection,
                    &core.module,
                    call_count,
                )?;
                for (index, function) in rewritten {
                    core.functions[index] = function;
                }
                core.functions.retain(|function| {
                    function.name != candidate.function || function.arity != candidate.arity
                });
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
    let mut calls_origin = false;
    if origin != module {
        super::application::dynamic_targets::walk_expressions(body, &mut |expr| {
            if let CoreExpr::Call { function, .. } = expr {
                calls_origin |= function
                    .rsplit_once('.')
                    .is_some_and(|(provider, _)| provider == origin);
            }
        });
    }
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
        CoreExpr::Call { args, .. }
        | CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. } => args
            .iter_mut()
            .all(|arg| rewrite_calls(arg, candidate, ordinal, call_count)),
        CoreExpr::Intrinsic(call) => call
            .args
            .iter_mut()
            .all(|arg| rewrite_calls(arg, candidate, ordinal, call_count)),
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => items
            .iter_mut()
            .all(|item| rewrite_calls(item, candidate, ordinal, call_count)),
        CoreExpr::Map(fields) => fields
            .iter_mut()
            .all(|field| rewrite_calls(&mut field.value, candidate, ordinal, call_count)),
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            fields
                .iter_mut()
                .all(|field| rewrite_calls(&mut field.value, candidate, ordinal, call_count))
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            rewrite_calls(base, candidate, ordinal, call_count)
                && fields
                    .iter_mut()
                    .all(|field| rewrite_calls(&mut field.value, candidate, ordinal, call_count))
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            rewrite_calls(head, candidate, ordinal, call_count)
                && rewrite_calls(tail, candidate, ordinal, call_count)
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Lam { body: base, .. } => rewrite_calls(base, candidate, ordinal, call_count),
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            rewrite_calls(expr, candidate, ordinal, call_count)
                && generators.iter_mut().all(|generator| {
                    rewrite_calls(&mut generator.source, candidate, ordinal, call_count)
                })
                && guards
                    .iter_mut()
                    .all(|guard| rewrite_calls(guard, candidate, ordinal, call_count))
        }
        CoreExpr::Let { bindings, body } => {
            bindings
                .iter_mut()
                .all(|binding| rewrite_calls(&mut binding.value, candidate, ordinal, call_count))
                && rewrite_calls(body, candidate, ordinal, call_count)
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            args.iter_mut()
                .all(|arg| rewrite_calls(arg, candidate, ordinal, call_count))
                && rewrite_calls(record, candidate, ordinal, call_count)
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            rewrite_calls(receiver, candidate, ordinal, call_count)
                && args
                    .iter_mut()
                    .all(|arg| rewrite_calls(arg, candidate, ordinal, call_count))
        }
        CoreExpr::FunctionCall { callee, args } => {
            rewrite_calls(callee, candidate, ordinal, call_count)
                && args
                    .iter_mut()
                    .all(|arg| rewrite_calls(arg, candidate, ordinal, call_count))
        }
        CoreExpr::SqlQuery { parameters, .. } => parameters
            .iter_mut()
            .all(|parameter| rewrite_calls(parameter, candidate, ordinal, call_count)),
        CoreExpr::Case { scrutinee, clauses } => {
            rewrite_calls(scrutinee, candidate, ordinal, call_count)
                && clauses.iter_mut().all(|clause| {
                    clause
                        .guard
                        .as_mut()
                        .is_none_or(|guard| rewrite_calls(guard, candidate, ordinal, call_count))
                        && rewrite_calls(&mut clause.body, candidate, ordinal, call_count)
                })
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            rewrite_calls(body, candidate, ordinal, call_count)
                && of_clauses
                    .iter_mut()
                    .chain(catch_clauses.iter_mut())
                    .all(|clause| {
                        clause.guard.as_mut().is_none_or(|guard| {
                            rewrite_calls(guard, candidate, ordinal, call_count)
                        }) && rewrite_calls(&mut clause.body, candidate, ordinal, call_count)
                    })
                && after_clause.as_mut().is_none_or(|after| {
                    rewrite_calls(&mut after.trigger, candidate, ordinal, call_count)
                        && rewrite_calls(&mut after.body, candidate, ordinal, call_count)
                })
        }
        CoreExpr::If { clauses } => clauses.iter_mut().all(|clause| {
            rewrite_calls(&mut clause.condition, candidate, ordinal, call_count)
                && rewrite_calls(&mut clause.body, candidate, ordinal, call_count)
        }),
        CoreExpr::RemoteFunRef {
            function, arity, ..
        } if addresses_candidate(function, candidate) && *arity == candidate.arity => false,
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => true,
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

/// Checks each caller before staging it and again after rewriting.
fn function_uses_callee(function: &CoreFunction, candidate: &ProjectionCallee) -> bool {
    function.clauses.iter().any(|clause| {
        clause
            .guard
            .as_ref()
            .and_then(|guard| guard.core_expr.as_ref())
            .is_some_and(|expr| expr_uses_callee(expr, candidate))
            || clause
                .body
                .core_expr
                .as_ref()
                .is_some_and(|expr| expr_uses_callee(expr, candidate))
    })
}

/// Reports whether an expression contains a direct call or reference to a helper.
fn expr_uses_callee(expr: &CoreExpr, candidate: &ProjectionCallee) -> bool {
    match expr {
        CoreExpr::Call { function, args, .. } => {
            (addresses_candidate(function, candidate) && args.len() == candidate.arity)
                || args.iter().any(|arg| expr_uses_callee(arg, candidate))
        }
        CoreExpr::RemoteFunRef {
            function, arity, ..
        } => addresses_candidate(function, candidate) && *arity == candidate.arity,
        CoreExpr::RemoteCall { args, .. } | CoreExpr::ConstructorCall { args, .. } => {
            args.iter().any(|arg| expr_uses_callee(arg, candidate))
        }
        CoreExpr::Intrinsic(call) => call.args.iter().any(|arg| expr_uses_callee(arg, candidate)),
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            items.iter().any(|item| expr_uses_callee(item, candidate))
        }
        CoreExpr::Map(fields) => fields
            .iter()
            .any(|field| expr_uses_callee(&field.value, candidate)),
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            fields
                .iter()
                .any(|field| expr_uses_callee(&field.value, candidate))
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            expr_uses_callee(base, candidate)
                || fields
                    .iter()
                    .any(|field| expr_uses_callee(&field.value, candidate))
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => expr_uses_callee(head, candidate) || expr_uses_callee(tail, candidate),
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Lam { body: base, .. } => expr_uses_callee(base, candidate),
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            expr_uses_callee(expr, candidate)
                || generators
                    .iter()
                    .any(|generator| expr_uses_callee(&generator.source, candidate))
                || guards
                    .iter()
                    .any(|guard| expr_uses_callee(guard, candidate))
        }
        CoreExpr::Let { bindings, body } => {
            bindings
                .iter()
                .any(|binding| expr_uses_callee(&binding.value, candidate))
                || expr_uses_callee(body, candidate)
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            args.iter().any(|arg| expr_uses_callee(arg, candidate))
                || expr_uses_callee(record, candidate)
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            expr_uses_callee(receiver, candidate)
                || args.iter().any(|arg| expr_uses_callee(arg, candidate))
        }
        CoreExpr::FunctionCall { callee, args } => {
            expr_uses_callee(callee, candidate)
                || args.iter().any(|arg| expr_uses_callee(arg, candidate))
        }
        CoreExpr::SqlQuery { parameters, .. } => parameters
            .iter()
            .any(|parameter| expr_uses_callee(parameter, candidate)),
        CoreExpr::Case { scrutinee, clauses } => {
            expr_uses_callee(scrutinee, candidate)
                || clauses.iter().any(|clause| {
                    clause
                        .guard
                        .as_ref()
                        .is_some_and(|guard| expr_uses_callee(guard, candidate))
                        || expr_uses_callee(&clause.body, candidate)
                })
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            expr_uses_callee(body, candidate)
                || of_clauses.iter().chain(catch_clauses.iter()).any(|clause| {
                    clause
                        .guard
                        .as_ref()
                        .is_some_and(|guard| expr_uses_callee(guard, candidate))
                        || expr_uses_callee(&clause.body, candidate)
                })
                || after_clause.as_ref().is_some_and(|after| {
                    expr_uses_callee(&after.trigger, candidate)
                        || expr_uses_callee(&after.body, candidate)
                })
        }
        CoreExpr::If { clauses } => clauses.iter().any(|clause| {
            expr_uses_callee(&clause.condition, candidate)
                || expr_uses_callee(&clause.body, candidate)
        }),
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_) => false,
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
            CoreExpr::FieldAccess { base, .. } if matches!(base.as_ref(), CoreExpr::Var(name) if name == self.target) =>
            {
                self.projected = true;
                **base = self.replacement.clone();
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
