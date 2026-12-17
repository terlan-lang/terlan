use super::*;

/// Checks concrete trait arguments against visible explicit denials.
pub(crate) fn trait_bound_is_explicitly_denied(
    trait_name: &str,
    bound_args: &[Type],
    ctx: &ExprInferContext<'_>,
) -> bool {
    if bound_args
        .iter()
        .any(|arg| !trait_bound_type_is_concrete(arg))
    {
        return false;
    }
    let Some(candidates) = ctx.negative_trait_impl_type_args.get(trait_name) else {
        return false;
    };
    candidates.iter().any(|candidate| {
        let expanded = candidate
            .iter()
            .map(|arg| expand_type_aliases(arg, ctx.aliases))
            .collect::<Vec<_>>();
        types_unify_with_renaming(bound_args, &expanded).is_ok()
    })
}

/// Returns whether a bound argument is resolved enough for denial matching.
fn trait_bound_type_is_concrete(ty: &Type) -> bool {
    match ty {
        Type::Var(_) | Type::Apply { .. } | Type::Placeholder | Type::Existential { .. } => false,
        Type::Named { args, .. } => args.iter().all(trait_bound_type_is_concrete),
        Type::List(inner) => trait_bound_type_is_concrete(inner),
        Type::Array { size, elem } => {
            matches!(size, crate::terlan_typeck::types::ArraySize::Known(_))
                && trait_bound_type_is_concrete(elem)
        }
        Type::Tuple(items) | Type::Union(items) => items.iter().all(trait_bound_type_is_concrete),
        Type::Map(fields) => fields
            .iter()
            .all(|field| trait_bound_type_is_concrete(&field.value)),
        Type::Function { params, ret } => params
            .iter()
            .chain(std::iter::once(ret.as_ref()))
            .all(trait_bound_type_is_concrete),
        Type::Callable {
            params,
            ret,
            effects,
        } => params
            .iter()
            .chain([ret.as_ref(), effects.as_ref()])
            .all(trait_bound_type_is_concrete),
        Type::Int
        | Type::Float
        | Type::Number
        | Type::Binary
        | Type::Atom
        | Type::Bool
        | Type::Term
        | Type::Dynamic
        | Type::Never
        | Type::LiteralAtom(_)
        | Type::LiteralInt(_)
        | Type::LiteralBool(_) => true,
    }
}

