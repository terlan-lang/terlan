use super::*;
use crate::support::js_binding_registry::{FixedKeyOperation, RecordKeys};
use crate::support::record_property_projection::{overlapping_property_types, ProjectionField};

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
                let function = candidate
                    .overload
                    .as_ref()
                    .map(|(_, function)| function.as_str())
                    .or_else(|| {
                        (!adapters.is_empty()
                            && candidate.scheme.params.len() == arg_types.len()
                            && expr.arg_names.iter().any(Option::is_some))
                        .then_some(method)
                    });
                if let Some(function) = function {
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
                    crate::terlan_typeck::checked_receiver_calls::record_overload(expr, Some(call));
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
                if has_overloads {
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

    if let Some(ty) =
        infer_trait_receiver_method_call(method, receiver_type, arg_types, ctx, subst, errors)
    {
        return Some(ty);
    }

    let candidate_types = candidates
        .iter()
        .map(|candidate| pretty_type(&candidate.receiver_type))
        .collect::<Vec<_>>()
        .join(", ");
    errors.push(format!(
        "no receiver method `{}` / {} for {}; candidates: {}",
        method,
        arg_types.len(),
        pretty_type(receiver_type),
        candidate_types
    ));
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
    let module = candidate.imported_from.as_deref()?;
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

pub(super) struct DependentKeyCall<'a> {
    pub(super) projected: ReceiverMethodDispatchSignature,
    runtime: &'a ReceiverMethodDispatchSignature,
    runtime_name: &'static str,
    type_arguments: Vec<CoreType>,
    argument_casts: Vec<(usize, Type, CoreType)>,
    pub(super) key_arity: usize,
}

pub(super) fn dependent_key_call<'a>(
    expr: &SyntaxExprOutput,
    method: &str,
    receiver: &Type,
    arguments: &[Type],
    ctx: &'a ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<DependentKeyCall<'a>> {
    if arguments.len() < 2 || expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let receiver = qualify_imported_named_heads(&apply_subst(receiver, subst), ctx);
    let receiver = expand_type_aliases(&receiver, ctx.aliases);
    let Type::Named {
        module: Some(module),
        name,
        ..
    } = &receiver
    else {
        return None;
    };
    let owner = crate::terlan_hir::public_type_path(module, name);
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let (operation, key_arity) =
        registry.dependent_method_program(&owner, method, arguments.len() + 1)?;
    let explicit = !expr.type_args.is_empty();
    if explicit && expr.type_args.len() != key_arity {
        return None;
    }
    let (selectors, tail) = arguments.split_at_checked(key_arity)?;
    let keys = selectors
        .iter()
        .enumerate()
        .map(|(index, ty)| {
            let actual = expression_string_keys(expr.children.get(index + 1)?, ty, ctx, subst)?;
            let declared = expr
                .type_args
                .get(index)
                .map(|argument| {
                    super::super::function_inference::parse_explicit_call_type_arg(argument, ctx)
                })
                .transpose()
                .ok()?;
            let RecordKeys::Finite(keys) =
                checked_key_domain(actual, declared.as_ref(), ctx, subst)?
            else {
                return None;
            };
            Some(keys)
        })
        .collect::<Option<Vec<_>>>()?;
    if !explicit && keys.iter().all(|keys| keys.len() == 1) {
        return None;
    }
    let (result, parameters) = crate::commands::bind::type_projection::evaluate_keyed_method(
        &operation,
        &receiver,
        &keys,
        tail.len(),
    )?;
    let declared_type = crate::terlan_typeck::type_system::record_property_at::declared_type;
    let ret = declared_type(&result)?;
    let parameters = parameters
        .iter()
        .map(declared_type)
        .collect::<Option<Vec<_>>>()?;
    let (runtime, runtime_name) = ctx
        .receiver_methods
        .get(&(method.to_owned(), arguments.len()))?
        .iter()
        .find_map(|candidate| {
            if canonical_runtime_type(&candidate.receiver_type, ctx) != receiver {
                return None;
            }
            let provider = candidate.imported_from.as_deref()?;
            let name =
                registry.equivalent_keyed_runtime(&owner, provider, method, arguments.len() + 1)?;
            Some((candidate, name))
        })?;
    let type_arguments = keyed_runtime_type_arguments(&runtime.scheme, &ret, ctx)?;
    let mut projected = runtime.clone();
    projected.scheme = FunctionScheme {
        skip_inference: Vec::new(),
        params: std::iter::repeat_n(Type::Binary, key_arity)
            .chain(parameters)
            .collect(),
        ret,
        generic_params: Vec::new(),
        bounds: Vec::new(),
    };
    let argument_casts =
        keyed_runtime_argument_casts(&projected.scheme.params, &runtime.scheme.params, ctx);
    Some(DependentKeyCall {
        projected,
        runtime,
        runtime_name,
        type_arguments,
        argument_casts,
        key_arity,
    })
}

/// Reuses the generated option adapter when its payload is a checked host
/// object and the runtime signature erases that payload to JavaScript unknown.
fn keyed_runtime_argument_casts(
    projected: &[Type],
    runtime: &[Type],
    ctx: &ExprInferContext,
) -> Vec<(usize, Type, CoreType)> {
    projected
        .iter()
        .zip(runtime)
        .enumerate()
        .filter_map(|(index, (projected, runtime))| {
            let runtime = canonical_runtime_type(runtime, ctx);
            let Type::Named {
                module: Some(module),
                name,
                args,
            } = option_value(&runtime)?
            else {
                return None;
            };
            if !matches!(module.as_str(), "std.js.Unknown" | "std.js")
                || name != "Unknown"
                || !args.is_empty()
            {
                return None;
            }
            let projected = canonical_runtime_type(projected, ctx);
            if !declared_host_object(option_value(&projected)?) {
                return None;
            }
            let target =
                crate::terlan_typeck::checked_receiver_calls::checked_parameter_type(&runtime)?;
            Some((index, runtime, target))
        })
        .collect()
}

pub(super) fn option_value(ty: &Type) -> Option<&Type> {
    if let Type::Named {
        module: Some(module),
        name,
        args,
    } = ty
    {
        if module == "std.core.Option" && name == "Option" {
            let [value] = args.as_slice() else {
                return None;
            };
            return Some(value);
        }
    }
    let Type::Union(arms) = ty else {
        return None;
    };
    if arms.len() != 2
        || !arms
            .iter()
            .any(|arm| matches!(arm, Type::LiteralAtom(name) if name == "none"))
    {
        return None;
    }
    arms.iter().find_map(|arm| {
        let Type::Tuple(items) = arm else {
            return None;
        };
        match items.as_slice() {
            [Type::LiteralAtom(tag), value] if tag == "some" => Some(value),
            _ => None,
        }
    })
}

fn declared_host_object(ty: &Type) -> bool {
    match ty {
        Type::Map(_) => true,
        Type::Named {
            module: Some(module),
            name,
            ..
        } => {
            let binding = crate::terlan_hir::public_type_path(module, name);
            crate::support::js_binding_registry::is_declared_object_type(&binding)
        }
        Type::Union(arms) => !arms.is_empty() && arms.iter().all(declared_host_object),
        _ => false,
    }
}

fn keyed_runtime_type_arguments(
    scheme: &FunctionScheme,
    result: &Type,
    ctx: &ExprInferContext,
) -> Option<Vec<CoreType>> {
    let runtime = canonical_runtime_type(&scheme.ret, ctx);
    let result = canonical_runtime_type(result, ctx);
    if runtime == result {
        return Some(Vec::new());
    }
    // The runtime result parameter may be specialized independently only
    // when no parameter type or bound depends on it.
    if scheme.generic_params.len() != 1
        || !scheme.bounds.is_empty()
        || scheme.params.iter().any(|ty| max_type_var(ty).is_some())
    {
        return None;
    }
    let variable = max_type_var(&runtime)?;
    let mut substitution = HashMap::new();
    unify(&runtime, &result, &mut substitution).ok()?;
    if apply_subst(&runtime, &substitution) != result {
        return None;
    }
    let argument = substitution.get(&variable)?;
    Some(vec![
        crate::terlan_typeck::checked_receiver_calls::checked_parameter_type(argument)?,
    ])
}

fn canonical_runtime_type(ty: &Type, ctx: &ExprInferContext) -> Type {
    expand_type_aliases(&qualify_imported_named_heads(ty, ctx), ctx.aliases)
}

struct StringLiteralTarget<'a> {
    parameter_names: &'a [&'a str],
    candidate: &'a ReceiverMethodDispatchSignature,
    receiver_type: &'a Type,
}

