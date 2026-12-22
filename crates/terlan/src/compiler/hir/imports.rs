use std::collections::{BTreeSet, HashMap};

use crate::terlan_syntax::{span::Span, SyntaxImportItem};

use crate::terlan_hir::{Diagnostic, ImportedItem, ModuleInterface, TypeVisibility};

pub(super) struct ImportResolutionTables<'a> {
    pub(super) types: &'a mut HashMap<String, ImportedItem>,
    pub(super) implicit_types: &'a mut HashMap<String, Option<ImportedItem>>,
    pub(super) traits: &'a mut HashMap<String, ImportedItem>,
    pub(super) constants: &'a mut HashMap<String, ImportedItem>,
    pub(super) diagnostics: &'a mut Vec<Diagnostic>,
}

/// Implicit names must not override a language type. An ordinary owner
/// still participates in duplicate import diagnostics.
fn can_bind_implicitly(provider: &str, name: &str) -> bool {
    !super::imported_type_refs::is_prelude_type(name)
        || matches!(
            (provider, name),
            ("std.core.Option", "Option")
                | ("std.core.Result", "Result")
                | ("std.core.Unit", "Unit")
                | ("std.collections.List", "List")
        )
}

/// Install only unambiguous shorthand names after resolving all explicit
/// imports. Local declarations and named imports always take precedence.
pub(super) fn finish_type_imports(
    module: &crate::terlan_syntax::SyntaxModuleOutput,
    mut implicit: HashMap<String, Option<ImportedItem>>,
    types: &mut HashMap<String, ImportedItem>,
) {
    if implicit.is_empty() {
        return;
    }
    use crate::terlan_syntax::SyntaxDeclarationPayload as Decl;
    for declaration in &module.declarations {
        if let Decl::Type { name, .. } | Decl::Struct { name, .. } = &declaration.payload {
            implicit.remove(name);
        }
    }
    for (name, item) in implicit {
        if let Some(item) = item {
            types.entry(name).or_insert(item);
        }
    }
}

