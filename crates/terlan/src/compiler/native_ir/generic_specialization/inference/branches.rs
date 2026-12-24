//! Branch result inference preserves lexical pattern scope and existing layouts.
use super::super::pattern_types::bind_pattern_types_with_templates;
use super::{
    contains_implicit_generic_type, infer_type, CallableTemplates, CoreExpr, CoreType, HashMap,
};
use crate::compiler::native_ir::{
    expression::free_variable_analysis::pattern_bound_names,
    structured_case::{compatible_tagged_branches, control_type_covers, merge_control_types},
};
use crate::terlan_typeck::CoreCaseClause;

pub(super) fn infer_match_type(
    scrutinee: &CoreExpr,
    clauses: &[CoreCaseClause],
    catches: &[CoreCaseClause],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let scrutinee_type = infer_type(scrutinee, variables, templates, module);
    let mut inferred = Vec::new();
    if clauses.is_empty() {
        // A protected expression without success arms returns its own value.
        inferred.push(scrutinee_type.clone()?);
    }
    for (arms, subject) in CoreType::try_subjects(clauses, catches, scrutinee_type.as_ref()) {
        for clause in arms {
            let mut locals = variables.clone();
            for name in pattern_bound_names(&clause.pattern) {
                locals.remove(&name);
            }
            if let Some(ty) = subject {
                bind_pattern_types_with_templates(
                    &clause.pattern,
                    ty,
                    &mut locals,
                    templates,
                    module,
                );
            }
            inferred.push(infer_type(&clause.body, &locals, templates, module)?);
        }
    }
    common_branch_type(inferred)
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