fn contextualize_string_literals(
    expr: &SyntaxExprOutput,
    target: StringLiteralTarget<'_>,
    argument_types: &mut [Type],
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) {
    let StringLiteralTarget {
        parameter_names,
        candidate,
        receiver_type,
    } = target;
    let scheme = &candidate.scheme;
    if scheme.bounds.is_empty() {
        return;
    }
    let mut expected = None;
    for (index, argument) in expr.children.iter().skip(1).enumerate() {
        let slot = match expr.arg_names.get(index).and_then(Option::as_deref) {
            Some(name) => parameter_names
                .iter()
                .position(|parameter| *parameter == name),
            None => Some(index),
        };
        let Some(slot) =
            slot.filter(|slot| *slot < argument_types.len() && *slot < scheme.params.len())
        else {
            continue;
        };
        if expr.type_args.is_empty() {
            if let Some(widened_fields) = const_method_parameter(scheme, &scheme.params[slot], ctx)
            {
                argument_types[slot] = const_method_argument_type(
                    argument,
                    &argument_types[slot],
                    locals,
                    ctx,
                    subst,
                    widened_fields,
                );
                continue;
            }
        }
        if argument.kind != SyntaxExprKind::Binary || argument_types[slot] != Type::Binary {
            continue;
        }
        let Some(literal) = argument
            .text
            .as_deref()
            .and_then(|text| serde_json::from_str::<String>(text).ok())
        else {
            continue;
        };
        if is_key_argument(scheme, &scheme.params[slot], ctx) {
            argument_types[slot] = Type::LiteralAtom(literal);
        } else if is_projected_call_argument(scheme, slot, ctx) {
            let types = expected.get_or_insert_with(|| {
                // The receiver supplies the owner even when the argument
                // mentions it as well as the projected field value.
                let args = std::iter::once(qualify_imported_named_heads(receiver_type, ctx))
                    .chain(argument_types.iter().enumerate().map(|(index, ty)| {
                        if ty == &Type::Binary
                            && index < scheme.params.len()
                            && is_projected_call_argument(scheme, index, ctx)
                        {
                            Type::Dynamic
                        } else {
                            qualify_imported_named_heads(ty, ctx)
                        }
                    }))
                    .collect::<Vec<_>>();
                contextual_argument_types(
                    &receiver_call_scheme(candidate, ctx),
                    &args,
                    &expr.type_args,
                    ctx,
                    subst,
                )
            });
            if let Some(ty) = types
                .as_ref()
                .and_then(|types| types.get(slot + 1))
                .and_then(|ty| string_literal_type(ty, &literal, ctx))
            {
                argument_types[slot] = ty;
            }
        }
    }
}

