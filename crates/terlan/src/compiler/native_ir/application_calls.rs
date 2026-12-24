//! Closed-application call locality checks for direct AOT admission.

use std::collections::HashSet;

use crate::terlan_typeck::{CoreExpr, CoreLetBinding, CorePattern};

use super::{condition_yield_region_at_depth, expr_is_scalar, YieldRegion};

/// Tail-call fast paths may lower arguments directly only when evaluating them
/// cannot suspend. Otherwise their eager evaluation needs continuation lowering.
pub(super) fn arguments_are_non_suspending(
    args: &[CoreExpr],
    suspending: &HashSet<(String, usize)>,
) -> bool {
    args.iter()
        .all(|argument| !may_suspend(argument, suspending))
}

/// Extracts the first suspending argument while preserving eager prefix order.
pub(super) fn eager_argument_yield<'a>(
    args: impl IntoIterator<Item = &'a CoreExpr> + Clone,
    depth: usize,
) -> Option<(YieldRegion, Vec<CoreExpr>)> {
    for (yield_index, arg) in args.clone().into_iter().enumerate() {
        let Some(mut region) = condition_yield_region_at_depth(arg, depth.saturating_add(1)) else {
            if !expr_is_scalar(arg) {
                return None;
            }
            continue;
        };
        let mut resumed = Vec::new();
        let mut prefix = Vec::with_capacity(yield_index + region.prefix.len());
        let mut remaining = args.into_iter();
        for (index, earlier) in remaining.by_ref().take(yield_index).enumerate() {
            // In particular, preserve tagged-tuple discriminants across a
            // direct runtime transition; a literal needs no capture slot.
            if matches!(earlier, CoreExpr::Atom(_)) {
                resumed.push(earlier.clone());
                continue;
            }
            let name = format!("$native_eager_arg_{depth}_{index}");
            prefix.push(CoreLetBinding {
                pattern: CorePattern::Var(name.clone()),
                value: earlier.clone(),
            });
            resumed.push(CoreExpr::Var(name));
        }
        prefix.append(&mut region.prefix);
        resumed.push(region.resume.clone());
        resumed.extend(remaining.skip(1).cloned());
        region.prefix = prefix;
        return Some((region, resumed));
    }
    None
}

/// Visit every direct call site and count the transitions which do not
/// depend on a statically resolved target. Deferred bodies run separately.
pub(super) fn walk_immediate_calls(
    expr: &CoreExpr,
    visit: &mut impl FnMut(&str, &[CoreExpr]),
) -> usize {
    walk_call_scope(expr, &mut |node| {
        if let CoreExpr::Call { function, args, .. } = node {
            visit(function, args);
        }
    })
}

/// Visit each immediate expression, including the lambda that introduces
/// a deferred body. Only immediate transitions count against this scope.
pub(super) fn walk_call_scope(expr: &CoreExpr, visit: &mut impl FnMut(&CoreExpr)) -> usize {
    let mut transitions = 0;
    any_evaluated(expr, &mut |node| {
        visit(node);
        transitions += usize::from(matches!(node, CoreExpr::FunctionCall { .. }));
        transitions += usize::from(super::is_process_transition(node));
        false
    });
    transitions
}

/// Short-circuit over one evaluation scope. Locality, closure admission and
/// continuation counts must agree on the expressions that can run here.
pub(super) fn any_evaluated(expr: &CoreExpr, test: &mut impl FnMut(&CoreExpr) -> bool) -> bool {
    search::<false>(expr, test)
}

/// Search across lexical scopes, including deferred lambda bodies.
pub(super) fn any_expression(expr: &CoreExpr, test: &mut impl FnMut(&CoreExpr) -> bool) -> bool {
    search::<true>(expr, test)
}

fn search<const ENTER_LAMBDAS: bool>(
    expr: &CoreExpr,
    test: &mut impl FnMut(&CoreExpr) -> bool,
) -> bool {
    test(expr)
        || ((ENTER_LAMBDAS || !matches!(expr, CoreExpr::Lam { .. }))
            && any_child(expr, |child| search::<ENTER_LAMBDAS>(child, test)))
}

