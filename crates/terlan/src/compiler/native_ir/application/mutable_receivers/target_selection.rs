//! Type-directed receiver target selection.

use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreType};

use super::type_inference::indexed_receiver_refines_literal;
use super::{receiver_types_match, NominalTypes, ReceiverTarget, ReceiverTargets};

/// Uses the same visibility, generic matching and ambiguity rules during
/// contextual callback inference as during application receiver resolution.
pub(in crate::compiler::native_ir) fn receiver_callable(
    targets: &ReceiverTargets,
    method: &str,
    arity: usize,
    receiver: &CoreType,
    caller: &str,
) -> Option<String> {
    let target = receiver_target(method, arity, receiver, caller, targets)?;
    Some(format!("{}.{}", target.module, target.function))
}

/// Returns the selected receiver declaration's checked generic signature.
/// Generic specialization uses this alongside the callable identity because
/// transparent storage expansion can erase nominal parameters from the copied
/// `CoreFunction` while the receiver index still retains them.
pub(in crate::compiler::native_ir) fn receiver_signature(
    targets: &ReceiverTargets,
    method: &str,
    arity: usize,
    receiver: &CoreType,
    caller: &str,
) -> Option<(CoreType, Option<CoreType>, CoreType, Vec<String>)> {
    let target = receiver_target(method, arity, receiver, caller, targets)?;
    Some((
        target.receiver.clone(),
        target.receiver_storage.clone(),
        target.result.clone()?,
        target.generic_params.clone(),
    ))
}

/// Captures a receiver declaration's storage shape while its nominal catalog
/// is still available. This is compiler-internal type evidence, so even an
/// opaque public type may use its provider-owned body for method inference.
pub(super) fn receiver_storage_type(receiver: &CoreType, types: &NominalTypes) -> Option<CoreType> {
    let (constructor, arguments) = match receiver {
        CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
        CoreType::Named(constructor) => (constructor.as_str(), &[][..]),
        _ => return None,
    };
    let declaration = types.get(constructor)?;
    if declaration.params.len() != arguments.len() {
        return None;
    }
    let substitution = declaration
        .params
        .iter()
        .cloned()
        .zip(arguments.iter().cloned())
        .collect();
    Some(super::super::super::generic_specialization::substitute(
        &declaration.body,
        &declaration.params,
        &substitution,
    ))
}

pub(super) fn receiver_target<'a>(
    method: &str,
    arity: usize,
    receiver_type: &CoreType,
    caller_module: &str,
    targets: &'a HashMap<(String, usize), Vec<ReceiverTarget>>,
) -> Option<&'a ReceiverTarget> {
    let identity = (method.to_string(), arity);
    let matches = targets
        .get(&identity)
        .into_iter()
        .flatten()
        .filter(|target| {
            receiver_matches(target, receiver_type)
                && (target.public || target.module == caller_module)
        });
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        eprintln!(
            "[native-aot receiver] module={caller_module} method={method}/{arity} receiver={} candidates={:?}",
            receiver_type.contract_text(),
            targets
                .get(&identity)
                .into_iter()
                .flatten()
                .map(|target| (
                    target.module.as_str(),
                    target.function.as_str(),
                    target.receiver.contract_text(),
                    target
                        .result
                        .as_ref()
                        .map(crate::terlan_typeck::CoreType::contract_text),
                    target.generic_params.as_slice(),
                    target.trait_fallback,
                    target.public,
                ))
                .collect::<Vec<_>>(),
        );
    }
    // Declared receiver methods take precedence over trait fallback, matching
    // frontend dispatch. Generated aliases can expose the same host operation.
    for trait_fallback in [false, true] {
        let mut tier = matches
            .clone()
            .filter(|target| target.trait_fallback == trait_fallback)
            .collect::<Vec<_>>();
        if !trait_fallback
            && !matches!(receiver_type, CoreType::Union(_))
            && tier
                .iter()
                .any(|target| !matches!(target.receiver, CoreType::Union(_)))
        {
            tier.retain(|target| !matches!(target.receiver, CoreType::Union(_)));
        }
        let preferred = tier
            .iter()
            .copied()
            .filter(|target| target.scope_preferred_by.contains(caller_module))
            .collect::<Vec<_>>();
        let exact = tier
            .iter()
            .copied()
            .filter(|target| receiver_types_match(&target.receiver, receiver_type))
            .collect::<Vec<_>>();
        let selected = if trait_fallback && !preferred.is_empty() {
            preferred
        } else if !trait_fallback && !exact.is_empty() {
            exact
        } else {
            tier
        };
        if !selected.is_empty() {
            return match selected.as_slice() {
                [target] => Some(*target),
                [first, rest @ ..] if !trait_fallback => {
                    if arity == 1 {
                        if let Some(target) = equivalent_unary_receiver(first, rest, caller_module)
                        {
                            return Some(target);
                        }
                    }
                    equivalent_receiver_alias(first, rest, arity, caller_module)
                }
                _ => None,
            };
        }
    }
    None
}

