use std::collections::{HashMap, HashSet};

use crate::terlan_hir::{ModuleInterface, ResolvedModule};
use crate::terlan_syntax::{
    span::Span, SyntaxDeclarationPayload, SyntaxImportKind, SyntaxModuleOutput,
};

use super::{
    alias_constructor_param_names_from_variants, expand_interface_global_aliases,
    expand_type_aliases, interface_qualified_type_names, interface_type_aliases,
    interface_type_names, normalize_type_param_name, normalize_union,
    parse_structural_implication_bounds, parse_type_expr, qualify_type_names, type_param_variances,
    QualifiedTypeName, Type, TypeAlias, TypeVarId,
};

/// Import maps consumed by expression and declaration type checking.
///
/// Inputs:
/// - Source import declarations from syntax output.
///
/// Output:
/// - Grouped aliases for modules, raw file imports, markdown imports, and
///   selected function imports.
///
/// Transformation:
/// - Normalizes import declarations into lookup tables so later inference
///   code does not need to inspect raw syntax declaration payloads.
#[derive(Debug, Clone, Default)]
pub(super) struct TypeCheckImportMaps {
    pub(super) module_aliases: HashMap<String, String>,
    pub(super) file_imports: HashMap<String, String>,
    pub(super) markdown_imports: HashMap<String, String>,
    pub(super) function_imports: HashMap<String, Vec<ImportedFunctionTarget>>,
}

/// Selected function import target visible under a local call name.
///
/// Inputs:
/// - Produced from source imports such as `import std.io.Console.{println}` or
///   `import module.{source as local}`.
///
/// Output:
/// - Source module/function identity used by call inference.
///
/// Transformation:
/// - Keeps the source function separate from the local alias so selected
///   imports can be typechecked against the provider interface before backend
///   emission rewrites the call target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ImportedFunctionTarget {
    pub(super) module: String,
    pub(super) function: String,
    pub(super) arity: Option<usize>,
    pub(super) span: Span,
}

/// Returns the exact provider modules explicitly imported by one source module.
pub(super) fn source_imported_module_names(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> HashSet<String> {
    let mut providers = HashSet::new();
    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Import {
            import_kind: SyntaxImportKind::Module,
            module_name,
            items,
            ..
        } = &declaration.payload
        {
            if interfaces.contains_key(module_name) {
                providers.insert(module_name.clone());
            }
            for item in items {
                let nested = format!("{module_name}.{}", item.name);
                if interfaces.contains_key(&nested) {
                    providers.insert(nested);
                }
            }
        }
    }
    providers
}

