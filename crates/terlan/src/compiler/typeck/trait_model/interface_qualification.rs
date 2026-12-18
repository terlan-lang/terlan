use std::collections::HashMap;

use crate::terlan_hir::ModuleInterface;

use super::super::{
    interface_qualified_type_names, interface_type_names, normalize_type_param_name,
    parse_type_expr,
};
use super::imported_type_text_refs;
use crate::terlan_syntax::{lexer::lex, TokenKind};

/// Qualifies provider-local trait arguments from interface metadata.
///
/// Declared conformance binders are registered before parsing so they retain
/// lexical precedence over provider types with the same spelling.
pub(in super::super) fn qualify_interface_trait_type_args(
    type_args: &[String],
    generic_params: &[String],
    interface: &ModuleInterface,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Vec<String> {
    let names = imported_type_text_refs(&interface_qualified_type_names(interface));
    type_args
        .iter()
        .map(|text| {
            qualify_provider_type(text, generic_params, &names, interfaces)
                .unwrap_or_else(|| text.clone())
        })
        .collect()
}

/// Qualifies one provider-local type expression from interface metadata.
///
/// The returned text preserves declared generic binders while qualifying
/// provider-owned nominal type heads for consumer-side dispatch.
pub(in super::super) fn qualify_interface_trait_type_text(
    text: &str,
    generic_params: &[String],
    interface: &ModuleInterface,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Option<String> {
    let (mut vars, mut next_var) = declared_variables(generic_params);
    parse_type_expr(
        text,
        &interface_type_names(interface),
        &mut vars,
        &mut next_var,
    )?;
    let names = imported_type_text_refs(&interface_qualified_type_names(interface));
    qualify_provider_type(text, generic_params, &names, interfaces)
}

/// Creates the canonical type-variable namespace for one conformance.
fn declared_variables(generic_params: &[String]) -> (HashMap<String, usize>, usize) {
    let vars = generic_params
        .iter()
        .enumerate()
        .map(|(index, param)| (normalize_type_param_name(param), index))
        .collect();
    (vars, generic_params.len())
}

/// Qualify only names in the original syntax. Diagnostic formatting loses
/// tuple delimiters, field modifiers and the names of nested type variables.
fn qualify_provider_type(
    text: &str,
    params: &[String],
    names: &HashMap<String, String>,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Option<String> {
    let source = crate::terlan_hir::qualify_syntax_type_text_with_binders(text, names, params);
    if !source.contains('.') {
        return Some(source);
    }
    let tokens = lex(&source).ok()?;
    let mut output = String::new();
    let mut cursor = 0;
    let mut i = 0;
    while i < tokens.len() {
        let start = &tokens[i];
        i += 1;
        if !start.text.starts_with(char::is_lowercase) {
            continue;
        }
        let mut path = start.text.clone();
        while i + 1 < tokens.len()
            && tokens[i].kind == TokenKind::Dot
            && tokens[i + 1].text.starts_with(char::is_alphabetic)
        {
            path.push('.');
            path.push_str(&tokens[i + 1].text);
            i += 2;
        }
        if !path.contains('.') {
            continue;
        }
        output.push_str(&source[cursor..start.start]);
        output.push_str(&qualified_head(&path, interfaces));
        cursor = tokens[i - 1].end;
    }
    output.push_str(&source[cursor..]);
    Some(output)
}

/// Resolve a module's same-named default type without re-parsing its arguments.
fn qualified_head(text: &str, interfaces: &HashMap<String, ModuleInterface>) -> String {
    if let Some(qualified) = text.strip_prefix("std.core.") {
        let (owner, name) = qualified.split_once('.').unwrap_or((qualified, qualified));
        if owner == name
            && matches!(
                owner,
                "Int"
                    | "Float"
                    | "Number"
                    | "Binary"
                    | "String"
                    | "Atom"
                    | "Bool"
                    | "Term"
                    | "Dynamic"
                    | "Never"
            )
        {
            return owner.to_string();
        }
    }
    if let Some(interface) = interfaces.get(text) {
        if let Some(name) = text.rsplit('.').next().filter(|name| {
            interface.public_types.contains(*name) || interface.opaque_types.contains(*name)
        }) {
            return format!("{text}.{name}");
        }
    }
    text.to_owned()
}
