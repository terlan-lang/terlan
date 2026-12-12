//! Branch result inference preserves lexical pattern scope and existing layouts.
use super::super::pattern_types::bind_pattern_types_with_templates;
use super::{
    contains_implicit_generic_type, infer_type, CallableTemplates, CoreExpr, CoreType, HashMap,
};
use crate::compiler::native_ir::{
    expression::free_variable_analysis::pattern_bound_names, structured_case::control_type_covers,
};
use crate::terlan_typeck::CoreCaseClause;

pub(super) fn infer_case_type(
    scrutinee: &CoreExpr,
    clauses: &[CoreCaseClause],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let scrutinee_type = infer_type(scrutinee, variables, templates, module);
    let inferred = clauses
        .iter()
        .map(|clause| {
            let mut locals = variables.clone();
            for name in pattern_bound_names(&clause.pattern) {
                locals.remove(&name);
            }
            if let Some(ty) = &scrutinee_type {
                bind_pattern_types_with_templates(
                    &clause.pattern,
                    ty,
                    &mut locals,
                    templates,
                    module,
                );
            }
            infer_type(&clause.body, &locals, templates, module)
        })
        .collect::<Option<Vec<_>>>()?;
    common_branch_type(inferred)
}

/// Retains an existing concrete branch type that covers every result, including
/// a sum alongside one of its variants, without inventing a native layout.
pub(super) fn common_branch_type(inferred: Vec<CoreType>) -> Option<CoreType> {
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
    } else {
        let first = inferred.first()?;
        inferred
            .iter()
            .all(|candidate| candidate == first)
            .then(|| first.clone())
    }
}