fn infer_fixed_key_method(
    expr: &SyntaxExprOutput,
    method: &str,
    base: &ReceiverMethodDispatchSignature,
    receiver_type: &Type,
    args: &[Type],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let key = base.param_names.first()?;
    let index = expr
        .arg_names
        .iter()
        .position(|name| name.as_ref() == Some(key))
        .or_else(|| {
            expr.arg_names
                .first()
                .is_none_or(Option::is_none)
                .then_some(0)
        })?;
    let literal = receiver_argument_literal(expr, index)?;
    let (_, tail) = args.split_first()?;
    let module = base.imported_from.as_deref()?;
    let operation = crate::support::js_binding_registry::registry()
        .ok()?
        .fixed_key_method(module, method, literal, args.len() + 1)?;
    let mut trial = subst.clone();
    let ty = infer_fixed_key_operation(module, operation, receiver_type, tail, ctx, &mut trial)?;
    *subst = trial;
    Some(ty)
}

fn infer_receiver_key_result(
    expr: &SyntaxExprOutput,
    method: &str,
    base: &ReceiverMethodDispatchSignature,
    receiver: &Type,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let [key_type] = arg_types else {
        return None;
    };
    let module = base.imported_from.as_deref()?;
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let actual_keys = receiver_string_keys(expr, key_type, ctx, subst)?;
    let literal_result = match &actual_keys {
        RecordKeys::Finite(keys)
            if expr.type_args.is_empty()
                && keys.len() == 1
                && literal_receiver_key(expr).is_none() =>
        {
            registry.literal_result_method(module, method, keys.first()?)
        }
        _ => None,
    };
    if let Some(operation) = literal_result {
        return infer_fixed_key_operation(
            module,
            operation,
            receiver,
            &[],
            ctx,
            &mut subst.clone(),
        );
    }
    infer_indexed_key_result(
        IndexedKeyTarget {
            module,
            method,
            receiver,
            type_args: &expr.type_args,
            raw_result: false,
        },
        || Some(actual_keys),
        ctx,
        subst,
    )
}

