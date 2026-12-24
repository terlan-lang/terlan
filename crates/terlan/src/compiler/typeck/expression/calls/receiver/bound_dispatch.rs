//! Checked generic-bound receiver dispatch.

use super::*;

/// Retains the exact trait dispatch selected by an enclosing generic bound.
///
/// A bounded receiver call is parametric even when the receiver later becomes
/// concrete. Lowering it as `__receiver__` would allow an unrelated ordinary
/// receiver method to replace the checked trait implementation.
pub(in crate::compiler::typeck::expression) fn infer_current_bound_receiver_call(
    expr: &SyntaxExprOutput,
    required: Option<&FunctionBound>,
    method: &str,
    arg_types: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Option<Type>, String> {
    if ctx.current_bounds.is_empty() {
        return Ok(None);
    }
    let visible = visible_receiver_trait_names(method, ctx);
    let bounds = required.map_or(ctx.current_bounds, std::slice::from_ref);
    let matched = function_inference::unique_bound_method(method, bounds, ctx, subst, |bound| {
        if required.is_none() && !visible.contains(&bound.trait_name.as_str()) {
            return None;
        }
        let mut trial = subst.clone();
        let (result, mutable, declared) = function_inference::infer_bound_method(
            bound,
            method,
            arg_types,
            &expr.type_args,
            ctx,
            &mut trial,
        )?;
        Some((result, mutable, declared, trial))
    })?;
    let Some((bound, (result, mutable, declared, trial))) = matched else {
        return Ok(None);
    };
    *subst = trial;
    let trait_name = &bound.trait_name;
    if expr.arg_names.iter().all(Option::is_none) {
        let trait_owner = trait_identity(trait_name, ctx);
        let type_arguments = expr
            .type_args
            .iter()
            .map(|ty| crate::terlan_typeck::core_type_argument_from_text(&ty.text))
            .collect::<Option<Vec<_>>>();
        if let Some(type_arguments) = type_arguments {
            let dispatch_owner = crate::terlan_typeck::bound_trait_dispatch_owner(&trait_owner);
            if !mutable {
                crate::terlan_typeck::checked_receiver_calls::record_bound_result(
                    expr,
                    &dispatch_owner,
                    method,
                    apply_subst(&result, subst),
                    ctx,
                );
            }
            let mut call = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                &dispatch_owner,
                method,
                None,
                type_arguments,
                arg_types
                    .iter()
                    .map(|arg| apply_subst(arg, subst))
                    .enumerate(),
            );
            if !mutable {
                call.bound_result = Some(declared.into_boxed_str());
            }
            crate::terlan_typeck::checked_receiver_calls::record_overload(
                expr,
                Some((call, Vec::new())),
            );
        }
    }
    if let Some(receiver) = arg_types.first() {
        return Ok(Some(ctx.command_result(expr, mutable, receiver, result)));
    }
    Ok(Some(result))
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

pub(in super::super) fn visible_receiver_trait_names<'a>(
    method: &str,
    ctx: &'a ExprInferContext<'_>,
) -> Vec<&'a str> {
    let mut names = ctx
        .trait_signatures
        .iter()
        .filter_map(|(trait_name, signature)| {
            let canonical_is_imported_under_alias = trait_name.contains('.')
                && ctx.imported_traits.values().any(|imported| {
                    crate::terlan_hir::public_type_path(
                        &imported.source_module,
                        &imported.source_name,
                    ) == *trait_name
                });
            (!canonical_is_imported_under_alias
                && (signature
                    .methods
                    .get(method)
                    .is_some_and(|signature| signature.has_receiver)
                    || ctx
                        .current_bounds
                        .iter()
                        .any(|bound| bound.trait_name == *trait_name)
                        && collect_trait_methods_with_inheritance(
                            ctx.trait_signatures,
                            trait_name,
                            &mut HashMap::new(),
                            &mut HashSet::new(),
                        )
                        .is_some_and(|methods| {
                            methods
                                .get(method)
                                .is_some_and(|method| method.has_receiver)
                        })))
            .then_some(trait_name.as_str())
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

/// Probe the same visible implementations when contextualizing a callback
/// and when committing the checked trait dispatch.
pub(in super::super) fn trait_receiver_candidates<'a, 'ctx: 'a>(
    method: &'a str,
    arguments: &'a [Type],
    ctx: &'ctx ExprInferContext<'_>,
    subst: &'a HashMap<TypeVarId, Type>,
) -> impl Iterator<Item = (&'ctx str, &'ctx ResolvedTraitMethod)> + 'a {
    let mut candidates = ctx
        .trait_method_calls
        .iter()
        .filter_map(move |((name, key), methods)| {
            if key != method
                || (name.contains('.')
                    && ctx.imported_traits.values().any(|imported| {
                        crate::terlan_hir::public_type_path(
                            &imported.source_module,
                            &imported.source_name,
                        ) == *name
                    }))
            {
                return None;
            }
            // Candidate construction already resolved the inherited signature.
            // Looking up only direct declarations here drops child conformances.
            Some((name, methods))
        })
        .flat_map(move |(name, methods)| {
            methods
                .iter()
                .filter(move |candidate| {
                    candidate.has_receiver
                        && candidate.scheme.params.len() == arguments.len()
                        && candidate
                            .scheme
                            .params
                            .first()
                            .is_some_and(|ty| accepts_dispatch_type(&arguments[0], ty))
                        && trait_method_candidate_matches_call(candidate, arguments, ctx, subst)
                })
                .map(move |candidate| (name.as_str(), candidate))
        })
        .collect::<Vec<_>>();
    // A concrete call uses the original contract when that same receiver
    // implements it directly. Keep distinct declarations ambiguous. An
    // explicit child bound already selected its own witness before this step.
    if candidates.len() > 1 && candidates.iter().any(|(_, c)| c.inherited_from.is_some()) {
        let direct = candidates
            .iter()
            .filter(|(_, c)| c.inherited_from.is_none())
            .map(|(_, c)| {
                (
                    c.dispatch_trait_name.as_str(),
                    function_inference::canonicalize_trait_lookup_types(&c.scheme.params),
                )
            })
            .collect::<HashSet<_>>();
        candidates.retain(|(_, c)| {
            c.inherited_from.as_ref().is_none_or(|parent| {
                !direct.contains(&(
                    parent.as_str(),
                    function_inference::canonicalize_trait_lookup_types(&c.scheme.params),
                ))
            })
        });
    }
    candidates.into_iter()
}
