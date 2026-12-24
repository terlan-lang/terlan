//! Trial dispatch for guard and pure-body checks. Argument labels must be
//! interpreted against the same declaration as the ordinary call.
use super::super::guard_purity::{callback_is_proven_pure, CallResolution, LocalCall};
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
    let signatures = ctx.contracts.public(interface, function, Some(expr.arity));
    if !signatures.iter().any(|signature| signature.pure) {
        return false;
    }
    // A single declaration fixes the meaning of every label. Check its
    // callbacks in source order without instantiating the whole call again.
    // Named overloads may assign the same label to different slots.
    if signatures.len() == 1
        || (!call_has_named_args(&expr.arg_names) && signatures.iter().all(|s| s.pure))
    {
        return signatures.iter().all(|signature| {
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
    let Some(scheme) = ctx.contracts.scheme(interface, signature) else {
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
pub(in super::super) fn local_direct_receiver_resolution(
    method: &str,
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<CallResolution> {
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let (types, _) = infer_call_inputs(expr, None, locals, ctx, &mut trial, &mut errors)?;
    if !errors.is_empty() {
        return None;
    }
    let arguments = SyntaxCallArguments::new(expr, &types, locals);
    let (_, candidate) = direct::resolve(None, method, arguments, ctx, &mut trial, true)?.ok()?;
    if method_has_effects(candidate, ctx) {
        return Some(CallResolution::EffectfulLocal);
    }
    receiver_contract_is_pure(candidate, expr, true, locals, ctx, &trial)
        .then_some(CallResolution::Pure)
}

fn method_has_effects(
    candidate: &ReceiverMethodDispatchSignature,
    ctx: &ExprInferContext<'_>,
) -> bool {
    candidate.local_declaration.is_some_and(|index| {
        ctx.effectful_calls
            .local_has_effects(LocalCall::Method(index))
    })
}

/// Only matching declarations can supply a purity contract. Infer arguments
/// once, then trial each candidate with its own parameter order and defaults.
pub(in super::super) fn receiver_resolution(
    method: &str,
    expr: &SyntaxExprOutput,
    receiver: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<CallResolution> {
    if matches!(receiver, Type::Dynamic | Type::Placeholder) {
        return None;
    }
    let mut trial = subst.clone();
    let mut errors = Vec::new();
    let (types, _) = infer_call_inputs(expr, Some(receiver), locals, ctx, &mut trial, &mut errors)?;
    if !errors.is_empty() || types.contains(&Type::Placeholder) {
        return None;
    }
    let mut matched = false;
    // A real Dynamic argument cannot prove an overload pure. It can still
    // be passed to a method whose checked owner performs an effect.
    let mut pure = !types.contains(&Type::Dynamic);
    for candidate in receiver_candidates_for_arity(ctx, method, expr.arity) {
        let names = candidate
            .param_names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let mut errors = Vec::new();
        if !validate_call_arguments(
            method,
            &expr.arg_names,
            &names,
            RequiredArguments::Receiver(candidate),
            &mut errors,
        ) {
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
        if method_has_effects(candidate, ctx) {
            return Some(CallResolution::EffectfulLocal);
        }
        pure &= receiver_contract_is_pure(candidate, expr, false, locals, ctx, &trial);
        matched = true;
    }
    (matched && pure).then_some(CallResolution::Pure)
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