/// Infers a trait method call using the active callable's generic bounds.
///
/// Inputs:
/// - `trait_name`: scoped trait name used at the call site.
/// - `method_name`: trait method name used at the call site.
/// - `arg_types`: already-inferred argument types at the call site.
/// - `ctx`: expression inference context with visible trait signatures and
///   active callable bounds.
/// - `subst`: mutable type substitution accumulated by the enclosing
///   expression inference.
///
/// Output:
/// - `Some(return_type)` when an active bound such as `Eq[A]` satisfies
///   `value.equal(...)` and the trait method signature type-checks with the
///   provided arguments.
/// - `None` when no active bound applies or the signature does not match.
///
/// Transformation:
/// - Specializes the trait method signature through the active bound's trait
///   arguments, then runs ordinary function-call inference against that
///   specialized signature. This does not synthesize a global impl candidate,
///   so concrete calls without an impl still produce the normal missing-impl
///   diagnostic.
pub(crate) fn infer_trait_method_call_from_current_bounds(
    trait_name: &str,
    method_name: &str,
    arg_types: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let trait_signature = ctx.trait_signatures.get(trait_name)?;
    let inherited_methods = collect_trait_methods_with_inheritance(
        ctx.trait_signatures,
        trait_name,
        &mut HashMap::new(),
        &mut HashSet::new(),
    )?;
    let method_sig = inherited_methods.get(method_name)?;

    for bound in ctx
        .current_bounds
        .iter()
        .filter(|bound| bound.trait_name == trait_name)
    {
        if bound.trait_args.len() != trait_signature.type_params.len() {
            continue;
        }

        let mut method_vars = HashMap::new();
        let mut next_method_var = 0usize;
        for name in &trait_signature.type_params {
            method_vars.insert(normalize_type_param_name(name), next_method_var);
            next_method_var += 1;
        }

        let parsed_params = method_sig
            .params
            .iter()
            .map(|param| {
                parse_type_expr(
                    &param.ty,
                    ctx.alias_names,
                    &mut method_vars,
                    &mut next_method_var,
                )
            })
            .collect::<Option<Vec<_>>>()?;
        let parsed_return = parse_type_expr(
            &method_sig.return_type,
            ctx.alias_names,
            &mut method_vars,
            &mut next_method_var,
        )?;

        let mut trait_subst = HashMap::new();
        for (param_name, arg_type) in trait_signature.type_params.iter().zip(&bound.trait_args) {
            let var_id = *method_vars.get(&normalize_type_param_name(param_name))?;
            trait_subst.insert(var_id, arg_type.clone());
        }

        let bounds: Vec<FunctionBound> =
            parse_generic_bounds(&method_sig.generic_bounds, &method_vars, ctx.alias_names)?
                .into_iter()
                .map(|method_bound| FunctionBound {
                    trait_name: method_bound.trait_name,
                    trait_args: method_bound
                        .trait_args
                        .into_iter()
                        .map(|arg| substitute_type_vars(&arg, &trait_subst))
                        .collect(),
                })
                .collect();
        let scheme = FunctionScheme {
            skip_inference: Vec::new(),
            params: parsed_params
                .into_iter()
                .map(|param| {
                    qualify_imported_named_heads(&substitute_type_vars(&param, &trait_subst), ctx)
                })
                .collect(),
            ret: qualify_imported_named_heads(
                &substitute_type_vars(&parsed_return, &trait_subst),
                ctx,
            ),
            generic_params: Vec::new(),
            bounds: bounds
                .into_iter()
                .map(|bound| FunctionBound {
                    trait_name: bound.trait_name,
                    trait_args: bound
                        .trait_args
                        .iter()
                        .map(|arg| qualify_imported_named_heads(arg, ctx))
                        .collect(),
                })
                .collect(),
        };

        let mut trial_subst = subst.clone();
        if let Ok(return_type) = infer_instantiated_function_with_bounds_from(
            &scheme,
            Some(method_name),
            arg_types,
            ctx,
            &mut trial_subst,
            None,
        ) {
            *subst = trial_subst;
            return Some(return_type);
        }
    }

    None
}

/// Checks whether a trait bound has a visible implementation.
///
/// Inputs:
/// - `trait_name`: required trait name.
/// - `bound_args`: canonicalized trait arguments.
/// - `ctx`: expression context with impl candidates and active bounds.
///
/// Output:
/// - `true` when an impl or active bound satisfies the requirement.
///
/// Transformation:
/// - Uses a cache for top-level lookups, compares impl arguments with
///   renaming-tolerant unification, and falls back to current bounds.
pub(crate) fn trait_has_bound_implementation(
    trait_name: &str,
    bound_args: &[Type],
    ctx: &ExprInferContext<'_>,
) -> bool {
    let cache_key = TraitBoundLookupKey {
        trait_name: trait_name.to_string(),
        bound_args: bound_args.to_vec(),
    };
    if ctx.current_bounds.is_empty() {
        let cache = ctx.trait_lookup_cache.borrow();
        if let Some(cached) = cache.bound_checks.get(&cache_key) {
            return *cached;
        }
    }

    let matches = |impl_args: &Vec<Type>| {
        if impl_args.len() != bound_args.len() {
            return false;
        }
        let expanded = impl_args
            .iter()
            .map(|arg| expand_type_aliases(arg, ctx.aliases))
            .collect::<Vec<_>>();
        types_unify_with_renaming(bound_args, &expanded).is_ok()
    };
    // Existence checks may stop at the first witness. Only refinement
    // needs every applicable provider to establish an unambiguous output.
    let found = ctx
        .trait_bound_impl_type_args
        .get(trait_name)
        .is_some_and(|local| local.iter().any(matches))
        || current_bounds_satisfy_trait_bound(trait_name, bound_args, ctx)
        || trait_bound_candidates(trait_name, ctx, true)
            .iter()
            .any(matches);

    if ctx.current_bounds.is_empty() {
        ctx.trait_lookup_cache
            .borrow_mut()
            .bound_checks
            .insert(cache_key, found);
    }
    found
}

