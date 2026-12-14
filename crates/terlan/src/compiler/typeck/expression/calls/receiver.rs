use super::*;
use crate::support::js_binding_registry::{FixedKeyOperation, RecordKeys};
use crate::support::record_property_projection::{overlapping_property_types, ProjectionField};

mod bound_dispatch;
mod keyed;
use bound_dispatch::infer_current_bound_receiver_call;
pub(crate) use keyed::qualified_constrained_methods;
use keyed::{
    checked_key_callback_arguments, contextualize_string_literals,
    infer_constrained_receiver_field, infer_fixed_key_method, infer_projected_key_method,
    infer_receiver_key_result, ProjectedKeyTarget, StringLiteralTarget,
};
pub(super) use keyed::{
    dependent_key_call, infer_direct_constrained_call, infer_direct_indexed_call, option_value,
    projected_key_candidates,
};

/// Infers a local receiver-method call.
///
/// Inputs:
/// - `expr`: syntax-output call expression whose callee may be field access.
/// - `arg_types`: inferred non-receiver argument types.
/// - `receiver_type`: receiver inferred once by shared call dispatch.
/// - `ctx`, `subst`, and `errors`: active inference context.
///
/// Output:
/// - `Some(Type)` for a resolved local receiver method or a method-shaped call
///   that has candidates but no matching receiver.
/// - `None` when the expression is not a receiver-method call known to the
///   current module.
///
/// Transformation:
/// - Reads `receiver.method(args...)` from the field-access callee, infers the
///   receiver type, selects a receiver-method signature by method/arity and
///   receiver unification, then checks the non-receiver arguments with the
///   existing function-scheme inference path.
pub(super) fn infer_syntax_receiver_method_call(
    expr: &SyntaxExprOutput,
    arg_types: &[Type],
    receiver_type: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let callee = expr.children.first()?;
    if !matches!(callee.kind, SyntaxExprKind::FieldAccess) {
        return None;
    }
    let method = callee.text.as_deref()?;
    // A generic receiver capability is selected by the enclosing bound, not
    // by whichever concrete receiver declaration happens to be visible in
    // the same module. Resolve that parametric contract before ordinary
    // receiver candidates so it remains late-bound until instantiation.
    let lookup_arg_types = std::iter::once(receiver_type)
        .chain(arg_types.iter())
        .map(|arg| apply_subst(arg, subst))
        .collect::<Vec<_>>();
    for trait_name in visible_receiver_trait_names(method, ctx) {
        if let Some(ty) = infer_current_bound_receiver_call(
            expr,
            trait_name,
            method,
            &lookup_arg_types,
            ctx,
            subst,
        ) {
            return Some(ty);
        }
    }
    if let Some(call) = dependent_key_call(expr, method, receiver_type, arg_types, ctx, subst) {
        let mut arguments = arg_types.to_vec();
        arguments[..call.key_arity].fill(Type::Binary);
        let mut trial = subst.clone();
        let result = infer_receiver_method_candidate(
            &call.projected,
            Some(method),
            receiver_type,
            &arguments,
            &[],
            ctx,
            &mut trial,
        );
        if let Ok(ty) = result {
            let mut runtime_trial = trial.clone();
            for (index, runtime_type, _) in &call.argument_casts {
                arguments[*index] = runtime_type.clone();
            }
            if infer_receiver_method_candidate(
                call.runtime,
                Some(method),
                receiver_type,
                &arguments,
                &[],
                ctx,
                &mut runtime_trial,
            )
            .is_ok()
            {
                let module = call.runtime.imported_from.as_deref()?;
                let arguments =
                    checked_key_callback_arguments(expr, arg_types, 0, ctx, &runtime_trial);
                let mut checked = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                    module,
                    call.runtime_name,
                    None,
                    call.type_arguments,
                    arguments,
                );
                checked.argument_casts = call
                    .argument_casts
                    .into_iter()
                    .map(|(index, _, target)| (index, target))
                    .collect();
                // Selector type arguments have already selected the TypeScript
                // signature. Lower using the runtime adapter's own type arguments.
                crate::terlan_typeck::checked_receiver_calls::record_overload(
                    expr,
                    Some((checked, Vec::new())),
                );
                *subst = runtime_trial;
                return Some(ty);
            }
        }
    }
    if let Some(ty) = infer_projected_key_method(
        ProjectedKeyTarget {
            expr,
            method,
            receiver_type,
            arg_types,
            dependent: true,
        },
        ctx,
        subst,
        errors,
    ) {
        return Some(ty);
    }
    let mut candidates =
        receiver_method_candidates_accepting_call(ctx, method, arg_types.len()).unwrap_or_default();
    if candidates.len() > 1 {
        // A callable receiver can use its direct adapter even when it is also
        // an arm of a union that exposes a guarded call.
        let receiver = qualify_imported_named_heads(&apply_subst(receiver_type, subst), ctx);
        let receiver = expand_type_aliases(&receiver, ctx.aliases);
        candidates.sort_by_cached_key(|candidate| {
            let declared = qualify_imported_named_heads(&candidate.receiver_type, ctx);
            let declared = expand_type_aliases(&declared, ctx.aliases);
            (
                declared != receiver,
                matches!(declared, Type::Union(_)) && !matches!(receiver, Type::Union(_)),
                candidate
                    .overload
                    .as_ref()
                    .map_or(0, |(position, _)| position + 1),
            )
        });
    }

    let has_overloads = candidates
        .iter()
        .any(|candidate| candidate.overload.is_some());
    let mut bound_error = None;
    let mut named_errors = None;
    let source_arguments = SyntaxCallArguments {
        call: expr,
        types: arg_types,
        type_args: &expr.type_args,
        names: &expr.arg_names,
        expressions: &expr.children[1..],
        locals,
    };
    let mut can_adapt_arrays = None;
    let attempts = candidates.iter().map(|candidate| (candidate, false)).chain(
        candidates
            .iter()
            .filter(|candidate| candidate.imported_from.is_some())
            .map(|candidate| (candidate, true)),
    );
    for (candidate, adapt_arrays) in attempts {
        if adapt_arrays
            && !*can_adapt_arrays.get_or_insert_with(|| {
                host_array_arguments::has_array_source(source_arguments, ctx, subst)
            })
        {
            break;
        }
        let mut trial_subst = subst.clone();
        let param_names = candidate
            .param_names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let mut argument_errors = Vec::new();
        if !validate_named_call_args(method, &expr.arg_names, &param_names, &mut argument_errors)
            || !validate_required_defaulted_receiver_call_args(
                method,
                &expr.arg_names,
                candidate,
                &mut argument_errors,
            )
        {
            if !has_overloads {
                errors.extend(argument_errors);
                return Some(Type::Dynamic);
            }
            named_errors.get_or_insert(argument_errors);
            continue;
        }
        named_errors = Some(Vec::new());
        let mut effective_arg_types = complete_defaulted_receiver_call_arg_types(
            arg_types,
            &expr.arg_names,
            &param_names,
            candidate,
        );
        contextualize_string_literals(
            expr,
            StringLiteralTarget {
                parameter_names: &param_names,
                candidate,
                receiver_type,
            },
            &mut effective_arg_types,
            locals,
            ctx,
            subst,
        );
        let projected_result = if candidate.overload.is_none() {
            infer_receiver_key_result(
                expr,
                method,
                candidate,
                receiver_type,
                &effective_arg_types,
                ctx,
                &trial_subst,
            )
        } else {
            None
        };
        // A proved lookup key already has the JavaScript string representation.
        let call_types = if projected_result.is_some() {
            &[Type::Binary][..]
        } else {
            &effective_arg_types
        };
        // Indexed foreign calls bind the method's type argument separately
        // from the receiver's inferred generic arguments.
        let type_args = if projected_result.is_some() {
            &[][..]
        } else {
            &expr.type_args
        };
        let adapted = if adapt_arrays {
            if projected_result.is_some() {
                continue;
            }
            let operation = candidate.overload.as_ref().map_or(method, |(_, name)| name);
            let Some(adapted) = candidate.imported_from.as_deref().and_then(|module| {
                host_array_arguments::adapt(
                    host_array_arguments::CallTarget {
                        module,
                        operation,
                        receiver_count: 1,
                        parameters: &candidate.scheme.params,
                        parameter_names: &param_names,
                    },
                    source_arguments,
                    &effective_arg_types,
                    ctx,
                    subst,
                )
            }) else {
                continue;
            };
            Some(adapted)
        } else {
            None
        };
        let call_types = adapted
            .as_ref()
            .map_or(call_types, |adapted| adapted.types.as_slice());
        match infer_receiver_method_candidate(
            candidate,
            Some(method),
            receiver_type,
            call_types,
            type_args,
            ctx,
            &mut trial_subst,
        ) {
            Ok(ty) => {
                let adapters = adapted.map_or_else(Default::default, |adapted| adapted.adapters);
                let primitive_provider = candidate.imported_from.as_deref().is_some_and(|module| {
                    crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
                        module,
                        candidate.source_name.as_deref().unwrap_or(method),
                        arg_types.len() + 1,
                    )
                    .is_some()
                });
                let function = candidate
                    .overload
                    .as_ref()
                    .map(|(_, function)| function.as_str())
                    .or(candidate.source_name.as_deref())
                    .or_else(|| {
                        (!adapters.is_empty()
                            && candidate.scheme.params.len() == arg_types.len()
                            && expr.arg_names.iter().any(Option::is_some))
                        .then_some(method)
                    });
                if let Some(function) = function {
                    if primitive_provider && candidate.source_name.is_none() {
                        *subst = trial_subst;
                        return Some(ty);
                    }
                    let Some(call) = checked_receiver_overload(
                        expr,
                        candidate,
                        function,
                        arg_types,
                        ctx,
                        &trial_subst,
                    ) else {
                        errors.push(format!("cannot lower receiver overload `{method}`"));
                        return Some(Type::Dynamic);
                    };
                    if candidate.receiver_mutable {
                        crate::terlan_typeck::checked_receiver_calls::record_mutable(
                            expr,
                            Some(call),
                        );
                    } else if primitive_provider {
                        crate::terlan_typeck::checked_receiver_calls::record_primitive(
                            expr,
                            Some(call),
                        );
                    } else {
                        crate::terlan_typeck::checked_receiver_calls::record_overload(
                            expr,
                            Some(call),
                        );
                    }
                    crate::terlan_typeck::checked_receiver_calls::record_host_array_arguments(
                        expr, adapters,
                    );
                    *subst = trial_subst;
                    return Some(ty);
                }
                if let Some(result) = projected_result {
                    *subst = trial_subst;
                    return Some(result);
                }
                if let Some(ty) = infer_fixed_key_method(
                    expr,
                    method,
                    candidate,
                    receiver_type,
                    &effective_arg_types,
                    ctx,
                    subst,
                ) {
                    return Some(ty);
                }
                // Mutable receivers must remain `MutableReceiverCall` nodes so
                // lowering can write the updated collection back to its
                // lexical binding. Encoding them as ordinary remote-call
                // overloads preserves the provider but silently drops the
                // mutation.
                // Primitive std receivers must also remain unrecorded here:
                // CoreIR lowering replaces them with closed intrinsic IDs.
                // Recording `std.core.String.length`, for example, would
                // retain a remote call that JS and Rust emitters cannot lower.
                let retained_provider = if !primitive_provider {
                    checked_receiver_overload(expr, candidate, method, arg_types, ctx, &trial_subst)
                        .map(|call| {
                            if candidate.receiver_mutable {
                                crate::terlan_typeck::checked_receiver_calls::record_mutable(
                                    expr,
                                    Some(call),
                                );
                            } else {
                                crate::terlan_typeck::checked_receiver_calls::record_overload(
                                    expr,
                                    Some(call),
                                );
                            }
                        })
                        .is_some()
                } else {
                    false
                };
                if has_overloads && !retained_provider {
                    crate::terlan_typeck::checked_receiver_calls::record_overload(expr, None);
                }
                crate::terlan_typeck::checked_receiver_calls::record_host_array_arguments(
                    expr, adapters,
                );
                *subst = trial_subst;
                return Some(ty);
            }
            Err(message) => {
                if message.starts_with("unproven_implication:")
                    || message.starts_with("unproven record key:")
                    || message.starts_with("unproven record payload:")
                    || (message.contains("trait bound") && message.contains("explicitly denied"))
                {
                    bound_error.get_or_insert(message);
                }
                continue;
            }
        }
    }

    if let Some(ty) = infer_projected_key_method(
        ProjectedKeyTarget {
            expr,
            method,
            receiver_type,
            arg_types,
            dependent: false,
        },
        ctx,
        subst,
        errors,
    ) {
        return Some(ty);
    }

    if let Some(message) = bound_error {
        errors.push(message);
        return Some(Type::Dynamic);
    }
    if let Some(messages) = named_errors.filter(|messages| !messages.is_empty()) {
        errors.extend(messages);
        return Some(Type::Dynamic);
    }

    if let Some(ty) =
        infer_constrained_receiver_field(expr, method, receiver_type, arg_types, ctx, subst, errors)
    {
        return Some(ty);
    }
    if candidates.is_empty() {
        return None;
    }

    if let Some(ty) = infer_trait_receiver_method_call(
        Some(expr),
        method,
        receiver_type,
        arg_types,
        ctx,
        subst,
        errors,
    ) {
        return Some(ty);
    }

    let candidate_types = candidates
        .iter()
        .map(|candidate| pretty_type(&candidate.receiver_type))
        .collect::<Vec<_>>()
        .join(", ");
    let actual = pretty_type(receiver_type);
    let arity = arg_types.len();
    let message = format!(
        "no receiver method `{method}` / {arity} for {actual}; candidates: {candidate_types}"
    );
    errors.push(spanned_expression_error(expr.span.into(), message));
    Some(Type::Dynamic)
}
fn checked_receiver_overload(
    expr: &SyntaxExprOutput,
    candidate: &ReceiverMethodDispatchSignature,
    function: &str,
    args: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<(
    crate::terlan_typeck::checked_receiver_calls::ReceiverCall,
    Vec<usize>,
)> {
    // Type checking has selected this exact declaration. Preserve that
    // provider for local receiver methods as well as imported methods so Core
    // and native lowering never have to reconstruct the selection from a
    // method name and an inferred receiver type.
    let module = candidate
        .imported_from
        .as_deref()
        .unwrap_or(ctx.current_module);
    let type_arguments = expr
        .type_args
        .iter()
        .map(|ty| crate::terlan_typeck::core_type_from_text(&ty.text))
        .collect::<Option<Vec<_>>>()?;
    let arguments = checked_key_callback_arguments(expr, args, 0, ctx, subst);
    let call = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
        module,
        function,
        None,
        type_arguments,
        arguments,
    );
    let mut order = Vec::new();
    if expr.arg_names.iter().any(Option::is_some) {
        order.extend(0..=args.len());
        for (index, name) in expr.arg_names.iter().enumerate() {
            if let Some(name) = name {
                let slot = candidate
                    .param_names
                    .iter()
                    .position(|param| param == name)?;
                *order.get_mut(slot + 1)? = index + 1;
            }
        }
    }
    Some((call, order))
}

