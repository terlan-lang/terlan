use std::collections::{HashMap, HashSet};

use crate::terlan_hir::ResolvedModule;
use crate::terlan_syntax::{span::Span, SyntaxDeclarationPayload, SyntaxModuleOutput};

use super::{
    imported_type_names_for_module, imported_type_text_refs, normalize_type_param_name,
    parse_generic_bounds, parse_structural_implication_bounds, parse_type_expr,
    substitute_type_vars, syntax_declared_implements, syntax_trait_impl_to_parsed, FunctionScheme,
    Type,
};

mod interface_methods;
use interface_methods::collect_imported_interface_trait_method_calls;
mod interface_qualification;
pub(super) use interface_qualification::{
    qualify_interface_trait_type_args, qualify_interface_trait_type_text,
};
mod imported_signatures;
use imported_signatures::collect_imported_trait_signatures;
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
    pub(super) receiver_position: Option<usize>,
    /// Binder names belong to this impl declaration, independently of call-site IDs.
    pub(super) impl_binders: std::sync::Arc<HashMap<usize, String>>,
    pub(super) has_receiver: bool,
    /// Keep the inherited receiver contract alongside its specialized scheme.
    pub(super) mutable_receiver: bool,
    pub(super) inherited_from: Option<String>,
    /// Canonical trait identity used by NativeIR overload selection.
    pub(super) dispatch_trait_name: String,
    /// Module that owns the executable implementation selected by checking.
    pub(super) provider_module: String,
}

#[derive(Clone, Copy)]
struct TraitMethodProvider<'a> {
    module: &'a str,
    trait_name: &'a str,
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
    /// Canonical declaration retained when a child specializes this method.
    pub(super) declared_by: String,
    pub(super) has_receiver: bool,
    pub(super) generic_params: Vec<String>,
    pub(super) params: Vec<TraitMethodParamSignature>,
    pub(super) return_type: String,
    pub(super) generic_bounds: Vec<String>,
    pub(super) has_default: bool,
    pub(super) pure: bool,
}

impl TraitMethodSignature {
    pub(super) fn mutable_receiver(&self) -> bool {
        self.has_receiver && self.params.first().is_some_and(|p| p.is_mutable)
    }

