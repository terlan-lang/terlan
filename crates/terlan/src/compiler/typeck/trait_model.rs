use std::collections::{HashMap, HashSet};

use crate::terlan_hir::{ModuleInterface, ResolvedModule};
use crate::terlan_syntax::{span::Span, SyntaxDeclarationPayload, SyntaxModuleOutput};

use super::{
    imported_type_names_for_module, imported_type_text_refs, normalize_type_param_name,
    parse_generic_bounds, parse_structural_implication_bounds, parse_type_expr,
    substitute_type_vars, syntax_declared_implements, syntax_trait_impl_to_parsed, FunctionBound,
    FunctionScheme, Type,
};

mod interface_qualification;
pub(super) use interface_qualification::{
    qualify_interface_trait_type_args, qualify_interface_trait_type_text,
};
mod text;
pub(super) use text::{
    normalize_trait_type_text, parse_trait_instance_from_text, specialize_trait_type_text,
    trait_instance_key, trait_type_text_equal, ParsedTraitInstance,
};

/// Parsed trait declaration surface visible to type checking.
///
/// Inputs:
/// - Local trait declarations and imported trait interface metadata.
///
/// Output:
/// - Normalized trait parameter, method, and inheritance shape.
///
/// Transformation:
/// - Converts syntax/interface text into a lookup-ready model while preserving
///   method defaults and super trait references.
#[derive(Debug, Clone)]
pub(super) struct ParsedTraitSignature {
    pub(super) type_params: Vec<String>,
    pub(super) methods: HashMap<String, TraitMethodSignature>,
    pub(super) super_traits: Vec<String>,
}

/// Resolved trait method implementation candidate.
///
/// Inputs:
/// - Declared or explicit trait implementation method plus resolved type args.
///
/// Output:
/// - Callable function scheme paired with implementation type arguments.
///
/// Transformation:
/// - Binds generic implementation context to the method shape used by
///   expression dispatch.
#[derive(Debug, Clone)]
pub(super) struct ResolvedTraitMethod {
    pub(super) scheme: FunctionScheme,
    pub(super) impl_type_args: Vec<Type>,
    pub(super) has_receiver: bool,
}

/// Method requirement declared by a trait.
///
/// Inputs:
/// - Trait method syntax or imported interface method metadata.
///
/// Output:
/// - Parameter, return, generic-bound, and default-method metadata.
///
/// Transformation:
/// - Normalizes source-level type text into the comparable trait signature
///   format used for conformance checks.
#[derive(Debug, Clone)]
pub(super) struct TraitMethodSignature {
    pub(super) has_receiver: bool,
    pub(super) generic_params: Vec<String>,
    pub(super) params: Vec<TraitMethodParamSignature>,
    pub(super) return_type: String,
    pub(super) generic_bounds: Vec<String>,
    pub(super) has_default: bool,
    pub(super) pure: bool,
}

/// Trait method parameter requirement.
///
/// Inputs:
/// - One trait method parameter annotation and mutability marker.
///
/// Output:
/// - Normalized parameter type text and mutable receiver/argument flag.
///
/// Transformation:
/// - Keeps mutability explicit so trait conformance can validate mutable
///   receiver methods.
#[derive(Debug, Clone)]
pub(super) struct TraitMethodParamSignature {
    pub(super) ty: String,
    pub(super) is_mutable: bool,
}

/// Parsed explicit trait implementation declaration.
///
/// Inputs:
/// - `impl Trait[...] for Type` syntax-output declaration.
///
/// Output:
/// - Target trait instance, optional `for` type, and implemented methods.
///
/// Transformation:
/// - Converts implementation syntax into a compact semantic shape before
///   coherence and signature validation.
#[derive(Debug, Clone)]
pub(super) struct ParsedTraitImpl {
    pub(super) target: ParsedTraitInstance,
    pub(super) generic_params: Vec<String>,
    pub(super) for_type: Option<String>,
    pub(super) methods: Vec<ParsedMethodSignature>,
}

