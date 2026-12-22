//! Free-variable discovery for checked CoreIR expressions.

use std::collections::HashSet;

use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreFunctionClause, CoreLetBinding, CorePattern,
};

/// Returns the free value references in a function clause body or guard.
pub(crate) fn free_clause_variables(
    function: &CoreFunction,
    clause: &CoreFunctionClause,
    expr: &CoreExpr,
) -> HashSet<String> {
    free_variables_with_bindings(
        expr,
        function
            .params
            .iter()
            .map(|parameter| parameter.name.clone()),
        clause.core_patterns.iter().flatten(),
    )
}

/// Returns the names read by an expression outside its lexical bindings.
pub(in crate::compiler::native_ir) fn free_variables(expr: &CoreExpr) -> HashSet<String> {
    free_variables_with_bindings(expr, [], [])
}

/// Continuations stay in the same module. Only lexical bindings cross the
/// split, including bound callbacks represented as direct calls in Core.
pub(in crate::compiler::native_ir) fn lexical_captures(
    expr: &CoreExpr,
    locals: &HashSet<String>,
) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    collect_free_variables(expr, &mut HashSet::new(), &mut |read| {
        let (FreeRead::Value(name) | FreeRead::Call(name, _)) = read;
        if locals.contains(name) {
            names.insert(name.to_owned());
        }
    });
    names.into_iter().collect()
}

/// Returns free reads after admitting enclosing parameters and clause patterns.
pub(in crate::compiler::native_ir) fn free_variables_with_bindings<'a>(
    expr: &CoreExpr,
    parameters: impl IntoIterator<Item = String>,
    patterns: impl IntoIterator<Item = &'a CorePattern>,
) -> HashSet<String> {
    let mut free = HashSet::new();
    let mut bound = parameters.into_iter().collect();
    for pattern in patterns {
        bind_pattern(pattern, &mut bound);
    }
    collect_free_variables(expr, &mut bound, &mut |read| {
        if let FreeRead::Value(name) = read {
            free.insert(name.to_owned());
        }
    });
    free
}

