//! Iterative static-callable budget preflight across the complete CoreIR tree.

use crate::terlan_typeck::{CoreExpr, CorePattern};
use std::collections::{HashMap, HashSet};

use super::MAX_STATIC_CALL_EXPANSIONS;

/// Check the expansion bound and decide whether early normalization has
/// any work in one iterative walk. An empty name set still requires a pass
/// when a lambda is applied directly, without a local binding.
pub(super) fn inspect(expr: &CoreExpr, early: bool) -> Result<Option<HashSet<String>>, String> {
    let mut pending = vec![expr];
    let mut immediate = 0usize;
    let mut direct = false;
    let mut stored = false;
    while let Some(node) = pending.pop() {
        match node {
            CoreExpr::FunctionCall { callee, .. }
                if matches!(
                    callee.as_ref(),
                    CoreExpr::Lam { .. } | CoreExpr::RemoteFunRef { .. }
                ) =>
            {
                immediate = immediate.saturating_add(1);
                if early && !direct {
                    direct = simple_lambda(callee);
                }
                if immediate > MAX_STATIC_CALL_EXPANSIONS && (!early || direct) {
                    break;
                }
            }
            CoreExpr::Let { bindings, .. } if early && !stored => {
                stored = bindings.iter().any(|binding| simple_lambda(&binding.value));
            }
            _ => {}
        }
        push_children(node, &mut pending);
    }
    let names = if stored && !(direct && immediate > MAX_STATIC_CALL_EXPANSIONS) {
        invoked_lambdas(expr)
    } else {
        HashSet::new()
    };
    if early && !direct && names.is_empty() {
        return Ok(None);
    }
    if immediate > MAX_STATIC_CALL_EXPANSIONS {
        return Err(format!(
            "error[native_ir.specialization_limit]: static function-value expansion exceeds {MAX_STATIC_CALL_EXPANSIONS} calls"
        ));
    }
    Ok(early.then_some(names))
}

fn push_children<'a>(expr: &'a CoreExpr, pending: &mut Vec<&'a CoreExpr>) {
    match expr {
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            pending.extend(items);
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
            pending.push(head);
            pending.push(tail);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            pending.push(expr);
            pending.extend(generators.iter().map(|generator| &generator.source));
            pending.extend(guards);
        }
        CoreExpr::Map(fields) => pending.extend(fields.iter().map(|field| &field.value)),
        CoreExpr::RemoteCall { args, .. }
        | CoreExpr::Call { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            pending.extend(args);
        }
        CoreExpr::FunctionCall { callee, args } => {
            pending.push(callee);
            pending.extend(args);
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            pending.extend(fields.iter().map(|field| &field.value));
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            pending.push(base);
            pending.extend(fields.iter().map(|field| &field.value));
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            pending.extend(args);
            pending.push(record);
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            pending.push(receiver);
            pending.extend(args);
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Lam { body: base, .. } => pending.push(base),
        CoreExpr::Let { bindings, body } => {
            pending.extend(bindings.iter().map(|binding| &binding.value));
            pending.push(body);
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                pending.push(&clause.condition);
                pending.push(&clause.body);
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            pending.push(scrutinee);
            push_clauses(clauses, pending);
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            pending.push(body);
            push_clauses(of_clauses, pending);
            push_clauses(catch_clauses, pending);
            if let Some(after) = after_clause {
                pending.push(&after.trigger);
                pending.push(&after.body);
            }
        }
        CoreExpr::SqlQuery { parameters, .. } => pending.extend(parameters),
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}

fn push_clauses<'a>(
    clauses: &'a [crate::terlan_typeck::CoreCaseClause],
    pending: &mut Vec<&'a CoreExpr>,
) {
    for clause in clauses {
        if let Some(guard) = &clause.guard {
            pending.push(guard);
        }
        pending.push(&clause.body);
    }
}

pub(super) fn simple_lambda(value: &CoreExpr) -> bool {
    matches!(value, CoreExpr::Lam {params, ..}
        if params.iter().all(|p| matches!(p, CorePattern::Var(_))))
}

/// Select local lambdas used as callees or direct inputs to a signature.
/// A struct field supplies the same callback contract as a call parameter.
/// Other escapes keep the whole alias chain available for closure conversion.
/// Name collisions can only defer work. The rewriter tracks lexical scope.
fn invoked_lambdas(expr: &CoreExpr) -> HashSet<String> {
    let mut pending = vec![expr];
    let mut lambdas = HashSet::new();
    let mut calls = HashSet::new();
    let mut escapes = HashSet::new();
    let mut aliases = HashMap::<&str, Vec<&str>>::new();
    while let Some(node) = pending.pop() {
        match node {
            CoreExpr::Let { bindings, body } => {
                pending.push(body);
                for binding in bindings {
                    if let CorePattern::Var(name) = &binding.pattern {
                        match &binding.value {
                            value if simple_lambda(value) => {
                                lambdas.insert(name.as_str());
                            }
                            CoreExpr::Var(source) => {
                                aliases.entry(name).or_default().push(source);
                                continue;
                            }
                            _ => {}
                        }
                    }
                    pending.push(&binding.value);
                }
            }
            CoreExpr::Call { function, args, .. } => {
                calls.insert(function.as_str());
                signature_inputs(args, &mut calls, &mut pending);
            }
            CoreExpr::RemoteCall { args, .. } => {
                signature_inputs(args, &mut calls, &mut pending);
            }
            CoreExpr::RecordConstruct { fields, .. } => {
                signature_inputs(
                    fields.iter().map(|field| &field.value),
                    &mut calls,
                    &mut pending,
                );
            }
            CoreExpr::FunctionCall { callee, args } => {
                if let CoreExpr::Var(name) = callee.as_ref() {
                    calls.insert(name.as_str());
                } else {
                    pending.push(callee);
                }
                pending.extend(args);
            }
            CoreExpr::Var(name) => {
                escapes.insert(name.as_str());
            }
            _ => push_children(node, &mut pending),
        }
    }
    if lambdas.is_empty() {
        return HashSet::new();
    }
    for names in [&mut calls, &mut escapes] {
        let mut work = names.iter().copied().collect::<Vec<_>>();
        while let Some(name) = work.pop() {
            for source in aliases.get(name).into_iter().flatten() {
                if names.insert(source) {
                    work.push(source);
                }
            }
        }
    }
    lambdas
        .into_iter()
        .filter(|name| calls.contains(name) && !escapes.contains(name))
        .map(str::to_owned)
        .collect()
}

/// Reify direct references at their use site. Nested expressions keep their
/// own scope and escape rules, including ordinary data and returned closures.
fn signature_inputs<'a>(
    operands: impl IntoIterator<Item = &'a CoreExpr>,
    calls: &mut HashSet<&'a str>,
    pending: &mut Vec<&'a CoreExpr>,
) {
    for operand in operands {
        if let CoreExpr::Var(name) = operand {
            calls.insert(name);
        } else {
            pending.push(operand);
        }
    }
}
