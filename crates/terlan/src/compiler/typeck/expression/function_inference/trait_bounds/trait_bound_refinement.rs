use super::*;

/// Completes fresh call-site variables from one unambiguous visible
/// conformance without specializing variables owned by the enclosing caller.
///
/// A generic helper can place some parameters only in its trait bound and
/// return type. For example, `Streaming[M, S, I, O, F]` may receive values of
/// `M`, `S`, and `I`, while `O` and `F` are determined by the selected
/// implementation. Ordinary argument unification cannot discover those two
/// types. This pass matches the partially resolved bound against visible impl
/// heads and adopts a refinement only when every matching impl yields the same
/// substitution for variables allocated by this call.
pub(crate) fn refine_call_local_trait_bounds(
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    call_local_var_floor: TypeVarId,
) {
    refine_with_inputs(scheme, ctx, subst, call_local_var_floor, &[]);
}

/// Only use a union domain if each supplied alternative fits that candidate.
/// Distinct applicable substitutions remain ambiguous, regardless of order.
pub(crate) fn refine_with_inputs(
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    call_local_var_floor: TypeVarId,
    inputs: &[(&Type, &Type)],
) {
    for bound in &scheme.bounds {
        if bound.trait_name == STRUCTURAL_IMPLICATION_BOUND
            || js_record_field_bound(&bound.trait_name, ctx).is_some()
            || is_js_record_string_key_bound(&bound.trait_name, ctx)
            || js_record_payload_bound(&bound.trait_name, ctx).is_some()
            || is_typescript_method_bound(&bound.trait_name, ctx)
        {
            continue;
        }
        let resolved = bound
            .trait_args
            .iter()
            .map(|arg| expand_type_aliases(&apply_subst(arg, subst), ctx.aliases))
            .collect::<Vec<_>>();
        let local_ids = bound
            .trait_args
            .iter()
            .filter_map(max_type_var)
            .max()
            .filter(|maximum| *maximum >= call_local_var_floor)
            .map(|maximum| (call_local_var_floor..=maximum).collect::<Vec<_>>())
            .unwrap_or_default();
        // An annotated callback can alias a call parameter to an inference
        // variable allocated while checking the argument. Look through that
        // alias before deciding whether the bound is already fully known.
        if local_ids.is_empty()
            || !resolved
                .iter()
                .filter_map(max_type_var)
                .any(|id| id >= ctx.fresh_type_var_floor)
        {
            continue;
        }

        // A public interface may supply output-only variables once a
        // concrete argument anchors the bound. Local evidence remains
        // available even before arguments are checked.
        let anchored = resolved
            .iter()
            .any(|arg| max_type_var(arg).is_none() && !matches!(arg, Type::Never | Type::Dynamic));
        let candidates = trait_bound_candidates(&bound.trait_name, ctx, anchored);
        // A provider's own type variables are fresh for the entire call.
        // Another bound may already have solved a later parameter, even
        // though that parameter is absent from the current bound.
        let candidate_floor = ctx
            .fresh_start(next_function_type_var(&resolved, subst))
            .max(call_local_var_floor);
        let mut refinements = Vec::<(Vec<Type>, HashMap<TypeVarId, Type>)>::new();
        // A forwarded provider may fix an output that appears nowhere in
        // the value arguments. Its bound refers to the enclosing function's
        // own variables, whereas each impl head introduces fresh binders.
        let forwarded = ctx
            .current_bounds
            .iter()
            .filter(|active| trait_names_match(&bound.trait_name, &active.trait_name, ctx))
            .map(|active| (&active.trait_args, false));
        for (candidate, freshen) in candidates
            .iter()
            .map(|candidate| (candidate, true))
            .chain(forwarded)
        {
            if candidate.len() != resolved.len() {
                continue;
            }
            let mut next_var = candidate_floor;
            let mut remap = HashMap::new();
            let normalized_candidate = candidate
                .iter()
                .map(|arg| {
                    let expanded = expand_type_aliases(arg, ctx.aliases);
                    if freshen {
                        remap_type_var_id(&expanded, &mut next_var, &mut remap)
                    } else {
                        expanded
                    }
                })
                .collect::<Vec<_>>();
            let mut trial = subst.clone();
            if resolved
                .iter()
                .zip(&normalized_candidate)
                .any(|(required, implementation)| {
                    if freshen {
                        match_bound_argument(required, implementation, &mut trial).is_err()
                    } else {
                        unify(required, implementation, &mut trial).is_err()
                    }
                })
            {
                continue;
            }
            // Inference variables allocated while checking earlier argument
            // expressions may be refined together with this call. Only
            // variables below the module's inference floor belong to an
            // enclosing generic declaration and remain universally
            // quantified.
            if !preserve_caller_variables(&mut trial, subst, ctx.fresh_type_var_floor) {
                continue;
            }
            if inputs.iter().any(|(param, actual)| {
                if !bound.trait_args.contains(param) {
                    return false;
                }
                let domain = expand_type_aliases(&apply_subst(param, &trial), ctx.aliases);
                !matches!(domain, Type::Union(_))
                    || !is_subtype_with_aliases(actual, &domain, ctx.aliases)
            }) {
                continue;
            }
            let projection = local_ids
                .iter()
                .map(|id| apply_subst(&Type::Var(*id), &trial))
                .collect::<Vec<_>>();
            if projection
                .iter()
                .zip(&local_ids)
                .all(|(ty, id)| *ty == Type::Var(*id))
            {
                continue;
            }
            if !refinements
                .iter()
                .any(|(existing, _)| existing == &projection)
            {
                refinements.push((projection, trial));
            }
        }
        if let [(_, refinement)] = refinements.as_slice() {
            ctx.reserve_fresh_types(refinement.values());
            *subst = refinement.clone();
        }
    }
}

