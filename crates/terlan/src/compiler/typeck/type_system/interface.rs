use std::collections::HashSet;

use super::*;

#[path = "interface_alias_cache.rs"]
mod alias_cache;
use crate::terlan_typeck::{
    constructor_coverage_template, normalize_type_param_name, parse_generic_bounds,
    parse_structural_implication_bounds, primitive_type_names, type_param_variances, FunctionBound,
    FunctionScheme,
};

/// Parses a resolved function symbol into a callable type scheme.
///
/// Inputs:
/// - `symbol`: public function symbol loaded from an interface or summary.
///
/// Outputs:
/// - Function scheme when all parameter and return annotations can be parsed.
/// - `None` when the return type annotation is not representable.
///
/// Transformation:
/// - Converts textual interface types into internal type variables and checked
///   parameter/return types without applying trait bounds.
pub(crate) fn parse_symbol_scheme(symbol: &FunctionSymbol) -> Option<FunctionScheme> {
    let mut vars = HashMap::new();
    let mut next_var: TypeVarId = 0;
    for param in &symbol.generic_params {
        vars.insert(normalize_type_param_name(param), next_var);
        next_var += 1;
    }
    let params = symbol
        .params
        .iter()
        .filter_map(|param| {
            parse_type_expr(&param.annotation, &HashSet::new(), &mut vars, &mut next_var)
        })
        .collect::<Vec<_>>();
    let ret = parse_type_expr(
        &symbol.return_type,
        &HashSet::new(),
        &mut vars,
        &mut next_var,
    )?;

    let bounds =
        parse_structural_implication_bounds(&symbol.generic_params, &vars, &HashSet::new());
    Some(FunctionScheme {
        params,
        ret,
        generic_params: symbol.generic_params.clone(),
        generic_vars: ordered_type_variables(&vars),
        bounds,
    })
}

/// Parses an interface function signature into a type scheme.
///
/// Inputs:
/// - `signature`: function signature from a module interface.
/// - `interface`: interface that owns local public/opaque type names.
/// - `global_aliases`: dependency aliases keyed by qualified name.
///
/// Outputs:
/// - Function scheme with local and global aliases expanded where possible.
/// - `None` when the return annotation cannot be parsed.
///
/// Transformation:
/// - Parses parameters and returns, expands interface aliases, qualifies
///   provider-owned names, then resolves dependency aliases in the caller.
pub(crate) fn parse_interface_signature(
    signature: &FunctionSignature,
    interface: &ModuleInterface,
    global_aliases: &HashMap<String, TypeAlias>,
) -> Option<FunctionScheme> {
    InterfaceSignatureContext::new(interface, global_aliases).parse(signature)
}

/// Immutable alias tables shared by signatures from the same interface.
pub(crate) struct InterfaceSignatureContext<'a> {
    module: &'a str,
    global_aliases: &'a HashMap<String, TypeAlias>,
    local_type_names: HashSet<String>,
    local_trait_names: HashSet<String>,
    alias_names: HashSet<String>,
    qualified_names: HashMap<String, QualifiedTypeName>,
    interface_aliases: HashMap<String, TypeAlias>,
}

impl<'a> InterfaceSignatureContext<'a> {
    /// Resolves provider names once while keeping dependency aliases borrowed.
    pub(crate) fn new(
        interface: &'a ModuleInterface,
        global_aliases: &'a HashMap<String, TypeAlias>,
    ) -> Self {
        let local_type_names = interface_type_names(interface);
        let mut alias_names = local_type_names.clone();
        alias_names.extend(unique_global_alias_short_names(global_aliases));
        Self {
            module: &interface.module,
            global_aliases,
            local_type_names,
            local_trait_names: interface.traits.keys().cloned().collect(),
            alias_names,
            qualified_names: interface_qualified_type_names(interface),
            interface_aliases: interface_type_aliases(interface),
        }
    }

    /// Parses each signature with fresh generic variables and shared name tables.
    pub(crate) fn parse(&self, signature: &FunctionSignature) -> Option<FunctionScheme> {
        parse_interface_signature_in_context(signature, self)
    }
}

