use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};

use super::*;

#[path = "interface_alias_cache.rs"]
mod alias_cache;
use crate::terlan_typeck::{
    constructor_coverage_template, normalize_type_param_name, parse_generic_bounds,
    parse_structural_implication_bounds, primitive_type_names, type_param_variances, FunctionBound,
    FunctionScheme,
};

/// Selects the explicit constructor addressed by `Module.new(...)`.
///
/// The constructor whose name matches the module's final component is the
/// canonical choice. Relocated or generated modules may retain a differently
/// named source type; they remain constructible when they expose exactly one
/// public explicit constructor.
pub(crate) fn interface_default_constructor_name<'a>(
    interface: &'a ModuleInterface,
    module: &str,
) -> Option<&'a str> {
    let module_name = module.rsplit('.').next()?;
    if let Some((name, _)) = interface
        .constructors
        .get_key_value(module_name)
        .filter(|(_, signatures)| signatures.iter().any(|signature| signature.public))
    {
        return Some(name);
    }

    let mut public = interface
        .constructors
        .iter()
        .filter(|(_, signatures)| signatures.iter().any(|signature| signature.public))
        .map(|(name, _)| name.as_str());
    let constructor = public.next()?;
    public.next().is_none().then_some(constructor)
}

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
        skip_inference: Vec::new(),
        params,
        ret,
        generic_params: symbol.generic_params.clone(),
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
    expanded_aliases: RefCell<VecDeque<(Type, Type)>>,
}

impl<'a> InterfaceSignatureContext<'a> {
    /// Resolves provider names once while keeping dependency aliases borrowed.
    pub(crate) fn new(
        interface: &'a ModuleInterface,
        global_aliases: &'a HashMap<String, TypeAlias>,
    ) -> Self {
        Self::with_global_alias_names(
            interface,
            global_aliases,
            unique_global_alias_short_names(global_aliases),
        )
    }

    /// Reuses a caller's immutable dependency-name index across provider contexts.
    pub(crate) fn with_global_alias_names(
        interface: &'a ModuleInterface,
        global_aliases: &'a HashMap<String, TypeAlias>,
        global_alias_names: impl IntoIterator<Item = String>,
    ) -> Self {
        let local_type_names = interface_type_names(interface);
        let mut alias_names = local_type_names.clone();
        alias_names.extend(global_alias_names);
        Self {
            module: &interface.module,
            global_aliases,
            local_type_names,
            local_trait_names: interface.traits.keys().cloned().collect(),
            alias_names,
            qualified_names: interface_qualified_type_names(interface),
            interface_aliases: interface_type_aliases(interface),
            expanded_aliases: RefCell::new(VecDeque::new()),
        }
    }

    /// Reuses expansions only within this immutable dependency environment.
    fn expand_global_aliases(&self, ty: &Type) -> Type {
        const MAX_EXPANSIONS: usize = 128;
        if let Some((_, expanded)) = self
            .expanded_aliases
            .borrow()
            .iter()
            .find(|(input, _)| input == ty)
        {
            return expanded.clone();
        }
        let expanded = expand_interface_global_aliases(ty, self.global_aliases);
        let mut cache = self.expanded_aliases.borrow_mut();
        if cache.len() == MAX_EXPANSIONS {
            cache.pop_front();
        }
        cache.push_back((ty.clone(), expanded.clone()));
        expanded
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
        .map(|param| context.expand_global_aliases(&param))
        .collect::<Vec<_>>();

    let ret = parse_type_expr(
        &signature.return_type,
        alias_names,
        &mut vars,
        &mut next_var,
    )?;
    let ret = expand_type_aliases(&ret, interface_aliases);
    let ret = qualify_type_names(&ret, qualified_names);
    let ret = context.expand_global_aliases(&ret);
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
                .map(|arg| context.expand_global_aliases(&arg))
                .collect(),
        })
        .collect();
    Some(FunctionScheme {
        skip_inference: binding_inference_mask(context.module, signature),
        params,
        ret,
        generic_params: signature.generic_params.clone(),
        bounds,
    })
}

