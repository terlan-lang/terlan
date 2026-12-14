//! Contextual JavaScript arrays at generated binding call sites.

use super::*;
use crate::terlan_typeck::checked_receiver_calls::{
    checked_type, HostArrayArgument, HostArrayArguments, HostArrayConversion,
};

pub(super) struct AdaptedCall {
    pub(super) types: Vec<Type>,
    pub(super) adapters: HostArrayArguments,
}

pub(super) struct CallTarget<'a> {
    pub(super) module: &'a str,
    pub(super) operation: &'a str,
    pub(super) receiver_count: usize,
    pub(super) parameters: &'a [Type],
    pub(super) parameter_names: &'a [&'a str],
}

pub(super) fn has_array_source(
    call: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    call.expressions
        .iter()
        .zip(call.types)
        .any(|(expression, ty)| {
            expression.kind == SyntaxExprKind::List
                || (matches!(ty, Type::Named { .. } | Type::Var(_))
                    && js_array(&canonical_argument_type(ty, ctx, subst)).is_some())
        })
}

pub(super) fn adapt(
    target: CallTarget<'_>,
    call: SyntaxCallArguments<'_>,
    types_in_parameter_order: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<AdaptedCall> {
    let CallTarget {
        module,
        operation,
        receiver_count,
        parameters,
        parameter_names,
    } = target;
    if types_in_parameter_order.len() != parameters.len() {
        return None;
    }
    let binding = crate::support::js_binding_registry::registry()
        .ok()?
        .call_binding(module, operation, parameters.len() + receiver_count)?;
    let implicit_parameters = parameters.len().checked_sub(binding.parameters.len())?;
    let mut adapters = HostArrayArguments::default();
    let mut types = types_in_parameter_order.to_vec();
    let offset = call
        .call
        .children
        .len()
        .checked_sub(1 + call.expressions.len())?;
    for (index, expr) in call.expressions.iter().enumerate() {
        let slot = match call.names.get(index).and_then(Option::as_deref) {
            Some(name) => parameter_names
                .iter()
                .position(|parameter| *parameter == name)?,
            None => index,
        };
        let host_type = slot
            .checked_sub(implicit_parameters)
            .and_then(|index| binding.parameters.get(index))
            .map(|parameter| parameter.ty.as_str());
        let Some((argument, adapter)) = argument(
            expr,
            parameters.get(slot)?,
            types.get(slot)?,
            host_type,
            call.locals,
            ctx,
            subst,
        ) else {
            continue;
        };
        types[slot] = argument;
        adapters.push((index + offset, adapter));
    }
    (!adapters.is_empty()).then_some(AdaptedCall { types, adapters })
}

pub(super) fn infer_interface_call<'interface>(
    interface: &'interface ModuleInterface,
    function: &str,
    display_name: &str,
    call: SyntaxCallArguments<'_>,
    types_in_parameter_order: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<
    Option<(
        Type,
        &'interface crate::terlan_hir::FunctionSignature,
        HostArrayArguments,
    )>,
    String,
> {
    let ordinary = |subst: &mut _| {
        infer_interface_function_overload_with_selection(
            interface,
            function,
            display_name,
            types_in_parameter_order,
            call.type_args,
            ctx,
            subst,
        )
        .map_err(|failure| match failure {
            CallFailure::Call(message) => message,
            CallFailure::Argument((slot, name), message) => {
                // Defaulted and named arguments have already been put into
                // parameter order. The syntax stays in source order.
                let span = call
                    .expressions
                    .iter()
                    .enumerate()
                    .find_map(|(i, expr)| {
                        let matches = call
                            .names
                            .get(i)
                            .and_then(Option::as_deref)
                            .map_or(i == slot, |supplied| supplied == name);
                        matches.then_some(expr.span)
                    })
                    .unwrap_or(call.call.span);
                spanned_expression_error(span.into(), message)
            }
        })
        .map(|selected| {
            selected.map(|(ty, signature)| (ty, signature, HostArrayArguments::default()))
        })
    };
    let can_adapt = crate::support::js_binding_registry::registry().is_ok_and(|registry| {
        registry
            .call_binding(&interface.module, function, types_in_parameter_order.len())
            .is_some()
    }) && has_array_source(call, ctx, subst);
    if !can_adapt {
        return ordinary(subst);
    }
    let mut trial = subst.clone();
    let original_error = match ordinary(&mut trial) {
        Ok(result) => {
            *subst = trial;
            return Ok(result);
        }
        Err(error) => error,
    };

    let mut selected = None;
    for signature in
        interface_function_signatures(interface, function, types_in_parameter_order.len())
    {
        let Some(scheme) = parse_interface_signature(signature, interface, ctx.aliases) else {
            continue;
        };
        let names = signature
            .params
            .iter()
            .map(|parameter| parameter.name.as_str())
            .collect::<Vec<_>>();
        let Some(adapted) = adapt(
            CallTarget {
                module: &interface.module,
                operation: function,
                receiver_count: 0,
                parameters: &scheme.params,
                parameter_names: &names,
            },
            call,
            types_in_parameter_order,
            ctx,
            subst,
        ) else {
            continue;
        };
        let mut trial = subst.clone();
        let Ok(ty) = infer_function_with_explicit_type_args(
            &scheme,
            Some(display_name),
            &adapted.types,
            call.type_args,
            ctx,
            &mut trial,
        ) else {
            continue;
        };
        if selected.is_some() {
            return Err(format!(
                "ambiguous overload of {display_name} / {} for JavaScript array arguments",
                call.types.len()
            ));
        }
        selected = Some((ty, signature, adapted.adapters, trial));
    }
    let Some((ty, signature, adapters, trial)) = selected else {
        return Err(original_error);
    };
    *subst = trial;
    Ok(Some((ty, signature, adapters)))
}

fn argument(
    expr: &SyntaxExprOutput,
    parameter: &Type,
    actual: &Type,
    host_type: Option<&str>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<(Type, HostArrayArgument)> {
    // Parameters in the declaration scheme are freshened later. Only apply
    // the caller's substitution to the actual argument.
    let parameter = expand_type_aliases(&qualify_imported_named_heads(parameter, ctx), ctx.aliases);
    let actual = canonical_argument_type(actual, ctx, subst);
    let mut array = &parameter;
    let mut option_layers = 0;
    while let Some(payload) = receiver::option_value(array) {
        array = payload;
        option_layers += 1;
    }
    let (mut adapted, conversion) = if let Some((module, name, expected_element)) = js_array(array)
    {
        match actual {
            Type::List(element) if expr.kind == SyntaxExprKind::List => {
                let element = *element;
                let element =
                    if expr.children.is_empty() && max_type_var(expected_element).is_none() {
                        expected_element.clone()
                    } else {
                        contextual_string_elements(expr, expected_element, ctx).unwrap_or(element)
                    };
                let array = Type::Named {
                    module: Some(module.into()),
                    name: name.into(),
                    args: vec![element.clone()],
                };
                let core_element = if element == Type::Binary {
                    CoreType::String
                } else {
                    checked_type(&element, ctx.current_type_parameters)?
                };
                // The TypeScript signature retains the JS spelling of aliases such
                // as JsString and module-name unions that Typeck already expanded.
                let host_element = host_type
                    .filter(|_| max_type_var(expected_element).is_none())
                    .and_then(binding_array_element)
                    .unwrap_or_else(|| core_element.clone());
                let array_type = CoreType::Apply {
                    constructor: crate::terlan_hir::public_type_path(module, name),
                    args: vec![host_element],
                };
                (
                    array,
                    Some(HostArrayConversion::FromList {
                        input: CoreType::List(Box::new(core_element)),
                        output: array_type,
                    }),
                )
            }
            actual if option_layers > 0 && js_array(&actual).is_some() => (actual, None),
            _ => return None,
        }
    } else {
        let (packed, conversion) = tuple_pack_argument(expr, array, locals, ctx, subst)?;
        (packed, Some(conversion))
    };
    for _ in 0..option_layers {
        adapted = Type::Tuple(vec![Type::LiteralAtom("some".into()), adapted]);
    }
    Some((
        adapted,
        HostArrayArgument {
            conversion,
            option_layers,
        },
    ))
}

fn tuple_pack_argument(
    expr: &SyntaxExprOutput,
    expected: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<(Type, HostArrayConversion)> {
    if expr.kind != SyntaxExprKind::List {
        return None;
    }
    let (tail, prefix) = expr.children.split_last()?;
    let (module, binding) = tuple_pack_binding(expected)?;
    let interface = ctx.interface_map.get(module)?;
    let signature = interface
        .functions
        .get(&(binding.name.clone(), binding.arity))?;
    let scheme = parse_interface_signature(signature, interface, ctx.aliases)?;
    let [prefix_parameter, _] = scheme.params.as_slice() else {
        return None;
    };
    let (prefix_module, prefix_name, _) = js_array(prefix_parameter)?;

    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let (element, callback) = call_observations::capture(|| {
        let items = prefix
            .iter()
            .map(|item| infer_syntax_expr(item, locals, ctx, &mut trial, &mut errors))
            .collect();
        let callback = infer_syntax_expr(tail, locals, ctx, &mut trial, &mut errors);
        (normalize_union(items), callback)
    })
    .0;
    if !errors.is_empty() {
        return None;
    }
    let arguments = [
        Type::Named {
            module: Some(prefix_module.into()),
            name: prefix_name.into(),
            args: vec![element],
        },
        callback,
    ];
    let result =
        infer_function_with_bounds(&scheme, Some(&binding.name), &arguments, ctx, &mut trial)
            .ok()?;
    let output = checked_type(&result, ctx.current_type_parameters)?;
    let parameters = vec![
        core_type_from_text(&binding.parameters.first()?.ty)?,
        checked_type(
            &apply_subst(&arguments[1], &trial),
            ctx.current_type_parameters,
        )?,
    ];
    let operation = format!("{module}.{}", binding.name);
    Some((
        result,
        HostArrayConversion::TuplePack {
            operation,
            parameters,
            output,
        },
    ))
}

fn tuple_pack_binding(
    expected: &Type,
) -> Option<(&str, &'static crate::support::js_binding_registry::Member)> {
    match expected {
        Type::Union(arms) => arms.iter().find_map(tuple_pack_binding),
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.len() == 1 => {
            let result = crate::terlan_hir::public_type_path(module, name);
            let registry = crate::support::js_binding_registry::registry().ok()?;
            registry
                .rest_tuple_pack(module, &result)
                .map(|binding| (module.as_str(), binding))
        }
        _ => None,
    }
}

fn binding_array_element(mut ty: &str) -> Option<CoreType> {
    while let Some(inner) = crate::support::js_binding_registry::option_payload(ty) {
        ty = inner;
    }
    let CoreType::Apply {
        constructor,
        mut args,
    } = core_type_from_text(ty)?
    else {
        return None;
    };
    (matches!(
        constructor.as_str(),
        "std.js.Array" | "std.js.ReadonlyArray"
    ) && args.len() == 1)
        .then(|| args.remove(0))
}

fn canonical_argument_type(
    ty: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Type {
    expand_type_aliases(
        &qualify_imported_named_heads(&apply_subst(ty, subst), ctx),
        ctx.aliases,
    )
}

fn js_array(ty: &Type) -> Option<(&str, &str, &Type)> {
    let Type::Named {
        module: Some(module),
        name,
        args,
    } = ty
    else {
        return None;
    };
    let [element] = args.as_slice() else {
        return None;
    };
    matches!(
        (module.as_str(), name.as_str()),
        ("std.js.Array", "Array") | ("std.js.ReadonlyArray", "ReadonlyArray")
    )
    .then_some((module, name, element))
}

fn contextual_string_elements(
    expr: &SyntaxExprOutput,
    element: &Type,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    let items = expr
        .children
        .iter()
        .map(|item| {
            if item.kind != SyntaxExprKind::Binary {
                return None;
            }
            let literal = serde_json::from_str::<String>(item.text.as_deref()?).ok()?;
            string_literal_type(element, &literal, ctx)
        })
        .collect::<Option<Vec<_>>>()?;
    (!items.is_empty()).then(|| normalize_union(items))
}
