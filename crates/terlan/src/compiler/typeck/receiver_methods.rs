use super::call_observations::ReceiverOrigin;
use std::collections::{HashMap, HashSet};

mod import_aliases;

use crate::terlan_hir::ResolvedModule;
use crate::terlan_syntax::{
    span::Span, SyntaxDeclarationPayload, SyntaxModuleOutput, SyntaxParamOutput, SyntaxTypeOutput,
};

use super::signature_loading::TypeResolutionEnvironment;
use super::{
    collect_local_syntax_struct_fields, normalize_trait_type_text, source_imported_module_names,
    FunctionScheme, InterfaceSignatureContext, QualifiedTypeName, Type, TypeAlias,
};

/// One immutable interface graph, indexed by provider, exported name,
/// declared arity and overload position. Only provider schemes are shared.
/// Method aliases, defaults, origins and dispatch still belong to each use.
type SchemeSlot = std::sync::OnceLock<Option<FunctionScheme>>;
type Overloads = HashMap<(String, usize), Vec<SchemeSlot>>;
pub(super) struct ReceiverTemplates(HashMap<String, std::sync::OnceLock<Overloads>>);

impl ReceiverTemplates {
    pub(super) fn new(interfaces: &HashMap<String, crate::terlan_hir::ModuleInterface>) -> Self {
        Self(
            interfaces
                .keys()
                .map(|name| (name.clone(), Default::default()))
                .collect(),
        )
    }

    fn provider(&self, interface: &crate::terlan_hir::ModuleInterface) -> Option<&Overloads> {
        Some(self.0.get(&interface.module)?.get_or_init(|| {
            interface
                .function_overloads
                .iter()
                .filter(|(_, group)| {
                    group
                        .iter()
                        .any(|signature| signature.public && signature.receiver_method)
                })
                .map(|(key, group)| {
                    (
                        key.clone(),
                        group.iter().map(|_| SchemeSlot::new()).collect(),
                    )
                })
                .collect()
        }))
    }
}

/// Receiver-method candidate used by expression dispatch.
///
/// Inputs:
/// - Receiver type, callable function scheme, and receiver mutability from
///   local or imported method declarations.
///
/// Output:
/// - Dispatch candidate stored under method name and non-receiver arity.
///
/// Transformation:
/// - Rewrites receiver-first declarations into the call shape needed for
///   `value.method(args...)` type inference.
#[derive(Debug, Clone)]
pub(super) struct ReceiverMethodDispatchSignature {
    /// Index in the checked module. Inherited methods retain the defining body.
    pub(super) local_declaration: Option<usize>,
    pub(super) origin: Option<std::sync::Arc<ReceiverOrigin>>,
    pub(super) imported_from: Option<String>,
    pub(super) source_name: Option<String>,
    pub(super) overload: Option<(usize, String)>,
    pub(super) receiver_name: String,
    pub(super) receiver_type: Type,
    pub(super) scheme: FunctionScheme,
    pub(super) param_names: Vec<String>,
    pub(super) param_defaults: Vec<Option<std::sync::Arc<crate::terlan_syntax::SyntaxExprOutput>>>,
    pub(super) receiver_mutable: bool,
    pub(super) pure: bool,
}

/// Declaration-site receiver-method signature.
///
/// Inputs:
/// - Syntax-output receiver method declaration.
///
/// Output:
/// - Normalized parameter, return, mutability, and source-span metadata.
///
/// Transformation:
/// - Preserves declaration shape for trait conformance and inherited receiver
///   method checks before dispatch candidates are generated.
#[derive(Debug, Clone)]
pub(super) struct ReceiverMethodSignature {
    pub(super) generic_bounds: Vec<String>,
    pub(super) generic_params: Vec<String>,
    pub(super) params: Vec<String>,
    pub(super) param_mutability: Vec<bool>,
    pub(super) return_type: String,
    pub(super) receiver_mutable: bool,
    pub(super) span: Span,
}

