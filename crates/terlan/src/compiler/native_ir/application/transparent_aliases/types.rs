use super::*;

/// Project checked applications only when choosing native storage. Callable's
/// effect row constrains admission, but is not an extra runtime argument.
pub(super) fn native_application(constructor: &str, args: &[CoreType]) -> Option<CoreType> {
    use crate::compiler::native_ir::generic_specialization::computed_type_projection;

    match (constructor, args) {
        ("std.collections.List" | "std.collections.List.List", [item]) => {
            Some(CoreType::List(Box::new(item.clone())))
        }
        ("Callable" | "std.core.Callable.Callable", [domain, result, _effects]) => {
            let params = match domain {
                CoreType::Tuple(items) => items
                    .iter()
                    .map(|item| match item {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                            ty.clone()
                        }
                    })
                    .collect(),
                CoreType::Named(name) if name == "Unit" => Vec::new(),
                ty => vec![ty.clone()],
            };
            Some(CoreType::Arrow {
                params,
                return_type: Box::new(result.clone()),
            })
        }
        _ => computed_type_projection(constructor).and_then(|project| project(args)),
    }
}

/// Resolve one layer from the qualified owner. Nested references close at
/// this alias, even when its variants were written with unqualified names.
pub(super) fn recursive_union(
    name: &str,
    module: &str,
    imports: &[String],
    scope: &AliasScope<'_>,
) -> Option<CoreType> {
    let (key, alias) = find_alias(name, module, imports, scope)?;
    if !alias.recursive || !alias.params.is_empty() || !matches!(alias.body, CoreType::Union(_)) {
        return None;
    }
    let body = resolve(
        &CoreType::Named(key.clone()),
        module,
        imports,
        scope,
        &mut HashSet::new(),
        true,
    );
    crate::compiler::native_ir::constructors::has_recursive_payload(&key, &body).then_some(body)
}

pub(super) fn mark_recursive_aliases(aliases: &mut AliasInventory) {
    let graph = aliases
        .entries
        .iter()
        .map(|(key, alias)| {
            let mut references = HashSet::new();
            collect_alias_references(
                &alias.body,
                &alias.module,
                &alias.imports,
                &AliasScope {
                    inventory: aliases,
                    parameters: &alias.params,
                    defer_inferred_constructors: false,
                },
                &mut references,
            );
            (key.clone(), references)
        })
        .collect::<HashMap<_, _>>();
    let recursive = graph
        .keys()
        .filter(|start| {
            let mut pending = graph[*start].iter().collect::<Vec<_>>();
            let mut visited = HashSet::new();
            while let Some(candidate) = pending.pop() {
                if candidate == *start {
                    return true;
                }
                if visited.insert(candidate) {
                    pending.extend(graph.get(candidate).into_iter().flatten());
                }
            }
            false
        })
        .cloned()
        .collect::<HashSet<_>>();
    for key in recursive {
        if let Some(alias) = aliases.entries.get_mut(&key) {
            alias.recursive = true;
        }
    }
}

pub(super) fn collect_alias_references(
    ty: &CoreType,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
    references: &mut HashSet<String>,
) {
    match ty {
        CoreType::Named(name) => {
            if let Some((key, _)) = find_alias(name, module, imports, aliases) {
                references.insert(key);
            }
        }
        CoreType::Apply { constructor, args } => {
            if let Some((key, _)) = find_alias(constructor, module, imports, aliases) {
                references.insert(key);
            }
            for arg in args {
                collect_alias_references(arg, module, imports, aliases, references);
            }
        }
        CoreType::List(element) => {
            collect_alias_references(element, module, imports, aliases, references);
        }
        CoreType::Tuple(elements) => {
            for element in elements {
                collect_alias_references(
                    match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    },
                    module,
                    imports,
                    aliases,
                    references,
                );
            }
        }
        CoreType::Struct { fields, .. } => {
            for field in fields.iter() {
                collect_alias_references(&field.ty, module, imports, aliases, references);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                collect_alias_references(&field.value, module, imports, aliases, references);
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for param in params {
                collect_alias_references(param, module, imports, aliases, references);
            }
            collect_alias_references(return_type, module, imports, aliases, references);
        }
        CoreType::Union(types) => {
            for ty in types {
                collect_alias_references(ty, module, imports, aliases, references);
            }
        }
        CoreType::ValuedUnion { .. }
        | CoreType::Int
        | CoreType::Float
        | CoreType::Number
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom
        | CoreType::Bool
        | CoreType::Term
        | CoreType::Deferred
        | CoreType::Dynamic
        | CoreType::Never
        | CoreType::AtomLiteral(_) => {}
    }
}

