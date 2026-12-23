use std::collections::HashMap;

use crate::terlan_syntax::{SyntaxDeclarationPayload, SyntaxImportKind, SyntaxModuleOutput};

/// Collects source-visible imported type references from import declarations.
///
/// Inputs:
/// - `module`: syntax-output module whose import declarations are scanned.
///
/// Output:
/// - Map from local imported type name or alias to fully qualified type name.
///
/// Transformation:
/// - Uses the import declaration shape directly so interface extraction can
///   qualify conformance facts without requiring a full resolver pass or a
///   serialized interface schema change.
pub(super) fn collect_syntax_imported_type_refs(
    module: &SyntaxModuleOutput,
) -> HashMap<String, String> {
    let mut refs = collect_syntax_type_refs(module, true);
    // Importing an operation module does not introduce a second nominal
    // representation of the corresponding primitive in a trait signature.
    for target in refs.values_mut() {
        if let Some(
            name @ ("Int" | "Float" | "Number" | "String" | "Text" | "Binary" | "Bool" | "Atom"),
        ) = target.strip_prefix("std.core.")
        {
            *target = name.to_owned();
        }
    }
    refs
}

fn collect_syntax_type_refs(
    module: &SyntaxModuleOutput,
    include_default_imports: bool,
) -> HashMap<String, String> {
    let mut refs = HashMap::new();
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
        if items.is_empty() {
            if let Some(name) = module_name.rsplit('.').next().filter(|name| {
                name.starts_with(char::is_uppercase)
                    && (include_default_imports || !is_prelude_helper(name))
            }) {
                refs.insert(name.to_string(), module_name.clone());
            }
        }
        for item in items {
            if !item.name.starts_with(char::is_uppercase) {
                continue;
            }
            let selected_from_provider = selects_provider_symbols(module_name, *is_selected);
            if !include_default_imports && !selected_from_provider && is_prelude_helper(&item.name)
            {
                continue;
            }
            let local_name = item.as_alias.clone().unwrap_or_else(|| item.name.clone());
            if let Some(target) = imported_type_ref_target(module_name, &item.name, *is_selected) {
                refs.insert(local_name, target);
            }
        }
    }
    if let Some(default_name) = module.module_name.rsplit('.').next() {
        let declares_default_type = module.declarations.iter().any(|declaration| {
            matches!(
                &declaration.payload,
                SyntaxDeclarationPayload::Type { name, .. }
                    | SyntaxDeclarationPayload::Struct { name, .. }
                    if name == default_name
            )
        });
        if declares_default_type {
            refs.insert(
                module.module_name.clone(),
                format!("{}.{}", module.module_name, default_name),
            );
        }
    }
    refs
}

/// Collects selected type names and module-prefix aliases used by callable
/// annotations without treating a default module import as a type alias.
pub(crate) fn collect_syntax_callable_type_refs(
    module: &SyntaxModuleOutput,
) -> HashMap<String, String> {
    let mut refs = collect_syntax_type_refs(module, false);
    for_each_module_alias(module, |alias, canonical| {
        refs.insert(format!("{alias}."), canonical);
    });
    refs
}

// Grouped imports can name modules in a namespace (http.{Sse}) or
// individual exports of a module (http.Sse.{Handler}).
fn selects_provider_symbols(module_name: &str, is_selected: bool) -> bool {
    is_selected
        && module_name
            .rsplit('.')
            .next()
            .is_some_and(|name| name.starts_with(char::is_uppercase))
}

/// Selected symbols do not bring their provider's namespace into scope.
pub(super) fn for_each_module_alias(
    module: &SyntaxModuleOutput,
    mut visit: impl FnMut(&str, String),
) {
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
        if items.is_empty() {
            if let Some(local_name) = module_name.rsplit('.').next() {
                visit(local_name, module_name.clone());
            }
            continue;
        }
        if !selects_provider_symbols(module_name, *is_selected) {
            for item in items {
                let local_name = item.as_alias.as_deref().unwrap_or(&item.name);
                visit(local_name, format!("{module_name}.{}", item.name));
            }
        }
    }
}

