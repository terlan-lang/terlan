//! Qualified trait-call specialization.

use super::*;

/// Resolves a checked qualified trait-operation placeholder to its one
/// declaration-site implementation after generic arguments become concrete.
pub(in crate::compiler::native_ir) fn qualified_trait_callable(
    function: &str,
    args: &[CoreExpr],
    type_args: &[CoreType],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<String> {
    if !function.contains('.') {
        return None;
    }
    let method = function.rsplit('.').next()?;
    let owner = function.strip_suffix(&format!(".{method}"))?;
    let checked_trait_owner = crate::terlan_typeck::bound_trait_dispatch_name(owner);
    if checked_trait_owner.is_none()
        && callable_templates(templates, module, function, args.len()).is_some()
    {
        return None;
    }
    let owner = checked_trait_owner.unwrap_or(owner);
    let mut checked_trait_matches = templates
        .functions
        .values()
        .flatten()
        .filter(|candidate| {
            candidate.trait_method.as_ref().is_some_and(|identity| {
                identity.method == method
                    && (identity.trait_name == owner || identity.dispatch_owner() == owner)
            })
        })
        .filter(|candidate| {
            infer_generic_argument_types(candidate, args, type_args, variables, templates, module)
                .is_ok()
        })
        .map(|candidate| candidate.name.clone());
    if let Some(candidate) = checked_trait_matches.next() {
        if checked_trait_matches.next().is_none() {
            return Some(candidate);
        }
        return None;
    }
    let receiver = infer_type(args.first()?, variables, templates, module)?;
    if let Some(callable) = templates.receiver_callable(method, args.len(), &receiver, module) {
        return Some(callable);
    }
    let suffix = format!(".{method}");
    let mut matched = templates
        .functions
        .iter()
        .filter(|((candidate, arity), _)| *arity == args.len() && candidate.ends_with(&suffix))
        .flat_map(|(_, candidates)| candidates)
        .filter(|candidate| {
            infer_generic_argument_types(candidate, args, type_args, variables, templates, module)
                .is_ok()
        })
        .map(|candidate| candidate.name.clone());
    let candidate = matched.next()?;
    matched.next().is_none().then_some(candidate)
}