/// Collects receiver methods by receiver type and method name.
///
/// Inputs:
/// - `module`: syntax-output module to scan.
///
/// Output:
/// - Map keyed by `(receiver type text, method name)`.
///
/// Transformation:
/// - Converts receiver-method declarations into normalized signature summaries
///   used by declaration-site conformance validation.
pub(super) fn collect_syntax_receiver_method_signatures(
    module: &SyntaxModuleOutput,
) -> HashMap<(String, String), ReceiverMethodSignature> {
    let mut methods = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Method {
            receiver,
            name,
            generic_params,
            generic_bounds,
            params,
            return_type,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        methods.insert(
            (
                normalize_trait_type_text(&receiver.annotation.text),
                name.clone(),
            ),
            ReceiverMethodSignature {
                generic_bounds: generic_bounds.clone(),
                generic_params: generic_params.clone(),
                params: params
                    .iter()
                    .map(|param| normalize_trait_type_text(&param.annotation.text))
                    .collect(),
                param_mutability: params.iter().map(|param| param.is_mutable).collect(),
                return_type: normalize_trait_type_text(&return_type.text),
                receiver_mutable: receiver.is_mutable,
                span: declaration.span.into(),
            },
        );
    }

    extend_receiver_method_signatures_with_local_struct_includes(module, &mut methods);
    methods
}

/// Collects local and imported-inherited receiver-method dispatch signatures.
///
/// Inputs:
/// - `module`: syntax-output module containing receiver methods and struct
///   inclusion clauses.
/// - `resolved`: resolved module context with imported type/interface metadata.
/// - `alias_names`, `imported_type_names`, `imported_type_aliases`, and
///   `local_aliases`: visible type-resolution context.
///
/// Output:
/// - Receiver-method dispatch table including local receiver methods, local
///   inherited receiver methods, and imported parent receiver methods inherited
///   through `struct Child includes ImportedParent`.
///
/// Transformation:
/// - Starts with the local dispatch collector, then reads provider interfaces
///   for explicitly marked receiver methods whose receiver type is an imported
///   included parent. Inherited imported candidates are rewritten to the local
///   child receiver type.
pub(super) fn collect_syntax_receiver_method_dispatch_signatures_with_imports(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    alias_names: &HashSet<String>,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
    imported_type_aliases: &HashMap<String, TypeAlias>,
    local_aliases: &HashMap<String, TypeAlias>,
    templates: Option<&ReceiverTemplates>,
) -> HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>> {
    let mut methods = collect_syntax_receiver_method_dispatch_signatures(
        module,
        alias_names,
        imported_type_names,
        imported_type_aliases,
        local_aliases,
    );
    extend_receiver_method_dispatch_with_imported_receiver_methods(
        module,
        resolved,
        imported_type_aliases,
        templates,
        &mut methods,
    );
    extend_receiver_method_dispatch_with_imported_struct_includes(
        module,
        resolved,
        imported_type_aliases,
        &mut methods,
    );
    methods
}

