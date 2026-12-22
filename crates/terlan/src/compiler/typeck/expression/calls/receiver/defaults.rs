//! Arity selection and parameter ordering for defaulted receiver methods.
use super::*;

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
    ctx.receiver_methods
        .iter()
        .filter(move |((name, _), _)| name == method)
        .flat_map(|(_, methods)| methods)
        .filter(move |candidate| receiver_method_candidate_accepts_arity(candidate, supplied_arity))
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
pub(in super::super) fn validate_required_defaulted_receiver_call_args(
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