/// Infers a receiver call through a visible trait implementation.
///
/// Inputs:
/// - `expr`: syntax-output call expression whose callee may be field access.
/// - `arg_types`: inferred non-receiver argument types.
/// - `receiver_type`: receiver inferred once by shared call dispatch.
/// - `ctx`, `subst`, and `errors`: active inference context.
///
/// Output:
/// - `Some(Type)` when `receiver.method(args...)` resolves to a trait method
///   declared with an explicit receiver.
/// - `None` when no visible trait method matches the receiver call.
///
/// Transformation:
/// - Reuses trait implementation candidates while admitting only methods whose
///   contracts explicitly declare receiver syntax.
pub(super) fn infer_syntax_trait_receiver_method_call(
    expr: &SyntaxExprOutput,
    arg_types: &[Type],
    receiver_type: &Type,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let callee = expr.children.first()?;
    if !matches!(callee.kind, SyntaxExprKind::FieldAccess) {
        return None;
    }
    let method = callee.text.as_deref()?;

    infer_trait_receiver_method_call(
        Some(expr),
        method,
        receiver_type,
        arg_types,
        ctx,
        subst,
        errors,
    )
}

fn visible_receiver_trait_names<'a>(method: &str, ctx: &'a ExprInferContext<'_>) -> Vec<&'a str> {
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
                && signature
                    .methods
                    .get(method)
                    .is_some_and(|signature| signature.has_receiver))
            .then_some(trait_name.as_str())
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