fn binding_inference_mask(module: &str, signature: &FunctionSignature) -> Vec<bool> {
    if signature.generic_params.is_empty() {
        return Vec::new();
    }
    let Ok(registry) = crate::support::js_binding_registry::registry() else {
        return Vec::new();
    };
    let Some(member) = registry.modules.get(module).and_then(|members| {
        members
            .iter()
            .find(|member| member.name == signature.name && member.arity == signature.params.len())
    }) else {
        return Vec::new();
    };
    if !member
        .parameters
        .iter()
        .any(|parameter| parameter.skip_inference)
    {
        return Vec::new();
    }
    let receiver = signature
        .params
        .len()
        .saturating_sub(member.parameters.len());
    std::iter::repeat_n(false, receiver)
        .chain(
            member
                .parameters
                .iter()
                .map(|parameter| parameter.skip_inference),
        )
        .collect()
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
    let scope = GlobalAliasScope {
        aliases: global_aliases,
        local: HashMap::new(),
    };
    expand_interface_global_aliases_inner(ty, &scope, &mut HashSet::new())
}

/// Provider-local names overlay borrowed dependency aliases without copying bodies.
struct GlobalAliasScope<'a> {
    aliases: &'a HashMap<String, TypeAlias>,
    local: HashMap<String, &'a TypeAlias>,
}

impl<'a> GlobalAliasScope<'a> {
    fn get(&self, name: &str) -> Option<&'a TypeAlias> {
        self.aliases
            .get(name)
            .or_else(|| self.local.get(name).copied())
    }

    fn get_key_value(&self, name: &str) -> Option<(&String, &'a TypeAlias)> {
        self.aliases.get_key_value(name).or_else(|| {
            self.local
                .get_key_value(name)
                .map(|(key, alias)| (key, *alias))
        })
    }

    fn iter(&self) -> impl Iterator<Item = (&String, &TypeAlias)> {
        self.aliases
            .iter()
            .chain(self.local.iter().map(|(name, alias)| (name, *alias)))
    }
}