/// Parsed method signature inside an explicit trait implementation.
///
/// Inputs:
/// - Implementation method syntax-output declaration.
///
/// Output:
/// - Method name, parameter type text, mutability markers, return type, and
///   diagnostic span.
///
/// Transformation:
/// - Captures the implementation method surface used for trait signature
///   matching without retaining the method body.
#[derive(Debug, Clone)]
pub(super) struct ParsedMethodSignature {
    pub(super) name: String,
    pub(super) has_receiver: bool,
    pub(super) params: Vec<String>,
    pub(super) mutable_params: Vec<bool>,
    pub(super) return_type: String,
    pub(super) span: Span,
}

/// Collects visible trait signatures from imports and local declarations.
///
/// Inputs:
/// - `module`: syntax-output module containing local trait declarations.
/// - `resolved`: resolved module with imported trait interfaces.
///
/// Output:
/// - Trait signatures keyed by the local trait name visible in this module.
///
/// Transformation:
/// - Starts with selected imported trait signatures, then overlays local trait
///   declarations using normalized type text and default-method metadata.
pub(super) fn collect_syntax_trait_signatures(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> HashMap<String, ParsedTraitSignature> {
    let mut traits = collect_imported_trait_signatures(resolved);
    let imported_type_refs =
        imported_type_text_refs(&imported_type_names_for_module(module, resolved));

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Trait {
            name,
            params,
            super_traits,
            methods,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        let mut method_signatures = HashMap::new();
        for method in methods {
            let binders = params
                .iter()
                .chain(method.generic_params.iter())
                .cloned()
                .collect::<Vec<_>>();
            method_signatures.insert(
                method.name.clone(),
                TraitMethodSignature {
                    has_receiver: method.has_receiver,
                    generic_params: method.generic_params.clone(),
                    params: method
                        .params
                        .iter()
                        .map(|param| TraitMethodParamSignature {
                            ty: normalize_trait_type_text(
                                &crate::terlan_hir::qualify_syntax_type_text_with_binders(
                                    &param.annotation.text,
                                    &imported_type_refs,
                                    &binders,
                                ),
                            ),
                            is_mutable: param.is_mutable,
                        })
                        .collect(),
                    return_type: normalize_trait_type_text(
                        &crate::terlan_hir::qualify_syntax_type_text_with_binders(
                            &method.return_type.text,
                            &imported_type_refs,
                            &binders,
                        ),
                    ),
                    generic_bounds: method
                        .generic_bounds
                        .iter()
                        .map(|bound| {
                            crate::terlan_hir::qualify_syntax_type_text_with_binders(
                                bound,
                                &imported_type_refs,
                                &binders,
                            )
                        })
                        .collect(),
                    has_default: method.default_body.is_some(),
                    pure: method.is_pure,
                },
            );
        }

        traits.insert(
            name.clone(),
            ParsedTraitSignature {
                type_params: params.clone(),
                methods: method_signatures,
                super_traits: super_traits
                    .iter()
                    .map(|super_trait| {
                        crate::terlan_hir::qualify_syntax_type_text_with_binders(
                            super_trait,
                            &imported_type_refs,
                            params,
                        )
                    })
                    .collect(),
            },
        );
    }

    traits
}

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
fn collect_imported_trait_signatures(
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
                has_receiver: method_signature.has_receiver,
                generic_params: method_signature.generic_params.clone(),
                params: method_signature
                    .params
                    .iter()
                    .map(|param| TraitMethodParamSignature {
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

/// Collects all methods required by a trait and its super traits.
///
/// Inputs:
/// - `signatures`: visible trait signatures.
/// - `trait_name`: trait whose inherited method surface should be collected.
/// - `cache`: shared inheritance cache.
/// - `visiting`: active recursion stack for cycle detection.
///
/// Output:
/// - Method map for the trait including inherited defaults and requirements.
/// - `None` when inheritance cycles are detected or the trait is unknown.
///
/// Transformation:
/// - Recursively walks super trait references, merges parent methods first, and
///   overlays direct methods from the requested trait.
pub(super) fn collect_trait_methods_with_inheritance(
    signatures: &HashMap<String, ParsedTraitSignature>,
    trait_name: &str,
    cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
    visiting: &mut HashSet<String>,
) -> Option<HashMap<String, TraitMethodSignature>> {
    if let Some(cached) = cache.get(trait_name) {
        return cached.clone();
    }

    if !visiting.insert(trait_name.to_string()) {
        cache.insert(trait_name.to_string(), None);
        return None;
    }

    let signature = signatures.get(trait_name)?;
    let mut methods = HashMap::new();

    for super_trait_text in &signature.super_traits {
        let Some(super_trait) = parse_trait_instance_from_text(super_trait_text) else {
            continue;
        };

        if let Some(parent_methods) =
            collect_trait_methods_with_inheritance(signatures, &super_trait.name, cache, visiting)
        {
            methods.extend(parent_methods);
        }
    }

    for (name, method) in &signature.methods {
        methods.insert(name.clone(), method.clone());
    }

    visiting.remove(trait_name);
    let methods = Some(methods);
    cache.insert(trait_name.to_string(), methods.clone());
    methods
}

/// Collects visible trait method dispatch candidates.
///
/// Inputs:
/// - `module`: syntax-output module containing local conformance declarations.
/// - `alias_names`: visible type names for type-expression parsing.
/// - `trait_signatures`: visible trait signatures.
/// - `resolved`: resolved module with imported interface conformances.
///
/// Output:
/// - Dispatch candidates keyed by `(trait_name, method_name)`.
///
/// Transformation:
/// - Seeds every visible trait method key, then adds declaration-site,
///   explicit-impl, and imported interface conformance candidates.
pub(super) fn collect_syntax_trait_method_calls(
    module: &SyntaxModuleOutput,
    alias_names: &HashSet<String>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    resolved: &ResolvedModule,
) -> HashMap<(String, String), Vec<ResolvedTraitMethod>> {
    let mut methods: HashMap<(String, String), Vec<ResolvedTraitMethod>> = HashMap::new();
    let mut inheritance_cache: HashMap<String, Option<HashMap<String, TraitMethodSignature>>> =
        HashMap::new();
    let imported_type_refs =
        imported_type_text_refs(&imported_type_names_for_module(module, resolved));

    seed_syntax_trait_method_call_keys(trait_signatures, &mut methods, &mut inheritance_cache);
    collect_syntax_declared_implements_trait_method_calls(
        module,
        &mut methods,
        trait_signatures,
        alias_names,
        &imported_type_refs,
        &mut inheritance_cache,
    );
    collect_syntax_explicit_trait_method_calls(
        module,
        &mut methods,
        trait_signatures,
        alias_names,
        &imported_type_refs,
        &mut inheritance_cache,
    );
    collect_imported_interface_trait_method_calls(
        resolved,
        &mut methods,
        trait_signatures,
        alias_names,
        &mut inheritance_cache,
    );
    collect_implicit_receiver_trait_method_calls(
        resolved,
        &mut methods,
        trait_signatures,
        alias_names,
        &mut inheritance_cache,
    );
    collect_imported_index_trait_method_calls(
        resolved,
        &mut methods,
        trait_signatures,
        alias_names,
        &mut inheritance_cache,
    );

    methods
}

/// Registers receiver-capable conformances under canonical trait identities.
/// This makes `value.method(...)` depend on the receiver type and its public
/// conformance rather than on whether source imported the trait name.
fn collect_implicit_receiver_trait_method_calls(
    resolved: &ResolvedModule,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for trait_interface in resolved.interface_map.values() {
        for (trait_name, interface_signature) in &trait_interface.traits {
            if !interface_signature
                .methods
                .values()
                .any(|method| method.has_receiver)
            {
                continue;
            }
            let canonical_trait =
                crate::terlan_hir::public_type_path(&trait_interface.module, trait_name);
            for (provider_module, provider_interface) in &resolved.interface_map {
                for conformance in &provider_interface.trait_conformances {
                    if !conformance.public || conformance.is_negative {
                        continue;
                    }
                    let Some(mut implemented_trait) =
                        parse_trait_instance_from_text(&conformance.trait_ref)
                    else {
                        continue;
                    };
                    let provider_local_trait = provider_module == &trait_interface.module
                        && implemented_trait.name == *trait_name;
                    if !provider_local_trait && implemented_trait.name != canonical_trait {
                        continue;
                    }
                    implemented_trait.name = canonical_trait.clone();
                    implemented_trait.type_args = qualify_interface_trait_type_args(
                        &implemented_trait.type_args,
                        &conformance.generic_params,
                        provider_interface,
                        &resolved.interface_map,
                    );
                    let for_type = qualify_interface_trait_type_text(
                        &conformance.for_type,
                        &conformance.generic_params,
                        provider_interface,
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
                        &canonical_trait,
                        trait_signatures,
                        alias_names,
                        inheritance_cache,
                    );
                }
            }
        }
    }
}

/// Registers the implementation facts required by bracket syntax.
///
/// Bracket reads and writes are language syntax, so callers must not need to
/// import the backing `IndexGet` or `IndexSet` trait explicitly. Loading a
/// collection provider is sufficient to make its public implementation facts
/// available, just as loading its ordinary receiver methods is sufficient.
fn collect_imported_index_trait_method_calls(
    resolved: &ResolvedModule,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for interface in resolved.interface_map.values() {
        for conformance in &interface.trait_conformances {
            if !conformance.public || conformance.is_negative {
                continue;
            }
            let Some(mut implemented_trait) =
                parse_trait_instance_from_text(&conformance.trait_ref)
            else {
                continue;
            };
            let short_name = implemented_trait
                .name
                .rsplit('.')
                .next()
                .unwrap_or(&implemented_trait.name)
                .to_string();
            if !matches!(short_name.as_str(), "IndexGet" | "IndexSet") {
                continue;
            }
            let trait_name = if trait_signatures.contains_key(&implemented_trait.name) {
                implemented_trait.name.clone()
            } else if trait_signatures.contains_key(&short_name) {
                short_name
            } else {
                continue;
            };
            implemented_trait.name = trait_name.clone();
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
            let mut synthesized = HashMap::new();
            collect_trait_method_candidates(
                &mut synthesized,
                &ParsedTraitImpl {
                    target: implemented_trait,
                    generic_params: conformance.generic_params.clone(),
                    for_type: Some(for_type),
                    methods: Vec::new(),
                },
                &trait_name,
                trait_signatures,
                alias_names,
                inheritance_cache,
            );
            for (key, candidates) in synthesized {
                let existing = methods.entry(key).or_default();
                for candidate in candidates {
                    if !existing
                        .iter()
                        .any(|current| current.impl_type_args == candidate.impl_type_args)
                    {
                        existing.push(candidate);
                    }
                }
            }
        }
    }
}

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
fn collect_imported_interface_trait_method_calls(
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
                    &imported.local_name,
                    trait_signatures,
                    alias_names,
                    inheritance_cache,
                );
            }
        }
    }
}

