use super::*;

mod js_record_bounds;
mod json_encodable;
mod persistable;
mod record_field_type;
mod record_payload;
mod record_shape_bound;
mod record_string_key;
mod trait_bound_refinement;
mod trait_lookup;
pub(super) use record_field_type::{is_projected_argument, refine as refine_record_field_types};
pub(crate) use record_string_key::is_key_argument;
pub(crate) use trait_bound_refinement::refine_call_local_trait_bounds;
pub(super) use trait_bound_refinement::refine_with_inputs;
pub(crate) use trait_lookup::*;

pub(super) fn accepts_conditional_unknown_argument(
    scheme: &FunctionScheme,
    index: usize,
    expected: &Type,
    actual: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    record_shape_bound::is_host_unknown(expected)
        && scheme.bounds.iter().any(|bound| {
            js_record_field_bound(&bound.trait_name, ctx)
                == Some(crate::support::js_binding_registry::RecordFieldBound::Conditional)
                && matches!(bound.trait_args.as_slice(), [_, _, value] if value == &scheme.params[index])
        })
        && record_payload::raw_value(&structural_evidence_type(actual, ctx, subst), ctx)
}

/// Cache for repeated trait lookup work during expression inference.
///
/// Inputs:
/// - Trait bound checks and method lookup requests encountered while checking
///   one module.
///
/// Output:
/// - Memoized lookup results reused by expression inference.
///
/// Transformation:
/// - Avoids recomputing trait conformance and method dispatch searches while
///   keeping cache scope local to one typecheck pass.
#[derive(Debug, Default)]
pub(crate) struct TraitLookupCache {
    bound_checks: HashMap<TraitBoundLookupKey, bool>,
    imported_bound_impls: HashMap<String, Vec<Vec<Type>>>,
    pub(crate) method_calls: HashMap<TraitMethodLookupKey, TraitMethodLookupResult>,
}

/// Cache key for a trait bound conformance lookup.
///
/// Inputs:
/// - Trait name and concrete bound type arguments.
///
/// Output:
/// - Hashable key for `TraitLookupCache`.
///
/// Transformation:
/// - Normalizes the lookup request into owned type data so repeated bound
///   checks can share the same memoized result.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TraitBoundLookupKey {
    trait_name: String,
    bound_args: Vec<Type>,
}

/// Cache key for a trait method dispatch lookup.
///
/// Inputs:
/// - Trait name, method name, explicit implementation target, and call argument types.
///
/// Output:
/// - Hashable key for trait method call lookup results.
///
/// Transformation:
/// - Records the full method dispatch request so repeated calls can reuse the
///   previous ambiguity/single-candidate result.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TraitMethodLookupKey {
    pub(crate) trait_name: String,
    pub(crate) method_name: String,
    pub(crate) explicit_target: Option<Type>,
    pub(crate) arg_types: Vec<Type>,
}

/// Cached trait method lookup result.
///
/// Inputs:
/// - Candidate trait methods and call argument types.
///
/// Output:
/// - No match, ambiguous match, or a single selected candidate index.
///
/// Transformation:
/// - Stores dispatch outcome without keeping borrowed candidate data in the
///   cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TraitMethodLookupResult {
    NoMatch,
    Ambiguous,
    Single(usize),
}

/// Finds a transparent alias name for a concrete type.
///
/// Inputs:
/// - `ty`: type to match.
/// - `aliases`: visible transparent aliases.
///
/// Output:
/// - Alias name whose expanded representation equals `ty`.
///
/// Transformation:
/// - Expands zero-parameter aliases and compares their pretty-printed
///   representation to the target type.
pub(crate) fn alias_name_for_type(
    ty: &Type,
    aliases: &HashMap<String, TypeAlias>,
) -> Option<String> {
    let rendered = pretty_type(ty);
    aliases.iter().find_map(|(name, alias)| {
        if !alias.params.is_empty() {
            return None;
        }
        if pretty_type(&expand_type_aliases(&alias.body, aliases)) == rendered {
            Some(name.clone())
        } else {
            None
        }
    })
}