/// Resolves one syntax-output import declaration.
///
/// Bind type, trait and constant names. During module resolution, also
/// validate explicit selectors independently of calls that might use them.
pub(crate) fn resolve_syntax_import(
    module_name: &str,
    items: &[SyntaxImportItem],
    check_selectors: bool,
    interfaces: &HashMap<String, ModuleInterface>,
    tables: &mut ImportResolutionTables<'_>,
) {
    let iface = interfaces.get(module_name);
    if let (Some(iface), Some(item), Some(owner_name)) =
        (iface, items.first(), module_name.rsplit('.').next())
    {
        // A wildcard or explicit owner already handles this binding, including
        // renames. Other selections implicitly expose the module's owner.
        let selects_owner = items
            .iter()
            .any(|item| item.name == "*" || item.name == owner_name);
        if !selects_owner
            && type_names_contains(iface, owner_name)
            && can_bind_implicitly(module_name, owner_name)
        {
            let owner = ImportedItem {
                local_name: owner_name.to_string(),
                source_module: module_name.to_string(),
                source_name: owner_name.to_string(),
                visibility: TypeVisibility::Public,
                span: item.span.into(),
            };
            if let Err(diagnostic) = insert_imported_type(owner, item.span.into(), tables.types) {
                tables.diagnostics.push(diagnostic);
            }
        }
    }
    for item in items {
        if item.name == "*" {
            if let Some(iface) = iface {
                resolve_wildcard_import(module_name, item, iface, tables)
            }
            continue;
        }

        if let Some(default_import) = resolve_default_type_import(module_name, item, interfaces) {
            if default_import.source_name != item.name {
                // A module alias explicitly binds the type. Without one, a
                // second provider makes the unqualified shorthand ambiguous.
                if item.as_alias.is_none() {
                    if !can_bind_implicitly(
                        &default_import.source_module,
                        &default_import.local_name,
                    ) {
                        continue;
                    }
                    tables
                        .implicit_types
                        .entry(default_import.local_name.clone())
                        .and_modify(|previous| {
                            if previous.as_ref().is_some_and(|bound| {
                                bound.source_module != default_import.source_module
                            }) {
                                *previous = None;
                            }
                        })
                        .or_insert(Some(default_import));
                } else if let Err(diagnostic) =
                    insert_imported_type(default_import, item.span.into(), tables.types)
                {
                    tables.diagnostics.push(diagnostic);
                }
            } else if let Some(provider) = interfaces.get(&default_import.source_module) {
                resolve_wildcard_import(&default_import.source_module, item, provider, tables);
            }
            continue;
        }

        if let Some(default_import) = resolve_default_trait_import(module_name, item, interfaces) {
            if let Err(diagnostic) =
                insert_imported_trait(default_import, item.span.into(), tables.traits)
            {
                tables.diagnostics.push(diagnostic);
            }
            continue;
        }

        let local_name = item.as_alias.clone().unwrap_or_else(|| item.name.clone());

        if let Some(iface) = iface {
            let has_public_type =
                iface.public_types.contains(&item.name) || iface.opaque_types.contains(&item.name);
            let has_public_constructor = iface
                .constructors
                .get(&item.name)
                .is_some_and(|signatures| signatures.iter().any(|signature| signature.public));
            let has_public_trait = iface.traits.contains_key(&item.name);
            let has_public_constant = iface.constants.contains_key(&item.name);

            if iface.private_types.contains(&item.name) {
                tables.diagnostics.push(Diagnostic {
                    span: item.span.into(),
                    message: format!("type {module_name}.{} is private", item.name),
                });
                continue;
            }

            if !has_public_type
                && !has_public_constructor
                && !has_public_trait
                && !has_public_constant
            {
                if check_selectors
                    && !interfaces.contains_key(&format!("{module_name}.{}", item.name))
                {
                    if let Some(message) = selector_error(iface, &item.name, interfaces) {
                        tables.diagnostics.push(Diagnostic {
                            span: item.span.into(),
                            message,
                        });
                    }
                }
                continue;
            }

            if has_public_constant {
                if !is_screaming_snake_case(&local_name) {
                    tables.diagnostics.push(Diagnostic {
                        span: item.span.into(),
                        message: format!(
                            "imported constant alias `{local_name}` must use SCREAMING_SNAKE_CASE"
                        ),
                    });
                    continue;
                }
                let imported = ImportedItem {
                    local_name: local_name.clone(),
                    source_module: module_name.to_string(),
                    source_name: item.name.clone(),
                    visibility: TypeVisibility::Public,
                    span: item.span.into(),
                };
                if tables
                    .constants
                    .insert(local_name.clone(), imported)
                    .is_some()
                {
                    tables.diagnostics.push(Diagnostic {
                        span: item.span.into(),
                        message: format!("duplicate imported constant `{local_name}`"),
                    });
                }
            }

            if has_public_type {
                let imported = ImportedItem {
                    local_name: local_name.clone(),
                    source_module: module_name.to_string(),
                    source_name: item.name.clone(),
                    visibility: TypeVisibility::Public,
                    span: item.span.into(),
                };
                if let Err(diagnostic) =
                    insert_imported_type(imported, item.span.into(), tables.types)
                {
                    tables.diagnostics.push(diagnostic);
                    continue;
                }
            }

            if has_public_trait {
                let imported = ImportedItem {
                    local_name: local_name.clone(),
                    source_module: module_name.to_string(),
                    source_name: item.name.clone(),
                    visibility: TypeVisibility::Public,
                    span: item.span.into(),
                };
                if let Err(diagnostic) =
                    insert_imported_trait(imported, item.span.into(), tables.traits)
                {
                    tables.diagnostics.push(diagnostic);
                    continue;
                }
            }

            if has_public_constructor && !has_public_type && !has_public_trait {
                let imported = ImportedItem {
                    local_name,
                    source_module: module_name.to_string(),
                    source_name: item.name.clone(),
                    visibility: TypeVisibility::Public,
                    span: item.span.into(),
                };
                if let Err(diagnostic) =
                    insert_imported_type(imported, item.span.into(), tables.types)
                {
                    tables.diagnostics.push(diagnostic);
                    continue;
                }
            }
        }
    }
}

