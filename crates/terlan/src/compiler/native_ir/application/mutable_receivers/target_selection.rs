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
    receiver_target(method, arity, receiver, caller, targets).map(ReceiverTarget::qualified_name)
}

impl ReceiverTarget {
    /// Uses the selected declaration even when its result needs argument inference.
    pub(in crate::compiler::native_ir) fn qualified_name(&self) -> String {
        format!("{}.{}", self.module, self.function)
    }

    /// The declaration retains nominal parameters after the callable body
    /// has expanded to storage. Borrow its signature until specialization.
    pub(in crate::compiler::native_ir) fn signature(
        &self,
    ) -> Option<(&CoreType, Option<&CoreType>, &CoreType, &[String])> {
        Some((
            &self.receiver,
            self.receiver_storage.as_ref(),
            self.result.as_ref()?,
            &self.generic_params,
        ))
    }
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

pub(in crate::compiler::native_ir) fn receiver_target<'a>(
    method: &str,
    arity: usize,
    receiver_type: &CoreType,
    caller_module: &str,
    targets: &'a HashMap<(String, usize), Vec<ReceiverTarget>>,
) -> Option<&'a ReceiverTarget> {
    let identity = (method.to_string(), arity);
    let candidates = targets
        .get(&identity)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        eprintln!(
            "[native-aot receiver] module={caller_module} method={method}/{arity} receiver={} candidates={:?}",
            receiver_type.contract_text(),
            candidates.iter()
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
    select_receiver(
        candidates,
        arity,
        receiver_type,
        caller_module,
        receiver_match,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverMatch {
    Direct,
    Specialized,
}

/// Check only visible methods in the active tier. Keep ties in declaration
/// order because only equivalent aliases may share a successful resolution.
fn select_receiver<'a>(
    candidates: &'a [ReceiverTarget],
    arity: usize,
    receiver_type: &CoreType,
    caller: &str,
    mut classify: impl FnMut(&ReceiverTarget, &CoreType) -> Option<ReceiverMatch>,
) -> Option<&'a ReceiverTarget> {
    let mut rest = Vec::new();
    for fallback in [false, true] {
        let mut first = None;
        let mut best = (false, false);
        for target in candidates {
            if target.trait_fallback != fallback || !(target.public || target.module == caller) {
                continue;
            }
            let Some(matched) = classify(target, receiver_type) else {
                continue;
            };
            // For concrete receivers a non-union method wins before exactness
            // is considered. Trait fallback uses import scope alone.
            let rank = if fallback {
                (target.scope_preferred_by.contains(caller), false)
            } else {
                (
                    matches!(receiver_type, CoreType::Union(_))
                        || !matches!(target.receiver, CoreType::Union(_)),
                    matched == ReceiverMatch::Direct,
                )
            };
            if first.is_none() || rank > best {
                first = Some(target);
                best = rank;
                rest.clear();
            } else if rank == best {
                rest.push(target);
            }
        }
        let Some(first) = first else { continue };
        if rest.is_empty() {
            return Some(first);
        }
        if fallback {
            return None;
        }
        if arity == 1 {
            if let Some(target) = equivalent_unary_receiver(first, &rest, caller) {
                return Some(target);
            }
        }
        return equivalent_receiver_alias(first, &rest, arity, caller);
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
            .is_some_and(|(typed, _)| typed == id && typed.requires_receiver_writeback())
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
    receiver_match(target, actual).is_some()
}

fn receiver_match(target: &ReceiverTarget, actual: &CoreType) -> Option<ReceiverMatch> {
    if receiver_types_match(&target.receiver, actual) {
        return Some(ReceiverMatch::Direct);
    }
    let specialized = matches_after_substitution(&target.receiver, actual, &target.generic_params)
        || target.receiver_storage.as_ref().is_some_and(|storage| {
            receiver_signature_matches(storage, actual, &target.generic_params)
        });
    specialized.then_some(ReceiverMatch::Specialized)
}

pub(super) fn receiver_signature_matches(
    expected: &CoreType,
    actual: &CoreType,
    generic_params: &[String],
) -> bool {
    receiver_types_match(expected, actual)
        || matches_after_substitution(expected, actual, generic_params)
}

fn matches_after_substitution(
    expected: &CoreType,
    actual: &CoreType,
    generic_params: &[String],
) -> bool {
    use super::super::super::generic_specialization::{substitute, unify};

    let mut substitution = HashMap::new();
    unify(expected, actual, generic_params, &mut substitution).is_ok()
        && receiver_types_match(&substitute(expected, generic_params, &substitution), actual)
}

#[test]
fn receiver_selection_checks_only_visible_candidates_in_the_active_tier_once() {
    let actual = CoreType::List(Box::new(CoreType::Named("model.Item".into())));
    let direct = ReceiverTarget {
        module: "app.Methods".into(),
        function: "direct".into(),
        receiver: actual.clone(),
        receiver_storage: None,
        result: Some(actual.clone()),
        public: true,
        generic_params: vec![],
        callback_parameters: vec![],
        field_type_bounds: vec![],
        field_key_parameters: vec![],
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
    };
    let generic = ReceiverTarget {
        function: "generic".into(),
        receiver: CoreType::List(Box::new(CoreType::Named("T".into()))),
        generic_params: vec!["T".into()],
        ..direct.clone()
    };
    let hidden = ReceiverTarget {
        public: false,
        function: "private".into(),
        ..direct.clone()
    };
    let fallback = ReceiverTarget {
        trait_fallback: true,
        function: "default".into(),
        ..direct.clone()
    };
    let storage = ReceiverTarget {
        receiver: CoreType::Named("app.Items".into()),
        receiver_storage: Some(actual.clone()),
        function: "storage".into(),
        ..direct.clone()
    };
    let check = |candidates: &[ReceiverTarget], expected: Option<&str>, visited: &[&str]| {
        let mut seen = Vec::new();
        let selected = select_receiver(candidates, 2, &actual, "app.Caller", |target, ty| {
            seen.push(target.function.clone());
            receiver_match(target, ty)
        });
        assert_eq!(selected.map(|target| target.function.as_str()), expected);
        assert_eq!(seen, visited);
    };
    check(
        &[hidden.clone(), fallback.clone()],
        Some("default"),
        &["default"],
    );
    check(
        &[generic.clone(), storage.clone(), fallback.clone()],
        None,
        &["generic", "storage"],
    );
    let mut candidates = [fallback, generic, direct, hidden, storage];
    check(
        &candidates,
        Some("direct"),
        &["generic", "direct", "storage"],
    );
    candidates.reverse();
    check(
        &candidates,
        Some("direct"),
        &["storage", "direct", "generic"],
    );
}
