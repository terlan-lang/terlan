// Native-call admission kept separate from the primary lowering orchestration.

use super::*;

pub(in super::super) fn expr_calls_are_supported(
    expr: &CoreExpr,
    identities: &HashSet<(&str, usize)>,
    suspending: &HashSet<(String, usize)>,
    composable: &HashSet<(String, usize)>,
    tail_position: bool,
) -> bool {
    suspending_call_count(expr, suspending) <= MAX_NATIVE_CALL_COMPOSITION_DEPTH
        && calls_in_checked_scope(expr, identities, suspending, composable, tail_position)
}

/// Each evaluated child is covered by its parent's call budget. A lambda
/// starts its own scope. Recheck rewritten resumes at their new root.
fn calls_in_checked_scope(
    expr: &CoreExpr,
    identities: &HashSet<(&str, usize)>,
    suspending: &HashSet<(String, usize)>,
    composable: &HashSet<(String, usize)>,
    tail_position: bool,
) -> bool {
    let is_composable =
        |function: &str, arity: usize| composable.contains(&(function.to_string(), arity));
    if let Some(region) = composed_call_region(expr, suspending, &is_composable, &HashMap::new()) {
        // `composed_call_region` proves the next evaluation context, and the
        // resume is lowered recursively by `lower_owned_expr_with_yields`.
        // Revalidating the whole resume through the narrower scalar-control
        // predicate rejects valid grouped-let/case continuations. Local-call
        // closure plus the region's explicit gate contracts are the matching
        // admission proof; the recursive lowerer remains authoritative for
        // every later suspension context.
        return region.gates.iter().all(|gate| {
            expr_is_scalar(&gate.condition)
                    && gate.prefix.iter().all(|binding| {
                        calls_are_local_and_synchronous(&binding.value, identities, suspending)
                    })
                    && expr_is_native_control(&gate.bypass_resume)
                    // A gate bypass is the same surrounding continuation as
                    // `region.resume`, with only the short-circuit result
                    // substituted. Recursing into every bypass revalidates
                    // the shared suffix once per boolean term and makes
                    // admission exponential for long assertion pipelines.
                    && expr_calls_are_local(&gate.bypass_resume, identities)
        }) && expr_calls_are_local(expr, identities);
    }
    if let Some(region) = condition_yield_region(expr) {
        return region.prefix.iter().all(|binding| {
            calls_are_local_and_synchronous(&binding.value, identities, suspending)
        }) && expr_calls_are_supported(
            &region.resume,
            identities,
            suspending,
            composable,
            tail_position,
        );
    }
    match expr {
        CoreExpr::Call {
            function,
            args,
            type_args,
        } => {
            let identity = (function.clone(), args.len());
            let is_local = identities.contains(&(function.as_str(), args.len()));
            type_args.is_empty()
                && is_local
                && (!suspending.contains(&identity) || tail_position)
                && args
                    .iter()
                    .all(|arg| calls_are_local_and_synchronous(arg, identities, suspending))
        }
        CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => args
            .iter()
            .all(|arg| calls_are_local_and_synchronous(arg, identities, suspending)),
        CoreExpr::RecordConstruct { fields, .. } => fields
            .iter()
            .all(|field| calls_are_local_and_synchronous(&field.value, identities, suspending)),
        CoreExpr::RecordUpdate { base, fields, .. } => {
            calls_are_local_and_synchronous(base, identities, suspending)
                && fields.iter().all(|field| {
                    calls_are_local_and_synchronous(&field.value, identities, suspending)
                })
        }
        CoreExpr::UnaryOp { operand, .. } => {
            calls_in_checked_scope(operand, identities, suspending, composable, false)
        }
        CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => {
            calls_in_checked_scope(base, identities, suspending, composable, false)
        }
        CoreExpr::BinaryOp { left, right, .. } => {
            calls_in_checked_scope(left, identities, suspending, composable, false)
                && calls_are_local_and_synchronous(right, identities, suspending)
        }
        CoreExpr::Let { bindings, body } => {
            bindings.iter().all(|binding| {
                (calls_are_local_and_synchronous(&binding.value, identities, suspending))
                    || (expr_is_native_control(&binding.value)
                        && calls_in_checked_scope(
                            &binding.value,
                            identities,
                            suspending,
                            composable,
                            false,
                        ))
            }) && calls_in_checked_scope(body, identities, suspending, composable, tail_position)
        }
        CoreExpr::If { clauses } => clauses.iter().all(|clause| {
            calls_in_checked_scope(&clause.condition, identities, suspending, composable, false)
                && calls_in_checked_scope(
                    &clause.body,
                    identities,
                    suspending,
                    composable,
                    tail_position,
                )
        }),
        CoreExpr::Case { scrutinee, clauses } => {
            calls_in_checked_scope(scrutinee, identities, suspending, composable, false)
                && clauses.iter().all(|clause| {
                    clause.guard.as_ref().is_none_or(|guard| {
                        calls_in_checked_scope(guard, identities, suspending, composable, false)
                    }) && calls_in_checked_scope(
                        &clause.body,
                        identities,
                        suspending,
                        composable,
                        tail_position,
                    )
                })
        }
        CoreExpr::Lam { body, .. } => {
            // Creating the closure has no continuation. Its lifted entry runs
            // independently and can compose a suspending short-circuit operand
            // just like a top-level function, within the closure depth limit.
            suspending_call_count(body, suspending) <= MAX_NATIVE_CALL_COMPOSITION_DEPTH
                && ((super::super::is_composable_suspending_body(body, suspending, composable)
                    && expr_calls_are_local(body, identities))
                    || calls_in_checked_scope(body, identities, suspending, composable, true))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_call_budget_is_independent_of_the_enclosing_scope() {
        let targets = HashSet::from([("park".to_string(), 0)]);
        let call = CoreExpr::Call {
            function: "park".into(),
            args: vec![],
            type_args: vec![],
        };
        let accepts = |count| {
            let closure = CoreExpr::Lam {
                params: vec![],
                parameter_types: vec![],
                body: Box::new(CoreExpr::Tuple(vec![call.clone(); count])),
            };
            expr_calls_are_supported(
                &closure,
                &HashSet::from([("park", 0)]),
                &targets,
                &targets,
                true,
            )
        };
        let limit = MAX_NATIVE_CALL_COMPOSITION_DEPTH;
        assert!(accepts(limit));
        assert!(!accepts(limit + 1));
    }
}