/// A checked integer singleton has Int storage in a value position. Numeric
/// type arguments (including array sizes) must retain their exact value.
pub(super) fn signature_storage_type(text: &str) -> Option<CoreType> {
    if text.trim().parse::<i64>().is_ok() {
        Some(CoreType::Int)
    } else {
        core_type_from_source_text(text)
    }
}

/// Parses backend-relevant source types whose generic arguments include
/// compile-time integer constants. CoreType intentionally has no executable
/// numeric type, so the constant is retained as a nominal substitution token;
/// transparent aliases such as `Bits[3] = BinaryDescriptor` erase it while an
/// ABI that truly depends on the constant remains unsupported.
pub(super) fn core_type_from_source_text(text: &str) -> Option<CoreType> {
    core_type_from_text(text).or_else(|| {
        let text = text.trim();
        let open = text.find('[')?;
        let constructor = text[..open].trim();
        let inner = text.get(open + 1..text.len().checked_sub(1)?)?;
        if !text.ends_with(']')
            || constructor.is_empty()
            || !constructor
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.'))
        {
            return None;
        }
        let args = split_type_arguments(inner)?
            .into_iter()
            .map(|arg| {
                core_type_from_source_text(arg).or_else(|| {
                    arg.chars()
                        .all(|ch| ch.is_ascii_digit())
                        .then(|| CoreType::Named(format!("$const:{arg}")))
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(CoreType::Apply {
            constructor: constructor.to_string(),
            args,
        })
    })
}

pub(super) fn split_type_arguments(text: &str) -> Option<Vec<&str>> {
    let mut depth = 0_usize;
    let mut start = 0_usize;
    let mut args = Vec::new();
    for (index, ch) in text.char_indices() {
        match ch {
            '[' | '{' | '(' => depth = depth.checked_add(1)?,
            ']' | '}' | ')' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                let arg = text[start..index].trim();
                if arg.is_empty() {
                    return None;
                }
                args.push(arg);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    let arg = text[start..].trim();
    if arg.is_empty() {
        return None;
    }
    args.push(arg);
    Some(args)
}

pub(super) fn find_alias<'a>(
    name: &str,
    module: &str,
    imports: &[String],
    scope: &AliasScope<'a>,
) -> Option<(String, &'a Alias)> {
    if scope.parameters.iter().any(|parameter| parameter == name) {
        return None;
    }
    let aliases = &scope.inventory.entries;
    if let Some(alias) = aliases.get(name) {
        return Some((name.to_string(), alias));
    }
    // A module's default nominal has public path `pkg.Value`, while the
    // declaration catalog is keyed as `pkg.Value.Value`. Generated package
    // interfaces use the public spelling, including inside generic results.
    if let Some(leaf) = name.rsplit('.').next() {
        let default = format!("{name}.{leaf}");
        if let Some(alias) = aliases.get(&default) {
            return Some((default, alias));
        }
    }
    let local = format!("{module}.{name}");
    if let Some(alias) = aliases.get(&local) {
        return Some((local, alias));
    }
    let mut matches = imports
        .iter()
        .map(|import| format!("{import}.{name}"))
        .filter_map(|key| aliases.get(&key).map(|alias| (key, alias)))
        .collect::<Vec<_>>();
    if matches.len() == 1 {
        return matches.pop();
    }
    let key = scope.inventory.suffixes.get(name)?.as_ref()?;
    Some((key.clone(), aliases.get(key)?))
}

/// Reports whether an alias is a named arm of another transparent union.
/// Variant aliases such as `Some[T]` must keep their existing contextual-union
/// lowering instead of being deferred as standalone generic constructors.
pub(super) fn alias_is_union_variant(identity: &str, scope: &AliasScope<'_>) -> bool {
    scope
        .inventory
        .union_variants
        .get_or_init(|| {
            let mut variants = HashSet::new();
            for owner in scope.inventory.entries.values() {
                let CoreType::Union(arms) = &owner.body else {
                    continue;
                };
                let owner_scope = AliasScope {
                    inventory: scope.inventory,
                    parameters: &owner.params,
                    defer_inferred_constructors: false,
                };
                for arm in arms {
                    let name = match arm {
                        CoreType::Named(name) => name,
                        CoreType::Apply { constructor, .. } => constructor,
                        _ => continue,
                    };
                    if let Some((candidate, _)) =
                        find_alias(name, &owner.module, &owner.imports, &owner_scope)
                    {
                        variants.insert(candidate);
                    }
                }
            }
            variants
        })
        .contains(identity)
}

/// Reports whether an inferred constructor needs its declared result as a
/// contextual witness because a direct transparent payload can narrow a union
/// or erase a generic field's checked identity. Nominal applications are
/// boundaries: a `Process[Command[T]]` field does not make the enclosing
/// `Task[T]` constructor contextual merely because `Command[T]` is generic.
pub(super) fn alias_constructor_needs_context(identity: &str, scope: &AliasScope<'_>) -> bool {
    let Some(alias) = scope.inventory.entries.get(identity) else {
        return false;
    };
    let CoreType::Tuple(elements) = &alias.body else {
        return false;
    };
    let mut active = HashSet::from([identity.to_string()]);
    let evidence = elements.iter().skip(1).fold(
        ConstructorContextEvidence::default(),
        |evidence, element| {
            let ty = match element {
                CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
            };
            evidence.merged(constructor_context_evidence(
                ty,
                &alias.module,
                &alias.imports,
                &alias.params,
                scope,
                &mut active,
            ))
        },
    );
    evidence.union || (evidence.generic && !evidence.nominal_boundary)
}

#[derive(Clone, Copy, Default)]
struct ConstructorContextEvidence {
    union: bool,
    generic: bool,
    nominal_boundary: bool,
}

impl ConstructorContextEvidence {
    fn merged(self, other: Self) -> Self {
        Self {
            union: self.union || other.union,
            generic: self.generic || other.generic,
            nominal_boundary: self.nominal_boundary || other.nominal_boundary,
        }
    }
}

fn constructor_context_evidence(
    ty: &CoreType,
    module: &str,
    imports: &[String],
    generic_parameters: &[String],
    scope: &AliasScope<'_>,
    active: &mut HashSet<String>,
) -> ConstructorContextEvidence {
    match ty {
        CoreType::Union(_) => ConstructorContextEvidence {
            union: true,
            ..ConstructorContextEvidence::default()
        },
        CoreType::Named(name) if generic_parameters.iter().any(|parameter| parameter == name) => {
            ConstructorContextEvidence {
                generic: true,
                ..ConstructorContextEvidence::default()
            }
        }
        CoreType::Named(name) => {
            let Some((identity, alias)) = find_alias(name, module, imports, scope) else {
                return ConstructorContextEvidence {
                    nominal_boundary: true,
                    ..ConstructorContextEvidence::default()
                };
            };
            if !active.insert(identity.clone()) {
                return ConstructorContextEvidence::default();
            }
            let result = constructor_context_evidence(
                &alias.body,
                &alias.module,
                &alias.imports,
                generic_parameters,
                scope,
                active,
            );
            active.remove(&identity);
            result
        }
        CoreType::Apply { constructor, args } => {
            let Some((identity, alias)) = find_alias(constructor, module, imports, scope) else {
                return ConstructorContextEvidence {
                    nominal_boundary: true,
                    ..ConstructorContextEvidence::default()
                };
            };
            if alias.params.len() != args.len() || !active.insert(identity.clone()) {
                return ConstructorContextEvidence::default();
            }
            let values = alias
                .params
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect::<HashMap<_, _>>();
            let body = substitute(&alias.body, &values);
            let result = constructor_context_evidence(
                &body,
                &alias.module,
                &alias.imports,
                generic_parameters,
                scope,
                active,
            );
            active.remove(&identity);
            result
        }
        CoreType::List(element) => constructor_context_evidence(
            element,
            module,
            imports,
            generic_parameters,
            scope,
            active,
        ),
        CoreType::Tuple(elements) => elements.iter().fold(
            ConstructorContextEvidence::default(),
            |evidence, element| {
                evidence.merged(constructor_context_evidence(
                    match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    },
                    module,
                    imports,
                    generic_parameters,
                    scope,
                    active,
                ))
            },
        ),
        CoreType::Struct { fields, .. } => {
            fields
                .iter()
                .fold(ConstructorContextEvidence::default(), |evidence, field| {
                    evidence.merged(constructor_context_evidence(
                        &field.ty,
                        module,
                        imports,
                        generic_parameters,
                        scope,
                        active,
                    ))
                })
        }
        CoreType::Map(fields) => {
            fields
                .iter()
                .fold(ConstructorContextEvidence::default(), |evidence, field| {
                    evidence.merged(constructor_context_evidence(
                        &field.value,
                        module,
                        imports,
                        generic_parameters,
                        scope,
                        active,
                    ))
                })
        }
        CoreType::ValuedUnion { .. } | CoreType::Arrow { .. } => ConstructorContextEvidence {
            nominal_boundary: true,
            ..ConstructorContextEvidence::default()
        },
        CoreType::Int
        | CoreType::Float
        | CoreType::Number
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom
        | CoreType::Bool
        | CoreType::Term
        | CoreType::Deferred
        | CoreType::Dynamic
        | CoreType::Never
        | CoreType::AtomLiteral(_) => ConstructorContextEvidence::default(),
    }
}

pub(super) fn substitute(ty: &CoreType, values: &HashMap<String, CoreType>) -> CoreType {
    match ty {
        CoreType::Named(name) => values.get(name).cloned().unwrap_or_else(|| ty.clone()),
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor: constructor.clone(),
            args: args.iter().map(|ty| substitute(ty, values)).collect(),
        },
        CoreType::List(element) => CoreType::List(Box::new(substitute(element, values))),
        CoreType::Tuple(elements) => CoreType::Tuple(
            elements
                .iter()
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => CoreTupleTypeElem::Type(substitute(ty, values)),
                    CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                        name: name.clone(),
                        ty: substitute(ty, values),
                    },
                })
                .collect(),
        ),
        CoreType::Struct { name, fields } => CoreType::Struct {
            name: name.clone(),
            fields: CoreStructTypeField::map_types(fields, |ty| substitute(ty, values)),
        },
        CoreType::Map(fields) => CoreType::Map(
            fields
                .iter()
                .cloned()
                .map(|mut field| {
                    field.value = substitute(&field.value, values);
                    field
                })
                .collect(),
        ),
        CoreType::Arrow {
            params,
            return_type,
        } => CoreType::Arrow {
            params: params.iter().map(|ty| substitute(ty, values)).collect(),
            return_type: Box::new(substitute(return_type, values)),
        },
        CoreType::Union(types) => {
            CoreType::Union(types.iter().map(|ty| substitute(ty, values)).collect())
        }
        _ => ty.clone(),
    }
}
