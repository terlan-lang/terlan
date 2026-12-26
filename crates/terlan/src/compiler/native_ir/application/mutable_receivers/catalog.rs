//! Build the receiver catalog from checked declarations.

use super::*;
use crate::support::js_binding_registry::Registry;
use crate::terlan_typeck::CoreFunction;

pub(super) fn collect_targets(cores: &[CoreModule], types: &NominalTypes) -> ReceiverTargets {
    let mut targets = ReceiverTargets::new();
    let mut preferred_callers = HashMap::<String, HashSet<String>>::new();
    for core in cores {
        preferred_callers
            .entry(core.module.clone())
            .or_default()
            .insert(core.module.clone());
        for import in &core.imports {
            if matches!(
                import.kind,
                crate::terlan_typeck::CoreImportKind::Module
                    | crate::terlan_typeck::CoreImportKind::TypeModule
            ) {
                preferred_callers
                    .entry(import.module.clone())
                    .or_default()
                    .insert(core.module.clone());
            }
        }
    }
    let preferred_callers = preferred_callers
        .into_iter()
        .map(|(module, callers)| (module, Arc::new(callers)))
        .collect::<HashMap<_, _>>();
    let nominal_parameters =
        crate::compiler::native_ir::generic_specialization::nominal_parameter_catalog(cores);
    let registry = crate::support::js_binding_registry::registry().ok();
    for core in cores {
        for function in &core.functions {
            let Some(method) = target_method(function) else {
                continue;
            };
            let Some(receiver) = checked_receiver(function) else {
                continue;
            };
            let receiver = receiver.into_owned();
            let receiver_storage = receiver_storage_type(&receiver, types);
            let target = ReceiverTarget {
                module: core.module.clone(),
                function: function.name.clone(),
                receiver,
                receiver_storage,
                result: function
                    .core_return_type
                    .clone()
                    .or_else(|| core_type_from_text(&function.return_type)),
                public: function.public,
                trait_fallback: !function.receiver_method,
                scope_preferred_by: preferred_callers
                    .get(&core.module)
                    .cloned()
                    .unwrap_or_default(),
                mutable: function.receiver_mutable,
                command: function.receiver_command,
                generic_params:
                    crate::compiler::native_ir::generic_specialization::generic_parameters_with_nominals(
                        function,
                        &nominal_parameters,
                    ),
                callback_parameters: function
                    .params
                    .iter()
                    .skip(1)
                    .enumerate()
                    .filter_map(|(index, parameter)| {
                        let ty = parameter.core_ty.clone()
                            .or_else(|| core_type_from_text(&parameter.ty))?;
                        let CoreType::Arrow { params, .. } = ty else {
                            return None;
                        };
                        Some((index, params))
                    })
                    .collect(),
                field_type_bounds: function
                    .generic_bounds
                    .iter()
                    .filter(|bound| matches!(bound, CoreType::Apply { constructor, .. }
                        if crate::support::js_binding_registry::RecordFieldBound::from_canonical_name(constructor).is_some()))
                    .cloned()
                    .collect(),
                field_key_parameters: function.params.iter().enumerate().filter_map(|(index, parameter)| {
                    let ty = parameter.core_ty.as_ref()?;
                    let CoreType::Named(name) = ty else {
                        return None;
                    };
                    crate::compiler::native_ir::generic_specialization::record_key_parameter(function, ty)
                        .then(|| (index, name.clone()))
                }).collect(),
            };
            let names = target_names(&core.module, function, method, registry);
            for name in names {
                let candidates = targets.entry((name, function.arity)).or_default();
                if !candidates.contains(&target) {
                    candidates.push(target.clone());
                }
            }
        }
    }
    targets
}

// A trait receiver can have a more precise checked domain than its
// storage parameter. Both discovery and dispatch require a real first
// parameter even if a separate domain is present.
fn checked_receiver(function: &CoreFunction) -> Option<std::borrow::Cow<'_, CoreType>> {
    use std::borrow::Cow;
    let first = function.params.first()?;
    let receiver = match &first.core_ty {
        Some(ty) => Cow::Borrowed(ty),
        None => Cow::Owned(core_type_from_text(&first.ty)?),
    };
    Some(
        function
            .trait_method
            .as_ref()
            .and_then(|id| id.receiver_domain.as_ref())
            .map(Cow::Borrowed)
            .unwrap_or(receiver),
    )
}

fn target_method(function: &CoreFunction) -> Option<&str> {
    let method = if function.receiver_method {
        &function.name
    } else {
        &function.trait_method.as_ref()?.method
    };
    Some(source_receiver_method_name(method))
}

fn target_names(
    module: &str,
    function: &CoreFunction,
    method: &str,
    registry: Option<&Registry>,
) -> Vec<String> {
    let alias = registry
        .filter(|_| function.receiver_method)
        .and_then(|registry| registry.receiver_method_alias(module, method, function.arity));
    // The checker qualifies trait calls by the applied trait. After
    // linking, the very same call names the concrete implementation.
    // Keep both identities so write-back survives either pass order.
    let mut names = vec![method.to_owned()];
    if let Some(alias) = alias {
        names.push(alias.to_owned());
    }
    if let Some(identity) = function
        .trait_method
        .as_ref()
        .filter(|_| function.receiver_mutable)
    {
        names.extend(
            identity
                .dispatch_owners()
                .into_iter()
                .map(|owner| format!("{owner}.{}", identity.method)),
        );
        names.push(function.name.clone());
    }
    names
}

/// Collect just the names that can trigger command write-back. Keep alias
/// and trait spellings in lockstep with full target selection.
pub(super) fn mutable_names(cores: &[CoreModule]) -> HashMap<String, Vec<usize>> {
    let mut names = HashMap::<String, Vec<usize>>::new();
    let registry = crate::support::js_binding_registry::registry().ok();
    for core in cores {
        for function in core.functions.iter().filter(|f| f.receiver_mutable) {
            let Some(method) = target_method(function) else {
                continue;
            };
            if checked_receiver(function).is_none() {
                continue;
            }
            for name in target_names(&core.module, function, method, registry) {
                let arities = names.entry(name).or_default();
                if !arities.contains(&function.arity) {
                    arities.push(function.arity);
                }
            }
        }
    }
    names
}