/// Checks instantiated function trait bounds.
///
/// Inputs:
/// - `scheme`: instantiated function scheme with bounds.
/// - `function_name`: optional call-site diagnostic context.
/// - `ctx`: expression context with trait impl visibility.
/// - `subst`: current type substitutions.
///
/// Output:
/// - `Ok(())` when all bounds are satisfied, otherwise a diagnostic string.
///
/// Transformation:
/// - Resolves bound arguments through substitutions and alias expansion, then
///   checks visible impls and active callable bounds.
pub(crate) fn check_function_bounds(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    check_function_bounds_with_structural_subst(scheme, function_name, ctx, subst, subst)
        .map_err(CallFailure::into_message)
}

/// Checks function bounds at a call site while retaining concrete structural
/// evidence that ordinary dynamic unification intentionally does not bind.
pub(crate) fn check_function_call_bounds(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), CallFailure<usize>> {
    for bound in &scheme.bounds {
        if bound.trait_name == STRUCTURAL_IMPLICATION_BOUND {
            if let [Type::Var(subject), Type::Named { .. }] = bound.trait_args.as_slice() {
                for (parameter, argument) in scheme.params.iter().zip(args) {
                    let parameter = expand_type_aliases(parameter, ctx.aliases);
                    let argument = structural_evidence_type(argument, ctx, subst);
                    if js_record_bounds::has_unchecked_slot(&parameter, &argument, *subject) {
                        let context = function_name.unwrap_or("expression");
                        return Err(format!(
                            "unproven_implication: `{context}` cannot use Dynamic as evidence for a named bound"
                        ).into());
                    }
                }
            }
            continue;
        }
        if js_record_field_bound(&bound.trait_name, ctx).is_some() {
            record_field_type::check_arguments(bound, &scheme.params, args, ctx, subst)?;
            continue;
        }
        if is_js_record_string_key_bound(&bound.trait_name, ctx) {
            record_string_key::check_arguments(bound, &scheme.params, args, ctx, subst)?;
            continue;
        }
        if is_typescript_method_bound(&bound.trait_name, ctx) {
            super::foreign_method_bounds::check_arguments(
                bound,
                &scheme.params,
                args,
                function_name.unwrap_or("expression"),
                ctx,
                subst,
            )?;
            continue;
        }
        if let Some(shape) = js_shape_bound(&bound.trait_name, ctx) {
            js_record_bounds::check_arguments(
                bound,
                shape,
                &scheme.params,
                args,
                function_name.unwrap_or("expression"),
                ctx,
                subst,
            )?;
            continue;
        }
        if !is_js_callable_bound(&bound.trait_name) {
            continue;
        }
        let [subject] = bound.trait_args.as_slice() else {
            continue;
        };
        for (parameter, argument) in scheme.params.iter().zip(args) {
            if parameter == subject && !has_js_callable_evidence(argument, ctx, subst) {
                return Err(format!(
                    "at `{}` call site: expected checked JavaScript callable, found {}",
                    function_name.unwrap_or("expression"),
                    pretty_type(&apply_subst(argument, subst)),
                )
                .into());
            }
        }
    }
    let structural_subst = structural_call_subst(scheme, args, subst);
    check_function_bounds_with_structural_subst(
        scheme,
        function_name,
        ctx,
        subst,
        &structural_subst,
    )
}