fn parse_interface_signature_in_context(
    signature: &FunctionSignature,
    context: &InterfaceSignatureContext<'_>,
) -> Option<FunctionScheme> {
    let mut vars = HashMap::new();
    let mut next_var: TypeVarId = 0;
    for param in &signature.generic_params {
        vars.insert(normalize_type_param_name(param), next_var);
        next_var += 1;
    }
    let global_aliases = context.global_aliases;
    let local_type_names = &context.local_type_names;
    let alias_names = &context.alias_names;
    let qualified_names = &context.qualified_names;
    let interface_aliases = &context.interface_aliases;

    let params = signature
        .params
        .iter()
        .enumerate()
        .filter_map(|(index, param)| {
            let visible_type_names = if signature.receiver_method && index == 0 {
                local_type_names
            } else {
                alias_names
            };
            parse_type_expr(
                &param.annotation,
                visible_type_names,
                &mut vars,
                &mut next_var,
            )
        })
        .map(|param| expand_type_aliases(&param, interface_aliases))
        .map(|param| qualify_type_names(&param, qualified_names))
        .map(|param| expand_interface_global_aliases(&param, global_aliases))
        .collect::<Vec<_>>();

    let ret = parse_type_expr(
        &signature.return_type,
        alias_names,
        &mut vars,
        &mut next_var,
    )?;
    let ret = expand_type_aliases(&ret, interface_aliases);
    let ret = qualify_type_names(&ret, qualified_names);
    let ret = expand_interface_global_aliases(&ret, global_aliases);
    let mut parsed_bounds = parse_generic_bounds(&signature.generic_bounds, &vars, alias_names);
    parsed_bounds.extend(parse_structural_implication_bounds(
        &signature.generic_params,
        &vars,
        alias_names,
    ));
    let bounds = parsed_bounds
        .into_iter()
        .map(|bound| FunctionBound {
            trait_name: if context.local_trait_names.contains(&bound.trait_name) {
                crate::terlan_hir::public_type_path(context.module, &bound.trait_name)
            } else {
                bound.trait_name
            },
            trait_args: bound
                .trait_args
                .into_iter()
                .map(|arg| expand_type_aliases(&arg, interface_aliases))
                .map(|arg| qualify_type_names(&arg, qualified_names))
                .map(|arg| expand_interface_global_aliases(&arg, global_aliases))
                .collect(),
        })
        .collect();
    Some(FunctionScheme {
        params,
        ret,
        generic_params: signature.generic_params.clone(),
        generic_vars: ordered_type_variables(&vars),
        bounds,
    })
}

/// Returns every explicit and inferred callable binder in parser order.
///
/// Explicit binders are seeded first and implicit uppercase binders are then
/// allocated while parameter and return annotations are parsed. Sorting their
/// numeric identities therefore preserves source order across interfaces
/// without depending on hash-map iteration order.
fn ordered_type_variables(vars: &HashMap<String, TypeVarId>) -> Vec<TypeVarId> {
    let mut ordered = vars.values().copied().collect::<Vec<_>>();
    ordered.sort_unstable();
    ordered.dedup();
    ordered
}

/// Collects unambiguous short type names from the loaded interface graph.
///
/// Inputs:
/// - `global_aliases`: aliases keyed by fully qualified provider type name.
///
/// Output:
/// - Short names that occur in exactly one provider interface.
///
/// Transformation:
/// - Lets interface signatures parse imported dependency types as named types
///   before global alias expansion. Ambiguous short names remain unresolved
///   rather than acquiring whichever provider appears first in a hash map.
pub(crate) fn unique_global_alias_short_names(
    global_aliases: &HashMap<String, TypeAlias>,
) -> HashSet<String> {
    let mut counts = HashMap::<&str, usize>::new();
    for qualified in global_aliases.keys() {
        let Some((_, short)) = qualified.rsplit_once('.') else {
            continue;
        };
        *counts.entry(short).or_default() += 1;
    }
    counts
        .into_iter()
        .filter(|&(_short, count)| count == 1)
        .map(|(short, _count)| short.to_string())
        .collect()
}

/// Expands aliases visible through the global interface map.
///
/// Inputs:
/// - `ty`: type parsed from a public interface signature.
/// - `global_aliases`: fully qualified aliases loaded from dependency
///   interfaces.
///
/// Output:
/// - Type with fully qualified aliases expanded, plus unqualified aliases
///   expanded only when their short name is unique globally.
///
/// Transformation:
/// - Preserves local/interface parsing while allowing checked std summaries
///   such as `Option[T]` to resolve to the single loaded
///   `std.core.Option.Option[T]` alias without requiring every summary to spell
///   fully qualified type names.
pub(crate) fn expand_interface_global_aliases(
    ty: &Type,
    global_aliases: &HashMap<String, TypeAlias>,
) -> Type {
    expand_interface_global_aliases_inner(ty, global_aliases, &mut HashSet::new())
}