/// A caller may implement a trait privately for one owner and also use
/// an imported provider for another. Both checking and refinement must see
/// the same set of implementations, including locally renamed traits.
pub(super) fn trait_bound_candidates(
    trait_name: &str,
    ctx: &ExprInferContext<'_>,
    include_imported: bool,
) -> BoundCandidates {
    // The local-only view must never reuse the anchored view. Their
    // interface evidence differs even for the same trait in one module.
    let key = (trait_name.to_owned(), include_imported);
    if let Some(cached) = ctx.trait_lookup_cache.borrow().candidates.get(&key) {
        return cached.clone();
    }
    let mut candidates = Vec::new();
    for (name, args) in ctx.trait_bound_impl_type_args {
        if trait_names_match(trait_name, name) {
            candidates.extend(args.iter().cloned());
        }
    }
    if include_imported {
        let canonical = ctx.imported_traits.get(trait_name).map(|item| {
            crate::terlan_hir::public_type_path(&item.source_module, &item.source_name)
        });
        let name = canonical.as_deref().unwrap_or(trait_name);
        if candidates.is_empty() || name.contains('.') {
            append_interface_conformances(name, ctx, &mut candidates);
        }
    }
    let mut seen = HashSet::new();
    candidates.retain(|args| seen.insert(args.clone()));
    let candidates = BoundCandidates::from(candidates);
    ctx.trait_lookup_cache
        .borrow_mut()
        .candidates
        .insert(key, candidates.clone());
    candidates
}

/// Loads provider conformance facts required only by imported function bounds.
///
/// Selected function imports retain declaration-site trait constraints without
/// making that trait a callable namespace in the consumer. The ordinary method
/// candidate map intentionally excludes those traits, so this lookup indexes
/// their public conformance facts lazily and caches the result per module.
fn append_interface_conformances(
    trait_name: &str,
    ctx: &ExprInferContext<'_>,
    candidates: &mut Vec<Vec<Type>>,
) {
    // A module's primary trait can be written as either a selected member
    // or the module path. Only equate these when the provider declares it.
    let primary_member = ctx.interface_map.get(trait_name).and_then(|provider| {
        let leaf = trait_name.rsplit('.').next()?;
        provider
            .traits
            .contains_key(leaf)
            .then(|| format!("{trait_name}.{leaf}"))
    });
    // Most interface conformances in a large project refer to other
    // traits. Only lex heads that could contain the requested identifier.
    let leaf = trait_name.rsplit('.').next().unwrap_or(trait_name);
    for interface in ctx.interface_map.values() {
        for conformance in &interface.trait_conformances {
            if !conformance.public
                || conformance.is_negative
                || !conformance.trait_ref.contains(leaf)
            {
                continue;
            }
            let Some(implemented_trait) = parse_trait_instance_from_text(&conformance.trait_ref)
            else {
                continue;
            };
            let short_name = implemented_trait
                .name
                .rsplit('.')
                .next()
                .unwrap_or(&implemented_trait.name);
            let provider_trait = format!("{}.{}", interface.module, implemented_trait.name);
            let matches = if trait_name.contains('.') {
                implemented_trait.name == trait_name
                    || provider_trait == trait_name
                    || primary_member.as_deref() == Some(implemented_trait.name.as_str())
            } else {
                implemented_trait.name == trait_name || short_name == trait_name
            };
            if !matches {
                continue;
            }
            let qualified_args =
                crate::compiler::typeck::trait_model::qualify_interface_trait_type_args(
                    &implemented_trait.type_args,
                    &conformance.generic_params,
                    interface,
                    ctx.interface_map,
                );
            let mut vars = conformance
                .generic_params
                .iter()
                .enumerate()
                .map(|(index, param)| (normalize_type_param_name(param), index))
                .collect::<HashMap<_, _>>();
            let mut next_var = vars.len();
            let Some(parsed_args) = qualified_args
                .iter()
                .map(|arg| parse_type_expr(arg, ctx.alias_names, &mut vars, &mut next_var))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            candidates.push(parsed_args);
        }
    }
}

