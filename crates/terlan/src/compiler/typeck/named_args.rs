use crate::terlan_typeck::Type;

/// Returns whether a call-site argument vector contains named arguments.
///
/// Inputs:
/// - `arg_names`: optional source argument names parallel to call arguments.
///
/// Output:
/// - `true` when at least one argument has a source name.
///
/// Transformation:
/// - Scans metadata only; expression and type values are not inspected.
pub(super) fn call_has_named_args(arg_names: &[Option<String>]) -> bool {
    arg_names.iter().any(Option::is_some)
}

/// Required slots come from the selected declaration. Direct calls that
/// materialize defaults themselves only need name validation here.
pub(super) enum RequiredArguments<'a> {
    NamesOnly,
    Function(&'a [crate::terlan_hir::ParamSignature]),
    Receiver(&'a super::ReceiverMethodDispatchSignature),
    Constructor(usize),
}

pub(super) fn validate_named_call_args(
    display_name: &str,
    arg_names: &[Option<String>],
    param_names: &[&str],
    errors: &mut Vec<String>,
) -> bool {
    validate_call_arguments(
        display_name,
        arg_names,
        param_names,
        RequiredArguments::NamesOnly,
        errors,
    )
}

/// Check names and missing slots in one pass. Earlier diagnostics belong
/// to their own expressions and cannot invalidate this declaration.
pub(super) fn validate_call_arguments(
    display_name: &str,
    arg_names: &[Option<String>],
    param_names: &[&str],
    required: RequiredArguments<'_>,
    errors: &mut Vec<String>,
) -> bool {
    let before = errors.len();
    let positional = arg_names.iter().take_while(|name| name.is_none()).count();
    let mut supplied = if positional < arg_names.len() {
        vec![false; param_names.len()]
    } else {
        Vec::new()
    };
    for name in arg_names.iter().flatten() {
        match param_names.iter().position(|param| param == name) {
            None => errors.push(format!(
                "unknown named argument `{name}` for call to `{display_name}`"
            )),
            Some(index) if index < positional => errors.push(format!(
                "argument `{name}` for call to `{display_name}` is already supplied positionally"
            )),
            Some(index) if supplied[index] => errors.push(format!(
                "duplicate named argument `{name}` for call to `{display_name}`"
            )),
            Some(index) => supplied[index] = true,
        }
    }
    if errors.len() != before {
        return false;
    }
    for (index, name) in param_names.iter().enumerate().skip(positional) {
        if supplied.get(index) == Some(&true) {
            continue;
        }
        let target = match required {
            RequiredArguments::Function(params) if params[index].default_text.is_none() => {
                "call to"
            }
            RequiredArguments::Receiver(method) if method.param_defaults[index].is_none() => {
                "call to"
            }
            RequiredArguments::Constructor(min) if index < min => "constructor",
            _ => continue,
        };
        errors.push(format!(
            "missing required argument `{name}` for {target} `{display_name}`"
        ));
    }
    errors.len() == before
}

/// Maps each declaration slot to its source position, retaining holes for
/// defaults. Every supplied argument must occupy one distinct slot.
pub(super) fn argument_slots(
    supplied: usize,
    names: &[Option<String>],
    parameters: &[&str],
) -> Option<Vec<Option<usize>>> {
    let mut slots = vec![None; parameters.len()];
    for index in 0..supplied {
        let slot = match names.get(index).and_then(Option::as_deref) {
            Some(name) => parameters.iter().position(|parameter| *parameter == name)?,
            None => index,
        };
        if slots.get_mut(slot)?.replace(index).is_some() {
            return None;
        }
    }
    Some(slots)
}

/// A fully supplied call must provide exactly one type for each slot.
/// Never fill gaps with Dynamic since that can select an unrelated overload.
pub(super) fn reorder_named_call_arg_types(
    arg_types: &[Type],
    arg_names: &[Option<String>],
    param_names: &[&str],
) -> Option<Vec<Type>> {
    if !call_has_named_args(arg_names) {
        return Some(arg_types.to_vec());
    }
    let slots = argument_slots(arg_types.len(), arg_names, param_names)?;
    slots
        .into_iter()
        .take(arg_types.len())
        .map(|slot| arg_types.get(slot?).cloned())
        .collect()
}

/// Completes call argument types by inserting defaulted parameter types.
///
/// Inputs:
/// - `arg_types`: inferred source argument types.
/// - `arg_names`: optional source names parallel to `arg_types`.
/// - `param_names`: declaration parameter names in positional order.
/// - `param_types`: declaration parameter types in positional order.
///
/// Output:
/// - Argument types in declaration order, including expected types for omitted
///   defaulted parameters.
///
/// Transformation:
/// - Keeps pure positional calls in source order and appends omitted trailing
///   parameter types. For named calls, places each supplied type into its
///   declaration slot and fills missing slots from `param_types`.
pub(super) fn complete_defaulted_call_arg_types(
    arg_types: &[Type],
    arg_names: &[Option<String>],
    param_names: &[&str],
    param_types: &[Type],
) -> Vec<Type> {
    complete_call_with_defaults(
        arg_types,
        arg_names,
        param_names,
        param_types.len(),
        |index| param_types[index].clone(),
    )
}

/// Resolve defaults lazily. Supplied slots already carry the caller's types.
pub(super) fn complete_call_with_defaults(
    arg_types: &[Type],
    arg_names: &[Option<String>],
    param_names: &[&str],
    count: usize,
    default: impl Fn(usize) -> Type,
) -> Vec<Type> {
    if !call_has_named_args(arg_names) {
        return arg_types
            .iter()
            .cloned()
            .chain((arg_types.len()..count).map(default))
            .collect();
    }

    let mut ordered = vec![None; count];
    for (index, arg_type) in arg_types.iter().enumerate() {
        match arg_names.get(index).and_then(Option::as_ref) {
            Some(name) => {
                if let Some(param_index) = param_names.iter().position(|param| param == name) {
                    if param_index < ordered.len() {
                        ordered[param_index] = Some(arg_type.clone());
                    }
                }
            }
            None => {
                if index < ordered.len() {
                    ordered[index] = Some(arg_type.clone());
                }
            }
        }
    }

    ordered
        .into_iter()
        .enumerate()
        .map(|(index, ty)| ty.unwrap_or_else(|| default(index)))
        .collect()
}