/// Expands global aliases while preserving references that close a recursive cycle.
fn expand_interface_global_aliases_inner(
    ty: &Type,
    global_aliases: &HashMap<String, TypeAlias>,
    active_aliases: &mut HashSet<String>,
) -> Type {
    match ty {
        Type::Named {
            module: None,
            name,
            args,
        } => {
            if let Some((qualified_name, alias)) = unique_global_alias(name, global_aliases) {
                if active_aliases.contains(qualified_name) {
                    return Type::Named {
                        module: None,
                        name: name.clone(),
                        args: args
                            .iter()
                            .map(|arg| {
                                expand_interface_global_aliases_inner(
                                    arg,
                                    global_aliases,
                                    active_aliases,
                                )
                            })
                            .collect(),
                    };
                }
                if alias.params.len() != args.len() {
                    return Type::Named {
                        module: None,
                        name: name.clone(),
                        args: args
                            .iter()
                            .map(|arg| {
                                expand_interface_global_aliases_inner(
                                    arg,
                                    global_aliases,
                                    active_aliases,
                                )
                            })
                            .collect(),
                    };
                }
                let args = args
                    .iter()
                    .map(|arg| {
                        expand_interface_global_aliases_inner(arg, global_aliases, active_aliases)
                    })
                    .collect::<Vec<_>>();
                let mapping = alias
                    .params
                    .iter()
                    .cloned()
                    .zip(args)
                    .collect::<HashMap<_, _>>();
                let scoped_aliases = module_scoped_global_aliases(qualified_name, global_aliases);
                let substituted_body = substitute_type_vars(&alias.body, &mapping);
                if alias.is_opaque {
                    return expand_type_aliases(&substituted_body, &scoped_aliases);
                }
                active_aliases.insert(qualified_name.to_string());
                let expanded = expand_interface_global_aliases_inner(
                    &substituted_body,
                    &scoped_aliases,
                    active_aliases,
                );
                active_aliases.remove(qualified_name);
                return expanded;
            }
            expand_type_aliases(ty, global_aliases)
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } => {
            let qualified_name = format!("{module}.{name}");
            let default_name = format!("{qualified_name}.{name}");
            let Some((alias_name, alias)) = global_aliases
                .get_key_value(&qualified_name)
                .or_else(|| global_aliases.get_key_value(&default_name))
            else {
                return expand_type_aliases(ty, global_aliases);
            };
            if alias.is_opaque {
                let (canonical_module, canonical_name) = alias_name
                    .rsplit_once('.')
                    .expect("qualified alias key has a type segment");
                return Type::Named {
                    module: Some(canonical_module.to_string()),
                    name: canonical_name.to_string(),
                    args: args
                        .iter()
                        .map(|arg| {
                            expand_interface_global_aliases_inner(
                                arg,
                                global_aliases,
                                active_aliases,
                            )
                        })
                        .collect(),
                };
            }
            if alias.params.len() != args.len() {
                return expand_type_aliases(ty, global_aliases);
            }
            if !active_aliases.insert(alias_name.clone()) {
                return Type::Named {
                    module: Some(module.clone()),
                    name: name.clone(),
                    args: args
                        .iter()
                        .map(|arg| {
                            expand_interface_global_aliases_inner(
                                arg,
                                global_aliases,
                                active_aliases,
                            )
                        })
                        .collect(),
                };
            }
            let scoped_aliases = module_scoped_global_aliases(alias_name, global_aliases);
            let mapping = alias
                .params
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect();
            let body = substitute_type_vars(&alias.body, &mapping);
            let expanded =
                expand_interface_global_aliases_inner(&body, &scoped_aliases, active_aliases);
            active_aliases.remove(alias_name);
            expanded
        }
        Type::Apply { constructor, args } => Type::Apply {
            constructor: *constructor,
            args: args
                .iter()
                .map(|arg| {
                    expand_interface_global_aliases_inner(arg, global_aliases, active_aliases)
                })
                .collect(),
        },
        Type::Existential { params, body } => Type::Existential {
            params: params.clone(),
            body: Box::new(expand_interface_global_aliases_inner(
                body,
                global_aliases,
                active_aliases,
            )),
        },
        Type::List(inner) => Type::List(Box::new(expand_interface_global_aliases_inner(
            inner,
            global_aliases,
            active_aliases,
        ))),
        Type::Tuple(items) => Type::Tuple(
            items
                .iter()
                .map(|item| {
                    expand_interface_global_aliases_inner(item, global_aliases, active_aliases)
                })
                .collect(),
        ),
        Type::Union(items) => Type::Union(
            items
                .iter()
                .map(|item| {
                    expand_interface_global_aliases_inner(item, global_aliases, active_aliases)
                })
                .collect(),
        ),
        Type::Map(fields) => Type::Map(
            fields
                .iter()
                .map(|field| MapFieldType {
                    key: field.key.clone(),
                    value: expand_interface_global_aliases_inner(
                        &field.value,
                        global_aliases,
                        active_aliases,
                    ),
                    required: field.required,
                })
                .collect(),
        ),
        Type::Function { params, ret } => Type::Function {
            params: params
                .iter()
                .map(|param| {
                    expand_interface_global_aliases_inner(param, global_aliases, active_aliases)
                })
                .collect(),
            ret: Box::new(expand_interface_global_aliases_inner(
                ret,
                global_aliases,
                active_aliases,
            )),
        },
        Type::Array { size, elem } => Type::Array {
            size: *size,
            elem: Box::new(expand_interface_global_aliases_inner(
                elem,
                global_aliases,
                active_aliases,
            )),
        },
        other => other.clone(),
    }
}