fn has_js_callable_evidence(
    subject: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let subject = apply_subst(subject, subst);
    let subject = qualify_imported_named_heads(&subject, ctx);
    match expand_type_aliases(&subject, ctx.aliases) {
        Type::Function { .. } | Type::Callable { .. } => true,
        Type::Named { module: Some(module), name, args }
            if module == "std.js.Callable"
                && ((name == "VariadicCallable" && args.len() == 1)
                    || (name == "VariadicFunction" && args.len() == 2)) =>
        {
            true
        }
        Type::Union(members) => !members.is_empty()
            && members.iter().all(|member| has_js_callable_evidence(member, ctx, subst)),
        Type::Named { module: Some(module), name, .. } => {
            crate::support::js_binding_registry::is_callable(&crate::terlan_hir::public_type_path(&module, &name))
        }
        subject @ Type::Var(_) => ctx.current_bounds.iter().any(|bound| {
            is_js_callable_bound(&bound.trait_name)
                && matches!(bound.trait_args.as_slice(), [evidence] if apply_subst(evidence, subst) == subject)
        }),
        _ => false,
    }
}

/// A checked callback adapter must carry even an unchecked result forward.
/// Ordinary unification leaves a generic variable free when it sees Dynamic.
/// Leaving that variable free on a callable reference would let a later call
/// infer a result type the original callback never supplied.
pub(super) fn retain_callable_result_evidence(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    arguments: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    for bound in &scheme.bounds {
        if !is_js_callable_bound(&bound.trait_name) {
            continue;
        }
        let [subject @ (Type::Function { ret: result, .. } | Type::Callable { ret: result, .. })] =
            bound.trait_args.as_slice()
        else {
            continue;
        };
        for (parameter, argument) in scheme.params.iter().zip(arguments) {
            if parameter != subject {
                continue;
            }
            let argument = expand_type_aliases(&apply_subst(argument, subst), ctx.aliases);
            if !matches!(
                argument,
                Type::Function { ret, .. } | Type::Callable { ret, .. }
                    if *ret == Type::Dynamic
            ) {
                continue;
            }
            if let Type::Var(id) = result.as_ref() {
                if !subst.contains_key(id) {
                    subst.insert(*id, Type::Dynamic);
                    continue;
                }
            }
            if apply_subst(result, subst) != Type::Dynamic {
                return Err(format!(
                    "at `{}` call site: a checked JavaScript callable result cannot be inferred from Dynamic",
                    function_name.unwrap_or("expression"),
                ));
            }
        }
    }
    Ok(())
}

fn has_js_shape_evidence(
    subject: &Type,
    shape: JsShapeBound,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    match subject {
        Type::Map(_) => true,
        Type::Array { .. }
        | Type::List(_)
        | Type::Tuple(_)
        | Type::Function { .. }
        | Type::Callable { .. } => {
            shape == JsShapeBound::ObjectLike
        }
        Type::Named { module, name, args } => {
            (module.as_deref() == Some("std.js.Record") && name == "Record" && args.len() == 1)
                || (shape == JsShapeBound::StringKeyed
                    && (js_record_bounds::has_string_dictionary_identity(subject, ctx)
                        || (record_shape_bound::declared_shape(subject, ctx).is_some()
                            && js_record_bounds::has_object_identity(subject, ctx))))
                || (shape == JsShapeBound::PropertyKeyed
                    && (js_record_bounds::has_property_key_record_identity(module.as_deref(), name, ctx)
                        || matches!(args.as_slice(), [inner]
                            if module.as_deref() == Some("std.js.ReadonlyRecord")
                                && name == "ReadonlyRecord"
                                && has_js_shape_evidence(inner, shape, ctx, subst))))
                || (shape == JsShapeBound::ObjectLike
                    && (is_known_js_object(module.as_deref(), name)
                        || js_record_bounds::has_object_identity(subject, ctx)))
                || match module {
                    None => ctx.struct_fields.contains_key(name),
                    Some(module) if module == ctx.current_module => ctx.struct_fields.contains_key(name),
                    Some(_) => ctx.imported_type_names.iter().any(|(local, qualified)| {
                        qualified.module == *module && qualified.name == *name
                            && ctx.struct_fields.contains_key(local)
                    }),
                }
        }
        Type::Union(members) => !members.is_empty()
            && members.iter().all(|member| has_js_shape_evidence(member, shape, ctx, subst)),
        Type::Var(_) => ctx.current_bounds.iter().any(|bound| {
            js_shape_bound(&bound.trait_name, ctx).is_some_and(|existing| {
                existing == shape || shape == JsShapeBound::ObjectLike
            })
                && matches!(bound.trait_args.as_slice(), [evidence] if apply_subst(evidence, subst) == *subject)
        }),
        _ => false,
    }
}