/// Checks whether active generic bounds satisfy a requested trait bound.
///
/// Inputs:
/// - `trait_name`: trait being required, such as `Eq`.
/// - `bound_args`: canonicalized required trait arguments.
/// - `ctx`: expression inference context carrying the current callable bounds.
///
/// Output:
/// - `true` when one active callable bound has the same trait name and
///   unifies with `bound_args`; otherwise `false`.
///
/// Transformation:
/// - Expands local aliases in the active bound arguments and performs a
///   renaming-tolerant unification check without mutating inference
///   substitution state.
fn current_bounds_satisfy_trait_bound(
    trait_name: &str,
    bound_args: &[Type],
    ctx: &ExprInferContext<'_>,
) -> bool {
    ctx.current_bounds.iter().any(|bound| {
        if !trait_names_match(trait_name, &bound.trait_name)
            || bound.trait_args.len() != bound_args.len()
        {
            return false;
        }

        let active_args = bound
            .trait_args
            .iter()
            .map(|arg| expand_type_aliases(arg, ctx.aliases))
            .collect::<Vec<_>>();
        types_unify_with_renaming(bound_args, &active_args).is_ok()
    })
}

pub(crate) fn trait_names_match(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    if left.contains('.') && right.contains('.') {
        return false;
    }
    left.rsplit('.').next() == right.rsplit('.').next()
}

/// Collects trait implementation argument shapes from resolved methods.
///
/// Inputs:
/// - `trait_method_calls`: resolved trait method dispatch table.
///
/// Output:
/// - Map from trait name to unique implemented type-argument vectors.
///
/// Transformation:
/// - Deduplicates implementation type arguments across methods so bound checks
///   can operate at trait level rather than method level.
pub(crate) fn collect_trait_bound_impl_type_args(
    trait_method_calls: &HashMap<(String, String), Vec<ResolvedTraitMethod>>,
) -> HashMap<String, Vec<Vec<Type>>> {
    let mut impl_type_args = HashMap::new();
    for ((trait_name, _), methods) in trait_method_calls {
        for method in methods {
            // Method tables also contain empty declaration keys. A canonical
            // empty key must not hide a local impl registered by its import
            // spelling. Keep evidence under the selected dispatch identity.
            for identity in [trait_name, &method.dispatch_trait_name] {
                let candidates: &mut Vec<Vec<Type>> =
                    impl_type_args.entry(identity.clone()).or_default();
                if !candidates
                    .iter()
                    .any(|existing| existing == &method.impl_type_args)
                {
                    candidates.push(method.impl_type_args.clone());
                }
            }
        }
    }
    impl_type_args
}

/// Unifies type lists while allowing type-variable renaming.
///
/// Inputs:
/// - `expected`: expected type arguments.
/// - `actual`: candidate type arguments.
///
/// Output:
/// - `Ok(())` when the lists unify after renaming candidate variables.
///
/// Transformation:
/// - Remaps candidate type-variable IDs into a fresh range before ordinary
///   unification.
fn types_unify_with_renaming(expected: &[Type], actual: &[Type]) -> Result<(), String> {
    let mut required_variables = HashSet::new();
    for argument in expected {
        remap_type(argument, &mut |id| {
            required_variables.insert(*id);
            *id
        });
    }
    let mut next_var = max_type_var_id(expected);
    let mut remap = HashMap::new();
    let normalized_actual = actual
        .iter()
        .map(|arg| remap_type_var_id(arg, &mut next_var, &mut remap))
        .collect::<Vec<_>>();

    let mut local_subst = HashMap::new();
    for (expected_arg, actual_arg) in expected.iter().zip(normalized_actual.iter()) {
        unify(expected_arg, actual_arg, &mut local_subst)?;
    }
    // Implementation variables may specialize to the requested types. The
    // caller's generic variables must stay universally quantified: a concrete
    // Show[Int] instance cannot prove Show[T] for an arbitrary T. Distinct
    // caller variables must also remain distinct after matching.
    let mut remaining_variables = HashSet::new();
    for variable in required_variables {
        match apply_subst(&Type::Var(variable), &local_subst) {
            Type::Var(id) if remaining_variables.insert(id) => {}
            _ => return Err("trait implementation restricts a generic argument".into()),
        }
    }
    Ok(())
}