/// Finds a globally unique alias by short type name.
///
/// Inputs:
/// - `name`: unqualified type name from an interface signature.
/// - `global_aliases`: fully qualified aliases keyed as `module.Type`.
///
/// Output:
/// - The fully qualified alias key and alias when exactly one global alias has
///   the requested final segment.
///
/// Transformation:
/// - Scans fully qualified alias keys by their final dotted segment and rejects
///   ambiguous short names so interface summaries do not accidentally bind to
///   the wrong module.
fn unique_global_alias<'a>(
    name: &str,
    global_aliases: &'a HashMap<String, TypeAlias>,
) -> Option<(&'a str, &'a TypeAlias)> {
    let mut matches = global_aliases.iter().filter_map(|(qualified, alias)| {
        qualified
            .rsplit_once('.')
            .and_then(|(_, short)| (short == name).then_some((qualified.as_str(), alias)))
    });
    let first = matches.next()?;
    if matches.next().is_some() {
        None
    } else {
        Some(first)
    }
}

/// Builds a provider-local alias scope for a globally resolved alias.
///
/// Inputs:
/// - `qualified_name`: fully qualified alias key such as
///   `std.core.Option.Option`.
/// - `global_aliases`: fully qualified aliases from all loaded interfaces.
///
/// Output:
/// - Alias map containing all global aliases plus unqualified aliases from the
///   owning module.
///
/// Transformation:
/// - Reintroduces provider-local short names while expanding a provider alias
///   body, so `Option[T] = None | Some[T]` resolves its own `None` even when
///   another interface also exports a `None` alias.
fn module_scoped_global_aliases(
    qualified_name: &str,
    global_aliases: &HashMap<String, TypeAlias>,
) -> HashMap<String, TypeAlias> {
    let mut scoped = global_aliases.clone();
    let Some((module_name, _)) = qualified_name.rsplit_once('.') else {
        return scoped;
    };
    let prefix = format!("{module_name}.");
    for (qualified, alias) in global_aliases {
        let Some(short) = qualified.strip_prefix(&prefix) else {
            continue;
        };
        scoped
            .entry(short.to_string())
            .or_insert_with(|| alias.clone());
    }
    scoped
}

