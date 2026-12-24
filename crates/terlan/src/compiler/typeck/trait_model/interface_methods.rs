//! Resolve public trait implementations supplied by other modules.

use std::collections::{HashMap, HashSet};

use crate::terlan_hir::{
    public_type_path, ModuleInterface, ResolvedModule, TraitConformanceSignature,
};

use super::{
    collect_trait_method_candidates, parse_trait_instance_from_text,
    qualify_interface_trait_type_args, qualify_interface_trait_type_text, ParsedTraitImpl,
    ParsedTraitInstance, ParsedTraitSignature, ResolvedTraitMethod, TraitMethodProvider,
    TraitMethodSignature,
};

struct ProviderImpl<'a> {
    module: &'a str,
    interface: &'a ModuleInterface,
    signature: &'a TraitConformanceSignature,
    target: ParsedTraitInstance,
}

impl ProviderImpl<'_> {
    fn qualified(&self, name: &str, resolved: &ResolvedModule) -> ParsedTraitImpl {
        let params = &self.signature.generic_params;
        let type_args = qualify_interface_trait_type_args(
            &self.target.type_args,
            params,
            self.interface,
            &resolved.interface_map,
        );
        let for_type = qualify_interface_trait_type_text(
            &self.signature.for_type,
            params,
            self.interface,
            &resolved.interface_map,
        )
        .unwrap_or_else(|| self.signature.for_type.clone());
        ParsedTraitImpl {
            target: ParsedTraitInstance {
                name: name.to_owned(),
                type_args,
            },
            generic_params: params.clone(),
            for_type: Some(for_type),
            methods: Vec::new(),
        }
    }
}

/// Parse each public implementation once per module. Preserve provider order
/// within each bucket, including when a provider spells its own trait locally.
#[derive(Default)]
struct Providers<'a> {
    entries: Vec<ProviderImpl<'a>>,
    by_trait: HashMap<String, Vec<usize>>,
}

impl<'a> Providers<'a> {
    fn collect(resolved: &'a ResolvedModule) -> Self {
        let mut providers = Self::default();
        for (module, interface) in resolved.interface_map.iter() {
            // The current module's implementations already came from source.
            if module == &resolved.name {
                continue;
            }
            for signature in &interface.trait_conformances {
                if !signature.public || signature.is_negative {
                    continue;
                }
                let Some(target) = parse_trait_instance_from_text(&signature.trait_ref) else {
                    continue;
                };
                let index = providers.entries.len();
                providers
                    .by_trait
                    .entry(target.name.clone())
                    .or_default()
                    .push(index);
                if !target.name.contains('.') {
                    let local = public_type_path(module, &target.name);
                    if local != target.name {
                        providers.by_trait.entry(local).or_default().push(index);
                    }
                }
                providers.entries.push(ProviderImpl {
                    module,
                    interface,
                    signature,
                    target,
                });
            }
        }
        providers
    }
}

pub(super) fn collect_imported_interface_trait_method_calls(
    resolved: &ResolvedModule,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    let providers = Providers::collect(resolved);
    let mut register = |owner: &str, name: &str, alias: Option<&str>| {
        let canonical = public_type_path(owner, name);
        let Some(indices) = providers.by_trait.get(&canonical) else {
            return;
        };
        let local = alias.unwrap_or(&canonical);
        for &index in indices {
            let provider = &providers.entries[index];
            // A module's primary type and a secondary type in its parent
            // can have the same public path. A short name is owner-local.
            if provider.target.name != canonical
                && !(provider.module == owner && provider.target.name == name)
            {
                continue;
            }
            collect_trait_method_candidates(
                methods,
                &provider.qualified(local, resolved),
                TraitMethodProvider {
                    module: provider.module,
                    trait_name: &canonical,
                },
                local,
                trait_signatures,
                alias_names,
                inheritance_cache,
            );
        }
    };
    for imported in resolved.imported_traits.values() {
        register(
            &imported.source_module,
            &imported.source_name,
            Some(&imported.local_name),
        );
    }
    // Receiver syntax can use a public conformance without importing the trait.
    for interface in resolved.interface_map.values() {
        for (name, signature) in &interface.traits {
            if !signature.super_traits.is_empty()
                || signature.methods.values().any(|method| method.has_receiver)
            {
                register(&interface.module, name, None);
            }
        }
    }
    collect_index_methods(
        &providers,
        resolved,
        methods,
        trait_signatures,
        alias_names,
        inheritance_cache,
    );
}

/// Bracket syntax also accepts a short IndexGet or IndexSet signature.
/// Do not duplicate a candidate already registered through a receiver.
fn collect_index_methods(
    providers: &Providers<'_>,
    resolved: &ResolvedModule,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for provider in &providers.entries {
        let name = provider.target.name.as_str();
        let short = name.rsplit('.').next().unwrap_or(name);
        if !matches!(short, "IndexGet" | "IndexSet") {
            continue;
        }
        let trait_name = if trait_signatures.contains_key(name) {
            name
        } else if trait_signatures.contains_key(short) {
            short
        } else {
            continue;
        };
        let dispatch = if name.contains('.') {
            name.to_owned()
        } else {
            public_type_path(&provider.interface.module, name)
        };
        let mut synthesized = HashMap::new();
        collect_trait_method_candidates(
            &mut synthesized,
            &provider.qualified(trait_name, resolved),
            TraitMethodProvider {
                module: &provider.interface.module,
                trait_name: &dispatch,
            },
            trait_name,
            trait_signatures,
            alias_names,
            inheritance_cache,
        );
        for (key, candidates) in synthesized {
            let existing = methods.entry(key).or_default();
            for candidate in candidates {
                if !existing.iter().any(|current| {
                    current.impl_type_args == candidate.impl_type_args
                        && current.provider_module == candidate.provider_module
                }) {
                    existing.push(candidate);
                }
            }
        }
    }
}