fn is_known_js_object(module: Option<&str>, name: &str) -> bool {
    matches!(
        (module, name),
        (Some("std.js.Object"), "Object")
            | (Some("std.js.Array"), "Array")
            | (Some("std.js.ReadonlyArray"), "ReadonlyArray")
            | (Some("std.js.ReadonlyRecord"), "ReadonlyRecord")
            | (Some("std.js.Map"), "Map")
            | (Some("std.js.Set"), "Set")
            | (
                Some("std.js.Callable"),
                "VariadicCallable"
                    | "VariadicFunction"
                    | "VariadicConstructor"
                    | "VariadicConstructorOf"
                    | "StringConstructor"
                    | "NumberConstructor"
                    | "BooleanConstructor"
            )
    )
}

fn check_function_bounds_with_structural_subst(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    structural_subst: &HashMap<TypeVarId, Type>,
) -> Result<(), CallFailure<usize>> {
    if scheme.bounds.is_empty() {
        return Ok(());
    }

    for bound in &scheme.bounds {
        if let Some(kind) = js_record_field_bound(&bound.trait_name, ctx) {
            record_field_type::check(
                bound,
                kind,
                function_name.unwrap_or("expression"),
                ctx,
                subst,
            )?;
            continue;
        }
        if is_js_record_string_key_bound(&bound.trait_name, ctx) {
            record_string_key::check(bound, function_name.unwrap_or("expression"), ctx, subst)?;
            continue;
        }
        if let Some(payload) = js_record_payload_bound(&bound.trait_name, ctx) {
            record_payload::check(
                payload,
                bound,
                function_name.unwrap_or("expression"),
                ctx,
                subst,
            )?;
            continue;
        }
        if is_typescript_method_bound(&bound.trait_name, ctx) {
            super::foreign_method_bounds::check_bound(
                bound,
                function_name.unwrap_or("expression"),
                ctx,
                subst,
            )?;
            continue;
        }
        let bound_subst = if bound.trait_name == STRUCTURAL_IMPLICATION_BOUND {
            structural_subst
        } else {
            subst
        };
        let resolved_args = bound
            .trait_args
            .iter()
            .map(|arg| {
                let arg = apply_subst(arg, bound_subst);
                let arg = qualify_imported_named_heads(&arg, ctx);
                expand_type_aliases(&arg, ctx.aliases)
            })
            .collect::<Vec<_>>();
        let context = function_name.unwrap_or("expression");
        if json_encodable::is_bound(&bound.trait_name, ctx) {
            if let [subject] = resolved_args.as_slice() {
                json_encodable::check(subject, context, ctx, subst)?;
                continue;
            }
        }
        if bound.trait_name == STRUCTURAL_IMPLICATION_BOUND {
            check_structural_implication_bound(&resolved_args, context, ctx, structural_subst)
                .map_err(|message| {
                    // Use the original type parameter, before substitution.
                    // Two unrelated parameters can have the same concrete type.
                    let Some(subject @ Type::Var(_)) = bound.trait_args.first() else {
                        return CallFailure::Call(message);
                    };
                    let mut slots = scheme
                        .params
                        .iter()
                        .enumerate()
                        .filter(|(_, parameter)| *parameter == subject);
                    match (slots.next(), slots.next()) {
                        (Some((index, _)), None) => CallFailure::Argument(index, message),
                        _ => CallFailure::Call(message),
                    }
                })?;
            continue;
        }

        if let Some(shape) = js_shape_bound(&bound.trait_name, ctx) {
            if let [subject] = resolved_args.as_slice() {
                // Forwarded evidence names the caller's original type variable.
                // Keep its identity until the built-in shape check is complete.
                if has_js_shape_evidence(subject, shape, ctx, bound_subst) {
                    continue;
                }
                return Err(format!(
                    "at `{context}` call site: expected {} for `{}[{}]`",
                    shape.description(),
                    bound.trait_name,
                    pretty_type(subject)
                )
                .into());
            }
            return Err(format!(
                "at `{context}` call site: expected one argument for `{}`",
                bound.trait_name
            )
            .into());
        }

        let resolved_args = canonicalize_trait_lookup_types(&resolved_args);
        let display_trait_name = ctx
            .imported_traits
            .values()
            .filter(|imported| {
                crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name)
                    == bound.trait_name
            })
            .min_by(|left, right| left.local_name.cmp(&right.local_name))
            .map_or(bound.trait_name.as_str(), |imported| {
                imported.local_name.as_str()
            });
        let trait_description = if resolved_args.is_empty() {
            display_trait_name.to_string()
        } else {
            format!(
                "{}[{}]",
                display_trait_name,
                resolved_args
                    .iter()
                    .map(pretty_type)
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        if is_js_callable_bound(&bound.trait_name) {
            if !matches!(resolved_args.as_slice(), [subject] if has_js_callable_evidence(subject, ctx, bound_subst))
            {
                return Err(format!("at `{context}` call site: expected checked JavaScript callable `{trait_description}`").into());
            }
            continue;
        }

        if trait_bound_is_explicitly_denied(&bound.trait_name, &resolved_args, ctx) {
            return Err(format!(
                "at `{}` call site: trait bound `{}` is explicitly denied",
                context, trait_description
            )
            .into());
        }

        if let [state] = resolved_args.as_slice() {
            persistable::check(&bound.trait_name, state, context, ctx)?;
        }
        if !trait_has_bound_implementation(&bound.trait_name, &resolved_args, ctx) {
            return Err(format!(
                "at `{}` call site: expected trait bound `{}`",
                context, trait_description
            )
            .into());
        }
    }

    Ok(())
}

/// Extends call substitutions only for direct generic parameters constrained
/// by structural implications. Dynamic remains a wildcard for ordinary type
/// inference, but cannot masquerade as unresolved implication evidence.
fn structural_call_subst(
    scheme: &FunctionScheme,
    args: &[Type],
    subst: &HashMap<TypeVarId, Type>,
) -> HashMap<TypeVarId, Type> {
    let mut structural_subst = subst.clone();

    for bound in &scheme.bounds {
        if bound.trait_name != STRUCTURAL_IMPLICATION_BOUND {
            continue;
        }
        let [Type::Var(subject), _] = bound.trait_args.as_slice() else {
            continue;
        };
        if !matches!(apply_subst(&Type::Var(*subject), subst), Type::Var(_)) {
            continue;
        }

        if let Some((_, actual)) = scheme
            .params
            .iter()
            .zip(args)
            .find(|(expected, _)| apply_subst(expected, subst) == Type::Var(*subject))
        {
            structural_subst.insert(*subject, apply_subst(actual, subst));
        }
    }

    structural_subst
}

fn structural_evidence_type(
    ty: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Type {
    let ty = qualify_imported_named_heads(&apply_subst(ty, subst), ctx);
    expand_type_aliases(&ty, ctx.aliases)
}

/// Exclude a bare type parameter when a concrete argument cannot meet its
/// TypeScript record bound. Other arms can still infer that parameter from a
/// nested position, as in `T | (() -> T)`.
pub(super) fn narrow_record_bound_union(
    expected: &Type,
    actual: &Type,
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let Type::Union(arms) = expected else {
        return None;
    };
    let actual = structural_evidence_type(actual, ctx, subst);
    if matches!(actual, Type::Dynamic | Type::Placeholder) || max_type_var(&actual).is_some() {
        return None;
    }
    let applicable = arms
        .iter()
        .filter(|arm| {
            let Type::Var(id) = arm else { return true };
            subst.contains_key(id)
                || !scheme.bounds.iter().any(|bound| {
                    let [subject @ Type::Var(_), target] = bound.trait_args.as_slice() else {
                        return false;
                    };
                    if bound.trait_name != STRUCTURAL_IMPLICATION_BOUND || subject != *arm {
                        return false;
                    }
                    let target = structural_evidence_type(target, ctx, subst);
                    record_shape_bound::declared_shape(&target, ctx).is_some()
                        && !proves_named_bound(&actual, &target, ctx)
                })
        })
        .cloned()
        .collect::<Vec<_>>();
    if applicable.is_empty() || applicable.len() == arms.len() {
        return None;
    }
    Some(normalize_union(applicable))
}

/// Returns a field type supplied by active structural implication evidence.
///
/// `None` means no structural evidence applies to the receiver. A matched
/// implication without the requested field returns a stable fail-closed error.
pub(crate) fn structural_implication_field_type(
    receiver: &Type,
    field: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Result<Type, String>> {
    let mut matched_subject = false;
    for bound in ctx
        .current_bounds
        .iter()
        .filter(|bound| bound.trait_name == STRUCTURAL_IMPLICATION_BOUND)
    {
        let [subject, Type::Map(fields)] = bound.trait_args.as_slice() else {
            continue;
        };
        if apply_subst(subject, subst) != *receiver {
            continue;
        }
        matched_subject = true;
        if let Some(required) = fields.iter().find(|required| required.key == field) {
            return Some(Ok(apply_subst(&required.value, subst)));
        }
    }

    matched_subject.then(|| {
        Err(format!(
            "implication_scope_error: structural evidence for {} does not include field `{field}`",
            pretty_type(receiver)
        ))
    })
}

/// Validates one instantiated structural implication at a declaration or call
/// boundary.
fn check_structural_implication_bound(
    args: &[Type],
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [subject, target] = args else {
        return Err(format!(
            "unproven_implication: malformed structural evidence at `{context}`"
        ));
    };
    let Type::Map(required_fields) = target else {
        return check_named_implication_bound(subject, target, context, ctx, subst);
    };

    if matches!(subject, Type::Var(_)) {
        let entailed = ctx.current_bounds.iter().any(|bound| {
            let [candidate_subject, Type::Map(candidate_fields)] = bound.trait_args.as_slice()
            else {
                return false;
            };
            bound.trait_name == STRUCTURAL_IMPLICATION_BOUND
                && structural_evidence_type(candidate_subject, ctx, subst) == *subject
                && structural_fields_entail(subject, candidate_fields, required_fields, ctx, subst)
        });
        return entailed.then_some(()).ok_or_else(|| {
            format!(
                "unproven_implication: `{context}` requires {} => {}",
                pretty_type(subject),
                pretty_type(&Type::Map(required_fields.clone()))
            )
        });
    }

    check_concrete_structural_shape(subject, required_fields, context, ctx)
}

fn check_named_implication_bound(
    subject: &Type,
    target: &Type,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let proved = matches!(target, Type::Named { .. } | Type::Binary)
        && if matches!(subject, Type::Var(_)) {
            ctx.current_bounds.iter().any(|bound| {
                let [candidate_subject, candidate_target] = bound.trait_args.as_slice() else {
                    return false;
                };
                bound.trait_name == STRUCTURAL_IMPLICATION_BOUND
                    && structural_evidence_type(candidate_subject, ctx, subst) == *subject
                    && proves_named_bound(
                        &structural_evidence_type(candidate_target, ctx, subst),
                        target,
                        ctx,
                    )
            })
        } else {
            proves_named_bound(subject, target, ctx)
        };
    proved.then_some(()).ok_or_else(|| {
        format!(
            "unproven_implication: `{context}` requires {} => {}",
            pretty_type(subject),
            pretty_type(target)
        )
    })
}

fn proves_named_bound(actual: &Type, target: &Type, ctx: &ExprInferContext<'_>) -> bool {
    proves_named_bound_inner(actual, target, ctx, &mut HashSet::new())
}

fn proves_named_bound_inner(
    actual: &Type,
    target: &Type,
    ctx: &ExprInferContext<'_>,
    ancestry: &mut HashSet<Type>,
) -> bool {
    if let Type::Named {
        module: Some(module),
        name,
        args,
    } = target
    {
        if crate::terlan_hir::public_type_path(module, name)
            == crate::support::js_binding_registry::TYPESCRIPT_ARGUMENT
        {
            return actual == target
                || crate::commands::bind::type_projection::proves_argument(actual, args);
        }
        if crate::terlan_hir::public_type_path(module, name)
            == crate::support::js_binding_registry::FUNCTION_OR_CONSTRUCTOR
            && args.is_empty()
        {
            return actual == target || crate::compiler::typeck::type_system::constructor_projection::is_function_or_constructor(actual);
        }
        if matches!(module.as_str(), "std.js" | "std.js.StringKeys") && name == "StringKeys" {
            if let [record] = args.as_slice() {
                return *actual == Type::Never
                    || record_string_key::contains_key(record, actual, ctx);
            }
        }
    }
    if *target == Type::Binary {
        return *actual == Type::Never || js_record_bounds::has_string_identity(actual, ctx);
    }
    if matches!(target, Type::Named { module: Some(module), name, args }
        if matches!(module.as_str(), "std.js.Object" | "std.js") && name == "Object" && args.is_empty())
        && has_js_shape_evidence(actual, JsShapeBound::ObjectLike, ctx, &HashMap::new())
    {
        return true;
    }
    if let Some(proved) = record_shape_bound::check(actual, target, ctx) {
        return proved;
    }
    match actual {
        Type::Named { module, name, args } => {
            if is_subtype_with_aliases(actual, target, ctx.aliases) {
                return true;
            }
            let owner = crate::terlan_hir::public_type_path(
                module.as_deref().unwrap_or(ctx.current_module),
                name,
            );
            let Some(heritage) = crate::support::js_binding_registry::typescript_heritage(&owner)
            else {
                return false;
            };
            if heritage.parameters.len() != args.len()
                || ancestry.len() >= 64
                || !ancestry.insert(actual.clone())
            {
                return false;
            }
            let first_var = args
                .iter()
                .filter_map(max_type_var)
                .max()
                .map_or(0, |id| id + 1);
            let vars: HashMap<_, _> = heritage
                .parameters
                .iter()
                .cloned()
                .zip(first_var..)
                .collect();
            let substitutions: HashMap<_, _> = (first_var..).zip(args.iter().cloned()).collect();
            let next_declared_var = first_var + args.len();
            let proved = heritage.parents.iter().any(|parent| {
                let mut vars = vars.clone();
                let mut next_var = next_declared_var;
                let Some(parent) =
                    parse_type_expr(parent, &HashSet::new(), &mut vars, &mut next_var)
                else {
                    return false;
                };
                if next_var != next_declared_var {
                    return false;
                }
                let parent = structural_evidence_type(&parent, ctx, &substitutions);
                proves_named_bound_inner(&parent, target, ctx, ancestry)
            });
            ancestry.remove(actual);
            proved
        }
        Type::Union(arms) => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| proves_named_bound_inner(arm, target, ctx, ancestry))
        }
        Type::Never => true,
        _ => false,
    }
}

/// Checks whether one evidence shape includes every field required by another.
fn structural_fields_entail(
    subject: &Type,
    available: &[MapFieldType],
    required: &[MapFieldType],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    required.iter().all(|required_field| {
        available
            .iter()
            .find(|field| {
                field.key == required_field.key && (!required_field.required || field.required)
            })
            .is_some_and(|available_field| {
                structural_field_type_satisfies(
                    &structural_evidence_type(&available_field.value, ctx, subst),
                    subject,
                    required_field,
                    "structural evidence",
                    ctx,
                )
                .is_ok()
            })
    })
}

/// Validates a concrete closed struct or typed map against a required shape.
fn check_concrete_structural_shape(
    subject: &Type,
    required_fields: &[MapFieldType],
    context: &str,
    ctx: &ExprInferContext<'_>,
) -> Result<(), String> {
    match subject {
        Type::Named { name, .. } => {
            let Some(available) = ctx.struct_fields.get(name) else {
                return Err(format!(
                    "unproven_implication: `{context}` requires closed structural evidence for {}, but the type has no visible struct shape",
                    pretty_type(subject)
                ));
            };
            for required in required_fields {
                if !available.contains_key(&required.key) {
                    return Err(format!(
                        "unproven_implication: `{context}` requires field `{}` on {}",
                        required.key,
                        pretty_type(subject)
                    ));
                }
                let is_private = ctx
                    .struct_field_visibility
                    .get(name)
                    .and_then(|fields| fields.get(&required.key))
                    .is_some_and(|visibility| visibility.is_private);
                if is_private {
                    return Err(format!(
                        "unproven_implication: `{context}` cannot use private field `{}` as structural evidence for {}",
                        required.key,
                        pretty_type(subject)
                    ));
                }
                let actual =
                    public_record_field(subject.clone(), &required.key, ctx).ok_or_else(|| {
                        format!(
                            "unproven_implication: `{context}` requires public field `{}` on {}",
                            required.key,
                            pretty_type(subject)
                        )
                    })?;
                structural_field_type_satisfies(&actual, subject, required, context, ctx)?;
            }
            Ok(())
        }
        Type::Map(available) if !available.is_empty() => {
            for required in required_fields {
                let Some(actual) = available.iter().find(|field| {
                    field.key == required.key && (!required.required || field.required)
                }) else {
                    return Err(format!(
                        "unproven_implication: `{context}` requires field `{}` on {}",
                        required.key,
                        pretty_type(subject)
                    ));
                };
                structural_field_type_satisfies(&actual.value, subject, required, context, ctx)?;
            }
            Ok(())
        }
        _ => Err(format!(
            "unproven_implication: `{context}` requires closed structural evidence, found {}",
            pretty_type(subject)
        )),
    }
}

/// Checks one concrete field type, recursively validating nested shapes.
fn structural_field_type_satisfies(
    actual: &Type,
    subject: &Type,
    field: &MapFieldType,
    context: &str,
    ctx: &ExprInferContext<'_>,
) -> Result<(), String> {
    let required = &field.value;
    if let Type::Map(required_fields) = required {
        return check_concrete_structural_shape(actual, required_fields, context, ctx);
    }

    let actual = expand_type_aliases(actual, ctx.aliases);
    let required = expand_type_aliases(required, ctx.aliases);
    if is_subtype_with_aliases(&actual, &required, ctx.aliases)
        || (required == Type::Binary && js_record_bounds::has_string_identity(&actual, ctx))
        || (record_shape_bound::is_host_unknown(&required)
            && record_payload::raw_value(&actual, ctx))
        || (matches!(&required, Type::Named { module: Some(module), name, args }
            if module == "std.js.Object" && name == "Object" && args.is_empty())
            && has_js_shape_evidence(&actual, JsShapeBound::ObjectLike, ctx, &HashMap::new()))
    {
        Ok(())
    } else {
        Err(format!(
            "unproven_implication: `{context}` requires field `{}` on {} to have type {}, found {}",
            field.key,
            pretty_type(subject),
            pretty_type(&required),
            pretty_type(&actual)
        ))
    }
}