/// Resolves a receiver-call shape against visible trait method candidates.
///
/// Inputs:
/// - `method`: source method name from `receiver.method(...)`.
/// - `receiver_type`: inferred receiver type.
/// - `arg_types`: inferred non-receiver argument types.
/// - `ctx`, `subst`, and `errors`: active inference context.
///
/// Output:
/// - `Some(Type)` for a single matching trait method candidate or an ambiguity
///   diagnostic.
/// - `None` when no visible trait method can accept the receiver-first call.
///
/// Transformation:
/// - Builds the callable argument list from the explicitly declared receiver
///   plus ordinary arguments and selects a matching trait implementation.
fn infer_trait_receiver_method_call(
    expr: Option<&SyntaxExprOutput>,
    method: &str,
    receiver_type: &Type,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let lookup_arg_types = std::iter::once(receiver_type)
        .chain(arg_types.iter())
        .map(|arg| apply_subst(arg, subst))
        .collect::<Vec<_>>();
    let dispatch_arg_types = lookup_arg_types
        .iter()
        .map(|arg| qualify_imported_named_heads(arg, ctx))
        .collect::<Vec<_>>();

    let mut success = None::<(Type, HashMap<TypeVarId, Type>, String, String, Vec<Type>)>;
    let mut matches = 0usize;
    let visible_trait_names = visible_receiver_trait_names(method, ctx);

    // A receiver constrained by the enclosing callable's generic bounds has
    // an exact capability contract even when many concrete implementations
    // are visible. Resolve that contract before considering global concrete
    // conformances so `value.method(...)` remains parametric rather than
    // becoming ambiguous as new implementations are loaded.
    for trait_name in &visible_trait_names {
        if let Some(ty) = expr.and_then(|expr| {
            infer_current_bound_receiver_call(
                expr,
                trait_name,
                method,
                &lookup_arg_types,
                ctx,
                subst,
            )
        }) {
            return Some(ty);
        }
        if expr.is_none() {
            if let Some(ty) = infer_trait_method_call_from_current_bounds(
                trait_name,
                method,
                &lookup_arg_types,
                ctx,
                subst,
            ) {
                return Some(ty);
            }
        }
    }

    for ((trait_name, method_name), impls) in ctx.trait_method_calls {
        if method_name != method {
            continue;
        }
        let canonical_is_imported_under_alias = trait_name.contains('.')
            && ctx.imported_traits.values().any(|imported| {
                crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name)
                    == *trait_name
            });
        if canonical_is_imported_under_alias {
            continue;
        }
        let directly_declared_receiver = ctx
            .trait_signatures
            .get(trait_name)
            .and_then(|signature| signature.methods.get(method_name))
            .is_some_and(|signature| signature.has_receiver);
        if !directly_declared_receiver {
            continue;
        }
        for impl_candidate in impls {
            if !impl_candidate.has_receiver {
                continue;
            }
            if !trait_method_candidate_matches_call(impl_candidate, &dispatch_arg_types, ctx, subst)
            {
                continue;
            }
            let mut trial_subst = subst.clone();
            if let Ok(ty) = infer_function_with_bounds(
                &impl_candidate.scheme,
                Some(method),
                &dispatch_arg_types,
                ctx,
                &mut trial_subst,
            ) {
                matches += 1;
                if success.is_none() {
                    success = Some((
                        ty,
                        trial_subst,
                        impl_candidate.provider_module.clone(),
                        impl_candidate.dispatch_trait_name.clone(),
                        impl_candidate.impl_type_args.clone(),
                    ));
                } else {
                    break;
                }
            }
        }
        if matches > 1 {
            break;
        }
    }

    if matches == 1 {
        if let Some((ty, inferred_subst, provider_module, dispatch_trait_name, impl_type_args)) =
            success
        {
            if let Some(expr) = expr {
                crate::terlan_typeck::checked_receiver_calls::record_trait_provider(
                    expr,
                    &provider_module,
                );
                if !expr.arg_names.iter().any(Option::is_some) {
                    let dispatch_args = impl_type_args
                        .iter()
                        .map(|ty| apply_subst(ty, &inferred_subst))
                        .map(|ty| checked_dispatch_parameter_type(&ty, &provider_module))
                        .collect::<Option<Vec<_>>>();
                    let type_arguments = expr
                        .type_args
                        .iter()
                        .map(|ty| crate::terlan_typeck::core_type_from_text(&ty.text))
                        .collect::<Option<Vec<_>>>();
                    if let Some((dispatch_args, type_arguments)) = dispatch_args.zip(type_arguments)
                    {
                        let dispatch_owner = crate::terlan_typeck::CoreTraitMethodIdentity {
                            trait_name: dispatch_trait_name,
                            type_args: dispatch_args,
                            method: method.to_string(),
                        }
                        .dispatch_owner();
                        let call = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                            &dispatch_owner,
                            method,
                            None,
                            type_arguments,
                            arg_types
                                .iter()
                                .map(|arg| apply_subst(arg, &inferred_subst))
                                .enumerate(),
                        );
                        crate::terlan_typeck::checked_receiver_calls::record_overload(
                            expr,
                            Some((call, Vec::new())),
                        );
                    }
                }
            }
            *subst = inferred_subst;
            return Some(ty);
        }
    }
    if matches > 1 {
        errors.push(format!(
            "ambiguous trait receiver method `{}` / {} for {}",
            method,
            arg_types.len(),
            pretty_type(receiver_type)
        ));
        return Some(Type::Dynamic);
    }

    if visible_trait_names.len() == 1 {
        errors.push(format!(
            "no impl for trait method {}.{}",
            visible_trait_names[0], method
        ));
        return Some(Type::Dynamic);
    }
    if !visible_trait_names.is_empty() {
        errors.push(format!(
            "no impl for receiver method `{}` / {} for {}; matching traits: {}",
            method,
            arg_types.len(),
            pretty_type(receiver_type),
            visible_trait_names.join(", ")
        ));
        return Some(Type::Dynamic);
    }

    None
}

