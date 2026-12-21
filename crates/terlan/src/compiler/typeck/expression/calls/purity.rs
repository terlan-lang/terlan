//! Trial dispatch for guard and pure-body checks. Argument labels must be
//! interpreted against the same declaration as the ordinary call.
use super::super::guard_purity::callback_is_proven_pure;
use super::*;

/// A mixed overload set needs the same selection as ordinary dispatch. A
/// speculative match must never bind the caller's variables or prove purity
/// from an unknown argument.
pub(in super::super) fn imported_call_is_pure(
    module: &str,
    function: &str,
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let Some(interface) = ctx.interface_map.get(module) else {
        return false;
    };
    let signatures = interface_function_signatures(interface, function, expr.arity);
    let mut public = signatures
        .iter()
        .copied()
        .filter(|signature| signature.public);
    if !public.clone().any(|signature| signature.pure) {
        return false;
    }
    if public.clone().all(|signature| signature.pure) && !call_has_named_args(&expr.arg_names) {
        return public.all(|signature| {
            signature_callbacks_are_pure(interface, signature, expr, locals, ctx, subst)
        });
    }
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let qualified = qualified_field_call(expr, locals, ctx);
    let call = qualified.as_ref().unwrap_or(expr);
    let Some((mut args, _)) = infer_call_inputs(call, None, locals, ctx, &mut trial, &mut errors)
    else {
        return false;
    };
    for arg in &mut args {
        *arg = apply_subst(arg, &trial);
    }
    if !errors.is_empty()
        || args.len() != expr.arity
        || args
            .iter()
            .any(|ty| matches!(ty, Type::Dynamic | Type::Placeholder))
    {
        return false;
    }
    let arguments = SyntaxCallArguments::new(expr, &args, locals);
    if let Some(selected) =
        direct::resolve(Some(module), function, arguments, ctx, &mut trial, false)
    {
        return selected.is_ok_and(|(_, candidate)| {
            receiver_contract_is_pure(candidate, expr, true, locals, ctx, &trial)
        });
    }
    let Some(ordered) = complete_defaulted_imported_call_args_for_any_signature(
        function,
        arguments,
        &signatures,
        interface,
        ctx,
        &trial,
        &mut errors,
    ) else {
        return false;
    };
    let Ok(Some((_, signature))) = infer_interface_function_overload_with_selection(
        interface,
        function,
        function,
        &ordered,
        &expr.type_args,
        ctx,
        &mut trial,
    ) else {
        return false;
    };
    signature.pure && signature_callbacks_are_pure(interface, signature, expr, locals, ctx, &trial)
}

fn signature_callbacks_are_pure(
    interface: &crate::terlan_hir::ModuleInterface,
    signature: &crate::terlan_hir::FunctionSignature,
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let names = signature
        .params
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>();
    let Some(slots) = argument_slots(expr.arity, &expr.arg_names, &names) else {
        return false;
    };
    let Some(scheme) = parse_interface_signature(signature, interface, ctx.aliases) else {
        return false;
    };
    scheme.params.iter().zip(slots).all(|(parameter, source)| {
        callback_is_proven_pure(
            source.and_then(|index| expr.children.get(index + 1)),
            parameter,
            locals,
            ctx,
            subst,
        )
    })
}

/// A positional call with a single receiver declaration normally uses
/// the local symbol fast path. Effects still need the selected method.
pub(in super::super) fn local_direct_receiver_is_pure(
    method: &str,
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let Some((types, _)) = infer_call_inputs(expr, None, locals, ctx, &mut trial, &mut errors)
    else {
        return false;
    };
    if !errors.is_empty() {
        return false;
    }
    let arguments = SyntaxCallArguments::new(expr, &types, locals);
    matches!(direct::resolve(None, method, arguments, ctx, &mut trial, true),
        Some(Ok((_, candidate))) if receiver_contract_is_pure(candidate, expr, true, locals, ctx, &trial))
}

/// Only matching declarations can supply a purity contract. Infer arguments
/// once, then trial each candidate with its own parameter order and defaults.
pub(in super::super) fn receiver_call_is_pure(
    method: &str,
    expr: &SyntaxExprOutput,
    receiver: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    if matches!(receiver, Type::Dynamic | Type::Placeholder) {
        return false;
    }
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let Some((types, _)) =
        infer_call_inputs(expr, Some(receiver), locals, ctx, &mut trial, &mut errors)
    else {
        return false;
    };
    if !errors.is_empty()
        || types
            .iter()
            .any(|ty| matches!(ty, Type::Dynamic | Type::Placeholder))
    {
        return false;
    }
    let mut matched = false;
    for candidate in receiver_candidates_for_arity(ctx, method, expr.arity) {
        let names = candidate
            .param_names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let mut errors = Vec::new();
        if !validate_named_call_args(method, &expr.arg_names, &names, &mut errors)
            || !validate_required_defaulted_receiver_call_args(
                method,
                &expr.arg_names,
                candidate,
                &mut errors,
            )
        {
            continue;
        }
        let ordered = complete_function_arguments(
            &types,
            &expr.arg_names,
            &names,
            &candidate.scheme,
            ctx,
            &trial,
        );
        if infer_receiver_method_candidate(
            candidate,
            Some(method),
            receiver,
            &ordered,
            &expr.type_args,
            ctx,
            &mut trial.clone(),
        )
        .is_err()
        {
            continue;
        }
        if !receiver_contract_is_pure(candidate, expr, false, locals, ctx, &trial) {
            return false;
        }
        matched = true;
    }
    matched
}

fn receiver_contract_is_pure(
    candidate: &ReceiverMethodDispatchSignature,
    expr: &SyntaxExprOutput,
    direct: bool,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    if !candidate.pure {
        return false;
    }
    let names = direct
        .then_some(candidate.receiver_name.as_str())
        .into_iter()
        .chain(candidate.param_names.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let Some(slots) = argument_slots(expr.arity, &expr.arg_names, &names) else {
        return false;
    };
    candidate
        .scheme
        .params
        .iter()
        .zip(slots.into_iter().skip(usize::from(direct)))
        .all(|(parameter, source)| {
            callback_is_proven_pure(
                source.and_then(|index| expr.children.get(index + 1)),
                parameter,
                locals,
                ctx,
                subst,
            )
        })
}