pub(super) fn infer_direct_indexed_call(
    expr: &SyntaxExprOutput,
    module: &str,
    method: &str,
    args: &[Type],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let ([receiver, key_type], [_, _, key]) = (args, expr.children.as_slice()) else {
        return None;
    };
    if expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let interface = ctx.interface_map.get(module)?;
    let result = infer_indexed_key_result(
        IndexedKeyTarget {
            module,
            method,
            receiver,
            type_args: &expr.type_args,
            raw_result: true,
        },
        || expression_string_keys(key, key_type, ctx, subst),
        ctx,
        subst,
    )?;
    let mut trial = subst.clone();
    let (_, signature) = infer_interface_function_overload_with_selection(
        interface,
        method,
        method,
        &[receiver.clone(), Type::Binary],
        &[],
        ctx,
        &mut trial,
    )
    .ok()??;
    let receiver = qualify_imported_named_heads(&apply_subst(receiver, &trial), ctx);
    let receiver = expand_type_aliases(&receiver, ctx.aliases);
    if !crate::terlan_typeck::checked_receiver_calls::record_indexed(
        expr,
        format!("{module}.{method}"),
        &receiver,
        &result,
        ctx.current_type_parameters,
    ) {
        return None;
    }
    call_observations::accepted(call_observations::interface_target(module, signature));
    *subst = trial;
    Some(result)
}

struct IndexedKeyTarget<'a> {
    module: &'a str,
    method: &'a str,
    receiver: &'a Type,
    type_args: &'a [SyntaxTypeOutput],
    raw_result: bool,
}

fn infer_indexed_key_result(
    target: IndexedKeyTarget<'_>,
    actual_keys: impl FnOnce() -> Option<RecordKeys>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let IndexedKeyTarget {
        module,
        method,
        receiver,
        type_args,
        raw_result,
    } = target;
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let (owner, args) = indexed_receiver_shape(receiver, ctx, subst)?;
    let rule = registry.indexed_receiver_fallback(module, method, &owner)?;
    let actual_keys = actual_keys()?;
    let explicit = match type_args {
        [] => None,
        [argument] => Some(
            super::super::function_inference::parse_explicit_call_type_arg(argument, ctx).ok()?,
        ),
        _ => return None,
    };
    let keys = checked_key_domain(actual_keys, explicit.as_ref(), ctx, subst);
    let record = indexed_record_shape(args.get(rule.record_parameter)?, ctx, 16);
    let results = keys.and_then(|keys| {
        keys.selections()
            .map(|key| {
                let Some(key) = key else {
                    return indexed_record_value(&record, None, ctx);
                };
                if rule.static_keys.contains(key) {
                    let raw = registry.raw_fixed_key_result(module, method, key);
                    if (raw_result || explicit.is_some()) && !raw {
                        return None;
                    }
                    let literal = serde_json::to_string(key).ok()?;
                    let operation = registry.fixed_key_method(module, method, &literal, 2)?;
                    let result = if raw_result {
                        // Qualified and selected calls use the operator's public signature.
                        // Its receiver method need not be in the caller's dispatch table.
                        let (result, _) = infer_interface_function_overload_with_selection(
                            ctx.interface_map.get(module)?,
                            operation,
                            operation,
                            std::slice::from_ref(receiver),
                            &[],
                            ctx,
                            &mut subst.clone(),
                        )
                        .ok()??;
                        result
                    } else {
                        infer_fixed_key_operation(
                            module,
                            operation,
                            receiver,
                            &[],
                            ctx,
                            &mut subst.clone(),
                        )?
                    };
                    if raw {
                        return Some(indexed_static_result(&record, key, result, ctx));
                    }
                    return Some(result);
                }
                indexed_record_value(&record, Some(key), ctx)
            })
            .collect::<Option<Vec<_>>>()
    });
    results
        .filter(|results| !results.is_empty())
        .map(crate::terlan_typeck::type_system::normalize_union)
        .or(explicit)
}

fn indexed_static_result(record: &Type, key: &str, fixed: Type, ctx: &ExprInferContext) -> Type {
    use crate::terlan_typeck::type_system::{normalize_union, record_property_at::projection_type};

    let fixed = qualify_imported_named_heads(&fixed, ctx);
    let fixed = expand_type_aliases(&fixed, ctx.aliases);
    let undefined = Type::Named {
        module: Some("std.js.Undefined".into()),
        name: "Undefined".into(),
        args: Vec::new(),
    };
    overlapping_property_types(
        record,
        key,
        &fixed,
        &undefined,
        projection_type,
        |record, key| match indexed_record_field(record, Some(key), ctx)? {
            ProjectionField::Named { value, required } => Some(ProjectionField::Named {
                value: expand_type_aliases(&qualify_imported_named_heads(&value, ctx), ctx.aliases),
                required,
            }),
            field => Some(field),
        },
        |fixed, declared| Type::Named {
            module: Some("std.js.Intersection".into()),
            name: "Intersection".into(),
            args: vec![fixed.clone(), declared.clone()],
        },
    )
    .map(normalize_union)
    .unwrap_or(fixed)
}