/// Collects all import maps needed by syntax-output type inference.
///
/// Inputs:
/// - `module`: syntax-output module containing import declarations.
///
/// Output:
/// - Grouped module, asset, markdown, and selected-function imports.
///
/// Transformation:
/// - Delegates each import category to its specialized collector so callers
///   can build one inference context without knowing import declaration shape.
pub(super) fn collect_syntax_import_maps(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> TypeCheckImportMaps {
    TypeCheckImportMaps {
        module_aliases: collect_syntax_module_aliases(module, interfaces),
        file_imports: collect_syntax_file_imports(module),
        markdown_imports: collect_syntax_markdown_imports(module),
        function_imports: collect_syntax_function_imports(module, interfaces),
    }
}

/// Collects imported type names visible under local aliases.
///
/// Inputs:
/// - `resolved`: resolved module context with imported type symbols.
///
/// Output:
/// - Map from local type name to provider module/name pair.
///
/// Transformation:
/// - Repackages resolver import metadata into the typechecker's compact
///   qualified-name representation.
pub(super) fn imported_type_names(resolved: &ResolvedModule) -> HashMap<String, QualifiedTypeName> {
    let mut names = resolved
        .imported_types
        .iter()
        .map(|(local_name, imported)| {
            (
                local_name.clone(),
                QualifiedTypeName {
                    module: Some(imported.source_module.clone()),
                    name: imported.source_name.clone(),
                },
            )
        })
        .collect::<HashMap<_, _>>();
    for interface in resolved.interface_map.values() {
        let Some(name) = interface.module.rsplit('.').next() else {
            continue;
        };
        if interface.public_types.contains(name) || interface.opaque_types.contains(name) {
            names.insert(
                interface.module.clone(),
                QualifiedTypeName {
                    module: Some(interface.module.clone()),
                    name: name.to_string(),
                },
            );
        }
    }
    names
}

/// Collects imported type identities, including names qualified through a
/// source-visible module alias.
///
/// A module import such as `import self_host.Document.` permits annotations
/// such as `Document.Node`. Interface signatures carry the canonical identity
/// `self_host.Document.Node`; recording the alias-qualified spelling here lets
/// declaration loading normalize both forms before nominal unification.
pub(super) fn imported_type_names_for_module(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> HashMap<String, QualifiedTypeName> {
    let mut names = imported_type_names(resolved);
    // Local annotations and constructor results must retain the same identity.
    for name in resolved.local_type_names.keys() {
        let qualified = QualifiedTypeName {
            module: None,
            name: name.clone(),
        };
        names.insert(name.clone(), qualified.clone());
        names.insert(format!("{}.{name}", resolved.name), qualified.clone());
        if resolved.name.rsplit('.').next() == Some(name.as_str()) {
            names.insert(resolved.name.clone(), qualified);
        }
    }
    for (alias, provider) in collect_syntax_module_aliases(module, &resolved.interface_map) {
        let Some(interface) = resolved.interface_map.get(&provider) else {
            continue;
        };
        for name in interface
            .public_types
            .iter()
            .chain(interface.opaque_types.iter())
        {
            names.insert(
                format!("{alias}.{name}"),
                QualifiedTypeName {
                    module: Some(provider.clone()),
                    name: name.clone(),
                },
            );
        }
    }
    names
}

/// Collects imported type aliases and identity aliases from interfaces.
///
/// Inputs:
/// - `resolved`: resolved module context with provider interfaces.
///
/// Output:
/// - Type aliases available to the current module.
///
/// Transformation:
/// - Imports explicit provider aliases, adds qualified identity aliases for
///   exported opaque/struct types, and exposes selected imports under their
///   local source alias without expanding opaque representations.
pub(super) fn imported_type_aliases(resolved: &ResolvedModule) -> HashMap<String, TypeAlias> {
    let global_interface_aliases = resolved
        .interface_map
        .values()
        .flat_map(|interface| {
            let mut aliases = interface_type_aliases(interface);
            for name in interface
                .public_types
                .iter()
                .chain(interface.opaque_types.iter())
            {
                if !aliases.contains_key(name) {
                    if let Some(alias) = interface_identity_type_alias(interface, name) {
                        aliases.insert(name.clone(), alias);
                    }
                }
            }
            aliases
                .into_iter()
                .map(|(name, alias)| (format!("{}.{}", interface.module, name), alias))
        })
        .collect::<HashMap<_, _>>();
    let mut aliases = HashMap::new();
    for interface in resolved.interface_map.values() {
        let interface_aliases = interface_type_aliases(interface);
        for (name, alias) in &interface_aliases {
            aliases.insert(
                format!("{}.{}", interface.module, name),
                normalize_imported_provider_alias(
                    alias,
                    interface,
                    &interface_aliases,
                    &global_interface_aliases,
                ),
            );
        }
        for name in interface
            .public_types
            .iter()
            .chain(interface.opaque_types.iter())
        {
            let qualified_name = format!("{}.{}", interface.module, name);
            if let std::collections::hash_map::Entry::Vacant(entry) = aliases.entry(qualified_name)
            {
                if let Some(alias) = interface_identity_type_alias(interface, name) {
                    entry.insert(alias);
                }
            }
        }
    }
    for (local_name, imported) in &resolved.imported_types {
        let Some(interface) = resolved.interface_map.get(&imported.source_module) else {
            continue;
        };
        if interface.opaque_types.contains(&imported.source_name) {
            if let Some(alias) = interface_identity_type_alias(interface, &imported.source_name) {
                aliases.insert(local_name.clone(), alias);
            }
            continue;
        }
        let interface_aliases = interface_type_aliases(interface);
        if let Some(alias) = interface_aliases.get(&imported.source_name) {
            aliases.insert(
                local_name.clone(),
                normalize_imported_provider_alias(
                    alias,
                    interface,
                    &interface_aliases,
                    &global_interface_aliases,
                ),
            );
        }
    }
    aliases
}

/// Expands provider-local references inside one imported alias body.
///
/// Inputs:
/// - `alias`: type alias selected through an import declaration.
/// - `interface`: provider that owns the alias and its local nominal names.
/// - `interface_aliases`: aliases declared by the provider module that owns
///   the selected alias.
/// - `global_aliases`: aliases from every loaded provider interface, keyed by
///   fully qualified `module.Type`.
///
/// Output:
/// - Cloned alias with the same parameters, constructor metadata, and opacity,
///   but with nested provider-local and imported aliases expanded in the body.
///
/// Transformation:
/// - Resolves dependencies such as `Config.mode: Mode` inside the provider
///   module, qualifies remaining provider-local nominal names, then resolves
///   unique global dependencies such as
///   `Option[String]`, before the alias is exposed under the importing
///   module's local name. This preserves imported outer identity while keeping
///   structural field comparisons from seeing unresolved provider-local names.
fn normalize_imported_provider_alias(
    alias: &TypeAlias,
    interface: &ModuleInterface,
    interface_aliases: &HashMap<String, TypeAlias>,
    global_aliases: &HashMap<String, TypeAlias>,
) -> TypeAlias {
    let body = expand_type_aliases(&alias.body, interface_aliases);
    let body = qualify_type_names(&body, &interface_qualified_type_names(interface));
    let body = expand_interface_global_aliases(&body, global_aliases);
    TypeAlias {
        params: alias.params.clone(),
        param_variance: alias.param_variance.clone(),
        bounds: alias.bounds.clone(),
        body,
        constructor_param_names: alias.constructor_param_names.clone(),
        is_opaque: alias.is_opaque,
    }
}

/// Builds an identity alias for an exported interface type.
///
/// Inputs:
/// - `interface`: provider interface exporting the type.
/// - `name`: exported type name within the provider interface.
///
/// Output:
/// - Alias whose body is the fully qualified type application with the same
///   type-parameter arity.
///
/// Transformation:
/// - Converts an exported opaque or struct type such as
///   `std.collections.Iterator.Iterator[T]` into an identity alias. This lets
///   import-erased interface summaries resolve globally unique type names
///   without exposing or expanding the provider representation.
fn interface_identity_type_alias(interface: &ModuleInterface, name: &str) -> Option<TypeAlias> {
    let generic_params = interface.type_params.get(name).cloned().unwrap_or_default();
    let params = generic_params
        .iter()
        .enumerate()
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let vars = generic_params
        .iter()
        .enumerate()
        .map(|(index, param)| (normalize_type_param_name(param), index))
        .collect::<HashMap<_, _>>();
    let bounds = parse_structural_implication_bounds(
        &generic_params,
        &vars,
        &interface_type_names(interface),
    )?;
    let body_args = params.iter().map(|param| Type::Var(*param)).collect();

    Some(TypeAlias {
        param_variance: interface
            .type_params
            .get(name)
            .map(|params| type_param_variances(params))
            .unwrap_or_default(),
        params,
        bounds,
        body: Type::Named {
            module: Some(interface.module.clone()),
            name: name.to_string(),
            args: body_args,
        },
        constructor_param_names: Vec::new(),
        is_opaque: true,
    })
}

/// Collects module-name aliases available to remote-call type inference.
///
/// Inputs:
/// - `module`: syntax-output module containing source import declarations.
///
/// Output:
/// - Map from source-visible module alias to fully qualified imported module
///   path.
///
/// Transformation:
/// - Treats bare module imports such as `import std.collections.Set.` as
///   binding the leaf name `Set` to `std.collections.Set`.
/// - Keeps the provider leaf available when selected members are imported, so
///   lowercase modules can still be called through the normative dotted form.
/// - Treats single imported upper names such as `import std.collections.Set.`
///   as binding `Set` to `std.collections.Set`.
/// - Treats selected module aliases such as `import std.text.{format as fmt}.`
///   as binding `fmt` to `std.text.format`.
/// - Binds selected types to their provider namespace so importing a type
///   also admits its receiver and static operations. Selected functions and
///   constructors remain unavailable without their explicit selections.
/// - Skips asset imports because they do not create module call targets.
pub(super) fn collect_syntax_module_aliases(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> HashMap<String, String> {
    let imported_traits = module
        .declarations
        .iter()
        .filter_map(|declaration| {
            let SyntaxDeclarationPayload::Import {
                import_kind: SyntaxImportKind::Module,
                module_name,
                items,
                ..
            } = &declaration.payload
            else {
                return None;
            };
            let interface = interfaces.get(module_name)?;
            Some(
                items
                    .iter()
                    .filter(|item| interface.traits.contains_key(&item.name))
                    .map(|item| item.as_alias.as_deref().unwrap_or(&item.name).to_string()),
            )
        })
        .flatten()
        .collect::<HashSet<_>>();
    let mut aliases = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import {
            import_kind: SyntaxImportKind::Module,
            module_name,
            items,
            is_selected,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        if let Some(interface) = interfaces.get(module_name) {
            if let Some(leaf) = module_name.rsplit('.').next().filter(|leaf| {
                !leaf.is_empty()
                    && !imported_traits.contains(*leaf)
                    && !items.iter().any(|item| {
                        interface.traits.contains_key(&item.name)
                            && item.as_alias.as_deref().unwrap_or(&item.name) == *leaf
                    })
            }) {
                // A selected member import keeps its provider leaf available
                // as a convenience, but that implicit binding must not replace
                // an explicit whole-module import with the same leaf.
                aliases
                    .entry(leaf.to_string())
                    .or_insert_with(|| module_name.clone());
            }
        }

        if items.is_empty() {
            if let Some(leaf) = module_name
                .rsplit('.')
                .next()
                .filter(|leaf| !leaf.is_empty())
            {
                aliases.insert(leaf.to_string(), module_name.clone());
            }
            continue;
        }

        for item in items {
            if interfaces
                .get(module_name)
                .is_some_and(|interface| interface.traits.contains_key(&item.name))
            {
                continue;
            }
            let full_module_name = format!("{}.{}", module_name, item.name);
            let imports_module = interfaces.contains_key(&full_module_name);
            let provider = if !imports_module
                && interfaces.get(module_name).is_some_and(|interface| {
                    interface.public_types.contains(&item.name)
                        || interface.opaque_types.contains(&item.name)
                }) {
                module_name.clone()
            } else {
                full_module_name.clone()
            };
            if interfaces.get(&full_module_name).is_some_and(|interface| {
                interface.traits.contains_key(&item.name)
                    && !interface
                        .functions
                        .values()
                        .any(|signature| signature.public)
                    && !interface
                        .function_overloads
                        .values()
                        .flatten()
                        .any(|signature| signature.public)
            }) {
                continue;
            }
            if let Some(alias) = &item.as_alias {
                if *is_selected && !imports_module {
                    aliases
                        .entry(alias.clone())
                        .or_insert_with(|| provider.clone());
                } else {
                    aliases.insert(alias.clone(), provider.clone());
                }
            } else if imports_module
                || item
                    .name
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_uppercase())
            {
                if *is_selected && !imports_module {
                    aliases
                        .entry(item.name.clone())
                        .or_insert_with(|| provider.clone());
                } else {
                    aliases.insert(item.name.clone(), provider.clone());
                }
            }
        }
    }

    aliases
}

/// Collects selected function imports visible as local call names.
///
/// Inputs:
/// - `module`: syntax-output module containing source import declarations.
///
/// Output:
/// - Map from local call name to imported source module/function target.
///
/// Transformation:
/// - Scans module imports such as `import foo.Bar.{baz}` and
///   `import foo.Bar.{baz as qux}`, skips non-module
///   asset imports, and preserves aliases so local calls can be checked
///   against the provider interface.
fn collect_syntax_function_imports(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> HashMap<String, Vec<ImportedFunctionTarget>> {
    let mut imports = HashMap::new();
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import {
            import_kind: SyntaxImportKind::Module,
            module_name,
            items,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        for item in items {
            if item.name == "*" {
                let Some(interface) = interfaces.get(module_name) else {
                    continue;
                };
                for signature in interface.functions.values() {
                    if !signature.public || signature.receiver_method {
                        continue;
                    }
                    imports.entry(signature.name.clone()).or_insert_with(|| {
                        vec![ImportedFunctionTarget {
                            module: module_name.clone(),
                            function: signature.name.clone(),
                            arity: Some(signature.params.len()),
                            span: item.span.into(),
                        }]
                    });
                }
                continue;
            }
            let local_name = item.as_alias.as_ref().unwrap_or(&item.name).clone();
            imports
                .entry(local_name)
                .or_insert_with(Vec::new)
                .push(ImportedFunctionTarget {
                    module: module_name.clone(),
                    function: item.name.clone(),
                    arity: unique_imported_function_arity(interfaces, module_name, &item.name),
                    span: item.span.into(),
                });
        }
    }
    imports
}

/// Returns the arity of one unambiguous selected function import.
fn unique_imported_function_arity(
    interfaces: &HashMap<String, ModuleInterface>,
    module_name: &str,
    function: &str,
) -> Option<usize> {
    let interface = interfaces.get(module_name)?;
    let candidates = interface
        .functions
        .iter()
        .filter(|((name, _), signature)| {
            name == function && signature.public && !signature.receiver_method
        })
        .collect::<Vec<_>>();
    let [((_, arity), _)] = candidates.as_slice() else {
        return None;
    };
    Some(*arity)
}

/// Collects imported file and CSS assets visible by local alias.
///
/// Inputs:
/// - `module`: syntax-output module containing asset import declarations.
///
/// Output:
/// - Map from local alias to source path.
///
/// Transformation:
/// - Selects file/css imports that have a source path and first import item,
///   ignoring malformed or unrelated declarations.
fn collect_syntax_file_imports(module: &SyntaxModuleOutput) -> HashMap<String, String> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Import {
                import_kind: SyntaxImportKind::File | SyntaxImportKind::Css,
                items,
                source_path: Some(source_path),
                ..
            } => {
                let alias = items.first()?;
                Some((alias.name.clone(), source_path.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Collects imported markdown assets visible by local alias.
///
/// Inputs:
/// - `module`: syntax-output module containing markdown import declarations.
///
/// Output:
/// - Map from local alias to source path.
///
/// Transformation:
/// - Selects markdown imports that have a source path and first import item,
///   ignoring malformed or unrelated declarations.
fn collect_syntax_markdown_imports(module: &SyntaxModuleOutput) -> HashMap<String, String> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Import {
                import_kind: SyntaxImportKind::Markdown,
                items,
                source_path: Some(source_path),
                ..
            } => {
                let alias = items.first()?;
                Some((alias.name.clone(), source_path.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Qualifies imported identities inside local alias bodies before checking uses.
///
/// Inputs:
/// - `module`: syntax-output module containing type declarations.
/// - `imported_names`: selected imported type identities.
///
/// Output:
/// - Map from local type name to typechecker alias metadata.
///
/// Transformation:
/// - Collects aliases and qualifies their bodies without erasing alias names.
pub(super) fn collect_qualified_syntax_type_aliases(
    module: &SyntaxModuleOutput,
    imported_names: &HashMap<String, QualifiedTypeName>,
) -> HashMap<String, TypeAlias> {
    let mut aliases = collect_syntax_type_aliases(module);
    for alias in aliases.values_mut() {
        alias.body = qualify_type_names(&alias.body, imported_names);
    }
    aliases
}

pub(super) fn collect_syntax_type_aliases(
    module: &SyntaxModuleOutput,
) -> HashMap<String, TypeAlias> {
    let mut aliases = HashMap::new();
    let mut alias_names = super::collect_syntax_type_names(module);
    // Alias bodies share the signature prelude. Otherwise Unit can acquire
    // the same variable ID as the first parameter of an enclosing union.
    alias_names.extend(super::primitive_type_names());
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import { items, .. } = &declaration.payload else {
            continue;
        };
        alias_names.extend(
            items
                .iter()
                .filter(|item| item.name != "*")
                .map(|item| item.as_alias.clone().unwrap_or_else(|| item.name.clone())),
        );
    }

    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Type {
            name,
            params,
            variants,
            is_opaque,
            representation,
            ..
        } = &declaration.payload
        {
            if representation.is_some() {
                continue;
            }
            let mut vars = HashMap::new();
            let mut next_var: TypeVarId = 0;
            let mut type_params = Vec::new();

            for param in params {
                vars.insert(normalize_type_param_name(param), next_var);
                type_params.push(next_var);
                next_var += 1;
            }

            let Some(parsed_variants) = variants
                .iter()
                .map(|variant| {
                    parse_type_expr(&variant.text, &alias_names, &mut vars, &mut next_var)
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let body = normalize_union(parsed_variants);
            let Some(bounds) = parse_structural_implication_bounds(params, &vars, &alias_names)
            else {
                continue;
            };

            aliases.insert(
                name.clone(),
                TypeAlias {
                    params: type_params,
                    param_variance: type_param_variances(params),
                    bounds,
                    body,
                    constructor_param_names: alias_constructor_param_names_from_variants(
                        &variants
                            .iter()
                            .map(|variant| variant.text.clone())
                            .collect::<Vec<_>>(),
                    ),
                    is_opaque: *is_opaque,
                },
            );
        }
    }

    for (name, alias) in aliases.clone() {
        aliases.insert(format!("{}.{}", module.module_name, name), alias);
    }

    aliases
}

/// Keep the same alias identities for receiver resolution and ordinary value
/// expressions. Collect them once in each pass, before rewriting calls.
pub(super) struct ModuleTypeAliases {
    pub(super) imported_names: HashMap<String, QualifiedTypeName>,
    pub(super) imported_aliases: HashMap<String, TypeAlias>,
    pub(super) local_aliases: HashMap<String, TypeAlias>,
    pub(super) aliases: HashMap<String, TypeAlias>,
}

impl ModuleTypeAliases {
    pub(super) fn resolve(
        module: &mut SyntaxModuleOutput,
        resolved: &ResolvedModule,
        imports: &TypeCheckImportMaps,
    ) -> Self {
        let result = Self::collect(module, resolved);
        super::singleton_receivers::resolve(
            module,
            resolved,
            &result.aliases,
            &imports.module_aliases,
        );
        result
    }

    pub(super) fn collect(module: &SyntaxModuleOutput, resolved: &ResolvedModule) -> Self {
        let imported_names = imported_type_names_for_module(module, resolved);
        let imported_aliases = imported_type_aliases(resolved);
        let local_aliases = collect_qualified_syntax_type_aliases(module, &imported_names);
        let mut aliases = imported_aliases.clone();
        aliases.extend(local_aliases.clone());
        Self {
            imported_names,
            imported_aliases,
            local_aliases,
            aliases,
        }
    }
}