/// Adds direct imported receiver-method dispatch signatures.
///
/// Inputs:
/// - `resolved`: resolved module context containing imported provider
///   interfaces.
/// - `global_aliases`: imported aliases shared by this module.
/// - `methods`: receiver-method dispatch table to extend.
///
/// Output:
/// - None; `methods` is updated in place.
///
/// Transformation:
/// - Scans loaded provider interfaces for public receiver-method signatures,
///   parses each receiver-first interface signature, removes the receiver from
///   callable parameters, and stores a receiver-specialized dispatch candidate.
///   This makes generated wrapper methods such as `value.set_text(...)`
///   callable from modules that import the wrapper type.
fn extend_receiver_method_dispatch_with_imported_receiver_methods(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    global_aliases: &HashMap<String, TypeAlias>,
    templates: Option<&ReceiverTemplates>,
    methods: &mut HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
) {
    let global_alias_names = std::cell::OnceCell::new();
    let mut imported_modules = source_imported_module_names(module, &resolved.interface_map);
    let source_imports = imported_modules.clone();
    let dependency_modules = imported_modules
        .iter()
        .filter_map(|module| resolved.interface_map.get(module))
        .flat_map(|interface| interface.dependency_modules.iter())
        .filter(|dependency| resolved.interface_map.contains_key(*dependency))
        .cloned()
        .collect::<Vec<_>>();
    imported_modules.extend(dependency_modules);
    let registry = crate::support::js_binding_registry::registry().ok();
    if let Some(registry) = &registry {
        // A generated receiver can return another binding type. Follow the
        // loaded declarations so that its receiver methods work at any depth.
        let mut pending = imported_modules
            .iter()
            .filter(|module| registry.modules.contains_key(*module))
            .cloned()
            .collect::<Vec<_>>();
        while let Some(module) = pending.pop() {
            let Some(interface) = resolved.interface_map.get(&module) else {
                continue;
            };
            for dependency in &interface.dependency_modules {
                if registry.modules.contains_key(dependency)
                    && imported_modules.insert(dependency.clone())
                {
                    pending.push(dependency.clone());
                }
            }
        }
    }
    let mut providers = resolved
        .interface_map
        .values()
        .filter(|interface| {
            imported_modules.contains(&interface.module)
                || interface.module.starts_with("std.core.")
                || matches!(
                    interface.module.as_str(),
                    "std.collections.List" | "std.collections.Map" | "std.collections.Set"
                )
        })
        .collect::<Vec<_>>();
    // Generated aliases can expose the same method on the same expanded
    // receiver. Keep direct imports ahead of dependencies and break ties by
    // module name, so hash iteration cannot change the lowered call target.
    providers.sort_unstable_by_key(|provider| {
        (!source_imports.contains(&provider.module), &provider.module)
    });
    let mut imported = providers
        .into_iter()
        .flat_map(|interface| {
            let global_alias_names = &global_alias_names;
            let explicit_binding = registry
                .as_ref()
                .filter(|_| source_imports.contains(&interface.module));
            let parser = std::cell::OnceCell::new();
            let provider = templates.and_then(|cache| cache.provider(interface));
            interface
                .function_overloads
                .iter()
                .flat_map(move |(key, group)| {
                    let slots = provider.and_then(|index| index.get(key));
                    group
                        .iter()
                        .enumerate()
                        .map(move |(i, s)| (i, s, slots.and_then(|slots| slots.get(i))))
                })
                .filter(|(_, signature, _)| signature.public)
                .filter_map(move |(position, signature, slot)| {
                    let (name, overload) = if signature.receiver_method {
                        (signature.name.clone(), None)
                    } else {
                        let js_name = explicit_binding?.method_query_receiver(
                            &interface.module,
                            &signature.name,
                            signature.params.len(),
                        )?;
                        (
                            crate::terlan_hir::source_name_to_terlan_identifier(js_name),
                            // Use the declared method and its ordinary overloads first.
                            Some((usize::MAX - 1, signature.name.clone())),
                        )
                    };
                    let parse = || {
                        parser
                            .get_or_init(|| {
                                InterfaceSignatureContext::with_global_alias_names(
                                    interface,
                                    global_aliases,
                                    global_alias_names
                                        .get_or_init(|| {
                                            super::unique_global_alias_short_names(global_aliases)
                                        })
                                        .iter()
                                        .cloned(),
                                )
                            })
                            .parse(signature)
                    };
                    let scheme = match slot {
                        Some(slot) => slot.get_or_init(parse).clone(),
                        None => parse(),
                    }?;
                    let mut params = scheme.params;
                    if params.is_empty() {
                        return None;
                    }
                    let receiver_type = params.remove(0);
                    Some((
                        (name, params.len()),
                        ReceiverMethodDispatchSignature {
                            local_declaration: None,
                            origin: ReceiverOrigin::capture(|| ReceiverOrigin::Imported {
                                module: interface.module.clone(),
                                key: (signature.name.clone(), signature.params.len()),
                                overload: Some(position),
                            }),
                            imported_from: Some(interface.module.clone()),
                            source_name: None,
                            overload,
                            receiver_type,
                            scheme: FunctionScheme {
                                skip_inference: scheme.skip_inference.into_iter().skip(1).collect(),
                                params,
                                ret: scheme.ret,
                                generic_params: scheme.generic_params,
                                bounds: scheme.bounds,
                            },
                            receiver_name: signature.params.first()?.name.clone(),
                            param_names: signature
                                .params
                                .iter()
                                .skip(1)
                                .map(|param| param.name.clone())
                                .collect(),
                            param_defaults: signature
                                .params
                                .iter()
                                .skip(1)
                                .map(|param| param.default.clone().map(std::sync::Arc::new))
                                .collect(),
                            receiver_mutable: signature.receiver_mutable,
                            pure: signature.pure,
                        },
                    ))
                })
        })
        .collect::<Vec<_>>();

    if let Some(registry) = registry {
        let aliases = imported
            .iter()
            .filter_map(|((name, arity), signature)| {
                if signature.overload.is_some() {
                    return None;
                }
                let owner = signature.imported_from.as_deref()?;
                let mut signature = signature.clone();
                let alias = if let Some((alias, position)) =
                    registry.receiver_method_overload(owner, name, arity + 1)
                {
                    signature.overload = Some((position, name.clone()));
                    alias
                } else {
                    let alias = registry.receiver_method_alias(owner, name, arity + 1)?;
                    // The short call selects a distinct declaration. Keep its
                    // name so lowering sees its arity, bounds and return type.
                    signature.source_name = Some(name.clone());
                    alias
                };
                Some(((alias.to_owned(), *arity), signature))
            })
            .collect::<Vec<_>>();
        imported.extend(aliases);
    }

    import_aliases::extend(module, &mut imported);

    for (key, signature) in imported {
        let candidates = methods.entry(key).or_default();
        if candidates.iter().any(|candidate| {
            candidate.receiver_type == signature.receiver_type
                && candidate.receiver_mutable == signature.receiver_mutable
                && candidate.scheme.params == signature.scheme.params
                && candidate.overload == signature.overload
                && candidate.imported_from == signature.imported_from
                && candidate.source_name == signature.source_name
        }) {
            continue;
        }
        candidates.push(signature);
    }
}