/// Parses public constructor signatures from an imported interface.
///
/// Inputs:
/// - `signatures`: optional constructor signature list.
/// - `interface`: owning module interface.
///
/// Outputs:
/// - Constructor schemes when signatures exist.
/// - `None` when the interface has no constructor signatures.
///
/// Transformation:
/// - Parses fixed and vararg constructor parameter types, expands local
///   aliases, qualifies local type names, and defaults unparseable annotations
///   to `Dynamic`.
pub(crate) fn parse_interface_constructor_schemes(
    signatures: Option<&[ConstructorSignature]>,
    interface: &ModuleInterface,
    global_aliases: &HashMap<String, TypeAlias>,
) -> Option<Vec<ConstructorScheme>> {
    let signatures = signatures?;
    let mut alias_names = interface_type_names(interface);
    alias_names.extend(unique_global_alias_short_names(global_aliases));
    let qualified_names = interface_qualified_type_names(interface);
    let mut interface_aliases = interface_type_aliases(interface);
    for (name, alias) in interface_aliases.clone() {
        interface_aliases.insert(format!("{}.{}", interface.module, name), alias);
    }

    let schemes = signatures
        .iter()
        .filter(|signature| signature.public)
        .map(|signature| {
            let mut vars = HashMap::new();
            let mut next_var: TypeVarId = 0;

            let fixed_params = signature
                .params
                .iter()
                .map(|param| {
                    parse_type_expr(&param.annotation, &alias_names, &mut vars, &mut next_var)
                        .unwrap_or(Type::Dynamic)
                })
                .map(|param| expand_type_aliases(&param, &interface_aliases))
                .map(|param| qualify_type_names(&param, &qualified_names))
                .map(|param| expand_interface_global_aliases(&param, global_aliases))
                .collect::<Vec<_>>();
            let param_names = signature
                .params
                .iter()
                .map(|param| param.name.clone())
                .collect::<Vec<_>>();

            let vararg = signature.vararg.as_ref().map(|param| {
                let parsed =
                    parse_type_expr(&param.annotation, &alias_names, &mut vars, &mut next_var)
                        .unwrap_or(Type::Dynamic);
                let parsed = expand_type_aliases(&parsed, &interface_aliases);
                let parsed = qualify_type_names(&parsed, &qualified_names);
                expand_interface_global_aliases(&parsed, global_aliases)
            });

            let ret = parse_type_expr(
                &signature.return_type,
                &alias_names,
                &mut vars,
                &mut next_var,
            )
            .unwrap_or(Type::Dynamic);
            let ret = expand_type_aliases(&ret, &interface_aliases);
            let ret = qualify_type_names(&ret, &qualified_names);
            let ret = expand_interface_global_aliases(&ret, global_aliases);

            let mut coverage_aliases = global_aliases.clone();
            coverage_aliases.extend(interface_aliases.clone());
            let coverage_template =
                crate::terlan_syntax::parse_expr_as_syntax_output(&signature.body)
                    .ok()
                    .and_then(|body| {
                        constructor_coverage_template(&body, &param_names, &coverage_aliases)
                    });

            ConstructorScheme {
                param_names,
                min_arity: signature.min_arity,
                fixed_params,
                vararg,
                ret,
                coverage_template,
            }
        })
        .collect::<Vec<_>>();

    Some(schemes)
}

/// Returns type names visible inside one module interface.
///
/// Inputs:
/// - `interface`: module interface with public and opaque type declarations.
///
/// Outputs:
/// - Set containing interface type names plus primitive type names.
///
/// Transformation:
/// - Merges public, opaque, and primitive names so interface type parsing can
///   recognize local type references.
pub(crate) fn interface_type_names(interface: &ModuleInterface) -> HashSet<String> {
    let mut names: HashSet<String> = interface
        .public_types
        .iter()
        .chain(interface.opaque_types.iter())
        .cloned()
        .collect();
    names.extend(primitive_type_names());
    names
}

/// Builds non-opaque type aliases declared by an interface.
///
/// Inputs:
/// - `interface`: module interface containing type bodies and type parameters.
///
/// Outputs:
/// - Alias map keyed by local type name.
///
/// Transformation:
/// - Parses each non-opaque type body, normalizes unions, records type
///   parameters, and skips opaque types so their representation stays hidden.
pub(crate) fn interface_type_aliases(interface: &ModuleInterface) -> HashMap<String, TypeAlias> {
    if interface.type_bodies.is_empty() {
        return HashMap::new();
    }
    alias_cache::get_or_parse(interface, || parse_interface_type_aliases(interface))
}