pub(super) fn receiver_call_target<'a>(
    method: &str,
    args: &[CoreExpr],
    type_args: &[CoreType],
    receiver_type: &CoreType,
    caller: &str,
    targets: &'a ReceiverTargets,
    types: &NominalTypes,
) -> Option<(&'a ReceiverTarget, usize)> {
    let base = receiver_target(method, args.len() + 1, receiver_type, caller, targets);
    if let ([CoreExpr::Binary(key), ..], []) = (args, type_args) {
        if let Some(target) = match base.filter(|base| !base.trait_fallback) {
            Some(base)
                if args.len() == 1
                    && indexed_receiver_refines_literal(base, receiver_type, key, types) =>
            {
                None
            }
            Some(base) => {
                fixed_key_target(base, key, args.len() + 1, targets).map(|target| (target, 1))
            }
            None => closed_key_target(method, key, args, receiver_type, caller, targets),
        } {
            return Some(target);
        }
    }
    base.map(|target| (target, 0))
}

/// A checked collection operation can be reached through a transparent alias.
/// Resolve only the representation needed for the built-in operation. Keep
/// nominal receiver identity intact for user methods and opaque declarations.
pub(super) fn collection_command_type(
    mut receiver: CoreType,
    method: &str,
    arity: usize,
    types: &NominalTypes,
) -> CoreType {
    use crate::compiler::native_ir::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic;
    let mut seen = std::collections::HashSet::new();
    while typed_receiver_intrinsic(&receiver, method, arity).is_none() {
        let owner = match &receiver {
            CoreType::Named(owner)
            | CoreType::Apply {
                constructor: owner, ..
            } => owner,
            _ => break,
        };
        if !seen.insert(owner.clone()) || types.get(owner).is_none_or(|ty| ty.opaque) {
            break;
        }
        let Some(body) = receiver_storage_type(&receiver, types) else {
            break;
        };
        receiver = body;
    }
    receiver
}

/// Validates one provider selected by type checking without re-resolving it.
pub(super) fn checked_receiver_call_target<'a>(
    identity: &crate::terlan_typeck::CoreCallableIdentity,
    source_method: &str,
    args: &[CoreExpr],
    receiver_type: &mut CoreType,
    targets: &'a ReceiverTargets,
    types: &NominalTypes,
) -> Result<Option<(&'a ReceiverTarget, usize)>, String> {
    use crate::compiler::native_ir::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic;
    use crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic;

    let arity = args.len() + 1;
    let mismatch = |receiver_type: &CoreType| {
        format!(
            "error[native_ir.checked_receiver_target]: `{}.{}/{arity}` no longer matches its checked receiver type `{receiver_type:?}`",
            identity.module, identity.function,
        )
    };
    // Collection mutations keep their lexical place until writeback. Their
    // checked provider names a built-in operation, with no application body.
    if let Some(id) = core_primitive_intrinsic(&identity.module, &identity.function, arity) {
        let storage = collection_command_type(receiver_type.clone(), source_method, arity, types);
        if !typed_receiver_intrinsic(&storage, source_method, arity)
            .is_some_and(|(typed, _)| typed == id && super::intrinsic_receiver_command(&typed))
        {
            return Err(mismatch(receiver_type));
        }
        *receiver_type = storage;
        return Ok(None);
    }
    let mut matching = targets
        .get(&(source_method.to_string(), arity))
        .into_iter()
        .flatten()
        .filter(|target| {
            target.module == identity.module
                && target.function == identity.function
                && receiver_matches(target, receiver_type)
        });
    match (matching.next(), matching.next()) {
        (Some(target), None) => Ok(Some((target, 0))),
        _ => Err(mismatch(receiver_type)),
    }
}

pub(super) fn seed_receiver_callbacks(
    target: &ReceiverTarget,
    receiver: &CoreType,
    arguments: &mut [CoreExpr],
) {
    use super::super::super::generic_specialization::{
        contains_generic_parameter, substitute, unify,
    };

    if target.callback_parameters.is_empty() {
        return;
    }
    let mut inferred = HashMap::new();
    if unify(
        &target.receiver,
        receiver,
        &target.generic_params,
        &mut inferred,
    )
    .is_err()
    {
        return;
    }
    for (index, expected) in &target.callback_parameters {
        let Some(CoreExpr::Lam {
            params,
            parameter_types,
            ..
        }) = arguments.get_mut(*index)
        else {
            continue;
        };
        if params.len() != expected.len() {
            continue;
        }
        parameter_types.resize_with(params.len(), || None);
        for (annotation, expected) in parameter_types.iter_mut().zip(expected) {
            if annotation.is_none() {
                let ty = substitute(expected, &target.generic_params, &inferred);
                if ty != CoreType::Dynamic
                    && !contains_generic_parameter(&ty, &target.generic_params)
                {
                    *annotation = Some(ty);
                }
            }
        }
    }
}