fn checked_dispatch_parameter_type(ty: &Type, provider_module: &str) -> Option<CoreType> {
    let mut ty = crate::terlan_typeck::checked_receiver_calls::checked_parameter_type(ty)?;
    ty.visit_names_mut(&mut |name| {
        // A provider emits the primitive Unit in its method identity. A
        // consumer may see the same type through its imported public path.
        if matches!(name.as_str(), "std.core.Unit" | "std.core.Unit.Unit") {
            *name = "Unit".to_string();
        } else if name != "Unit" && !name.contains('.') {
            *name = crate::terlan_hir::public_type_path(provider_module, name);
        }
    });
    Some(ty)
}

/// Returns receiver-method candidates that accept a supplied argument count.
///
/// Inputs:
/// - `ctx`: expression inference context with receiver dispatch metadata.
/// - `method`: source method name.
/// - `supplied_arity`: number of non-receiver arguments at the call site.
///
/// Output:
/// - Candidate receiver-method signatures whose required/full arity range
///   accepts the supplied arity.
/// - `None` when no receiver method with that source name can accept the arity.
///
/// Transformation:
/// - Scans receiver dispatch buckets by method name rather than exact arity so
///   trailing defaulted parameters are callable without duplicating dispatch
///   entries for every accepted arity.
pub(super) fn receiver_method_candidates_accepting_call<'a>(
    ctx: &'a ExprInferContext<'_>,
    method: &str,
    supplied_arity: usize,
) -> Option<Vec<&'a ReceiverMethodDispatchSignature>> {
    let candidates = ctx
        .receiver_methods
        .iter()
        .filter(|((candidate_method, _), _)| candidate_method == method)
        .flat_map(|(_, candidates)| candidates.iter())
        .filter(|candidate| receiver_method_candidate_accepts_arity(candidate, supplied_arity))
        .collect::<Vec<_>>();
    (!candidates.is_empty()).then_some(candidates)
}

