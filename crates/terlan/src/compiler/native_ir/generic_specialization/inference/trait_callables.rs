//! Qualified trait-call specialization.

use super::*;

/// Both pre-rewrite inference and specialization must see the same declarations.
/// Generated body names do not end in the source method name.
pub(super) fn trait_candidates<'a>(
    templates: &'a CallableTemplates,
    owner: &'a str,
    method: &'a str,
    arity: usize,
) -> impl Iterator<Item = &'a CoreFunction> {
    templates
        .functions
        .implementations(method, arity)
        .filter(move |candidate| {
            candidate.trait_method.as_ref().is_some_and(|identity| {
                identity.trait_name == owner || identity.dispatch_owner() == owner
            })
        })
}

/// Resolves a checked qualified trait-operation placeholder to its one
/// declaration-site implementation after generic arguments become concrete.
pub(in crate::compiler::native_ir) fn qualified_trait_callable(
    (owner, method): (&str, &str),
    args: &[CoreExpr],
    type_args: &[CoreType],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<String> {
    let accepts_arguments = |candidate: &&CoreFunction| {
        infer_generic_argument_types(
            candidate,
            Arguments::Inspect(args),
            type_args,
            variables,
            templates,
            module,
            None,
        )
        .is_ok()
    };
    let mut checked_trait_matches = trait_candidates(templates, owner, method, args.len())
        .filter(accepts_arguments)
        .map(|candidate| &candidate.name);
    if let Some(candidate) = checked_trait_matches.next() {
        if checked_trait_matches.next().is_none() {
            return Some(candidate.clone());
        }
        return None;
    }
    let receiver = infer_type(args.first()?, variables, templates, module)?;
    if let Some(callable) = templates.receiver_callable(method, args.len(), &receiver, module) {
        return Some(callable);
    }
    let mut matched = templates
        .functions
        .suffix(method, args.len())
        .flatten()
        .filter(accepts_arguments)
        .map(|candidate| &candidate.name);
    let candidate = matched.next()?;
    matched.next().is_none().then(|| candidate.clone())
}