/// Seeds trait method lookup keys before concrete impl candidates are added.
///
/// Inputs:
/// - `trait_signatures`: known local/imported trait signatures.
/// - `methods`: dispatch candidate map to initialize.
/// - `inheritance_cache`: inherited trait method cache shared with candidate
///   collection.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Inserts an empty candidate list for every visible trait method. This lets
///   trait-call inference distinguish “known trait method with no impl” from
///   ordinary remote calls and emit a conformance diagnostic instead of falling
///   through as dynamic.
fn seed_syntax_trait_method_call_keys(
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for trait_name in trait_signatures.keys() {
        let inherited_methods = collect_trait_methods_with_inheritance(
            trait_signatures,
            trait_name,
            inheritance_cache,
            &mut HashSet::new(),
        )
        .unwrap_or_default();

        for method_name in inherited_methods.keys() {
            methods
                .entry((trait_name.clone(), method_name.clone()))
                .or_default();
        }
    }
}

/// Registers declaration-site `implements` entries as trait dispatch candidates.
///
/// Inputs:
/// - `module`: syntax-output module containing type or struct declarations
///   with `implements` clauses.
/// - `methods`: dispatch candidate map to extend.
/// - `trait_signatures`: known local/imported trait signatures.
/// - `alias_names`: type names visible to type-expression parsing.
/// - `inheritance_cache`: inherited trait method cache shared with candidate
///   collection.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Converts each declaration-site conformance into the same specialized
///   trait method candidates used by trait-call inference. Receiver-method
///   conformance is validated separately; this function only exposes the
///   declared conformance to type inference.
fn collect_syntax_declared_implements_trait_method_calls(
    module: &SyntaxModuleOutput,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    imported_type_refs: &HashMap<String, String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for declaration in &module.declarations {
        let Some((_type_name, type_params, implements)) = syntax_declared_implements(declaration)
        else {
            continue;
        };

        for trait_ref in implements {
            let qualified_trait_ref = crate::terlan_hir::qualify_syntax_type_text_with_binders(
                &trait_ref.text,
                imported_type_refs,
                type_params,
            );
            let Some(implemented_trait) = parse_trait_instance_from_text(&qualified_trait_ref)
            else {
                continue;
            };
            let trait_name = implemented_trait.name.clone();
            let mut synthesized = HashMap::new();
            collect_trait_method_candidates(
                &mut synthesized,
                &ParsedTraitImpl {
                    target: implemented_trait,
                    generic_params: type_params.to_vec(),
                    for_type: None,
                    methods: Vec::new(),
                },
                &trait_name,
                trait_signatures,
                alias_names,
                inheritance_cache,
            );

            for (key, candidates) in synthesized {
                let existing = methods.entry(key).or_default();
                for method in candidates {
                    if !existing
                        .iter()
                        .any(|existing| existing.impl_type_args == method.impl_type_args)
                    {
                        existing.push(method);
                    }
                }
            }
        }
    }
}

