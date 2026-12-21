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

/// A blanket impl proves a generic call only if no visible denial can
/// match an instantiation of its owner. Check the reverse direction here
/// so the open owner can specialize while the denied target stays fixed.
pub(super) fn needs_explicit_evidence(
    name: &str,
    owner: &Type,
    ctx: &ExprInferContext<'_>,
) -> bool {
    let Some(denials) = ctx.negative_trait_impl_type_args.get(name) else {
        return false;
    };
    !trait_bound_type_is_concrete(owner)
        && denials.iter().any(|args| {
            let [denied] = args.as_slice() else {
                return false;
            };
            types_unify_with_renaming(
                &[expand_type_aliases(denied, ctx.aliases)],
                std::slice::from_ref(owner),
            )
            .is_ok()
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
    infer_bound_method(trait_name, method_name, arg_types, &[], ctx, subst)
}

pub(in crate::compiler::typeck) fn infer_bound_method(
    trait_name: &str,
    method_name: &str,
    arg_types: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let (result, inferred) = with_bound_method(
        trait_name,
        method_name,
        arg_types,
        type_args,
        ctx,
        subst,
        |scheme, mut trial, first| {
            let result = infer_instantiated_function_with_bounds_from(
                scheme,
                Some(method_name),
                arg_types,
                ctx,
                &mut trial,
                Some(first),
            )
            .ok()?;
            Some((result, trial))
        },
    )?;
    *subst = inferred;
    Some(result)
}

pub(in crate::compiler::typeck) fn bound_method_parameters(
    trait_name: &str,
    method_name: &str,
    arg_types: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    with_bound_method(
        trait_name,
        method_name,
        arg_types,
        type_args,
        ctx,
        subst,
        |scheme, trial, first| {
            if scheme.params.len() != arg_types.len() {
                return None;
            }
            contextual_instantiated_parameters(
                scheme,
                arg_types.iter().map(Some),
                ctx,
                trial,
                first,
            )
        },
    )
}

/// Instantiate inherited and direct methods once using the caller's bound.
/// Contextual checks keep substitutions private until normal dispatch succeeds.
fn with_bound_method<R>(
    trait_name: &str,
    method_name: &str,
    arg_types: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    mut resolve: impl FnMut(&FunctionScheme, HashMap<TypeVarId, Type>, TypeVarId) -> Option<R>,
) -> Option<R> {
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
        let first = call_type_var_floor(arg_types, type_args, ctx, subst);
        let (mut scheme, variables) = specialize_trait_method(
            trait_signature,
            method_sig,
            &bound.trait_args,
            ctx.alias_names,
            first,
        )?;
        scheme.qualify_method_types(ctx);
        ctx.reserve_fresh_types(
            scheme
                .params
                .iter()
                .chain(std::iter::once(&scheme.ret))
                .chain(scheme.bounds.iter().flat_map(|bound| &bound.trait_args)),
        );
        if !indexing::accepts_index_arguments(
            trait_name,
            Some(method_name),
            arg_types,
            &scheme.params,
            ctx,
        ) {
            continue;
        }
        let mut trial_subst = subst.clone();
        if !type_args.is_empty() {
            explicit_type_args::bind_explicit_variables(
                &scheme,
                Some(method_name),
                type_args,
                ctx,
                &mut trial_subst,
                variables.collect(),
                method_sig.has_receiver,
            )
            .ok()?;
        }
        if let Some(result) = resolve(&scheme, trial_subst, first) {
            return Some(result);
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
        bound_args: canonicalize_trait_lookup_types(bound_args),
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

/// Active bounds belong to the caller. Only independent provider schemes
/// may rename their variables before matching.
pub(super) fn current_bounds_satisfy_trait_bound(
    trait_name: &str,
    bound_args: &[Type],
    ctx: &ExprInferContext<'_>,
) -> bool {
    ctx.current_bounds.iter().any(|bound| {
        let provider = |name| trait_provider_path(name, ctx.current_module, ctx.imported_traits);
        if (trait_name != bound.trait_name && provider(trait_name) != provider(&bound.trait_name))
            || bound.trait_args.len() != bound_args.len()
        {
            return false;
        }

        let active_args = bound
            .trait_args
            .iter()
            .map(|arg| expand_type_aliases(arg, ctx.aliases))
            .collect::<Vec<_>>();
        bound_args == active_args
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

/// Narrow only the guarded branch. Never constrain a generic variable in
/// every branch just because one runtime predicate could succeed.
pub(crate) fn refine_by_syntax_guard(
    guard: &SyntaxExprOutput,
    locals: &mut HashMap<String, Type>,
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) {
    let [_, value, target] = guard.children.as_slice() else {
        return;
    };
    if guard.kind != SyntaxExprKind::Call
        || guard.remote.is_some()
        || syntax_callee_name(guard) != Some("is_type")
        || value.kind != SyntaxExprKind::Var
        || target.kind != SyntaxExprKind::Var
    {
        return;
    }
    let (Some(name), Some(target)) = (value.text.as_deref(), target.text.as_deref()) else {
        return;
    };
    if locals.contains_key(target) || locals.contains_key("is_type") {
        return;
    }
    let (Some(existing), Some(narrowed)) = (locals.get(name), guard_narrow_type(target)) else {
        return;
    };
    let actual = expand_type_aliases(&apply_subst(existing, subst), aliases);
    if matches!(actual, Type::Dynamic | Type::Term | Type::Var(_))
        || (actual == Type::Number && matches!(narrowed, Type::Int | Type::Float))
    {
        locals.insert(name.to_owned(), narrowed);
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