/// Checks whether one receiver-method candidate accepts a supplied arity.
///
/// Inputs:
/// - `candidate`: receiver-method dispatch signature.
/// - `supplied_arity`: number of non-receiver call arguments.
///
/// Output:
/// - `true` when supplied arguments cover required parameters and do not exceed
///   the method's full non-receiver arity.
///
/// Transformation:
/// - Uses declaration default metadata to compute the required arity.
fn receiver_method_candidate_accepts_arity(
    candidate: &ReceiverMethodDispatchSignature,
    supplied_arity: usize,
) -> bool {
    let required = candidate
        .param_defaults
        .iter()
        .filter(|default| default.is_none())
        .count();
    supplied_arity >= required && supplied_arity <= candidate.scheme.params.len()
}

/// Validates required receiver-method arguments for default-aware calls.
///
/// Inputs:
/// - `method`: source method name for diagnostics.
/// - `arg_names`: optional source names parallel to supplied arguments.
/// - `candidate`: selected receiver-method dispatch signature.
/// - `errors`: output diagnostics.
///
/// Output:
/// - `true` when every required non-receiver parameter is supplied.
///
/// Transformation:
/// - Computes supplied parameter slots from positional/named arguments and
///   rejects missing slots without defaults.
pub(super) fn validate_required_defaulted_receiver_call_args(
    method: &str,
    arg_names: &[Option<String>],
    candidate: &ReceiverMethodDispatchSignature,
    errors: &mut Vec<String>,
) -> bool {
    let param_names = candidate
        .param_names
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let supplied = supplied_named_parameter_slots(arg_names, &param_names);
    for (index, name) in candidate.param_names.iter().enumerate() {
        if candidate.param_defaults[index].is_none() && !supplied.contains(&index) {
            errors.push(format!(
                "missing required argument `{}` for call to `{}`",
                name, method
            ));
        }
    }

    errors.is_empty()
}