/// Qualifies imported type heads inside one conformance type expression.
///
/// Inputs:
/// - `text`: normalized type text from a trait conformance.
/// - `imported_type_refs`: local imported names mapped to qualified names.
///
/// Output:
/// - Type text with imported heads rewritten.
///
/// Transformation:
/// - Rewrites exact imported heads and recursively rewrites top-level generic
///   arguments. Generic variables and higher-kinded variables are preserved.
pub(crate) fn qualify_syntax_type_text(
    text: &str,
    imported_type_refs: &HashMap<String, String>,
) -> String {
    let mut qualified = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut qualified_heads = imported_type_refs
        .iter()
        .filter(|(visible, target)| {
            visible.contains('.')
                && !visible.ends_with('.')
                && *visible != *target
                && visible.starts_with(char::is_uppercase)
        })
        .collect::<Vec<_>>();
    qualified_heads.sort_by(|(left, _), (right, _)| {
        right.len().cmp(&left.len()).then_with(|| left.cmp(right))
    });

    while index < text.len() {
        let ch = text[index..].chars().next().expect("valid type text index");
        if ch == '"' || ch == '\'' {
            qualified.push(ch);
            index += ch.len_utf8();
            while index < text.len() {
                let next = text[index..]
                    .chars()
                    .next()
                    .expect("valid quoted type text");
                qualified.push(next);
                index += next.len_utf8();
                if next == '\\' && index < text.len() {
                    let escaped = text[index..]
                        .chars()
                        .next()
                        .expect("valid escaped type text");
                    qualified.push(escaped);
                    index += escaped.len_utf8();
                } else if next == ch {
                    break;
                }
            }
            continue;
        }
        if ch == '_' || ch.is_ascii_alphabetic() {
            let token_preceded_by_dot = text[..index].trim_end().ends_with('.');
            if !token_preceded_by_dot {
                if let Some((visible, target)) = qualified_heads.iter().find(|(visible, _)| {
                    let remaining = &text[index..];
                    if !remaining.starts_with(visible.as_str()) {
                        return false;
                    }
                    remaining[visible.len()..]
                        .chars()
                        .next()
                        .is_none_or(|next| {
                            next != '.' && next != '_' && !next.is_ascii_alphanumeric()
                        })
                }) {
                    qualified.push_str(target);
                    index += visible.len();
                    continue;
                }
            }
            let start = index;
            index += ch.len_utf8();
            while index < text.len() {
                let next = text[index..].chars().next().expect("valid type text index");
                if next == '_' || next.is_ascii_alphanumeric() {
                    index += next.len_utf8();
                } else {
                    break;
                }
            }
            let name = &text[start..index];
            // Syntax type text may be rendered with whitespace around module
            // separators (for example `provider . Type`). Treat that exactly
            // like `provider.Type`; otherwise the member token is mistaken
            // for an unqualified import and receives its provider twice.
            let preceded_by_dot = text[..start].trim_end().ends_with('.');
            let followed_by_dot = text[index..].trim_start().starts_with('.');
            if !preceded_by_dot && followed_by_dot && name.starts_with(char::is_lowercase) {
                // A lower-case leading segment is already a canonical module
                // path, never a local type/module alias to expand again.
                qualified.push_str(name);
                continue;
            }
            if !preceded_by_dot && followed_by_dot {
                let member_start = index + 1;
                let mut member_end = member_start;
                while member_end < text.len() {
                    let next = text[member_end..]
                        .chars()
                        .next()
                        .expect("valid qualified type text index");
                    if next == '_' || next.is_ascii_alphanumeric() {
                        member_end += next.len_utf8();
                    } else {
                        break;
                    }
                }
                let visible_name = &text[start..member_end];
                if !text[member_end..].starts_with('.') {
                    if let Some(target) = imported_type_refs.get(visible_name) {
                        qualified.push_str(target);
                        index = member_end;
                        continue;
                    }
                }
                if let Some(target) = imported_type_refs.get(&format!("{name}.")) {
                    qualified.push_str(target);
                    continue;
                }
                if let Some(target) = imported_type_refs.get(name) {
                    let duplicated_default_type = format!(".{name}.{name}");
                    let module_target = target
                        .strip_suffix(&duplicated_default_type)
                        .map(|prefix| format!("{prefix}.{name}"))
                        .unwrap_or_else(|| target.clone());
                    qualified.push_str(&module_target);
                    continue;
                }
            } else if !preceded_by_dot {
                if let Some(target) = imported_type_refs.get(name) {
                    qualified.push_str(target);
                    continue;
                }
            }
            qualified.push_str(name);
            continue;
        }
        qualified.push(ch);
        index += ch.len_utf8();
    }

    qualified
}

