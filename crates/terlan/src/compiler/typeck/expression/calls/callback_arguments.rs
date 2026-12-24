//! Context for anonymous functions and overloaded module members passed to a declared callable.

use super::super::function_inference::{contextual_argument_types, contextual_parameters};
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

/// Defer only values that depend on a parameter contract. Nested calls
/// supply their own context and must keep contributing sibling evidence.
pub(in super::super) fn defer_argument(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
) -> bool {
    match expr.kind {
        SyntaxExprKind::If | SyntaxExprKind::Case | SyntaxExprKind::Try | SyntaxExprKind::Let => {
            let result = match expr.kind {
                SyntaxExprKind::Let => expr.children.get(expr.arity),
                SyntaxExprKind::Try if expr.clauses.is_empty() => expr.children.first(),
                _ => None,
            };
            result.is_some_and(|body| defer_argument(body, locals, ctx))
                || expr
                    .clauses
                    .iter()
                    .chain(&expr.catch_clauses)
                    .any(|clause| defer_argument(&clause.body, locals, ctx))
        }
        SyntaxExprKind::Sequence => expr
            .children
            .last()
            .is_some_and(|value| defer_argument(value, locals, ctx)),
        SyntaxExprKind::Tuple
        | SyntaxExprKind::List
        | SyntaxExprKind::ListCons
        | SyntaxExprKind::Array => expr
            .children
            .iter()
            .any(|child| defer_argument(child, locals, ctx)),
        SyntaxExprKind::Map => expr
            .fields
            .iter()
            .any(|field| defer_argument(&field.value, locals, ctx)),
        _ => {
            needs_context(expr)
                || super::super::construction::contextual_module_member(expr, locals, ctx)
                || (expr.kind == SyntaxExprKind::Var
                    && expr.text.as_deref().is_some_and(|name| {
                        !locals.contains_key(name) && ctx.function_imports.overlaps_local(name)
                    }))
                || values::contextual_reference(expr, locals, ctx, None).is_some()
        }
    }
}