    pub(super) fn receiver_annotation(&self) -> Option<&str> {
        self.params
            .first()
            .filter(|_| self.has_receiver)
            .map(|p| p.ty.as_str())
    }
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
    pub(super) name: String,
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
    pub(super) generic_params: Vec<String>,
    pub(super) generic_bounds: Vec<String>,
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
                    declared_by: crate::terlan_hir::public_type_path(&resolved.name, name),
                    has_receiver: method.has_receiver,
                    generic_params: method.generic_params.clone(),
                    params: method
                        .params
                        .iter()
                        .map(|param| TraitMethodParamSignature {
                            name: param.name.clone(),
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
            // Imported parents retain their own binders in their interfaces.
            // Rebase each edge before merging or caching the child's surface.
            let parent = &signatures[&super_trait.name];
            for (name, mut method) in parent_methods {
                if signature.methods.contains_key(&name) {
                    continue;
                }
                let mut bindings = parent
                    .type_params
                    .iter()
                    .zip(&super_trait.type_args)
                    .map(|(param, arg)| (normalize_type_param_name(param), arg.clone()))
                    .collect();
                crate::terlan_hir::avoid_trait_capture(
                    &signature.type_params,
                    &mut method.generic_params,
                    &mut bindings,
                );
                let bind = |text: &str| {
                    crate::terlan_hir::qualify_syntax_type_text_with_binders(
                        text,
                        &bindings,
                        &method.generic_params,
                    )
                };
                for param in &mut method.params {
                    param.ty = bind(&param.ty);
                }
                method.return_type = bind(&method.return_type);
                for bound in &mut method.generic_bounds {
                    *bound = bind(bound);
                }
                methods.insert(name, method);
            }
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
        resolved,
        &mut methods,
        trait_signatures,
        alias_names,
        &imported_type_refs,
        &mut inheritance_cache,
    );
    collect_syntax_explicit_trait_method_calls(
        module,
        resolved,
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
    methods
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
    resolved: &ResolvedModule,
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
            let dispatch_trait_name =
                trait_provider_path(&trait_name, &module.module_name, &resolved.imported_traits);
            let mut synthesized = HashMap::new();
            collect_trait_method_candidates(
                &mut synthesized,
                &ParsedTraitImpl {
                    target: implemented_trait,
                    generic_params: type_params.to_vec(),
                    for_type: None,
                    methods: Vec::new(),
                },
                TraitMethodProvider {
                    module: &module.module_name,
                    trait_name: &dispatch_trait_name,
                },
                &trait_name,
                trait_signatures,
                alias_names,
                inheritance_cache,
            );

            for (key, candidates) in synthesized {
                let existing = methods.entry(key).or_default();
                for method in candidates {
                    if !existing.iter().any(|existing| {
                        existing.impl_type_args == method.impl_type_args
                            && existing.provider_module == method.provider_module
                    }) {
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
    resolved: &ResolvedModule,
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
        let dispatch_trait_name =
            trait_provider_path(&trait_name, &module.module_name, &resolved.imported_traits);
        let mut synthesized = HashMap::new();
        collect_trait_method_candidates(
            &mut synthesized,
            &impl_decl,
            TraitMethodProvider {
                module: &module.module_name,
                trait_name: &dispatch_trait_name,
            },
            &trait_name,
            trait_signatures,
            alias_names,
            inheritance_cache,
        );

        for (key, candidates) in synthesized {
            let existing = methods.entry(key).or_default();
            for method in candidates {
                if !existing.iter().any(|existing| {
                    existing.impl_type_args == method.impl_type_args
                        && existing.provider_module == method.provider_module
                }) {
                    existing.push(method);
                }
            }
        }
    }
}

/// Keep the same declaration identity at bound checking, Core conversion
/// and receiver dispatch, including renamed imports and primary traits.
pub(super) fn trait_provider_path(
    name: &str,
    module: &str,
    imports: &HashMap<String, crate::terlan_hir::ImportedItem>,
) -> String {
    if let Some(item) = imports.get(name) {
        crate::terlan_hir::public_type_path(&item.source_module, &item.source_name)
    } else if name.contains('.') {
        name.to_owned()
    } else {
        crate::terlan_hir::public_type_path(module, name)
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
    provider: TraitMethodProvider<'_>,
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

    let impl_binders = std::sync::Arc::new(
        arg_vars
            .iter()
            .map(|(name, id)| (*id, name.clone()))
            .collect::<HashMap<_, _>>(),
    );

    let inherited_methods = collect_trait_methods_with_inheritance(
        trait_signatures,
        trait_name,
        inheritance_cache,
        &mut HashSet::new(),
    )
    .unwrap_or_default();

    let receiver_position = crate::terlan_hir::receiver_position(
        &trait_signature.type_params,
        inherited_methods
            .values()
            .filter(|method| method.has_receiver)
            .map(|method| {
                (
                    method.params.first().map_or("", |param| param.ty.as_str()),
                    method.generic_params.as_slice(),
                )
            }),
    );
    for (method_name, method_sig) in &inherited_methods {
        let Some(mut method) = specialize_trait_method(
            trait_signature,
            method_sig,
            &impl_type_args,
            alias_names,
            next_arg_var,
        ) else {
            continue;
        };
        let Some(structural_bounds) =
            parse_structural_implication_bounds(&impl_decl.generic_params, &arg_vars, alias_names)
        else {
            continue;
        };
        method.scheme.bounds.extend(structural_bounds);
        let Some(specialized) = method.provider_scheme(&impl_binders, method_sig.has_receiver)
        else {
            continue;
        };

        methods
            .entry((trait_name.to_string(), method_name.clone()))
            .or_default()
            .push(ResolvedTraitMethod {
                scheme: specialized,
                impl_type_args: impl_type_args.clone(),
                receiver_position,
                impl_binders: impl_binders.clone(),
                has_receiver: method_sig.has_receiver,
                mutable_receiver: method_sig.mutable_receiver(),
                inherited_from: (method_sig.declared_by != provider.trait_name)
                    .then(|| method_sig.declared_by.clone()),
                dispatch_trait_name: provider.trait_name.to_string(),
                provider_module: provider.module.to_string(),
            });
    }
}

pub(super) struct SpecializedMethod {
    pub(super) scheme: FunctionScheme,
    pub(super) variables: std::ops::Range<usize>,
    names: HashMap<String, usize>,
}

impl SpecializedMethod {
    /// A concrete provider is instantiated again at every call. Trait
    /// substitution has already consumed the owner's slots. Rebuild the
    /// declaration prefix from implicit receiver variables and the method's
    /// own binders, including ones absent from the exposed signature.
    fn provider_scheme(
        self,
        implementation: &HashMap<usize, String>,
        receiver: bool,
    ) -> Option<FunctionScheme> {
        let mut implicit = Vec::new();
        if let Some(owner) = self.scheme.params.first().filter(|_| receiver) {
            super::collect_type_vars_in_order(owner, &mut implicit);
            implicit.retain(|id| !self.variables.contains(id));
        }
        let mut names = Vec::new();
        for id in &implicit {
            let name = implementation.get(id).or_else(|| {
                self.names
                    .iter()
                    .find_map(|(name, var)| (var == id).then_some(name))
            })?;
            names.push(name.clone());
        }
        let mut slots = implicit
            .into_iter()
            .chain(self.variables)
            .enumerate()
            .map(|(slot, id)| (id, slot))
            .collect::<HashMap<_, _>>();
        let mut scheme = super::remap_function_slots(&self.scheme, slots.len(), &mut slots);
        names.append(&mut scheme.generic_params);
        scheme.generic_params = names;
        Some(scheme)
    }
}

/// Provider declarations and active bounds use the same method scheme.
/// Allocate the signature outside its caller, then substitute only the trait
/// parameters. Each method retains its own independent generic arguments.
pub(super) fn specialize_trait_method(
    signature: &ParsedTraitSignature,
    method: &TraitMethodSignature,
    arguments: &[Type],
    aliases: &HashSet<String>,
    mut next: usize,
) -> Option<SpecializedMethod> {
    if signature.type_params.len() != arguments.len() {
        return None;
    }
    let mut vars = HashMap::new();
    let mut substitution = HashMap::new();
    for (name, argument) in signature.type_params.iter().zip(arguments) {
        vars.insert(normalize_type_param_name(name), next);
        substitution.insert(next, argument.clone());
        next += 1;
    }
    let first = next;
    for name in &method.generic_params {
        vars.insert(normalize_type_param_name(name), next);
        next += 1;
    }
    let method_variables = first..next;
    let mut parse = |text: &str| {
        let ty = parse_type_expr(text, aliases, &mut vars, &mut next)?;
        Some(substitute_type_vars(&ty, &substitution))
    };
    let params = method
        .params
        .iter()
        .map(|param| parse(&param.ty))
        .collect::<Option<Vec<_>>>()?;
    let ret = parse(&method.return_type)?;
    let mut bounds = parse_generic_bounds(&method.generic_bounds, &vars, aliases)?;
    for arg in bounds.iter_mut().flat_map(|bound| &mut bound.trait_args) {
        *arg = substitute_type_vars(arg, &substitution);
    }
    Some(SpecializedMethod {
        scheme: FunctionScheme {
            skip_inference: Vec::new(),
            params,
            ret,
            generic_params: method.generic_params.clone(),
            bounds,
        },
        variables: method_variables,
        names: vars,
    })
}
