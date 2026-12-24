use super::*;

mod constrained;
pub(crate) use constrained::qualified_constrained_methods;
pub(super) use constrained::{
    checked_key_callback_arguments, infer_projected_key_method, ProjectedKeyTarget,
};
use constrained::{
    indexed_receiver_shape, indexed_record_shape, infer_constrained_lookup,
    infer_fixed_key_operation, literal_receiver_key, receiver_argument_literal, type_string_keys,
    ConstrainedLookupTarget,
};
pub(in crate::compiler::typeck::expression::calls) use constrained::{
    infer_direct_constrained_call, projected_key_candidates,
};

pub(in crate::compiler::typeck::expression::calls) struct DependentKeyCall<'a> {
    pub(in crate::compiler::typeck::expression::calls) projected: ReceiverMethodDispatchSignature,
    pub(super) runtime: &'a ReceiverMethodDispatchSignature,
    pub(super) runtime_name: &'static str,
    pub(super) type_arguments: Vec<CoreType>,
    pub(super) argument_casts: Vec<(usize, Type, CoreType)>,
    pub(in crate::compiler::typeck::expression::calls) key_arity: usize,
}

pub(in crate::compiler::typeck::expression::calls) fn dependent_key_call<'a>(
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

pub(in crate::compiler::typeck::expression::calls) fn option_value(ty: &Type) -> Option<&Type> {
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

pub(super) struct StringLiteralTarget<'a> {
    pub(super) parameter_names: &'a [&'a str],
    pub(super) candidate: &'a ReceiverMethodDispatchSignature,
    pub(super) receiver_type: &'a Type,
}

pub(super) fn contextualize_string_literals(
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
                            Type::Placeholder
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

pub(super) fn infer_fixed_key_method(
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

pub(super) fn infer_receiver_key_result(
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

pub(in crate::compiler::typeck::expression::calls) fn infer_direct_indexed_call(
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
    call_observations::accepted(call_observations::interface_target(interface, signature));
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

pub(super) fn infer_constrained_receiver_field(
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