fn indexed_record_value(record: &Type, key: Option<&str>, ctx: &ExprInferContext) -> Option<Type> {
    let key = key.map_or(Type::Binary, |key| Type::LiteralAtom(key.into()));
    crate::terlan_typeck::type_system::record_property_at::index_key_with(
        record,
        &key,
        |record, key| indexed_record_field(record, key, ctx),
    )
}

fn indexed_record_field(
    record: &Type,
    key: Option<&str>,
    ctx: &ExprInferContext,
) -> Option<ProjectionField<Type>> {
    crate::terlan_typeck::type_system::record_property_at::field(record, key).or_else(|| {
        let value = public_record_field(record.clone(), key?, ctx)?;
        Some(ProjectionField::Named {
            value,
            required: true,
        })
    })
}

fn receiver_string_keys(
    expr: &SyntaxExprOutput,
    key_type: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<RecordKeys> {
    let [_, key] = expr.children.as_slice() else {
        return None;
    };
    expression_string_keys(key, key_type, ctx, subst)
}

fn expression_string_keys(
    key: &SyntaxExprOutput,
    key_type: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<RecordKeys> {
    if let Some(literal) = key
        .text
        .as_deref()
        .filter(|_| key.kind == SyntaxExprKind::Binary)
    {
        return Some(RecordKeys::Finite(
            [serde_json::from_str::<String>(literal).ok()?].into(),
        ));
    }
    type_string_keys(key_type, ctx, subst)
}

fn checked_key_domain(
    actual: RecordKeys,
    explicit: Option<&Type>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<RecordKeys> {
    match explicit {
        None => Some(actual),
        Some(argument) => {
            type_string_keys(argument, ctx, subst).filter(|keys| actual.is_subset_of(keys))
        }
    }
}

fn infer_constrained_receiver_field(
    expr: &SyntaxExprOutput,
    method: &str,
    receiver: &Type,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let [key_type] = arg_types else {
        return None;
    };
    let actual = receiver_string_keys(expr, key_type, ctx, subst)?;
    infer_constrained_lookup(
        ConstrainedLookupTarget {
            expr,
            method,
            receiver,
            actual,
            qualified_module: None,
        },
        ctx,
        subst,
        errors,
    )
}

pub(super) fn infer_direct_constrained_call(
    expr: &SyntaxExprOutput,
    module: &str,
    method: &str,
    args: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let ([receiver, key_type], [_, _, key]) = (args, expr.children.as_slice()) else {
        return None;
    };
    let actual = expression_string_keys(key, key_type, ctx, subst)?;
    infer_constrained_lookup(
        ConstrainedLookupTarget {
            expr,
            method,
            receiver,
            actual,
            qualified_module: Some(module),
        },
        ctx,
        subst,
        errors,
    )
}

struct ConstrainedLookupTarget<'a> {
    expr: &'a SyntaxExprOutput,
    method: &'a str,
    receiver: &'a Type,
    actual: RecordKeys,
    qualified_module: Option<&'a str>,
}

fn infer_constrained_lookup(
    target: ConstrainedLookupTarget<'_>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let ConstrainedLookupTarget {
        expr,
        method,
        receiver,
        actual,
        qualified_module,
    } = target;
    if expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let (owner, args) = indexed_receiver_shape(receiver, ctx, subst)?;
    if !ctx.interface_map.contains_key(&owner) {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let rule = registry.constrained_receiver_rule(&owner, method)?;
    if let Some(module) = qualified_module {
        let declared = generated_receiver_type(module, args.clone(), ctx)?;
        let (declared_owner, declared_args) = indexed_receiver_shape(&declared, ctx, subst)?;
        if declared_owner != owner || declared_args != args {
            return None;
        }
    }
    let explicit = match expr.type_args.as_slice() {
        [] => None,
        [argument] => Some(
            super::super::function_inference::parse_explicit_call_type_arg(argument, ctx).ok()?,
        ),
        _ => return None,
    };
    let Some(keys) = checked_key_domain(actual, explicit.as_ref(), ctx, subst) else {
        errors.push(format!(
            "method `{method}` key must belong to its explicit string key type"
        ));
        return Some(Type::Dynamic);
    };
    let record = indexed_record_shape(args.get(rule.record_parameter)?, ctx, 16);
    let fields = keys
        .selections()
        .map(|key| {
            registry.constrained_receiver_lookup(&owner, method, key)?;
            let field = indexed_record_value(&record, key, ctx)?;
            let field = qualify_imported_named_heads(&field, ctx);
            Some(expand_type_aliases(&field, ctx.aliases))
        })
        .collect::<Option<Vec<_>>>();
    let Some(fields) = fields else {
        explicit.as_ref()?;
        errors.push(format!(
            "explicit key type for `{method}` includes a key unavailable on the receiver"
        ));
        return Some(Type::Dynamic);
    };
    if fields.is_empty() {
        return None;
    }
    let field = crate::terlan_typeck::type_system::normalize_union(fields);
    let result = if rule.has_conditional_result() {
        conditional_lookup_case(&field, rule).or_else(|| {
            let result =
                crate::commands::bind::type_projection::evaluate_indexed_result(rule, &field)?;
            crate::terlan_typeck::type_system::record_property_at::declared_type(&result)
        })?
    } else {
        field
    };
    let receiver = qualify_imported_named_heads(&apply_subst(receiver, subst), ctx);
    let receiver = expand_type_aliases(&receiver, ctx.aliases);
    let recorded = crate::terlan_typeck::checked_receiver_calls::record_indexed(
        expr,
        rule.native_operation(method),
        &receiver,
        &result,
        ctx.current_type_parameters,
    );
    (recorded || (qualified_module.is_none() && explicit.is_none())).then_some(result)
}

fn generated_receiver_type(module: &str, args: Vec<Type>, ctx: &ExprInferContext) -> Option<Type> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if !registry.modules.contains_key(module) {
        return None;
    }
    let interface = ctx.interface_map.get(module)?;
    let name = module.rsplit('.').next()?;
    if !interface.public_types.contains(name) && !interface.opaque_types.contains(name) {
        return None;
    }
    Some(Type::Named {
        module: Some(module.into()),
        name: name.into(),
        args,
    })
}

pub(crate) fn qualified_constrained_methods(
    module: &str,
    ctx: &ExprInferContext,
) -> Option<Vec<String>> {
    let name = module.rsplit('.').next()?;
    let interface = ctx.interface_map.get(module)?;
    let arity = interface.type_params.get(name).map_or(0, Vec::len);
    let args = (0..arity)
        .map(|position| Type::Var(position as TypeVarId))
        .collect();
    let receiver = generated_receiver_type(module, args, ctx)?;
    let (owner, _) = indexed_receiver_shape(&receiver, ctx, &HashMap::new())?;
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let methods = registry
        .constrained_receiver_methods(&owner)
        .collect::<Vec<_>>();
    (!methods.is_empty()).then_some(methods)
}

fn runtime_string_keys(ty: &Type) -> Option<RecordKeys> {
    if let Some(literal) = crate::terlan_typeck::type_system::js_string_literal(ty) {
        return Some(RecordKeys::Finite([literal.to_owned()].into()));
    }
    match ty {
        Type::Binary => Some(RecordKeys::All),
        Type::Union(arms) => {
            let mut keys = RecordKeys::Finite(Default::default());
            for arm in arms {
                keys.union(runtime_string_keys(arm)?);
            }
            Some(keys)
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.is_empty() => {
            let path = crate::terlan_hir::public_type_path(module, name);
            let domain = crate::support::js_binding_registry::string_literal_domain(&path)?;
            Some(RecordKeys::Finite(domain.iter().cloned().collect()))
        }
        _ => None,
    }
}

fn type_string_keys(
    ty: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<RecordKeys> {
    let ty = qualify_imported_named_heads(&apply_subst(ty, subst), ctx);
    runtime_string_keys(&expand_type_aliases(&ty, ctx.aliases))
}

fn conditional_lookup_case(
    field: &Type,
    rule: &crate::support::js_binding_registry::IndexedReceiverLookup,
) -> Option<Type> {
    if let Type::Union(arms) = field {
        if !rule.distributive_result {
            return None;
        }
        let results = arms
            .iter()
            .map(|arm| conditional_lookup_case(arm, rule))
            .collect::<Option<_>>()?;
        return Some(crate::terlan_typeck::type_system::normalize_union(results));
    }
    let Type::Named {
        module: Some(module),
        name,
        args,
    } = field
    else {
        return None;
    };
    let input = crate::terlan_hir::public_type_path(module, name);
    let case = rule.result_case(&input, args.len())?;
    Some(Type::Named {
        module: Some(case.output.clone()),
        name: case.output.rsplit('.').next()?.into(),
        args: case
            .output_arguments
            .iter()
            .map(|position| args.get(*position).cloned())
            .collect::<Option<_>>()?,
    })
}

fn indexed_receiver_shape(
    receiver: &Type,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<(String, Vec<Type>)> {
    let mut receiver = apply_subst(receiver, subst);
    for _ in 0..16 {
        receiver = qualify_imported_named_heads(&receiver, ctx);
        // Keep the type arguments intact so a generated TS record can still
        // supply its original JavaScript field names and optionality.
        if let Some(body) = indexed_alias_body(&receiver, ctx) {
            receiver = body;
            continue;
        }
        let Type::Named {
            module: Some(owner),
            name,
            args,
        } = receiver
        else {
            return None;
        };
        return Some((crate::terlan_hir::public_type_path(&owner, &name), args));
    }
    None
}

fn indexed_record_shape(record: &Type, ctx: &ExprInferContext, remaining: usize) -> Type {
    let record = qualify_imported_named_heads(record, ctx);
    if remaining == 0 {
        return record;
    }
    if let Type::Union(arms) = &record {
        return Type::Union(
            arms.iter()
                .map(|arm| indexed_record_shape(arm, ctx, remaining - 1))
                .collect(),
        );
    }
    if let Type::Map(_) = record {
        return expand_type_aliases(&record, ctx.aliases);
    }
    if crate::terlan_typeck::type_system::record_property_at::field(&record, None).is_some() {
        return record;
    }
    if let Some(body) = indexed_alias_body(&record, ctx) {
        return indexed_record_shape(&body, ctx, remaining - 1);
    }
    expand_type_aliases(&record, ctx.aliases)
}

fn indexed_alias_body(ty: &Type, ctx: &ExprInferContext) -> Option<Type> {
    let Type::Named { module, name, args } = ty else {
        return None;
    };
    let alias = match module {
        None => ctx.aliases.get(name),
        Some(module) => {
            let path = format!("{module}.{name}");
            ctx.aliases
                .get(&path)
                .or_else(|| ctx.aliases.get(&format!("{path}.{name}")))
        }
    }?;
    if alias.is_opaque || alias.params.len() != args.len() {
        return None;
    }
    let replacements = alias
        .params
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect();
    Some(substitute_type_vars(&alias.body, &replacements))
}

fn literal_receiver_key(expr: &SyntaxExprOutput) -> Option<&str> {
    if expr.children.len() != 2 {
        return None;
    }
    first_receiver_literal(expr)
}

fn first_receiver_literal(expr: &SyntaxExprOutput) -> Option<&str> {
    receiver_argument_literal(expr, 0)
}

fn receiver_argument_literal(expr: &SyntaxExprOutput, position: usize) -> Option<&str> {
    let key = expr.children.get(position + 1)?;
    if !expr.type_args.is_empty() || !matches!(key.kind, SyntaxExprKind::Binary) {
        return None;
    }
    key.text.as_deref()
}

struct ProjectedKeyTarget<'a> {
    expr: &'a SyntaxExprOutput,
    method: &'a str,
    receiver_type: &'a Type,
    arg_types: &'a [Type],
    dependent: bool,
}

fn infer_projected_key_method(
    target: ProjectedKeyTarget<'_>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let ProjectedKeyTarget {
        expr,
        method,
        receiver_type,
        arg_types,
        dependent,
    } = target;
    if !expr.type_args.is_empty() || expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if dependent && (arg_types.len() < 2 || !registry.has_dependent_key_methods(method)) {
        return None;
    }
    let record = |operation| {
        if dependent {
            crate::terlan_typeck::checked_receiver_calls::record(expr, operation);
        }
    };
    if matches!(
        apply_subst(receiver_type, subst),
        Type::Dynamic | Type::Var(_)
    ) {
        record(None);
        return None;
    }
    let Some((key, operations)) =
        projected_key_candidates(expr, method, arg_types, ctx, subst, dependent)
    else {
        record(None);
        return None;
    };
    let mut selected: Option<(&FixedKeyOperation, Type, HashMap<TypeVarId, Type>)> = None;
    for operation in operations {
        let tail = &arg_types[operation.consumed()..];
        let mut trial = subst.clone();
        let Some(ty) = infer_fixed_key_operation(
            &operation.module,
            &operation.name,
            receiver_type,
            tail,
            ctx,
            &mut trial,
        ) else {
            continue;
        };
        if let Some((previous, prev_ty, _)) = &selected {
            if *prev_ty != ty || !registry.equivalent_fixed_key_adapters(previous, operation) {
                record(None);
                errors.push(format!(
                    "ambiguous receiver method `{method}` for key {key} on {}",
                    pretty_type(receiver_type)
                ));
                return Some(Type::Dynamic);
            }
        } else {
            selected = Some((operation, ty, trial));
        }
    }
    let Some((operation, ty, trial)) = selected else {
        record(None);
        return None;
    };
    let arguments =
        checked_key_callback_arguments(expr, arg_types, operation.consumed(), ctx, &trial);
    crate::terlan_typeck::checked_receiver_calls::record(
        expr,
        Some(
            crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                &operation.module,
                &operation.name,
                Some(operation),
                Vec::new(),
                arguments,
            ),
        ),
    );
    *subst = trial;
    Some(ty)
}

fn checked_key_callback_arguments<'a>(
    expr: &'a SyntaxExprOutput,
    arg_types: &'a [Type],
    consumed: usize,
    ctx: &'a ExprInferContext,
    subst: &'a HashMap<TypeVarId, Type>,
) -> impl Iterator<Item = (usize, Type)> + 'a {
    arg_types[consumed..]
        .iter()
        .enumerate()
        .filter_map(move |(index, ty)| {
            let expression = expr.children.get(index + consumed + 1)?;
            super::callback_arguments::needs_context(expression).then(|| {
                (
                    index,
                    qualify_imported_named_heads(&apply_subst(ty, subst), ctx),
                )
            })
        })
}