/// Finds the next free type-variable id after a list of types.
///
/// Inputs:
/// - `types`: type list to scan.
///
/// Output:
/// - One greater than the maximum contained type-variable id, or `0`.
///
/// Transformation:
/// - Traverses all nested type variables and computes the fresh-id lower bound.
fn max_type_var_id(types: &[Type]) -> TypeVarId {
    types
        .iter()
        .filter_map(max_type_var)
        .max()
        .map(|id| id + 1)
        .unwrap_or(0)
}

/// Remaps type-variable IDs inside one type.
///
/// Inputs:
/// - `ty`: type to remap.
/// - `next_var`: next fresh variable id.
/// - `remap`: accumulated old-to-new id table.
///
/// Output:
/// - Type with remapped variable IDs.
///
/// Transformation:
/// - Rewrites type variables through `remap_type`, allocating fresh IDs for
///   previously unseen variables.
pub(crate) fn remap_type_var_id(
    ty: &Type,
    next_var: &mut TypeVarId,
    remap: &mut HashMap<TypeVarId, TypeVarId>,
) -> Type {
    remap_type(ty, &mut |id| {
        if let Some(remapped) = remap.get(id) {
            *remapped
        } else {
            let remapped = *next_var;
            remap.insert(*id, remapped);
            *next_var += 1;
            remapped
        }
    })
}

/// Refines local types using a simple syntax guard.
///
/// Inputs:
/// - `guard`: syntax-output guard expression.
/// - `locals`: mutable local type environment.
/// - `aliases` and `subst`: visible aliases and current substitutions.
///
/// Output:
/// - No direct return value; `locals` may be narrowed.
///
/// Transformation:
/// - Recognizes supported type-test guard calls and narrows the target local
///   when the narrowed type unifies with the existing type.
pub(crate) fn refine_by_syntax_guard(
    guard: &SyntaxExprOutput,
    locals: &mut HashMap<String, Type>,
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) {
    if guard.kind != SyntaxExprKind::Call || guard.remote.is_some() || guard.children.len() != 2 {
        return;
    }

    let Some(callee_name) = syntax_callee_name(guard) else {
        return;
    };
    let Some(guard_target) = guard.children.get(1).and_then(|arg| match arg.kind {
        SyntaxExprKind::Var => arg.text.as_deref(),
        _ => None,
    }) else {
        return;
    };
    let Some(narrowed) = guard_narrow_type(callee_name) else {
        return;
    };

    if let Some(existing) = locals.get(guard_target) {
        if unify(existing, &narrowed, subst).is_ok() {
            let narrowed = expand_type_aliases(&narrowed, aliases);
            if let Some(value) = locals.get_mut(guard_target) {
                *value = narrowed;
            }
        }
    }
}

/// Canonicalizes trait lookup types for cache keys.
///
/// Inputs:
/// - `types`: trait lookup argument types.
///
/// Output:
/// - Type list with deterministic type-variable IDs.
///
/// Transformation:
/// - Remaps every type variable through a fresh dense ID sequence so equivalent
///   generic lookups share cache keys even when they came from different
///   instantiation sites.
pub(crate) fn canonicalize_trait_lookup_types(types: &[Type]) -> Vec<Type> {
    let mut next_var = 0usize;
    let mut remap = HashMap::new();
    types
        .iter()
        .map(|ty| remap_type_var_id(ty, &mut next_var, &mut remap))
        .collect()
}
