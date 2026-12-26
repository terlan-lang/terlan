use std::collections::HashMap;

use crate::terlan_hir::{ModuleInterface, ResolvedModule};

use super::{
    normalize_trait_type_text, ParsedTraitSignature, TraitMethodParamSignature,
    TraitMethodSignature,
};

/// Collects trait signatures selected from imported interfaces.
///
/// Inputs:
/// - `resolved`: resolved module with selected trait imports and provider
///   interfaces.
///
/// Output:
/// - Imported trait signatures keyed by their local import names.
///
/// Transformation:
/// - Reads only explicitly imported trait metadata from provider interfaces and
///   converts the interface signature shape into the local parsed trait model.
pub(super) fn collect_imported_trait_signatures(
    resolved: &ResolvedModule,
) -> HashMap<String, ParsedTraitSignature> {
    let mut traits = HashMap::new();

    // Receiver capabilities travel with their provider interfaces. Canonical
    // entries make them discoverable from the receiver type without requiring
    // a lexical trait import.
    for interface in resolved.interface_map.values() {
        for (name, signature) in &interface.traits {
            let canonical = crate::terlan_hir::public_type_path(&interface.module, name);
            traits
                .entry(canonical)
                .or_insert_with(|| imported_trait_signature(interface, signature));
        }
    }

    for imported in resolved.imported_traits.values() {
        let Some(interface) = resolved.interface_map.get(&imported.source_module) else {
            continue;
        };

        let Some(imported_signature) = interface.traits.get(&imported.source_name) else {
            continue;
        };

        traits.insert(
            imported.local_name.clone(),
            imported_trait_signature(interface, imported_signature),
        );
    }

    // Bracket syntax owns IndexGet/IndexSet dispatch. Their signatures must be
    // available whenever an imported collection provider contributes those
    // conformance facts, even if source code did not explicitly import the
    // implementation-detail traits themselves.
    if let Some(interface) = resolved.interface_map.get("std.collections.Index") {
        for name in ["IndexGet", "IndexSet"] {
            if let Some(signature) = interface.traits.get(name) {
                traits
                    .entry(name.to_string())
                    .or_insert_with(|| imported_trait_signature(interface, signature));
            }
        }
    }

    traits
}

fn imported_trait_signature(
    interface: &ModuleInterface,
    imported_signature: &crate::terlan_hir::TraitSignature,
) -> ParsedTraitSignature {
    let mut methods = HashMap::new();
    for (method_name, method_signature) in &imported_signature.methods {
        // A selected trait must retain its provider's types even when the
        // consumer has not imported those types (or declares a namesake).
        let provider_types = interface
            .public_types
            .iter()
            .chain(interface.opaque_types.iter())
            .map(|name| (name.clone(), format!("{}.{}", interface.module, name)))
            .chain(interface.traits.keys().map(|name| {
                (
                    name.clone(),
                    crate::terlan_hir::public_type_path(&interface.module, name),
                )
            }))
            .collect::<HashMap<_, _>>();
        let binders = imported_signature
            .type_params
            .iter()
            .chain(method_signature.generic_params.iter())
            .cloned()
            .collect::<Vec<_>>();
        methods.insert(
            method_name.clone(),
            TraitMethodSignature {
                declared_by: crate::terlan_hir::public_type_path(
                    &interface.module,
                    &imported_signature.name,
                ),
                has_receiver: method_signature.has_receiver,
                generic_params: method_signature.generic_params.clone(),
                params: method_signature
                    .params
                    .iter()
                    .map(|param| TraitMethodParamSignature {
                        name: param.name.clone(),
                        ty: normalize_trait_type_text(
                            &crate::terlan_hir::qualify_syntax_type_text_with_binders(
                                &param.annotation,
                                &provider_types,
                                &binders,
                            ),
                        ),
                        is_mutable: param.is_mutable,
                    })
                    .collect(),
                return_type: normalize_trait_type_text(
                    &crate::terlan_hir::qualify_syntax_type_text_with_binders(
                        &method_signature.return_type,
                        &provider_types,
                        &binders,
                    ),
                ),
                generic_bounds: method_signature
                    .generic_bounds
                    .iter()
                    .map(|bound| {
                        crate::terlan_hir::qualify_syntax_type_text_with_binders(
                            bound,
                            &provider_types,
                            &binders,
                        )
                    })
                    .collect(),
                has_default: method_signature.has_default,
                pure: method_signature.pure,
            },
        );
    }
    ParsedTraitSignature {
        type_params: imported_signature.type_params.clone(),
        methods,
        super_traits: imported_signature
            .super_traits
            .iter()
            .map(|super_trait| {
                crate::terlan_hir::qualify_syntax_type_text_with_binders(
                    super_trait,
                    &interface
                        .traits
                        .keys()
                        .map(|name| {
                            (
                                name.clone(),
                                crate::terlan_hir::public_type_path(&interface.module, name),
                            )
                        })
                        .collect(),
                    &imported_signature.type_params,
                )
            })
            .collect(),
    }
}