pub(super) fn projected_key_candidates<'a>(
    expr: &'a SyntaxExprOutput,
    method: &str,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    dependent: bool,
) -> Option<(std::borrow::Cow<'a, str>, Vec<&'static FixedKeyOperation>)> {
    if !expr.type_args.is_empty() || expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if dependent && (arg_types.len() < 2 || !registry.has_dependent_key_methods(method)) {
        return None;
    }
    let argument_key = |index| {
        if let Some(literal) = receiver_argument_literal(expr, index) {
            return Some(std::borrow::Cow::Borrowed(literal));
        }
        if dependent {
            if let RecordKeys::Finite(keys) = type_string_keys(arg_types.get(index)?, ctx, subst)? {
                if keys.len() == 1 {
                    return serde_json::to_string(keys.first()?)
                        .ok()
                        .map(std::borrow::Cow::Owned);
                }
            }
        }
        None
    };
    let key = argument_key(0)?;
    let operations = if dependent {
        registry.dependent_key_methods(method, &key, arg_types.len())
    } else {
        registry.projected_key_methods(method, &key, arg_types.len())
    };
    let matching = operations
        .iter()
        .filter(|operation| {
            let keys: Vec<_> = (0..operation.consumed()).map(argument_key).collect();
            operation.matches_literals(keys.iter().map(Option::as_deref))
        })
        .collect();
    Some((key, matching))
}