/// Registers explicit adapter impls as trait method dispatch candidates.
///
/// Inputs:
/// - `module`: syntax-output module containing structured trait impl
///   declarations.
/// - `methods`: dispatch candidate map to extend.
/// - `trait_signatures`: known local/imported trait signatures.
/// - `alias_names`: type names visible to type-expression parsing.
/// - `inheritance_cache`: inherited trait method cache shared with other
///   conformance candidate collectors.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Converts each `impl TraitRef for Type` declaration into the same
///   `ResolvedTraitMethod` candidates used by trait-call inference. The
///   structured path reads syntax output directly and does not reparse raw
///   source blocks.
fn collect_syntax_explicit_trait_method_calls(
    module: &SyntaxModuleOutput,
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    imported_type_refs: &HashMap<String, String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::TraitImpl {
            is_negative: false, ..
        } = &declaration.payload
        else {
            continue;
        };
        let Some(impl_decl) = syntax_trait_impl_to_parsed(declaration, imported_type_refs) else {
            continue;
        };
        let trait_name = impl_decl.target.name.clone();
        let mut synthesized = HashMap::new();
        collect_trait_method_candidates(
            &mut synthesized,
            &impl_decl,
            &trait_name,
            trait_signatures,
            alias_names,
            inheritance_cache,
        );

        for (key, candidates) in synthesized {
            let existing = methods.entry(key).or_default();
            for method in candidates {
                if !existing
                    .iter()
                    .any(|existing| existing.impl_type_args == method.impl_type_args)
                {
                    existing.push(method);
                }
            }
        }
    }
}