pub(super) fn fixed_key_target<'a>(
    base: &ReceiverTarget,
    key: &str,
    arity: usize,
    targets: &'a ReceiverTargets,
) -> Option<&'a ReceiverTarget> {
    let operation = crate::support::js_binding_registry::registry()
        .ok()?
        .fixed_key_method(&base.module, &base.function, key, arity)?;
    projected_key_target(base, operation, arity, targets)
}

pub(super) fn projected_key_target<'a>(
    base: &ReceiverTarget,
    operation: &str,
    arity: usize,
    targets: &'a ReceiverTargets,
) -> Option<&'a ReceiverTarget> {
    targets
        .get(&(operation.to_owned(), arity - 1))?
        .iter()
        .find(|target| {
            target.public && target.module == base.module && target.receiver == base.receiver
        })
}

fn closed_key_target<'a>(
    method: &str,
    key: &str,
    args: &[CoreExpr],
    receiver_type: &CoreType,
    caller: &str,
    targets: &'a ReceiverTargets,
) -> Option<(&'a ReceiverTarget, usize)> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let operations = registry.closed_key_methods(method, key, args.len());
    let mut candidates = operations
        .iter()
        .filter(|operation| {
            operation.matches_literals(args.iter().map(|argument| match argument {
                CoreExpr::Binary(literal) => Some(literal.as_str()),
                _ => None,
            }))
        })
        .flat_map(|operation| {
            targets
                .get(&(operation.name.clone(), operation.arity))
                .into_iter()
                .flatten()
                .filter_map(move |target| {
                    (target.public
                        && !target.trait_fallback
                        && target.module == operation.module
                        && receiver_matches(target, receiver_type))
                    .then_some((target, operation))
                })
        });
    let (first, operation) = candidates.next()?;
    let mut selected = first;
    for (target, other) in candidates {
        if !registry.equivalent_fixed_key_adapters(operation, other)
            || first.receiver != target.receiver
            || first.result != target.result
            || first.generic_params != target.generic_params
        {
            return None;
        }
        if (!target.scope_preferred_by.contains(caller), &target.module)
            < (
                !selected.scope_preferred_by.contains(caller),
                &selected.module,
            )
        {
            selected = target;
        }
    }
    Some((selected, operation.consumed()))
}

fn equivalent_unary_receiver<'a>(
    first: &'a ReceiverTarget,
    rest: &[&'a ReceiverTarget],
    caller: &str,
) -> Option<&'a ReceiverTarget> {
    equivalent_receiver_targets(first, rest, caller, |first, other| {
        crate::support::js_binding_registry::equivalent_unary_receivers(
            &first.module,
            &other.module,
            &first.function,
        )
    })
}

fn equivalent_receiver_alias<'a>(
    first: &'a ReceiverTarget,
    rest: &[&'a ReceiverTarget],
    arity: usize,
    caller: &str,
) -> Option<&'a ReceiverTarget> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    equivalent_receiver_targets(first, rest, caller, |first, other| {
        registry.equivalent_receiver_aliases(
            (&first.module, &first.function),
            (&other.module, &other.function),
            arity,
        )
    })
}

fn equivalent_receiver_targets<'a>(
    first: &'a ReceiverTarget,
    rest: &[&'a ReceiverTarget],
    caller: &str,
    equivalent: impl Fn(&ReceiverTarget, &ReceiverTarget) -> bool,
) -> Option<&'a ReceiverTarget> {
    if first.mutable
        || first.command
        || rest.iter().any(|other| {
            other.mutable
                || other.command
                || first.receiver != other.receiver
                || first.result != other.result
                || first.generic_params != other.generic_params
                || first.field_type_bounds != other.field_type_bounds
                || first.field_key_parameters != other.field_key_parameters
                || !equivalent(first, other)
        })
    {
        return None;
    }

    std::iter::once(first)
        .chain(rest.iter().copied())
        .min_by_key(|target| {
            (
                !target.scope_preferred_by.contains(caller),
                target.module.as_str(),
            )
        })
}

pub(super) fn callable_identity(target: &ReceiverTarget, caller_module: &str) -> String {
    if target.module == caller_module {
        target.function.clone()
    } else {
        format!("{}.{}", target.module, target.function)
    }
}

/// Instantiates only declared generic parameters, then checks the full receiver identity.
pub(super) fn receiver_matches(target: &ReceiverTarget, actual: &CoreType) -> bool {
    receiver_signature_matches(&target.receiver, actual, &target.generic_params)
        || target.receiver_storage.as_ref().is_some_and(|storage| {
            receiver_signature_matches(storage, actual, &target.generic_params)
        })
}

pub(super) fn receiver_signature_matches(
    expected: &CoreType,
    actual: &CoreType,
    generic_params: &[String],
) -> bool {
    use super::super::super::generic_specialization::{substitute, unify};

    if receiver_types_match(expected, actual) {
        return true;
    }
    let mut substitution = HashMap::new();
    unify(expected, actual, generic_params, &mut substitution).is_ok()
        && receiver_types_match(&substitute(expected, generic_params, &substitution), actual)
}