/// Adds inherited local receiver-method signatures for including structs.
///
/// Inputs:
/// - `module`: syntax-output module containing struct and receiver-method
///   declarations.
/// - `methods`: receiver-method signature map keyed by receiver type and
///   method name.
///
/// Output:
/// - None; `methods` is updated in place.
///
/// Transformation:
/// - For each local `struct Child includes Parent`, copies parent receiver
///   method signatures to the child receiver type unless the child already has
///   an explicit method with the same name. This affects type-level
///   conformance validation only; method bodies remain represented by the
///   original parent receiver declaration.
fn extend_receiver_method_signatures_with_local_struct_includes(
    module: &SyntaxModuleOutput,
    methods: &mut HashMap<(String, String), ReceiverMethodSignature>,
) {
    let include_edges = collect_local_syntax_struct_include_edges(module);
    let inherited = include_edges
        .iter()
        .flat_map(|(child, parent)| {
            methods
                .iter()
                .filter(move |((receiver, _), _)| receiver == parent)
                .map(move |((_, method_name), signature)| {
                    ((child.clone(), method_name.clone()), signature.clone())
                })
        })
        .collect::<Vec<_>>();

    for (key, signature) in inherited {
        methods.entry(key).or_insert(signature);
    }
}

/// Collects dispatchable receiver methods by method name and arity.
///
/// Inputs:
/// - `module`: syntax-output module containing receiver-method declarations.
/// - `alias_names`: visible type names used while parsing annotations.
/// - `imported_type_names`: imported type aliases that need qualification.
/// - `imported_type_aliases`: imported alias bodies visible to signatures.
/// - `local_aliases`: local alias bodies visible to signatures.
///
/// Output:
/// - Map keyed by `(method name, non-receiver arity)` with one or more
///   receiver-specialized callable schemes.
///
/// Transformation:
/// - Parses the receiver annotation and method parameter/return annotations in
///   one shared type-variable scope, preserving generic receiver relationships.
///   The resulting callable scheme excludes the receiver parameter because
///   receiver call inference checks the receiver separately, then checks the
///   ordinary call arguments through the existing function scheme path.
pub(super) fn collect_syntax_receiver_method_dispatch_signatures(
    module: &SyntaxModuleOutput,
    alias_names: &HashSet<String>,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
    imported_type_aliases: &HashMap<String, TypeAlias>,
    local_aliases: &HashMap<String, TypeAlias>,
) -> HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>> {
    let mut methods: HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>> =
        HashMap::new();

    for (index, declaration) in module.declarations.iter().enumerate() {
        let SyntaxDeclarationPayload::Method {
            receiver,
            name,
            generic_params,
            params,
            return_type,
            generic_bounds,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        let Some(mut signature) = receiver_method_dispatch_signature(
            receiver,
            params,
            return_type,
            generic_params,
            generic_bounds,
            super::declarations::declaration_has_marker_annotation(declaration, &["pure"]),
            TypeResolutionEnvironment {
                alias_names,
                imported_type_names,
                imported_type_aliases,
                local_aliases,
            },
        ) else {
            continue;
        };

        signature.local_declaration = Some(index);
        signature.origin = ReceiverOrigin::capture(|| ReceiverOrigin::Local {
            name: name.clone(),
            span: declaration.span.into(),
        });
        methods
            .entry((name.clone(), params.len()))
            .or_default()
            .push(signature);
    }

    extend_receiver_method_dispatch_with_local_struct_includes(module, &mut methods);
    methods
}

/// Adds imported parent receiver methods for local including structs.
///
/// Inputs:
/// - `module`: syntax-output module containing struct derivation clauses.
/// - `resolved`: resolved imports and provider interfaces.
/// - `global_aliases`: imported aliases shared by this module.
/// - `methods`: receiver-method dispatch table to extend.
///
/// Output:
/// - None; `methods` is updated in place.
///
/// Transformation:
/// - For each `struct Child includes Parent` where `Parent` is imported, scans
///   the provider interface for public receiver methods whose first parameter
///   is the provider's parent type. Each match is rewritten as a dispatch
///   candidate for `Child` with the receiver argument removed from the callable
///   scheme, matching local receiver-method dispatch.
fn extend_receiver_method_dispatch_with_imported_struct_includes(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    global_aliases: &HashMap<String, TypeAlias>,
    methods: &mut HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
) {
    let inherited = module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Struct { name, includes, .. } => Some((name, includes)),
            _ => None,
        })
        .flat_map(|(child, includes)| {
            includes.iter().filter_map(move |parent| {
                let imported = resolved.imported_types.get(parent)?;
                let interface = resolved.interface_map.get(&imported.source_module)?;
                Some((child.clone(), imported.source_name.clone(), interface))
            })
        })
        .flat_map(|(child, parent_source_name, interface)| {
            let parser = std::cell::OnceCell::new();
            interface
                .functions
                .values()
                .filter(move |signature| {
                    signature.public
                        && signature.receiver_method
                        && signature
                            .params
                            .first()
                            .is_some_and(|param| param.annotation == parent_source_name)
                })
                .filter_map(move |signature| {
                    let scheme = parser
                        .get_or_init(|| InterfaceSignatureContext::new(interface, global_aliases))
                        .parse(signature)?;
                    let mut params = scheme.params;
                    if params.is_empty() {
                        return None;
                    }
                    params.remove(0);
                    Some((
                        (signature.name.clone(), params.len()),
                        ReceiverMethodDispatchSignature {
                            local_declaration: None,
                            origin: ReceiverOrigin::capture(|| ReceiverOrigin::Imported {
                                module: interface.module.clone(),
                                key: (signature.name.clone(), signature.params.len()),
                                overload: None,
                            }),
                            imported_from: None,
                            source_name: None,
                            overload: None,
                            receiver_type: Type::Named {
                                module: None,
                                name: child.clone(),
                                args: Vec::new(),
                            },
                            scheme: FunctionScheme {
                                skip_inference: scheme.skip_inference.into_iter().skip(1).collect(),
                                params,
                                ret: scheme.ret,
                                generic_params: scheme.generic_params,
                                bounds: scheme.bounds,
                            },
                            receiver_name: signature.params.first()?.name.clone(),
                            param_names: signature
                                .params
                                .iter()
                                .skip(1)
                                .map(|param| param.name.clone())
                                .collect(),
                            param_defaults: signature
                                .params
                                .iter()
                                .skip(1)
                                .map(|param| param.default.clone().map(std::sync::Arc::new))
                                .collect(),
                            receiver_mutable: signature.receiver_mutable,
                            pure: signature.pure,
                        },
                    ))
                })
        })
        .collect::<Vec<_>>();

    for (key, signature) in inherited {
        let candidates = methods.entry(key).or_default();
        if candidates
            .iter()
            .any(|candidate| candidate.receiver_type == signature.receiver_type)
        {
            continue;
        }
        candidates.push(signature);
    }
}

