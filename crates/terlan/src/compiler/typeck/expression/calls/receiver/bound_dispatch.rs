//! Checked generic-bound receiver dispatch.

use super::*;

/// Retains the exact trait dispatch selected by an enclosing generic bound.
///
/// A bounded receiver call is parametric even when the receiver later becomes
/// concrete. Lowering it as `__receiver__` would allow an unrelated ordinary
/// receiver method to replace the checked trait implementation.
pub(super) fn infer_current_bound_receiver_call(
    expr: &SyntaxExprOutput,
    trait_name: &str,
    method: &str,
    arg_types: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let result =
        infer_trait_method_call_from_current_bounds(trait_name, method, arg_types, ctx, subst)?;
    if expr.arg_names.iter().all(Option::is_none) {
        let trait_owner = ctx.imported_traits.get(trait_name).map_or_else(
            || {
                if trait_name.contains('.') {
                    trait_name.to_string()
                } else {
                    crate::terlan_hir::public_type_path(ctx.current_module, trait_name)
                }
            },
            |imported| {
                crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name)
            },
        );
        let type_arguments = expr
            .type_args
            .iter()
            .map(|ty| crate::terlan_typeck::core_type_from_text(&ty.text))
            .collect::<Option<Vec<_>>>();
        if let Some(type_arguments) = type_arguments {
            let dispatch_owner = crate::terlan_typeck::bound_trait_dispatch_owner(&trait_owner);
            let call = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                &dispatch_owner,
                method,
                None,
                type_arguments,
                arg_types
                    .iter()
                    .map(|arg| apply_subst(arg, subst))
                    .enumerate(),
            );
            crate::terlan_typeck::checked_receiver_calls::record_overload(
                expr,
                Some((call, Vec::new())),
            );
        }
    }
    Some(result)
}

/// Implicit providers can resolve calls, but their presence in the interface
/// cache alone does not establish that the caller meant to use that trait.
/// Keep the direct argument error when no visible trait has the right arity.
pub(super) fn can_explain_failure(
    ctx: &ExprInferContext<'_>,
    name: &str,
    method: &str,
    arity: usize,
) -> bool {
    if name.contains('.')
        && !ctx
            .current_bounds
            .iter()
            .any(|bound| bound.trait_name == name)
    {
        return false;
    }
    ctx.trait_signatures
        .get(name)
        .and_then(|signature| signature.methods.get(method))
        .is_none_or(|signature| signature.params.len() == arity)
}
