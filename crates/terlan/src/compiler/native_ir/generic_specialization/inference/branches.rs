//! Branch result inference preserves lexical pattern scope and existing layouts.
use super::super::rebind_pattern;
use super::{contains_implicit_generic_type, CallableTemplates, CoreExpr, CoreType, HashMap};
use crate::compiler::native_ir::structured_case::{
    compatible_tagged_branches, control_type_covers, merge_control_types,
};

/// Evaluate each arm in its lexical scope. Generic inference may join
/// compatible layouts, while storage recovery requires identical origins.
pub(in crate::compiler::native_ir) fn infer_match_results(
    expr: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
    infer: impl Fn(&CoreExpr, &HashMap<String, CoreType>) -> Option<CoreType>,
) -> Option<Vec<CoreType>> {
    let (scrutinee, clauses, catches) = match expr {
        CoreExpr::Case { scrutinee, clauses } if !clauses.is_empty() => {
            (scrutinee, clauses.as_slice(), &[][..])
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            ..
        } => (body, of_clauses.as_slice(), catch_clauses.as_slice()),
        _ => return None,
    };
    let scrutinee_type = infer(scrutinee, variables);
    let mut inferred = Vec::with_capacity(clauses.len().max(1) + catches.len());
    // A protected expression without success arms returns its own value.
    if clauses.is_empty() {
        inferred.push(scrutinee_type.clone()?);
    }
    for (arms, subject) in CoreType::try_subjects(clauses, catches, scrutinee_type.as_ref()) {
        for clause in arms {
            let mut locals = variables.clone();
            rebind_pattern(&clause.pattern, subject, &mut locals, templates, module);
            inferred.push(infer(&clause.body, &locals)?);
        }
    }
    Some(inferred)
}

/// Prefer a declared layout covering every arm. When each arm only contributes
/// a constructor, use the same join as control-flow lowering.
pub(super) fn common_branch_type(inferred: Vec<CoreType>) -> Option<CoreType> {
    if crate::compiler::native_ir::dynamic_return::mixed_number_result(&inferred) {
        return Some(CoreType::Number);
    }
    let concrete = inferred
        .iter()
        .filter(|ty| !contains_implicit_generic_type(ty))
        .collect::<Vec<_>>();
    if !concrete.is_empty() {
        concrete
            .iter()
            .find(|candidate| {
                concrete
                    .iter()
                    .all(|branch| control_type_covers(candidate, branch))
            })
            .map(|candidate| (**candidate).clone())
            .or_else(|| {
                // Whole unions contribute checked payloads. Extra branches
                // may supply new tags, but cannot change a shared tag's type.
                if concrete.iter().any(|ty| matches!(ty, CoreType::Union(_)))
                    && !compatible_tagged_branches(&concrete)
                {
                    return None;
                }
                let mut arms = concrete.into_iter().cloned();
                let first = arms.next()?;
                arms.try_fold(first, merge_control_types)
            })
    } else {
        let first = inferred.first()?;
        inferred
            .iter()
            .all(|candidate| candidate == first)
            .then(|| first.clone())
    }
}
