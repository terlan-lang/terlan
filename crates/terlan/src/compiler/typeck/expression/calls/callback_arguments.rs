//! Context for anonymous functions and overloaded module members passed to a declared callable.

use super::super::function_inference::contextual_argument_types;
use super::*;

pub(super) fn needs_context(expr: &SyntaxExprOutput) -> bool {
    expr.kind == SyntaxExprKind::Fun
        && expr.clauses.iter().any(|clause| {
            (0..clause.patterns.len()).any(|index| {
                clause
                    .parameter_types
                    .get(index)
                    .and_then(Option::as_ref)
                    .is_none()
            })
        })
}

pub(super) fn parameters(
    expr: &SyntaxExprOutput,
    arguments: &[Type],
    receiver: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    if let Some(receiver) = receiver {
        let method = expr.children.first()?.text.as_deref()?;
        if let Some(call) = dependent_key_call(expr, method, receiver, arguments, ctx, subst) {
            let (keys, tail) = arguments.split_at(call.key_arity);
            let arguments = std::iter::once(qualify_imported_named_heads(receiver, ctx))
                .chain(std::iter::repeat_n(Type::Binary, keys.len()))
                .chain(
                    tail.iter()
                        .map(|argument| qualify_imported_named_heads(argument, ctx)),
                )
                .collect::<Vec<_>>();
            let scheme = receiver_call_scheme(&call.projected, ctx);
            return contextual_argument_types(&scheme, &arguments, &[], ctx, subst)
                .map(|parameters| parameters.into_iter().skip(1).collect());
        }
        if let Some(parameters) =
            projected_parameters(expr, method, arguments, receiver, ctx, subst)
        {
            return Some(parameters);
        }
        let candidates =
            receiver_method_candidates_accepting_call(ctx, method, arguments.len(), receiver)?;
        let mut matching = candidates.iter().filter_map(|candidate| {
            let scheme = receiver_call_scheme(candidate, ctx);
            let names = candidate
                .param_names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let receiver = qualify_imported_named_heads(receiver, ctx);
            for_signature(expr, arguments, &scheme, &names, Some(receiver), ctx, subst)
        });
        let parameters = matching.next()?;
        return matching.next().is_none().then_some(parameters);
    }

    let name = syntax_callee_name(expr)?;
    let arity = arguments.len();
    if expr.remote.is_none() {
        if let Some(local) = locals.get(name) {
            return match apply_subst(local, subst) {
                Type::Function { params, .. } | Type::Callable { params, .. } => Some(params),
                _ => None,
            };
        }
        if builtin_call(name, arity).is_some() {
            return None;
        }
    }
    // Named field initializers have no function symbol. Use their declared
    // types before checking lambda bodies, in the caller's argument order.
    if expr.remote.is_none()
        && syntax_callee_is_var(expr)
        && (!ctx.constructors.contains_key(name) || ctx.current_constructor_target == Some(name))
        && ctx.struct_fields.contains_key(name)
    {
        let fields = &ctx.struct_fields[name];
        let generic = ctx.struct_schemes.get(name);
        let params = expr
            .arg_names
            .iter()
            .map(|arg| {
                let (field, _) = split_private_field_spelling(arg.as_deref()?);
                match generic {
                    Some(scheme) => scheme
                        .fields
                        .iter()
                        .find(|(key, _)| key == field)
                        .map(|(_, ty)| ty.clone()),
                    None => fields.get(field).cloned(),
                }
            })
            .collect::<Option<Vec<_>>>()?;
        let scheme = FunctionScheme {
            params,
            ret: Type::Dynamic,
            generic_params: generic
                .map(|s| s.generic_params.clone())
                .unwrap_or_default(),
            bounds: generic.map(|s| s.bounds.clone()).unwrap_or_default(),
            skip_inference: Vec::new(),
        };
        return contextual_argument_types(&scheme, arguments, &expr.type_args, ctx, subst);
    }
    let remote = match expr.remote.as_deref() {
        Some(module) => Some((module, name)),
        None => match ctx.function_imports.get(name) {
            Some(targets) => {
                let [target] = targets.as_slice() else {
                    return None;
                };
                Some((target.module.as_str(), target.function.as_str()))
            }
            None => None,
        },
    };
    if let Some((module, function)) = remote {
        let module = ctx
            .module_aliases
            .get(module)
            .map(String::as_str)
            .unwrap_or(module);
        let interface = ctx.interface_map.get(module)?;
        let candidates = interface_function_signatures(interface, function, arity);
        let [signature] = candidates.as_slice() else {
            return None;
        };
        let scheme = parse_interface_signature(signature, interface, ctx.aliases)?;
        let names = signature
            .params
            .iter()
            .map(|param| param.name.as_str())
            .collect::<Vec<_>>();
        return for_signature(expr, arguments, &scheme, &names, None, ctx, subst);
    }

    let key = (name.to_owned(), arity);
    let symbol = ctx.local_fns.get(&key)?;
    let scheme = match ctx.signatures.get(&key).map(Vec::as_slice) {
        Some([scheme]) => scheme.clone(),
        Some(_) => return None,
        None => parse_symbol_scheme(symbol)?,
    };
    let names = symbol
        .params
        .iter()
        .map(|param| param.name.as_str())
        .collect::<Vec<_>>();
    for_signature(expr, arguments, &scheme, &names, None, ctx, subst)
}