/// Completes receiver-method argument types by inserting defaulted types.
///
/// Inputs:
/// - `arg_types`: inferred source argument types.
/// - `arg_names`: optional source names parallel to `arg_types`.
/// - `param_names`: declaration parameter names.
/// - `candidate`: selected receiver-method dispatch signature.
///
/// Output:
/// - Argument types in full method parameter order, including expected types
///   for omitted defaulted parameters.
///
/// Transformation:
/// - Places positional and named arguments into method declaration slots and
///   fills omitted slots with the selected method scheme's parameter type.
pub(super) fn complete_defaulted_receiver_call_arg_types(
    arg_types: &[Type],
    arg_names: &[Option<String>],
    param_names: &[&str],
    candidate: &ReceiverMethodDispatchSignature,
) -> Vec<Type> {
    complete_defaulted_call_arg_types(arg_types, arg_names, param_names, &candidate.scheme.params)
}

/// Infers compiler-known primitive receiver method calls.
///
/// Inputs:
/// - `expr`: syntax-output call expression whose callee may be field access.
/// - `arg_types`: inferred non-receiver argument types.
/// - `receiver_type`: receiver inferred once by shared call dispatch.
/// - `ctx`, `subst`, and `errors`: active inference context.
///
/// Output:
/// - `Some(Type)` for supported primitive receiver calls.
/// - `None` when the expression is not a supported primitive receiver call.
///
/// Transformation:
/// - Reads the receiver type from the field-access callee, prepends that type to
///   the argument check, validates the primitive method's arity and parameter
///   types, and returns the method result type.
pub(super) fn infer_syntax_primitive_receiver_method_call(
    expr: &SyntaxExprOutput,
    arg_types: &[Type],
    receiver_type: &Type,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let callee = expr.children.first()?;
    if !matches!(callee.kind, SyntaxExprKind::FieldAccess) {
        return None;
    }
    let method = callee.text.as_deref()?;
    let scheme = primitive_receiver_method_scheme(receiver_type, method, arg_types.len())?;
    let param_names =
        primitive_receiver_method_param_names(receiver_type, method, arg_types.len())?;
    if !validate_named_call_args(method, &expr.arg_names, &param_names, errors) {
        return Some(Type::Dynamic);
    }
    let effective_arg_types =
        reorder_named_call_arg_types(arg_types, &expr.arg_names, &param_names);

    infer_function_with_bounds(&scheme, Some(method), &effective_arg_types, ctx, subst)
        .map(|ty| {
            let module = match receiver_type {
                Type::Int | Type::LiteralInt(_) => "std.core.Int",
                Type::Float => "std.core.Float",
                Type::Binary => "std.core.String",
                _ => return Some(ty),
            };
            let call = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                module,
                method,
                None,
                Vec::new(),
                arg_types.iter().cloned().enumerate(),
            );
            let mut order = Vec::new();
            if expr.arg_names.iter().any(Option::is_some) {
                order.extend(0..=arg_types.len());
                for (index, name) in expr.arg_names.iter().enumerate() {
                    if let Some(name) = name {
                        let slot = param_names.iter().position(|param| param == name)?;
                        *order.get_mut(slot + 1)? = index + 1;
                    }
                }
            }
            crate::terlan_typeck::checked_receiver_calls::record_primitive(
                expr,
                Some((call, order)),
            );
            Some(ty)
        })
        .unwrap_or_else(|message| {
            errors.push(message);
            Some(Type::Dynamic)
        })
}