fn infer_fixed_key_operation(
    module: &str,
    operation: &str,
    receiver_type: &Type,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    // The base and the projection can have different generic variable IDs.
    // Check the projected signature against the actual receiver independently.
    for candidate in ctx
        .receiver_methods
        .get(&(operation.to_owned(), arg_types.len()))?
    {
        if candidate.imported_from.as_deref() == Some(module) {
            let mut trial = subst.clone();
            if let Ok(ty) = infer_receiver_method_candidate(
                candidate,
                Some(operation),
                receiver_type,
                arg_types,
                &[],
                ctx,
                &mut trial,
            ) {
                *subst = trial;
                return Some(ty);
            }
        }
    }
    None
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
///   by prepending the receiver as the trait method's first argument.
/// - `None` when no visible trait method matches the receiver call.
///
/// Transformation:
/// - Reuses ordinary trait-method dispatch candidates, preserving the standard
///   `Trait.method(receiver, args...)` semantics while allowing collection
///   traits such as `Enumerable` to expose receiver-style calls.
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

    infer_trait_receiver_method_call(method, receiver_type, arg_types, ctx, subst, errors)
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
/// - Builds the equivalent `Trait.method(receiver, args...)` argument list and
///   asks the existing trait dispatch matcher/inferencer to select an impl.
fn infer_trait_receiver_method_call(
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

    let mut success = None::<(Type, HashMap<TypeVarId, Type>)>;
    let mut matches = 0usize;
    let mut visible_trait_names = Vec::new();

    for ((trait_name, method_name), impls) in ctx.trait_method_calls {
        if method_name != method {
            continue;
        }
        visible_trait_names.push(trait_name.as_str());
        for impl_candidate in impls {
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
                    success = Some((ty, trial_subst));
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
        if let Some((ty, inferred_subst)) = success {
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

    for trait_name in visible_trait_names {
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

    None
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
        .map(Some)
        .unwrap_or_else(|message| {
            errors.push(message);
            Some(Type::Dynamic)
        })
}
