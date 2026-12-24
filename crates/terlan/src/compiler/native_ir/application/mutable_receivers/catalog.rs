//! Build the receiver catalog from checked declarations.

use super::*;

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
            let method = if function.receiver_method {
                &function.name
            } else if let Some(identity) = &function.trait_method {
                &identity.method
            } else {
                continue;
            };
            let method = source_receiver_method_name(method);
            let Some(receiver) = function.params.first().and_then(|parameter| {
                parameter
                    .core_ty
                    .clone()
                    .or_else(|| core_type_from_text(&parameter.ty))
            }) else {
                continue;
            };
            // Dispatch on the checked receiver. Its synthetic storage binders
            // are meaningful only after an implementation has been selected.
            let receiver = function
                .trait_method
                .as_ref()
                .and_then(|method| method.receiver_domain.clone())
                .unwrap_or(receiver);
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
            let alias = registry
                .filter(|_| function.receiver_method)
                .and_then(|registry| {
                    registry.receiver_method_alias(&core.module, method, function.arity)
                });
            // The checker qualifies trait calls by the applied trait. After
            // linking, the very same call names the concrete implementation.
            // Keep both identities so write-back survives either pass order.
            let mut names = vec![method.to_owned()];
            if let Some(alias) = alias {
                names.push(alias.to_owned());
            }
            if let Some(identity) = function.trait_method.as_ref().filter(|_| target.mutable) {
                names.extend(
                    identity
                        .dispatch_owners()
                        .into_iter()
                        .map(|owner| format!("{owner}.{}", identity.method)),
                );
                names.push(function.name.clone());
            }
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