/// Qualifies imported type heads without rewriting declared generic binders.
///
/// Binder names have lexical precedence over imports. Filtering the reference
/// map before ordinary qualification makes that precedence explicit for every
/// interface-generation caller and keeps the original text transformation
/// shared with non-generic declarations.
pub(crate) fn qualify_syntax_type_text_with_binders(
    text: &str,
    imported_type_refs: &HashMap<String, String>,
    generic_params: &[String],
) -> String {
    if generic_params.is_empty() {
        return qualify_syntax_type_text(text, imported_type_refs);
    }
    let binders = generic_params
        .iter()
        .filter_map(|param| {
            let name = param
                .trim()
                .trim_start_matches(['-', '+'])
                .chars()
                .take_while(|ch| *ch == '_' || ch.is_ascii_alphanumeric())
                .collect::<String>();
            (!name.is_empty()).then_some(name)
        })
        .collect::<Vec<_>>();
    let visible = imported_type_refs
        .iter()
        .filter(|(name, _)| {
            let root = name.trim_end_matches('.').split('.').next().unwrap_or(name);
            !binders.iter().any(|binder| binder == root)
        })
        .map(|(name, target)| (name.clone(), target.clone()))
        .collect();
    qualify_syntax_type_text(text, &visible)
}

/// Builds the fully qualified target for one imported type-like reference.
///
/// Inputs:
/// - `module_name`: syntax-output module prefix from the import declaration.
/// - `item_name`: imported symbol name.
/// - `is_selected`: whether the source used selected import syntax.
///
/// Output:
/// - Fully qualified type reference used in generated interface summaries.
///
/// Transformation:
/// - Qualifies selected types and namespace-group default types.
/// - Uses the provider module path for its same-named primary type.
/// - Preserves prelude type heads when importing their helper modules.
fn imported_type_ref_target(
    module_name: &str,
    item_name: &str,
    is_selected: bool,
) -> Option<String> {
    Some(if selects_provider_symbols(module_name, is_selected) {
        super::naming::public_type_path(module_name, item_name)
    } else {
        format!("{module_name}.{item_name}")
    })
}

/// Only the declaring scope may bind these compiler type spellings to a
/// user declaration. Seeing a namesake elsewhere in the graph is insufficient.
pub(crate) fn is_callable_type_name(name: &str) -> bool {
    matches!(name, "Callable" | "Effects" | "EmptyEffects")
}

/// Interfaces publish the module path for its same-named primary type.
pub(crate) const CALLABLE_MODULE: &str = "std.core.Callable";
pub(crate) const CALLABLE_TYPE_PATH: &str = "std.core.Callable.Callable";

/// An implicit single export must never shadow a language-owned type.
pub(super) fn is_prelude_type(name: &str) -> bool {
    name == "Array" || is_callable_type_name(name) || is_prelude_helper(name)
}

/// A helper import such as std.collections.List leaves List[T] portable.
/// Fixed arrays have no such helper. Importing an Array module explicitly
/// names a nominal provider, which must survive in exported signatures.
fn is_prelude_helper(name: &str) -> bool {
    matches!(
        name,
        "Bool"
            | "Int"
            | "Float"
            | "String"
            | "Text"
            | "Atom"
            | "Dynamic"
            | "Never"
            | "Term"
            | "Unit"
            | "List"
            | "Binary"
            | "Number"
            | "Type"
            | "Ast"
            | "Html"
            | "Option"
            | "Result"
    )
}

#[cfg(test)]
#[path = "imported_type_refs_test.rs"]
mod tests;