/// Adds inherited local receiver-method dispatch signatures for including structs.
///
/// Inputs:
/// - `module`: syntax-output module containing struct inclusion edges.
/// - `methods`: dispatch table keyed by method name and non-receiver arity.
///
/// Output:
/// - None; `methods` is updated in place.
///
/// Transformation:
/// - Copies dispatch candidates whose receiver type is a local parent struct to
///   each including child struct. Explicit child receiver methods win over
///   inherited candidates for the same method/arity/receiver type.
fn extend_receiver_method_dispatch_with_local_struct_includes(
    module: &SyntaxModuleOutput,
    methods: &mut HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
) {
    let include_edges = collect_local_syntax_struct_include_edges(module);
    let inherited = include_edges
        .iter()
        .flat_map(|(child, parent)| {
            methods.iter().flat_map(move |(key, candidates)| {
                candidates
                    .iter()
                    .filter(move |candidate| {
                        receiver_type_matches_local_struct(parent, &candidate.receiver_type)
                    })
                    .map(move |candidate| {
                        let mut inherited = candidate.clone();
                        inherited.receiver_type = Type::Named {
                            module: None,
                            name: child.clone(),
                            args: Vec::new(),
                        };
                        (key.clone(), inherited)
                    })
            })
        })
        .collect::<Vec<_>>();

    for (key, signature) in inherited {
        let candidates = methods.entry(key).or_default();
        if candidates
            .iter()
            .any(|candidate| candidate.receiver_type == signature.receiver_type)
        {
            continue;
        }
        candidates.push(signature);
    }
}

