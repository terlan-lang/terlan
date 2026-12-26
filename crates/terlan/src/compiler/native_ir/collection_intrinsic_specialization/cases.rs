//! Propagate collection witnesses without recursing down binding continuations.

use super::{merge_witness, replace_binding_type, specialize_expr, FunctionTypes};
use crate::terlan_typeck::{CoreCaseClause, CoreExpr, CoreType};
use std::collections::HashMap;

/// Each success sees previous bindings. Each fallback sees only its own
/// pattern and the scope at that step. Join witnesses from the inside out
/// in source arm order, even when an intermediate branch has no witness.
pub(super) fn specialize(
    mut expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let mut scope = variables.clone();
    let mut exits = Vec::new();
    let mut result = loop {
        let CoreExpr::Case { scrutinee, clauses } = expr else {
            break specialize_expr(expr, &scope, functions, module);
        };
        let ty = specialize_expr(scrutinee, &scope, functions, module);
        if let Some(ty) = &ty {
            if matches!(
                scrutinee.as_ref(),
                CoreExpr::Call { .. } | CoreExpr::Tuple(_)
            ) {
                let call = std::mem::replace(scrutinee.as_mut(), CoreExpr::Atom("Unit".into()));
                **scrutinee = CoreExpr::Cast {
                    expr: Box::new(call),
                    target_type: ty.clone(),
                };
            }
        }
        let branch = |clause: &mut CoreCaseClause| {
            specialize_arm(clause, ty.as_ref(), &scope, functions, module)
        };
        if !clauses.first().is_some_and(|c| c.binding_success) {
            let mut witness = (!clauses.is_empty()).then_some(CoreType::Never);
            for clause in clauses {
                merge_witness(&mut witness, branch(clause));
            }
            break witness;
        }
        let (success, failures) = clauses.split_first_mut().expect("checked binding success");
        exits.push(failures.iter_mut().map(branch).collect::<Vec<_>>());
        replace_binding_type(&success.pattern, ty.as_ref(), &mut scope, functions, module);
        if let Some(guard) = &mut success.guard {
            specialize_expr(guard, &scope, functions, module);
        }
        expr = &mut success.body;
    };
    for failures in exits.into_iter().rev() {
        for failure in failures {
            merge_witness(&mut result, failure);
        }
    }
    result
}

/// Bind the pattern before visiting either the guard or the result. An
/// outer List[Never] must never replace a shadowing payload with [].
fn specialize_arm(
    clause: &mut CoreCaseClause,
    subject: Option<&CoreType>,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let mut arm = variables.clone();
    replace_binding_type(&clause.pattern, subject, &mut arm, functions, module);
    if let Some(guard) = &mut clause.guard {
        specialize_expr(guard, &arm, functions, module);
    }
    specialize_expr(&mut clause.body, &arm, functions, module)
}

/// A try without success arms returns the protected result directly.
/// Catch patterns always bind the failure status. Cleanup sees neither.
pub(super) fn specialize_protected(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let CoreExpr::Try {
        body,
        of_clauses,
        catch_clauses,
        after_clause,
    } = expr
    else {
        return None;
    };
    let protected = specialize_expr(body, variables, functions, module);
    let mut witness = if of_clauses.is_empty() {
        protected.clone()
    } else {
        Some(CoreType::Never)
    };
    for (clauses, subject) in CoreType::try_subjects(of_clauses, catch_clauses, protected.as_ref())
    {
        for clause in clauses {
            merge_witness(
                &mut witness,
                specialize_arm(clause, subject, variables, functions, module),
            );
        }
    }
    if let Some(after) = after_clause {
        specialize_expr(&mut after.trigger, variables, functions, module);
        specialize_expr(&mut after.body, variables, functions, module);
    }
    witness
}
