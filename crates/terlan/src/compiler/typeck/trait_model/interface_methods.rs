//! Resolve public trait implementations supplied by other modules.

use std::collections::{HashMap, HashSet};

use crate::terlan_hir::ResolvedModule;

use super::{
    collect_trait_method_candidates, parse_trait_instance_from_text,
    qualify_interface_trait_type_args, qualify_interface_trait_type_text, ParsedTraitImpl,
    ParsedTraitSignature, ResolvedTraitMethod, TraitMethodProvider, TraitMethodSignature,
};

/// Registers imported interface conformances as trait dispatch candidates.
///
/// Inputs:
/// - `resolved`: resolved module carrying selected trait imports and provider
///   interfaces.
/// - `methods`: dispatch candidate map to extend.
/// - `trait_signatures`: known local/imported trait signatures, keyed by local
///   trait name.
/// - `alias_names`: type names visible to type-expression parsing.
/// - `inheritance_cache`: inherited trait method cache shared with other
///   conformance candidate collectors.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Reads public conformances from every loaded provider interface, keeps only
///   facts for selected imported traits, rewrites the trait head to the local
///   import name, and reuses the existing candidate specialization machinery.
pub(super) fn collect_imported_interface_trait_method_calls(
    resolved: &ResolvedModule,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for imported in resolved.imported_traits.values() {
        let canonical_trait =
            crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name);
        for (provider_module, interface) in &resolved.interface_map {
            // Project checks may supply the current module's public interface.
            // Its implementations were already collected from source above.
            // Reimporting an expanded union alias creates a second candidate.
            if provider_module == &resolved.name {
                continue;
            }
            for conformance in &interface.trait_conformances {
                if !conformance.public || conformance.is_negative {
                    continue;
                }
                let Some(mut implemented_trait) =
                    parse_trait_instance_from_text(&conformance.trait_ref)
                else {
                    continue;
                };
                let provider_local_trait = provider_module == &imported.source_module
                    && implemented_trait.name == imported.source_name;
                if !provider_local_trait && implemented_trait.name != canonical_trait {
                    continue;
                }
                implemented_trait.name = imported.local_name.clone();
                implemented_trait.type_args = qualify_interface_trait_type_args(
                    &implemented_trait.type_args,
                    &conformance.generic_params,
                    interface,
                    &resolved.interface_map,
                );
                let for_type = qualify_interface_trait_type_text(
                    &conformance.for_type,
                    &conformance.generic_params,
                    interface,
                    &resolved.interface_map,
                )
                .unwrap_or_else(|| conformance.for_type.clone());
                collect_trait_method_candidates(
                    methods,
                    &ParsedTraitImpl {
                        target: implemented_trait,
                        generic_params: conformance.generic_params.clone(),
                        for_type: Some(for_type),
                        methods: Vec::new(),
                    },
                    TraitMethodProvider {
                        module: provider_module,
                        trait_name: &canonical_trait,
                    },
                    &imported.local_name,
                    trait_signatures,
                    alias_names,
                    inheritance_cache,
                );
            }
        }
    }
}