fn projected_parameters(
    expr: &SyntaxExprOutput,
    method: &str,
    arguments: &[Type],
    receiver: &Type,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    let receiver = apply_subst(receiver, subst);
    if matches!(receiver, Type::Dynamic | Type::Var(_)) {
        return None;
    }
    let (_, operations) = projected_key_candidates(expr, method, arguments, ctx, subst, true)?;
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let receiver = qualify_imported_named_heads(&receiver, ctx);
    let mut selected: Option<(
        &crate::support::js_binding_registry::FixedKeyOperation,
        Vec<Type>,
    )> = None;
    for operation in operations {
        let tail = &arguments[operation.consumed()..];
        let key = (operation.name.clone(), tail.len());
        for candidate in ctx.receiver_methods.get(&key).into_iter().flatten() {
            if candidate.imported_from.as_deref() != Some(operation.module.as_str()) {
                continue;
            }
            let scheme = receiver_call_scheme(candidate, ctx);
            let Some(parameters) =
                for_signature(expr, tail, &scheme, &[], Some(receiver.clone()), ctx, subst)
            else {
                continue;
            };
            if let Some((previous, expected)) = &selected {
                if expected != &parameters
                    || !registry.equivalent_fixed_key_adapters(previous, operation)
                {
                    return None;
                }
            } else {
                selected = Some((operation, parameters));
            }
        }
    }
    let (operation, mut parameters) = selected?;
    let mut keys = vec![Type::Dynamic; operation.consumed()];
    keys.append(&mut parameters);
    Some(keys)
}

fn for_signature(
    expr: &SyntaxExprOutput,
    arguments: &[Type],
    scheme: &FunctionScheme,
    parameter_names: &[&str],
    receiver: Option<Type>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    let receiver_count = usize::from(receiver.is_some());
    let mut known = vec![Type::Dynamic; scheme.params.len()];
    if let Some(receiver) = receiver {
        known[0] = receiver;
    }
    let mut slots = Vec::with_capacity(arguments.len());
    for (index, argument) in arguments.iter().enumerate() {
        let parameter = match expr.arg_names.get(index).and_then(Option::as_deref) {
            Some(name) => parameter_names.iter().position(|param| *param == name)?,
            None => index,
        };
        let slot = parameter + receiver_count;
        *known.get_mut(slot)? = qualify_imported_named_heads(argument, ctx);
        slots.push(slot);
    }
    let parameters = contextual_argument_types(scheme, &known, &expr.type_args, ctx, subst)?;
    Some(
        slots
            .into_iter()
            .map(|slot| parameters[slot].clone())
            .collect(),
    )
}