/// Exhaustive child order for both dependency discovery and eager execution.
/// The caller decides which lexical scopes to enter and can stop at a match.
pub(super) fn any_child<'a>(
    expr: &'a CoreExpr,
    mut walk: impl FnMut(&'a CoreExpr) -> bool,
) -> bool {
    match expr {
        CoreExpr::Call { args, .. }
        | CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            args.iter().any(&mut walk)
        }
        CoreExpr::FunctionCall { callee, args } => walk(callee) || args.iter().any(&mut walk),
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            items.iter().any(&mut walk)
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        } => walk(head) || walk(tail),
        CoreExpr::Map(fields) => fields.iter().any(|field| walk(&field.value)),
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            fields.iter().any(|field| walk(&field.value))
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            walk(base) || fields.iter().any(|field| walk(&field.value))
        }
        CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => walk(base),
        CoreExpr::ConstructorChain { args, record, .. } => {
            args.iter().any(&mut walk) || walk(record)
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            walk(receiver) || args.iter().any(&mut walk)
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            walk(expr)
                || generators.iter().any(|generator| walk(&generator.source))
                || guards.iter().any(&mut walk)
        }
        CoreExpr::UnaryOp { operand, .. } | CoreExpr::Cast { expr: operand, .. } => walk(operand),
        CoreExpr::BinaryOp { left, right, .. } => walk(left) || walk(right),
        CoreExpr::Let { bindings, body } => {
            bindings.iter().any(|binding| walk(&binding.value)) || walk(body)
        }
        CoreExpr::If { clauses } => clauses
            .iter()
            .any(|clause| walk(&clause.condition) || walk(&clause.body)),
        CoreExpr::Case { scrutinee, clauses } => {
            walk(scrutinee)
                || clauses.iter().any(|clause| {
                    clause.guard.as_ref().is_some_and(&mut walk) || walk(&clause.body)
                })
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            walk(body)
                || of_clauses.iter().chain(catch_clauses).any(|clause| {
                    clause.guard.as_ref().is_some_and(&mut walk) || walk(&clause.body)
                })
                || after_clause
                    .as_ref()
                    .is_some_and(|after| walk(&after.trigger) || walk(&after.body))
        }
        CoreExpr::SqlQuery { parameters, .. } => parameters.iter().any(&mut walk),
        CoreExpr::Lam { body, .. } => walk(body),
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => false,
    }
}

pub(super) fn expr_calls_are_local(expr: &CoreExpr, identities: &HashSet<(&str, usize)>) -> bool {
    !any_evaluated(expr, &mut |node| match node {
        CoreExpr::Call { function, args, .. } => {
            !identities.contains(&(function.as_str(), args.len()))
        }
        _ => false,
    })
}

/// A scheduling primitive and a suspension-capable call both prevent eager
/// evaluation. Call-only admission checks targets independently.
pub(super) fn may_suspend(expr: &CoreExpr, suspending: &HashSet<(String, usize)>) -> bool {
    any_evaluated(expr, &mut |node| {
        super::is_process_transition(node) || suspending_call(node, suspending)
    })
}

pub(super) fn suspending_call(node: &CoreExpr, suspending: &HashSet<(String, usize)>) -> bool {
    match node {
        CoreExpr::FunctionCall { .. } => true,
        CoreExpr::Call { function, args, .. } => {
            !suspending.is_empty() && suspending.contains(&(function.clone(), args.len()))
        }
        _ => false,
    }
}

pub(super) fn calls_are_local_and_synchronous(
    expr: &CoreExpr,
    identities: &HashSet<(&str, usize)>,
    suspending: &HashSet<(String, usize)>,
) -> bool {
    !any_evaluated(expr, &mut |node| {
        suspending_call(node, suspending)
            || matches!(node, CoreExpr::Call {function,args,..} if !identities.contains(&(function.as_str(), args.len())))
    })
}

#[test]
fn full_expression_search_stops_inside_deferred_guards() {
    use crate::terlan_typeck::CoreCaseClause;
    let expr = CoreExpr::Tuple(vec![
        CoreExpr::Lam {
            params: vec![],
            parameter_types: vec![],
            body: Box::new(CoreExpr::Case {
                scrutinee: Box::new(CoreExpr::Var("input".into())),
                clauses: vec![CoreCaseClause {
                    binding_success: false,
                    pattern: CorePattern::Var("value".into()),
                    guard: Some(CoreExpr::Var("hit".into())),
                    body: CoreExpr::Var("body".into()),
                }],
            }),
        },
        CoreExpr::Var("sibling".into()),
    ]);
    let mut visited = Vec::new();
    let mut search = |node: &CoreExpr| match node {
        CoreExpr::Var(name) => {
            visited.push(name.clone());
            name == "hit"
        }
        _ => false,
    };
    assert!(!any_evaluated(&expr, &mut search));
    assert!(any_expression(&expr, &mut search));
    assert_eq!(visited, ["sibling", "input", "hit"]);
}
