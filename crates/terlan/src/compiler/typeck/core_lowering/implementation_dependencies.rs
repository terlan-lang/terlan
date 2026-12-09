//! Source dependencies for calls whose interfaces were visible without imports.

use std::collections::BTreeSet;

use super::{
    merge_core_imports, parse_trait_instance_from_text, CoreExpr, CoreImport, CoreImportKind,
    CoreModule, ResolvedModule,
};

/// Retains callable providers, including candidates resolved after specialization.
/// Interface visibility alone supplies no executable body. Record dependencies
/// from checked interface metadata without a standard-module dispatch table.
pub(super) fn retain(core: &mut CoreModule, resolved: &ResolvedModule) {
    let mut providers =
        crate::terlan_typeck::checked_receiver_calls::selected_trait_provider_modules()
            .into_iter()
            .collect::<BTreeSet<_>>();
    let mut receivers = BTreeSet::new();
    let imported_modules = core
        .imports
        .iter()
        .map(|import| import.module.as_str())
        .collect::<BTreeSet<_>>();
    for function in &mut core.functions {
        for clause in &mut function.clauses {
            for summary in clause
                .guard
                .iter_mut()
                .chain(std::iter::once(&mut clause.body))
            {
                if let Some(expr) = &mut summary.core_expr {
                    crate::terlan_typeck::visit_core_expr_mut(expr, &mut |expr| match expr {
                        CoreExpr::RemoteCall {
                            module,
                            function,
                            args,
                            ..
                        } if module == "__receiver__" => {
                            receivers.insert((function.clone(), args.len()));
                        }
                        CoreExpr::RemoteCall { module, .. }
                            if resolved.interface_map.contains_key(module) =>
                        {
                            providers.insert(module.clone());
                        }
                        CoreExpr::MutableReceiverCall { method, args, .. } => {
                            receivers.insert((method.clone(), args.len() + 1));
                        }
                        _ => {}
                    });
                }
            }
        }
    }
    if !receivers.is_empty() {
        let local_traits = resolved
            .interface
            .traits
            .iter()
            .map(|(name, signature)| (resolved.name.as_str(), name.as_str(), signature));
        let imported_traits = resolved.imported_traits.values().filter_map(|import| {
            let provider = resolved.interface_map.get(&import.source_module)?;
            Some((
                import.source_module.as_str(),
                import.source_name.as_str(),
                provider.traits.get(&import.source_name)?,
            ))
        });
        let visible_traits = local_traits
            .chain(imported_traits)
            .filter(|(_, _, signature)| {
                signature
                    .methods
                    .iter()
                    .any(|(name, method)| receivers.contains(&(name.clone(), method.params.len())))
            })
            .map(|(owner, name, _)| {
                (
                    owner,
                    name,
                    crate::terlan_hir::public_type_path(owner, name),
                )
            })
            .collect::<Vec<_>>();
        for interface in resolved.interface_map.values() {
            // Declared receiver methods follow the same import scope as
            // receiver dispatch. Unrelated visible interfaces are not runtime
            // dependencies merely because a method name and arity coincide.
            let declared_method = (imported_modules.contains(interface.module.as_str())
                || interface.module.starts_with("std.core."))
                && interface
                    .functions
                    .values()
                    .chain(interface.function_overloads.values().flatten())
                    .any(|function| {
                        function.public
                            && function.receiver_method
                            && receivers.contains(&(function.name.clone(), function.params.len()))
                    });
            // Interface visibility is typechecking evidence, not executable
            // reachability. Retain a deferred trait implementation only when
            // source imports its provider. Checked concrete calls already
            // carry their exact provider as a qualified CoreIR call.
            let trait_method = imported_modules.contains(interface.module.as_str())
                && interface
                    .trait_conformances
                    .iter()
                    .filter(|conformance| conformance.public && !conformance.is_negative)
                    .filter_map(|conformance| {
                        parse_trait_instance_from_text(&conformance.trait_ref)
                    })
                    .any(|instance| {
                        visible_traits.iter().any(|(owner, name, canonical)| {
                            (interface.module == *owner && instance.name == *name)
                                || instance.name == *canonical
                        })
                    });
            if declared_method || trait_method {
                providers.insert(interface.module.clone());
            }
        }
    }
    providers.remove(&core.module);
    merge_core_imports(
        &mut core.imports,
        providers
            .into_iter()
            .map(|module| CoreImport {
                module,
                kind: CoreImportKind::Module,
            })
            .collect(),
    );
}

#[cfg(test)]
#[path = "implementation_dependencies_test.rs"]
mod tests;