fn parse_interface_type_aliases(interface: &ModuleInterface) -> HashMap<String, TypeAlias> {
    let mut aliases = HashMap::new();
    let alias_names = interface_type_names(interface);

    for (name, variants) in &interface.type_bodies {
        if interface.opaque_types.contains(name) || interface.valued_unions.contains_key(name) {
            continue;
        }

        let mut vars = HashMap::new();
        let mut next_var: TypeVarId = 0;
        let mut params = Vec::new();
        for param in interface.type_params.get(name).into_iter().flatten() {
            vars.insert(normalize_type_param_name(param), next_var);
            params.push(next_var);
            next_var += 1;
        }

        let body = normalize_union(
            variants
                .iter()
                .filter_map(|variant| {
                    parse_type_expr(variant, &alias_names, &mut vars, &mut next_var)
                })
                .collect(),
        );
        // Only declared alias parameters are polymorphic. Unknown uppercase
        // dependency names must not silently become unconstrained variables.
        let dependencies = vars
            .iter()
            .filter(|(_, id)| !params.contains(id))
            .map(|(name, id)| {
                (
                    *id,
                    Type::Named {
                        module: None,
                        name: name.clone(),
                        args: Vec::new(),
                    },
                )
            })
            .collect();
        let body = substitute_type_vars(&body, &dependencies);
        aliases.insert(
            name.clone(),
            TypeAlias {
                params,
                param_variance: interface
                    .type_params
                    .get(name)
                    .map(|params| type_param_variances(params))
                    .unwrap_or_default(),
                bounds: interface
                    .type_params
                    .get(name)
                    .map(|generic_params| {
                        parse_structural_implication_bounds(generic_params, &vars, &alias_names)
                    })
                    .unwrap_or_default(),
                body,
                constructor_param_names: alias_constructor_param_names_from_variants(variants),
                is_opaque: false,
            },
        );
    }

    aliases
}

/// Returns qualified names for interface-owned public and opaque types.
///
/// Inputs:
/// - `interface`: module interface with module name and type declarations.
///
/// Outputs:
/// - Map from local type name to qualified module/type identity.
///
/// Transformation:
/// - Attaches the interface module path to every exported type name so imported
///   signatures can resolve local references deterministically.
pub(crate) fn interface_qualified_type_names(
    interface: &ModuleInterface,
) -> HashMap<String, QualifiedTypeName> {
    let mut names = HashMap::new();
    for name in interface
        .public_types
        .iter()
        .chain(interface.opaque_types.iter())
    {
        let qualified = QualifiedTypeName {
            module: Some(interface.module.clone()),
            name: name.clone(),
        };
        names.insert(name.clone(), qualified.clone());
        names.insert(
            crate::terlan_hir::public_type_path(&interface.module, name),
            qualified,
        );
    }
    names
}

/// Qualifies local named types using an interface-owned type map.
///
/// Inputs:
/// - `ty`: parsed type to rewrite.
/// - `qualified_names`: local names mapped to qualified type identities.
///
/// Outputs:
/// - Type with matching unqualified names rewritten to qualified names.
///
/// Transformation:
/// - Recursively walks compound types and rewrites only names present in the
///   interface qualification map.
pub(crate) fn qualify_type_names(
    ty: &Type,
    qualified_names: &HashMap<String, QualifiedTypeName>,
) -> Type {
    match ty {
        Type::Named {
            module: None,
            name,
            args,
        } => {
            let args = args
                .iter()
                .map(|arg| qualify_type_names(arg, qualified_names))
                .collect();
            if let Some(qualified) = qualified_names.get(name) {
                Type::Named {
                    module: qualified.module.clone(),
                    name: qualified.name.clone(),
                    args,
                }
            } else {
                Type::Named {
                    module: None,
                    name: name.clone(),
                    args,
                }
            }
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } => {
            let args = args
                .iter()
                .map(|arg| qualify_type_names(arg, qualified_names))
                .collect();
            let visible_name = format!("{module}.{name}");
            if let Some(qualified) = qualified_names.get(&visible_name) {
                Type::Named {
                    module: qualified.module.clone(),
                    name: qualified.name.clone(),
                    args,
                }
            } else {
                Type::Named {
                    module: Some(module.clone()),
                    name: name.clone(),
                    args,
                }
            }
        }
        Type::List(inner) => Type::List(Box::new(qualify_type_names(inner, qualified_names))),
        Type::Tuple(items) => Type::Tuple(
            items
                .iter()
                .map(|item| qualify_type_names(item, qualified_names))
                .collect(),
        ),
        Type::Union(items) => Type::Union(
            items
                .iter()
                .map(|item| qualify_type_names(item, qualified_names))
                .collect(),
        ),
        Type::Map(fields) => Type::Map(
            fields
                .iter()
                .map(|field| MapFieldType {
                    key: field.key.clone(),
                    value: qualify_type_names(&field.value, qualified_names),
                    required: field.required,
                })
                .collect(),
        ),
        Type::Function { params, ret } => Type::Function {
            params: params
                .iter()
                .map(|param| qualify_type_names(param, qualified_names))
                .collect(),
            ret: Box::new(qualify_type_names(ret, qualified_names)),
        },
        Type::Array { size, elem } => Type::Array {
            size: *size,
            elem: Box::new(qualify_type_names(elem, qualified_names)),
        },
        other => other.clone(),
    }
}