/// Unifying Decoder[Input] with Decoder[T] may bind the caller's Input to
/// the provider's fresh T. Orient that equality toward Input so the output
/// parameter also resolves to Input. Never specialize a caller variable to a
/// concrete type or equate two independent caller variables.
fn preserve_caller_variables(
    trial: &mut HashMap<TypeVarId, Type>,
    original: &HashMap<TypeVarId, Type>,
    floor: TypeVarId,
) -> bool {
    let changed = trial
        .iter()
        .filter_map(|(&id, value)| (id < floor && original.get(&id) != Some(value)).then_some(id))
        .collect::<Vec<_>>();
    for id in changed {
        let Type::Var(fresh) = apply_subst(&Type::Var(id), trial) else {
            return false;
        };
        if fresh < floor || original.contains_key(&id) {
            return false;
        }
        trial.remove(&id);
        trial.insert(fresh, Type::Var(id));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_variables_can_refer_to_independent_caller_parameters() {
        let mut trial = HashMap::from([
            (0, Type::Var(4)),
            (1, Type::Var(5)),
            (2, Type::Var(4)),
            (3, Type::Var(5)),
        ]);
        assert!(preserve_caller_variables(&mut trial, &HashMap::new(), 2));
        assert_eq!(apply_subst(&Type::Var(2), &trial), Type::Var(0));
        assert_eq!(apply_subst(&Type::Var(3), &trial), Type::Var(1));
        assert!(!trial.contains_key(&0) && !trial.contains_key(&1));
    }

    #[test]
    fn provider_evidence_cannot_collapse_or_specialize_caller_parameters() {
        for mut trial in [
            HashMap::from([(0, Type::Var(2)), (1, Type::Var(2))]),
            HashMap::from([(0, Type::Var(2)), (2, Type::Int)]),
            HashMap::from([(0, Type::Var(1))]),
        ] {
            assert!(!preserve_caller_variables(&mut trial, &HashMap::new(), 2));
        }
    }
}