/// A value or direct call whose name is not bound in the enclosing scope.
pub(in crate::compiler::native_ir) enum FreeRead<'a> {
    Value(&'a str),
    Call(&'a str, usize),
}

/// Source CoreIR still spells a bound callback invocation like a direct call.
/// Only unbound names participate in module import resolution.
pub(in crate::compiler::native_ir) fn visit_free_calls(
    function: &CoreFunction,
    clause: &CoreFunctionClause,
    expr: &CoreExpr,
    mut visit: impl FnMut(&str, usize),
) {
    visit_free_reads(function, clause, expr, |read| {
        if let FreeRead::Call(name, arity) = read {
            visit(name, arity);
        }
    });
}

/// Visits unbound calls and values together, including nested lexical scopes.
pub(in crate::compiler::native_ir) fn visit_free_reads(
    function: &CoreFunction,
    clause: &CoreFunctionClause,
    expr: &CoreExpr,
    mut visit: impl FnMut(FreeRead<'_>),
) {
    let mut bound = function
        .params
        .iter()
        .map(|param| param.name.clone())
        .collect();
    for pattern in clause.core_patterns.iter().flatten() {
        bind_pattern(pattern, &mut bound);
    }
    collect_free_variables(expr, &mut bound, &mut visit);
}

/// Returns every lexical name introduced by a checked binding pattern.
pub(crate) fn pattern_bound_names(pattern: &CorePattern) -> HashSet<String> {
    let mut names = HashSet::new();
    bind_pattern(pattern, &mut names);
    names
}

/// Traverses one expression while tracking lexical bindings and free reads.
fn collect_free_variables(
    expr: &CoreExpr,
    bound: &mut HashSet<String>,
    free: &mut impl FnMut(FreeRead<'_>),
) {
    match expr {
        CoreExpr::Var(name) if !matches!(name.as_str(), "Unit" | "true" | "false") => {
            if !bound.contains(name) {
                free(FreeRead::Value(name));
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            collect_many(items, bound, free);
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
            collect_free_variables(head, bound, free);
            collect_free_variables(tail, bound, free);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let original = bound.clone();
            for generator in generators {
                collect_free_variables(&generator.source, bound, free);
                bind_pattern(&generator.pattern, bound);
            }
            collect_many(guards, bound, free);
            collect_free_variables(expr, bound, free);
            *bound = original;
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                collect_free_variables(&field.value, bound, free);
            }
        }
        CoreExpr::Call { function, args, .. } => {
            if !bound.contains(function) {
                free(FreeRead::Call(function, args.len()));
            }
            collect_many(args, bound, free);
        }
        CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            collect_many(args, bound, free);
        }
        CoreExpr::FunctionCall { callee, args } => {
            collect_free_variables(callee, bound, free);
            collect_many(args, bound, free);
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                collect_free_variables(&field.value, bound, free);
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            collect_free_variables(base, bound, free);
            for field in fields {
                collect_free_variables(&field.value, bound, free);
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            collect_many(args, bound, free);
            collect_free_variables(record, bound, free);
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            collect_free_variables(receiver, bound, free);
            collect_many(args, bound, free);
        }
        CoreExpr::UnaryOp { operand, .. } => collect_free_variables(operand, bound, free),
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. } => collect_free_variables(base, bound, free),
        CoreExpr::Let { bindings, body } => {
            let original = bound.clone();
            for binding in bindings {
                collect_free_variables(&binding.value, bound, free);
                bind_pattern(&binding.pattern, bound);
            }
            collect_free_variables(body, bound, free);
            *bound = original;
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                collect_free_variables(&clause.condition, bound, free);
                collect_free_variables(&clause.body, bound, free);
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            collect_free_variables(scrutinee, bound, free);
            collect_case_clauses(clauses, bound, free);
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            collect_free_variables(body, bound, free);
            collect_case_clauses(of_clauses, bound, free);
            collect_case_clauses(catch_clauses, bound, free);
            if let Some(after) = after_clause {
                collect_free_variables(&after.trigger, bound, free);
                collect_free_variables(&after.body, bound, free);
            }
        }
        CoreExpr::Lam { params, body, .. } => {
            let original = bound.clone();
            for pattern in params {
                bind_pattern(pattern, bound);
            }
            collect_free_variables(body, bound, free);
            *bound = original;
        }
        CoreExpr::SqlQuery { parameters, .. } => collect_many(parameters, bound, free),
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::RemoteFunRef { .. }
        | CoreExpr::Var(_) => {}
    }
}

fn collect_many(
    expressions: &[CoreExpr],
    bound: &mut HashSet<String>,
    free: &mut impl FnMut(FreeRead<'_>),
) {
    for expression in expressions {
        collect_free_variables(expression, bound, free);
    }
}

fn collect_case_clauses(
    clauses: &[crate::terlan_typeck::CoreCaseClause],
    bound: &mut HashSet<String>,
    free: &mut impl FnMut(FreeRead<'_>),
) {
    for clause in clauses {
        let original = bound.clone();
        bind_pattern(&clause.pattern, bound);
        if let Some(guard) = &clause.guard {
            collect_free_variables(guard, bound, free);
        }
        collect_free_variables(&clause.body, bound, free);
        *bound = original;
    }
}

fn bind_pattern(pattern: &CorePattern, bound: &mut HashSet<String>) {
    match pattern {
        CorePattern::Var(name) => {
            bound.insert(name.clone());
        }
        CorePattern::Alias { alias, pattern } => {
            bound.insert(alias.clone());
            bind_pattern(pattern, bound);
        }
        CorePattern::Tuple(patterns) | CorePattern::List(patterns) => {
            for pattern in patterns {
                bind_pattern(pattern, bound);
            }
        }
        CorePattern::ListCons { head, tail } => {
            bind_pattern(head, bound);
            bind_pattern(tail, bound);
        }
        CorePattern::Map(fields) => {
            for field in fields {
                bind_pattern(&field.value, bound);
            }
        }
        CorePattern::Record { fields, .. } => {
            for field in fields {
                bind_pattern(&field.value, bound);
            }
        }
        CorePattern::Constructor { args, .. } => {
            for pattern in args {
                bind_pattern(pattern, bound);
            }
        }
        CorePattern::BinaryLayout { fields, .. } => {
            for field in fields {
                if field.name != "_" {
                    bound.insert(field.name.clone());
                }
            }
        }
        CorePattern::StringPattern(segments) => {
            for segment in segments {
                if let crate::terlan_typeck::CoreStringPatternSegment::Capture(capture) = segment {
                    bound.insert(capture.name.clone());
                }
            }
        }
        CorePattern::Wildcard
        | CorePattern::Int(_)
        | CorePattern::Float(_)
        | CorePattern::String(_)
        | CorePattern::Atom(_) => {}
    }
}

/// Locate the initializer whose value a let returns, following aliases in
/// reverse lexical order. A nested effect sequence may forward an outer
/// value. A local initializer or a destructuring pattern shadows it.
pub(in crate::compiler::native_ir) fn result_binding(
    bindings: &[CoreLetBinding],
    body: &CoreExpr,
) -> Option<usize> {
    let mut scopes = Vec::new();
    let mut value = body;
    while let CoreExpr::Let { bindings, body } = value {
        scopes.push((false, bindings.as_slice()));
        value = body;
    }
    let CoreExpr::Var(name) = value else {
        return None;
    };
    let mut name = name.as_str();
    for (outer, scope) in scopes.into_iter().rev().chain([(true, bindings)]) {
        for (index, binding) in scope.iter().enumerate().rev() {
            if let CorePattern::Var(bound) = &binding.pattern {
                if bound == name {
                    match &binding.value {
                        CoreExpr::Var(previous) => name = previous,
                        _ => return outer.then_some(index),
                    }
                }
            } else if pattern_bound_names(&binding.pattern).contains(name) {
                return None;
            }
        }
    }
    None
}