/// A selection names the whole overload set. A private overload cannot
/// hide a public one. Source interfaces may know that a name is private,
/// while a published interface can only establish that it is absent.
fn selector_error(
    iface: &ModuleInterface,
    name: &str,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Option<String> {
    if iface.shapes.contains_key(name)
        || iface.expression_macros.keys().any(|(n, _)| n == name)
        || iface.const_functions.keys().any(|(n, _)| n == name)
    {
        return None;
    }
    match iface.valued_union_arm(name) {
        Ok(Some(_)) => return None,
        Err(_) => {
            return Some(format!(
                "ambiguous import `{}.{name}`: qualify the arm with its union type",
                iface.module
            ))
        }
        Ok(None) => {}
    }
    let mut private = None;
    for signature in iface
        .function_overloads
        .values()
        .flatten()
        .chain(iface.functions.values())
    {
        if signature.name != name {
            continue;
        }
        if signature.public {
            return None;
        }
        if signature.receiver_method {
            private = Some("receiver method");
        } else {
            private.get_or_insert("function");
        }
    }
    for implementation in &iface.trait_conformances {
        if implementation.is_negative {
            continue;
        }
        let reference = implementation
            .trait_ref
            .split('[')
            .next()
            .unwrap_or_default();
        let contract = match reference.rsplit_once('.') {
            None => iface.traits.get(reference),
            Some((module, symbol)) => interfaces
                .get(module)
                .and_then(|provider| provider.traits.get(symbol))
                .or_else(|| interfaces.get(reference)?.traits.get(symbol)),
        };
        if contract.is_some_and(|signature| signature.methods.contains_key(name)) {
            if implementation.public {
                return None;
            }
            private.get_or_insert("trait method");
        }
    }
    if iface.constructors.contains_key(name) {
        private = Some("constructor");
    }
    let provider = &iface.module;
    Some(match private {
        Some(kind) => format!("{kind} `{provider}.{name}` is private"),
        None => {
            format!("unknown import `{provider}.{name}` (not exported)")
        }
    })
}

fn is_screaming_snake_case(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('_')
        && !name.ends_with('_')
        && !name.contains("__")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && name.bytes().any(|byte| byte.is_ascii_uppercase())
}

/// Expands one wildcard import through a loaded module interface.
///
/// Inputs:
/// - `module_name`: provider module named by the import declaration.
/// - `item`: wildcard import item used only for source span diagnostics.
/// - `iface`: provider interface to expand.
/// - Mutable import tables and diagnostics sink.
///
/// Output:
/// - Import tables contain every public type, opaque type, trait, and
///   constructor-only symbol selected by the wildcard.
///
/// Transformation:
/// - Reuses ordinary selected-import insertion rules after expanding `*` into
///   stable sorted names. Type-only wildcard imports skip constructors.
fn resolve_wildcard_import(
    module_name: &str,
    item: &SyntaxImportItem,
    iface: &ModuleInterface,
    tables: &mut ImportResolutionTables<'_>,
) {
    let mut type_names = BTreeSet::new();
    type_names.extend(iface.public_types.iter().cloned());
    type_names.extend(iface.opaque_types.iter().cloned());

    for name in type_names {
        // A default import also exposes associated types. Rename only the
        // selected type, without adding a second binding under its old name.
        let local_name = if name == item.name {
            item.as_alias.as_ref().unwrap_or(&name)
        } else {
            &name
        };
        let imported = ImportedItem {
            local_name: local_name.clone(),
            source_module: module_name.to_string(),
            source_name: name,
            visibility: TypeVisibility::Public,
            span: item.span.into(),
        };
        if let Err(diagnostic) = insert_imported_type(imported, item.span.into(), tables.types) {
            tables.diagnostics.push(diagnostic);
        }
    }

    let trait_names = iface.traits.keys().cloned().collect::<BTreeSet<_>>();
    for name in trait_names {
        let imported = ImportedItem {
            local_name: name.clone(),
            source_module: module_name.to_string(),
            source_name: name,
            visibility: TypeVisibility::Public,
            span: item.span.into(),
        };
        if let Err(diagnostic) = insert_imported_trait(imported, item.span.into(), tables.traits) {
            tables.diagnostics.push(diagnostic);
        }
    }

    for name in iface.constants.keys() {
        tables
            .constants
            .entry(name.clone())
            .or_insert_with(|| ImportedItem {
                local_name: name.clone(),
                source_module: module_name.to_string(),
                source_name: name.clone(),
                visibility: TypeVisibility::Public,
                span: item.span.into(),
            });
    }

    let constructor_names = iface.constructors.keys().cloned().collect::<BTreeSet<_>>();
    for name in constructor_names {
        if type_names_contains(iface, &name) || iface.traits.contains_key(&name) {
            continue;
        }
        let has_public_constructor = iface
            .constructors
            .get(&name)
            .is_some_and(|signatures| signatures.iter().any(|signature| signature.public));
        if !has_public_constructor {
            continue;
        }
        let imported = ImportedItem {
            local_name: name.clone(),
            source_module: module_name.to_string(),
            source_name: name,
            visibility: TypeVisibility::Public,
            span: item.span.into(),
        };
        if let Err(diagnostic) = insert_imported_type(imported, item.span.into(), tables.types) {
            tables.diagnostics.push(diagnostic);
        }
    }
}

/// Returns whether a provider interface exports a type-like symbol.
fn type_names_contains(iface: &ModuleInterface, name: &str) -> bool {
    iface.public_types.contains(name) || iface.opaque_types.contains(name)
}

/// Prefer the module's namesake type, otherwise expose its sole public type.
/// Preserve the provider's declared name for type identity and receiver lookup.
fn resolve_default_type_import(
    module_name: &str,
    item: &SyntaxImportItem,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Option<ImportedItem> {
    let default_module = default_type_import_module_name(module_name, &item.name)?;
    let iface = interfaces.get(&default_module)?;
    if iface.private_types.contains(&item.name) {
        return None;
    }
    let source_name = if type_names_contains(iface, &item.name) {
        &item.name
    } else {
        // Explicit parent selections and default trait imports take precedence.
        if iface.traits.contains_key(&item.name)
            || interfaces.get(module_name).is_some_and(|parent| {
                type_names_contains(parent, &item.name)
                    || parent.traits.contains_key(&item.name)
                    || parent.constants.contains_key(&item.name)
                    || parent.constructors.contains_key(&item.name)
            })
        {
            return None;
        }
        let mut exports = iface.public_types.union(&iface.opaque_types);
        let only = exports.next()?;
        if exports.next().is_some() {
            return None;
        }
        only
    };
    Some(ImportedItem {
        local_name: item.as_alias.as_ref().unwrap_or(source_name).clone(),
        source_module: default_module,
        source_name: source_name.clone(),
        visibility: TypeVisibility::Public,
        span: item.span.into(),
    })
}

/// Resolves a selected default trait import through a child module interface.
///
/// Inputs:
/// - `module_name`: parser module prefix such as `std.collections`.
/// - `item`: selected import item such as `Enumerable`.
/// - `interfaces`: loaded provider interfaces.
///
/// Output:
/// - Imported trait metadata for `std.collections.Enumerable.Enumerable` when
///   that child module exists and exposes the selected trait.
///
/// Transformation:
/// - Mirrors default type import resolution for collapsed formatter output such
///   as `import std.collections.{Enumerable}.`.
fn resolve_default_trait_import(
    module_name: &str,
    item: &SyntaxImportItem,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Option<ImportedItem> {
    let default_module = default_type_import_module_name(module_name, &item.name)?;
    let iface = interfaces.get(&default_module)?;
    if !iface.traits.contains_key(&item.name) {
        return None;
    }

    let local_name = item.as_alias.clone().unwrap_or_else(|| item.name.clone());
    Some(ImportedItem {
        local_name,
        source_module: default_module,
        source_name: item.name.clone(),
        visibility: TypeVisibility::Public,
        span: item.span.into(),
    })
}

/// Builds the candidate module path for a default type import.
///
/// Inputs:
/// - `module_name`: parser module prefix.
/// - `item_name`: parser import item.
///
/// Output:
/// - Full module path candidate, or `None` when the parser did not produce a
///   module prefix.
///
/// Transformation:
/// - Joins the prefix and item with a dot, preserving source spelling so the
///   resolver can test whether that full path is an actual interface module.
fn default_type_import_module_name(module_name: &str, item_name: &str) -> Option<String> {
    (!module_name.is_empty()).then(|| format!("{module_name}.{item_name}"))
}

/// Inserts a resolved imported type while enforcing duplicate import rules.
///
/// Inputs:
/// - `imported`: resolved imported type metadata.
/// - `span`: source span used for diagnostics.
/// - `imported_types`: mutable local import table.
///
/// Output:
/// - `Ok(())` when the type was inserted or already imported from the same
///   provider.
/// - `Err(Diagnostic)` when the local name is already bound to a different
///   provider type.
///
/// Transformation:
/// - Centralizes duplicate handling for selected type imports and default type
///   exports so both forms produce identical resolver behavior.
fn insert_imported_type(
    imported: ImportedItem,
    span: Span,
    imported_types: &mut HashMap<String, ImportedItem>,
) -> Result<(), Diagnostic> {
    if let Some(existing) = imported_types.get(&imported.local_name) {
        if existing.source_module == imported.source_module
            && existing.source_name == imported.source_name
        {
            return Ok(());
        }
        return Err(Diagnostic {
            span,
            message: format!(
                "duplicate imported type name '{}': {}.{} conflicts with {}.{}",
                imported.local_name,
                existing.source_module,
                existing.source_name,
                imported.source_module,
                imported.source_name
            ),
        });
    }

    imported_types.insert(imported.local_name.clone(), imported);
    Ok(())
}

fn insert_imported_trait(
    imported: ImportedItem,
    span: Span,
    imported_traits: &mut HashMap<String, ImportedItem>,
) -> Result<(), Diagnostic> {
    if let Some(existing) = imported_traits.get(&imported.local_name) {
        if existing.source_module == imported.source_module
            && existing.source_name == imported.source_name
        {
            return Ok(());
        }
        return Err(Diagnostic {
            span,
            message: format!(
                "ambiguous imported trait alias '{}': {}.{} conflicts with {}.{}",
                imported.local_name,
                existing.source_module,
                existing.source_name,
                imported.source_module,
                imported.source_name
            ),
        });
    }
    imported_traits.insert(imported.local_name.clone(), imported);
    Ok(())
}