/// Adds trait method candidates for one conformance declaration.
///
/// Inputs:
/// - `methods`: dispatch candidate map to extend.
/// - `impl_decl`: parsed conformance declaration.
/// - `trait_name`: local trait name being implemented.
/// - `trait_signatures`: visible trait signatures.
/// - `alias_names`: visible type names for parsing type expressions.
/// - `inheritance_cache`: inherited method cache.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Parses concrete impl type arguments, specializes inherited method
///   signatures and generic bounds, then stores resolved function schemes as
///   trait dispatch candidates.
fn collect_trait_method_candidates(
    methods: &mut HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    impl_decl: &ParsedTraitImpl,
    trait_name: &str,
    trait_signatures: &HashMap<String, ParsedTraitSignature>,
    alias_names: &HashSet<String>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) {
    let Some(trait_signature) = trait_signatures.get(trait_name) else {
        return;
    };

    if impl_decl.target.type_args.len() != trait_signature.type_params.len() {
        return;
    }

    let mut arg_vars = HashMap::new();
    let mut next_arg_var = 0usize;
    for param in &impl_decl.generic_params {
        arg_vars.insert(normalize_type_param_name(param), next_arg_var);
        next_arg_var += 1;
    }
    let mut impl_type_args = Vec::new();
    let mut parse_ok = true;

    for raw_arg in &impl_decl.target.type_args {
        let parsed = parse_type_expr(raw_arg, alias_names, &mut arg_vars, &mut next_arg_var);
        match parsed {
            Some(parsed) => impl_type_args.push(parsed),
            None => {
                parse_ok = false;
                break;
            }
        }
    }
    if !parse_ok {
        return;
    }

    let inherited_methods = collect_trait_methods_with_inheritance(
        trait_signatures,
        trait_name,
        inheritance_cache,
        &mut HashSet::new(),
    )
    .unwrap_or_default();

    for (method_name, method_sig) in &inherited_methods {
        let mut method_vars = HashMap::new();
        // Implementation arguments and trait signature parameters occupy
        // separate variable namespaces. Reusing zero-based IDs here makes a
        // blanket impl such as `IndexSet[Vector[T], Int, T]` substitute the
        // trait parameter with itself and erase the assigned value to Dynamic.
        let mut next_method_var = next_arg_var;
        for name in &trait_signature.type_params {
            method_vars.insert(normalize_type_param_name(name), next_method_var);
            next_method_var += 1;
        }
        for name in &method_sig.generic_params {
            method_vars.insert(normalize_type_param_name(name), next_method_var);
            next_method_var += 1;
        }

        let parsed_params = method_sig
            .params
            .iter()
            .map(|param| {
                parse_type_expr(
                    &param.ty,
                    alias_names,
                    &mut method_vars,
                    &mut next_method_var,
                )
            })
            .collect::<Option<Vec<_>>>();

        let parsed_return = parse_type_expr(
            &method_sig.return_type,
            alias_names,
            &mut method_vars,
            &mut next_method_var,
        );
        let Some(parsed_return) = parsed_return else {
            continue;
        };
        let Some(parsed_params) = parsed_params else {
            continue;
        };

        let mut substitution = HashMap::new();
        let mut valid = true;
        for (param_name, param_type) in trait_signature
            .type_params
            .iter()
            .zip(impl_type_args.iter())
        {
            if let Some(var_id) = method_vars.get(&normalize_type_param_name(param_name)) {
                substitution.insert(*var_id, param_type.clone());
            } else {
                valid = false;
                break;
            }
        }
        if !valid {
            continue;
        }

        let Some(parsed_bounds) =
            parse_generic_bounds(&method_sig.generic_bounds, &method_vars, alias_names)
        else {
            continue;
        };
        let mut specialized_bounds: Vec<FunctionBound> = parsed_bounds
            .into_iter()
            .map(|bound| FunctionBound {
                trait_name: bound.trait_name,
                trait_args: bound
                    .trait_args
                    .into_iter()
                    .map(|arg| substitute_type_vars(&arg, &substitution))
                    .collect(),
            })
            .collect();
        let Some(structural_bounds) =
            parse_structural_implication_bounds(&impl_decl.generic_params, &arg_vars, alias_names)
        else {
            continue;
        };
        specialized_bounds.extend(structural_bounds);

        let specialized = FunctionScheme {
            skip_inference: Vec::new(),
            params: parsed_params
                .into_iter()
                .map(|param| substitute_type_vars(&param, &substitution))
                .collect(),
            ret: substitute_type_vars(&parsed_return, &substitution),
            generic_params: method_sig.generic_params.clone(),
            bounds: specialized_bounds,
        };

        methods
            .entry((trait_name.to_string(), method_name.clone()))
            .or_default()
            .push(ResolvedTraitMethod {
                scheme: specialized,
                impl_type_args: impl_type_args.clone(),
                has_receiver: method_sig.has_receiver,
            });
    }
}