/// Expands global aliases while preserving references that close a recursive cycle.
fn expand_interface_global_aliases_inner(
    ty: &Type,
    global_aliases: &GlobalAliasScope<'_>,
    active_aliases: &mut HashSet<String>,
) -> Type {
    let expand_args = |args: &[Type], active_aliases: &mut HashSet<String>| {
        args.iter()
            .map(|arg| expand_interface_global_aliases_inner(arg, global_aliases, active_aliases))
            .collect()
    };
    match ty {
        Type::Named {
            module: None,
            name,
            args,
        } => {
            if let Some((qualified_name, alias)) = unique_global_alias(name, global_aliases) {
                if active_aliases.contains(qualified_name) || alias.params.len() != args.len() {
                    return Type::Named {
                        module: None,
                        name: name.clone(),
                        args: expand_args(args, active_aliases),
                    };
                }
                let args = expand_args(args, active_aliases);
                if alias.is_opaque {
                    let (canonical_module, canonical_name) = qualified_name
                        .rsplit_once('.')
                        .expect("qualified alias key has a type segment");
                    return Type::Named {
                        module: Some(canonical_module.to_string()),
                        name: canonical_name.to_string(),
                        args,
                    };
                }
                let mapping = alias
                    .params
                    .iter()
                    .cloned()
                    .zip(args)
                    .collect::<HashMap<_, _>>();
                let scoped_aliases = module_scoped_global_aliases(qualified_name, global_aliases);
                let substituted_body = substitute_type_vars(&alias.body, &mapping);
                active_aliases.insert(qualified_name.to_string());
                let expanded = expand_interface_global_aliases_inner(
                    &substituted_body,
                    &scoped_aliases,
                    active_aliases,
                );
                active_aliases.remove(qualified_name);
                return expanded;
            }
            if global_aliases.get(name).is_some() {
                return super::substitution::expand_type_aliases_with_lookup(ty, &|key| {
                    global_aliases.get(key)
                });
            }
            Type::Named {
                module: None,
                name: name.clone(),
                args: expand_args(args, active_aliases),
            }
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
                return Type::Named {
                    module: Some(module.clone()),
                    name: name.clone(),
                    args: expand_args(args, active_aliases),
                };
            };
            if alias.is_opaque {
                let (canonical_module, canonical_name) = alias_name
                    .rsplit_once('.')
                    .expect("qualified alias key has a type segment");
                return Type::Named {
                    module: Some(canonical_module.to_string()),
                    name: canonical_name.to_string(),
                    args: expand_args(args, active_aliases),
                };
            }
            if alias.params.len() != args.len() || !active_aliases.insert(alias_name.clone()) {
                return Type::Named {
                    module: Some(module.clone()),
                    name: name.clone(),
                    args: expand_args(args, active_aliases),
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
            args: expand_args(args, active_aliases),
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
                    readonly: field.readonly,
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
    global_aliases: &'a GlobalAliasScope<'_>,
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
fn module_scoped_global_aliases<'a>(
    qualified_name: &str,
    global_aliases: &'a GlobalAliasScope<'_>,
) -> GlobalAliasScope<'a> {
    let mut scoped = GlobalAliasScope {
        aliases: global_aliases.aliases,
        local: global_aliases.local.clone(),
    };
    let Some((module_name, _)) = qualified_name.rsplit_once('.') else {
        return scoped;
    };
    let prefix = format!("{module_name}.");
    for (qualified, alias) in global_aliases.iter() {
        let Some(short) = qualified.strip_prefix(&prefix) else {
            continue;
        };
        if !scoped.aliases.contains_key(short) {
            scoped.local.entry(short.to_string()).or_insert(alias);
        }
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
                    readonly: field.readonly,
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

#[cfg(test)]
mod expansion_context_tests {
    use super::*;

    #[test]
    fn provider_local_aliases_keep_precedence_with_ambiguous_dependency_names() {
        let alias = |body| TypeAlias {
            params: Vec::new(),
            param_variance: Vec::new(),
            bounds: Vec::new(),
            body,
            constructor_param_names: Vec::new(),
            is_opaque: false,
        };
        let aliases = HashMap::from([
            (
                "provider.Wrapper".into(),
                alias(Type::Named {
                    module: None,
                    name: "Payload".into(),
                    args: Vec::new(),
                }),
            ),
            ("provider.Payload".into(), alias(Type::Bool)),
            ("other.Payload".into(), alias(Type::Int)),
        ]);
        let ty = Type::Named {
            module: Some("provider".into()),
            name: "Wrapper".into(),
            args: Vec::new(),
        };
        assert_eq!(expand_interface_global_aliases(&ty, &aliases), Type::Bool);
    }

    #[test]
    fn signature_expansion_preserves_generic_ids_and_dependency_environments() {
        let interface = ModuleInterface {
            module: "consumer".into(),
            ..Default::default()
        };
        let signature = FunctionSignature {
            name: "read".into(),
            generic_params: vec!["T".into()],
            params: Vec::new(),
            return_type: "provider.Wrapper[T]".into(),
            generic_bounds: Vec::new(),
            receiver_method: false,
            receiver_mutable: false,
            public: true,
            pure: true,
            docs: Vec::new(),
        };
        let aliases = HashMap::from([(
            "provider.Wrapper".into(),
            TypeAlias {
                params: vec![0],
                param_variance: Vec::new(),
                bounds: Vec::new(),
                constructor_param_names: Vec::new(),
                body: Type::List(Box::new(Type::Var(0))),
                is_opaque: false,
            },
        )]);
        let context = InterfaceSignatureContext::new(&interface, &aliases);
        assert_eq!(
            context.parse(&signature).unwrap().ret,
            Type::List(Box::new(Type::Var(0)))
        );
        let mut shifted = signature.clone();
        shifted.generic_params.insert(0, "Other".into());
        assert_eq!(
            context.parse(&shifted).unwrap().ret,
            Type::List(Box::new(Type::Var(1)))
        );
        assert_eq!(
            context.parse(&signature).unwrap().ret,
            Type::List(Box::new(Type::Var(0)))
        );
        let other_aliases = HashMap::from([(
            "provider.Wrapper".into(),
            TypeAlias {
                params: vec![0],
                param_variance: Vec::new(),
                bounds: Vec::new(),
                constructor_param_names: Vec::new(),
                body: Type::Bool,
                is_opaque: false,
            },
        )]);
        let other = InterfaceSignatureContext::new(&interface, &other_aliases);
        assert_eq!(other.parse(&signature).unwrap().ret, Type::Bool);
    }
}