/// Returns local child-parent struct include edges.
///
/// Inputs:
/// - `module`: syntax-output module containing struct declarations.
///
/// Output:
/// - Ordered `(child, parent)` pairs for includes whose parent is also a local
///   struct.
///
/// Transformation:
/// - Filters `includes` clauses to local struct parents so receiver-method
///   inheritance does not guess at imported receiver-method metadata.
fn collect_local_syntax_struct_include_edges(module: &SyntaxModuleOutput) -> Vec<(String, String)> {
    let local_structs = collect_local_syntax_struct_fields(module);
    module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Struct { name, includes, .. } => Some((name, includes)),
            _ => None,
        })
        .flat_map(|(child, includes)| {
            let local_structs = &local_structs;
            includes
                .iter()
                .filter(move |parent| local_structs.contains_key(*parent))
                .map(move |parent| (child.clone(), parent.clone()))
        })
        .collect()
}

/// Checks whether a parsed receiver type is a local struct with no type args.
///
/// Inputs:
/// - `name`: expected local struct name.
/// - `ty`: parsed receiver type.
///
/// Output:
/// - `true` when `ty` is exactly the unqualified local struct name.
///
/// Transformation:
/// - Rejects generic and qualified receiver types for the first derivation
///   slice, keeping inherited receiver-method dispatch conservative.
fn receiver_type_matches_local_struct(name: &str, ty: &Type) -> bool {
    matches!(
        ty,
        Type::Named {
            module: None,
            name: receiver_name,
            args
        } if receiver_name == name && args.is_empty()
    )
}

/// Builds one dispatch signature for a receiver-method declaration.
///
/// Inputs:
/// - `receiver`: declared receiver parameter.
/// - `params`: non-receiver method parameters.
/// - `return_type`: declared method return type.
/// - `generic_params`: method generic parameters, including implications.
/// - `generic_bounds`: callable generic bounds from the method declaration.
/// - `alias_names`, `imported_type_names`, `imported_type_aliases`, and
///   `local_aliases`: visible type-resolution context.
///
/// Output:
/// - Dispatch signature with parsed receiver type and non-receiver function
///   scheme, or `None` when the receiver annotation cannot be parsed.
///
/// Transformation:
/// - Parses all type annotations in one variable scope, expands imported aliases
///   without erasing named imported identities, qualifies imported type names,
///   converts generic bounds into the same internal form used for normal
///   functions, and preserves the receiver mutability marker for later
///   compiler-owned rebinding analysis.
fn receiver_method_dispatch_signature(
    receiver: &SyntaxParamOutput,
    params: &[SyntaxParamOutput],
    return_type: &SyntaxTypeOutput,
    generic_params: &[String],
    generic_bounds: &[String],
    pure: bool,
    environment: TypeResolutionEnvironment<'_>,
) -> Option<ReceiverMethodDispatchSignature> {
    let annotations = std::iter::once(receiver)
        .chain(params)
        .map(|param| param.annotation.text.clone())
        .collect::<Vec<_>>();
    let parameters = super::interface_contract::callable_parameters(
        Some(&receiver.annotation.text),
        environment.alias_names,
        generic_params,
    );
    let mut scheme = super::signature_loading::function_decl_to_scheme(
        &annotations,
        &return_type.text,
        &parameters,
        generic_bounds,
        environment,
    )?;
    let receiver_type = scheme.params.remove(0);
    let param_names = params
        .iter()
        .map(|param| param.name.clone())
        .collect::<Vec<_>>();
    let param_defaults = params
        .iter()
        .map(|param| param.default.clone().map(std::sync::Arc::new))
        .collect::<Vec<_>>();
    Some(ReceiverMethodDispatchSignature {
        local_declaration: None,
        origin: None,
        imported_from: None,
        source_name: None,
        overload: None,
        receiver_name: receiver.name.clone(),
        receiver_type,
        scheme,
        param_names,
        param_defaults,
        receiver_mutable: receiver.is_mutable,
        pure,
    })
}
