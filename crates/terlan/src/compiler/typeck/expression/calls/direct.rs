//! Receiver-first calls must select a declaration before discarding argument
//! names. Keep the winning order and defaults through Core lowering.
use super::*;
use crate::terlan_typeck::checked_receiver_calls::{record_resolved, ReceiverCall};

pub(super) struct Selection {
    result: Type,
    call: ReceiverCall,
    order: Vec<usize>,
    origin: Option<std::sync::Arc<call_observations::ReceiverOrigin>>,
    arity: usize,
}

impl Selection {
    pub(super) fn commit(self, expr: &SyntaxExprOutput, ctx: &ExprInferContext<'_>) -> Type {
        if let Some(origin) = self.origin {
            origin.record(ctx, self.arity);
        }
        record_resolved(expr, (self.call, self.order), false);
        self.result
    }
}

pub(super) fn select(
    provider: Option<&str>,
    method: &str,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Result<Selection, String>> {
    resolve(provider, method, arguments, ctx, subst, false)
        .map(|result| result.map(|(selection, _)| selection))
}

/// Purity queries inspect the winner without recording a lowering target.
pub(super) fn resolve<'a>(
    provider: Option<&str>,
    method: &'a str,
    arguments: SyntaxCallArguments<'_>,
    ctx: &'a ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    include_single: bool,
) -> Option<Result<(Selection, &'a ReceiverMethodDispatchSignature), String>> {
    let count = arguments.types.len();
    let arity = count.checked_sub(1)?;
    let named = call_has_named_args(arguments.names);
    if provider.is_some() && !named {
        return None;
    }
    if let Some(module) = provider {
        let interface = ctx.interface_map.get(module)?;
        let signatures = ctx.contracts.public(interface, method, Some(count));
        if signatures.is_empty() || signatures.iter().any(|sig| !sig.receiver_method) {
            return None;
        }
    } else {
        let key = (method.to_owned(), count);
        if ctx.signatures.contains_key(&key)
            || ctx
                .local_fns
                .get(&key)
                .is_some_and(|symbol| !symbol.receiver_method)
        {
            return None;
        }
    }
    let candidates = receiver_candidates_for_arity(ctx, method, arity)
        .filter(|candidate| {
            candidate.imported_from.as_deref() == provider
                && candidate.source_name.is_none()
                && candidate.overload.is_none()
        })
        .collect::<Vec<_>>();
    // Even a single positional candidate needs its checked default slots
    // recorded when the written arity differs from the declaration.
    if !include_single
        && !named
        && matches!(candidates.as_slice(), [only] if only.scheme.params.len() == arity)
    {
        return None;
    }
    if candidates.is_empty() || candidates.iter().any(|method| method.receiver_mutable) {
        return None;
    }
    let mut matched = None;
    let mut failure = None;
    let mut receiver_error = None;
    for candidate in candidates {
        let mut trial = subst.clone();
        let selection = match check(method, candidate, arguments, ctx, &mut trial) {
            Ok(selection) => selection,
            Err(error) => {
                let error = match error {
                    CallFailure::Call(message) => message,
                    CallFailure::Argument(slot, message) => {
                        let name = if slot == 0 {
                            Some(candidate.receiver_name.as_str())
                        } else {
                            candidate.param_names.get(slot - 1).map(String::as_str)
                        };
                        arguments.argument_error(slot, name, message)
                    }
                };
                // Report errors against the matching owner even when a different
                // overload accepted the label and rejected the receiver.
                if receiver_error.is_none()
                    && candidate_matches_receiver(candidate, arguments, ctx, subst)
                {
                    receiver_error = Some(error);
                } else {
                    failure.get_or_insert(error);
                }
                continue;
            }
        };
        if matched.is_some() {
            return Some(Err(format!("ambiguous overload of {method} / {count}")));
        }
        matched = Some(((selection, candidate), trial));
    }
    Some(match matched {
        Some((selection, trial)) => {
            *subst = trial;
            Ok(selection)
        }
        None => Err(receiver_error
            .or(failure)
            .unwrap_or_else(|| format!("no matching overload of {method} / {count}"))),
    })
}

fn candidate_matches_receiver(
    candidate: &ReceiverMethodDispatchSignature,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let source = arguments
        .names
        .iter()
        .position(|name| name.as_deref() == Some(&candidate.receiver_name))
        .unwrap_or(0);
    let actual = qualify_imported_named_heads(&arguments.types[source], ctx);
    let scheme = receiver_call_scheme(candidate, ctx);
    let instance =
        ctx.instantiate_function(&scheme, next_function_type_var(arguments.types, subst));
    function_inference::check_argument(&instance.params[0], &actual, ctx, &mut subst.clone())
        .is_ok()
}

fn check(
    method: &str,
    candidate: &ReceiverMethodDispatchSignature,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Selection, CallFailure<usize>> {
    let names = std::iter::once(candidate.receiver_name.as_str())
        .chain(candidate.param_names.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let mut errors = Vec::new();
    if !validate_named_call_args(method, arguments.names, &names, &mut errors) {
        let error = errors.remove(0);
        let invalid = arguments
            .names
            .iter()
            .position(|name| name.as_deref().is_some_and(|label| !names.contains(&label)))
            .and_then(|index| arguments.expressions.get(index))
            .unwrap_or(arguments.call);
        return Err(CallFailure::Call(spanned_expression_error(
            invalid.span.into(),
            error,
        )));
    }
    let slots = argument_slots(arguments.types.len(), arguments.names, &names)
        .ok_or_else(|| format!("invalid argument order for call to `{method}`"))?;
    let Some(receiver) = slots[0] else {
        return Err(format!(
            "missing required argument `{}` for call to `{method}`",
            names[0]
        )
        .into());
    };
    let actual = apply_subst(&arguments.types[receiver], subst);
    if !accepts_dispatch_type(&actual, &candidate.receiver_type) {
        return Err(CallFailure::Argument(
            0,
            format!("unknown receiver for `{method}`"),
        ));
    }
    let mut defaults = Vec::new();
    for (slot, source) in slots.iter().enumerate().skip(1) {
        if source.is_none() {
            let default = candidate.param_defaults[slot - 1].clone().ok_or_else(|| {
                format!(
                    "missing required argument `{}` for call to `{method}`",
                    names[slot]
                )
            })?;
            defaults.push((slot, default));
        }
    }
    let scheme = receiver_call_scheme(candidate, ctx);
    let qualified = arguments
        .types
        .iter()
        .map(|ty| qualify_imported_named_heads(ty, ctx))
        .collect::<Vec<_>>();
    let ordered =
        complete_function_arguments(&qualified, arguments.names, &names, &scheme, ctx, subst);
    let result = function_inference::infer_function_call(
        &scheme,
        Some(method),
        &ordered,
        arguments.type_args,
        ctx,
        subst,
    )?;
    let type_arguments = arguments
        .type_args
        .iter()
        .map(|ty| crate::terlan_typeck::core_type_argument_from_text(&ty.text))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| format!("cannot lower type arguments for `{method}`"))?;
    let mut call = ReceiverCall::new(
        candidate
            .imported_from
            .as_deref()
            .unwrap_or(ctx.current_module),
        method,
        None,
        type_arguments,
        qualified.into_iter().skip(1).enumerate(),
    );
    call.defaults = defaults;
    Ok(Selection {
        result,
        call,
        order: slots.into_iter().flatten().collect(),
        origin: candidate.origin.clone(),
        arity: names.len(),
    })
}
