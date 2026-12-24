//! Arity selection and parameter ordering for defaulted receiver methods.
use super::*;

/// Filter the shared default-aware arity index by receiver type.
pub(in super::super) fn receiver_method_candidates_accepting_call<'a>(
    ctx: &'a ExprInferContext<'_>,
    method: &'a str,
    supplied_arity: usize,
    receiver: &Type,
) -> Option<Vec<&'a ReceiverMethodDispatchSignature>> {
    let candidates = receiver_candidates_for_arity(ctx, method, supplied_arity)
        .filter(|candidate| accepts_dispatch_type(receiver, &candidate.receiver_type))
        .collect::<Vec<_>>();
    (!candidates.is_empty()).then_some(candidates)
}

/// Share the same default-aware candidate set across both receiver call forms.
pub(in super::super) fn receiver_candidates_for_arity<'a>(
    ctx: &'a ExprInferContext<'_>,
    method: &'a str,
    supplied_arity: usize,
) -> impl Iterator<Item = &'a ReceiverMethodDispatchSignature> + 'a {
    ctx.call_arities.methods(method, supplied_arity)
}

/// Record the selected declaration and its source-to-parameter ordering.
pub(super) fn checked_receiver_overload(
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
    let module = candidate
        .imported_from
        .as_deref()
        .unwrap_or(ctx.current_module);
    let type_arguments = expr
        .type_args
        .iter()
        .map(|ty| crate::terlan_typeck::core_type_argument_from_text(&ty.text))
        .collect::<Option<Vec<_>>>()?;
    let arguments = checked_key_callback_arguments(expr, args, 0, ctx, subst);
    let mut call = crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
        module,
        function,
        None,
        type_arguments,
        arguments,
    );
    let mut order = Vec::new();
    if expr.arg_names.iter().any(Option::is_some) {
        // Keep source indices separate from declaration slots. A named
        // argument may target a slot beyond the number of supplied values.
        let names = candidate
            .param_names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let slots = argument_slots(args.len(), &expr.arg_names, &names)?;
        order.push(0);
        let last = slots.iter().rposition(Option::is_some)?;
        for (slot, source) in slots.into_iter().take(last + 1).enumerate() {
            match source {
                Some(index) => order.push(index + 1),
                None => call
                    .defaults
                    .push((slot + 1, candidate.param_defaults.get(slot)?.clone()?)),
            }
        }
    }
    if !candidate.receiver_mutable {
        call.retain_overloaded_receiver(ctx, args.len() + 1, &candidate.receiver_type);
    }
    Some((call, order))
}
