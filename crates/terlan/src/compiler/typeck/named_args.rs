use std::collections::HashSet;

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

/// Validates one named call-site argument list against parameter names.
///
/// Inputs:
/// - `display_name`: callable name used in diagnostics.
/// - `arg_names`: optional source argument names parallel to call arguments.
/// - `param_names`: declaration parameter names in positional order.
/// - `errors`: output diagnostics.
///
/// Output:
/// - `true` when names are absent or all names refer to unsupplied parameters.
///
/// Transformation:
/// - Treats leading positional arguments as already supplied, rejects unknown
///   names, rejects duplicate named arguments, and rejects names that target a
///   parameter already provided positionally.
pub(super) fn validate_named_call_args(
    display_name: &str,
    arg_names: &[Option<String>],
    param_names: &[&str],
    errors: &mut Vec<String>,
) -> bool {
    if !call_has_named_args(arg_names) {
        return true;
    }

    let positional_count = arg_names.iter().take_while(|name| name.is_none()).count();
    let mut supplied = HashSet::new();
    for name in param_names.iter().take(positional_count) {
        supplied.insert((*name).to_string());
    }

    for name in arg_names.iter().filter_map(Option::as_ref) {
        let Some(param_index) = param_names.iter().position(|param| param == name) else {
            errors.push(format!(
                "unknown named argument `{}` for call to `{}`",
                name, display_name
            ));
            continue;
        };

        if param_index < positional_count {
            errors.push(format!(
                "argument `{}` for call to `{}` is already supplied positionally",
                name, display_name
            ));
            continue;
        }

        if !supplied.insert(name.clone()) {
            errors.push(format!(
                "duplicate named argument `{}` for call to `{}`",
                name, display_name
            ));
        }
    }

    errors.is_empty()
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
    if !call_has_named_args(arg_names) {
        return arg_types
            .iter()
            .cloned()
            .chain(param_types.iter().skip(arg_types.len()).cloned())
            .collect();
    }

    let mut ordered = vec![None; param_types.len()];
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
        .map(|(index, ty)| ty.unwrap_or_else(|| param_types[index].clone()))
        .collect()
}

/// Computes supplied declaration parameter slots for a call.
///
/// Inputs:
/// - `arg_names`: optional source names parallel to supplied arguments.
/// - `param_names`: declaration parameter names in positional order.
///
/// Output:
/// - Set of parameter indexes supplied by positional or named arguments.
///
/// Transformation:
/// - Treats unnamed arguments as positional slots and named arguments as the
///   matching declaration slot.
pub(super) fn supplied_named_parameter_slots(
    arg_names: &[Option<String>],
    param_names: &[&str],
) -> HashSet<usize> {
    let mut supplied = HashSet::new();
    for (index, name) in arg_names.iter().enumerate() {
        match name {
            Some(name) => {
                if let Some(param_index) = param_names.iter().position(|param| param == name) {
                    supplied.insert(param_index);
                }
            }
            None => {
                supplied.insert(index);
            }
        }
    }
    supplied
}