/// Order checks, never operands. A result-position variable shared with
/// another input makes the first callback a producer for the second.
/// Unrelated or cyclic contracts retain source order. The ordinary call
/// check still validates the entire argument vector.
pub(super) fn dependency_order(deferred: &[bool], parameters: Option<&[Type]>) -> Vec<usize> {
    let mut pending = deferred
        .iter()
        .enumerate()
        .filter_map(|(i, &defer)| defer.then_some(i))
        .collect::<Vec<_>>();
    let Some(parameters) = parameters.filter(|_| pending.len() > 1) else {
        return pending;
    };
    let mut producers = HashMap::new();
    let mut contracts = pending
        .iter()
        .map(|&i| {
            let mut inputs = Vec::new();
            let mut outputs = Vec::new();
            if let Some(Type::Function { params, ret } | Type::Callable { params, ret, .. }) =
                parameters.get(i)
            {
                for input in params {
                    collect_type_vars_in_order(input, &mut inputs);
                }
                collect_type_vars_in_order(ret, &mut outputs);
                // Returning an input unchanged is not independent evidence for
                // that input. Wait for a sibling which can actually bind it.
                outputs.retain(|id| !inputs.contains(id));
                for id in &outputs {
                    *producers.entry(*id).or_insert(0usize) += 1;
                }
            }
            (inputs, outputs)
        })
        .collect::<Vec<_>>();
    for start in 0..pending.len() - 1 {
        let offset = contracts[start..]
            .iter()
            .position(|(inputs, _)| inputs.iter().all(|id| !producers.contains_key(id)))
            .unwrap_or(0);
        pending[start..=start + offset].rotate_right(1);
        contracts[start..=start + offset].rotate_right(1);
        for id in &contracts[start].1 {
            if let std::collections::hash_map::Entry::Occupied(mut count) = producers.entry(*id) {
                *count.get_mut() -= 1;
                if *count.get() == 0 {
                    count.remove();
                }
            }
        }
    }
    pending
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
        let actual = || {
            std::iter::once(receiver)
                .chain(arguments)
                .map(|ty| apply_subst(ty, subst))
                .collect::<Vec<_>>()
        };
        if !ctx.current_bounds.is_empty() {
            let inputs = actual();
            let visible = visible_receiver_trait_names(method, ctx);
            let matched = function_inference::unique_bound_method(
                method,
                ctx.current_bounds,
                ctx,
                subst,
                |bound| {
                    if !visible.contains(&bound.trait_name.as_str()) {
                        return None;
                    }
                    function_inference::bound_method_parameters(
                        bound,
                        method,
                        &inputs,
                        &expr.type_args,
                        ctx,
                        subst,
                    )
                },
            )
            .ok()?;
            if let Some((_, parameters)) = matched {
                return Some(parameters.into_iter().skip(1).collect());
            }
        }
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
            receiver_method_candidates_accepting_call(ctx, method, arguments.len(), receiver)
                .unwrap_or_default();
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
        if let Some(parameters) = matching.next() {
            return matching.next().is_none().then_some(parameters);
        }

        // A trait-backed receiver may have no ordinary method declaration.
        // Only a unique applicable contract can supply a lambda's domain.
        let inputs = actual()
            .iter()
            .map(|ty| qualify_imported_named_heads(ty, ctx))
            .collect::<Vec<_>>();
        let mut matching =
            trait_receiver_candidates(method, &inputs, ctx, subst).filter_map(|(_, candidate)| {
                let mut scheme = candidate.scheme.clone();
                scheme.qualify_method_types(ctx);
                contextual_argument_types(&scheme, &inputs, &expr.type_args, ctx, subst)
            });
        let parameters = matching.next()?;
        return matching
            .next()
            .is_none()
            .then(|| parameters.into_iter().skip(1).collect());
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
    if expr.remote.is_none() && syntax_callee_is_var(expr) && is_constructor_name(name) {
        // Selected imports can expose both the type's fields and a public
        // constructor. The declared signature owns the positional arguments.
        if !ctx.constructors.contains_key(name) {
            if let Some((_, schemes)) = imported_constructor_schemes(name, ctx) {
                return constructor_parameters(expr, arguments, &schemes, ctx, subst);
            }
        }
        if uses_struct_fields(name, arity, &expr.arg_names, ctx) {
            return construction::contextual_field_types(
                name,
                expr.arg_names.iter().map(Option::as_deref),
                arguments.iter().map(Some),
                &expr.type_args,
                ctx,
                subst,
            );
        }
        if let Some(schemes) = ctx.constructors.get(name) {
            return constructor_parameters(expr, arguments, schemes, ctx, subst);
        }
    }
    let remote = match expr.remote.as_deref() {
        Some(module) => Some((module, name)),
        None => match ctx.function_imports.for_call(name, arity) {
            Some(targets) => {
                let [target] = targets else {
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
        if candidates.is_empty() {
            let (_, schemes) = remote_constructor_schemes(interface, function, ctx)?;
            return constructor_parameters(expr, arguments, &schemes, ctx, subst);
        }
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
        None => local_symbol_scheme(symbol, ctx)?,
    };
    let names = symbol
        .params
        .iter()
        .map(|param| param.name.as_str())
        .collect::<Vec<_>>();
    for_signature(expr, arguments, &scheme, &names, None, ctx, subst)
}

/// A callback may use a constructor parameter only after the supplied
/// arity, labels and already checked arguments identify one contract.
fn constructor_parameters(
    expr: &SyntaxExprOutput,
    arguments: &[Type],
    schemes: &[ConstructorScheme],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    let mut matching = schemes
        .iter()
        .filter(|scheme| scheme.accepts_arity(arguments.len()))
        .filter_map(|scheme| {
            let names = scheme
                .param_names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            let callable = scheme.callable(arguments.len());
            for_signature(expr, arguments, &callable, &names, None, ctx, subst)
        });
    let selected = matching.next()?;
    matching.next().is_none().then_some(selected)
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
    let mut known = vec![None; scheme.params.len()];
    if let Some(receiver) = receiver {
        *known.first_mut()? = Some(receiver);
    }
    let mut slots = Vec::with_capacity(arguments.len());
    for (index, argument) in arguments.iter().enumerate() {
        let parameter = match expr.arg_names.get(index).and_then(Option::as_deref) {
            Some(name) => parameter_names.iter().position(|param| *param == name)?,
            None => index,
        };
        let slot = parameter + receiver_count;
        *known.get_mut(slot)? = Some(qualify_imported_named_heads(argument, ctx));
        slots.push(slot);
    }
    let parameters = contextual_parameters(
        scheme,
        known.iter().map(Option::as_ref),
        &expr.type_args,
        receiver_count != 0,
        ctx,
        subst,
    )?;
    Some(
        slots
            .into_iter()
            .map(|slot| parameters[slot].clone())
            .collect(),
    )
}
