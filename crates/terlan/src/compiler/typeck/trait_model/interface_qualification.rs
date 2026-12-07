use std::collections::HashMap;

use crate::terlan_hir::ModuleInterface;

use super::super::{
    interface_qualified_type_names, interface_type_names, normalize_type_param_name,
    parse_type_expr, pretty_type, qualify_type_names, substitute_type_vars, Type,
};
use super::{parse_trait_instance_from_text, trait_instance_key};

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
    let (mut vars, mut next_var) = declared_variables(generic_params);
    let alias_names = interface_type_names(interface);
    let qualified_names = interface_qualified_type_names(interface);
    type_args
        .iter()
        .map(|arg| {
            let Some(parsed) = parse_type_expr(arg, &alias_names, &mut vars, &mut next_var) else {
                return arg.clone();
            };
            let qualified = qualify_type_names(&parsed, &qualified_names);
            let qualified = pretty_type(&substitute_type_vars(&qualified, &variable_names(&vars)));
            qualify_default_module_type_text(&qualified, interfaces)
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
    let alias_names = interface_type_names(interface);
    let qualified_names = interface_qualified_type_names(interface);
    let parsed = parse_type_expr(text, &alias_names, &mut vars, &mut next_var)?;
    let qualified = qualify_type_names(&parsed, &qualified_names);
    let qualified = pretty_type(&substitute_type_vars(&qualified, &variable_names(&vars)));
    Some(qualify_default_module_type_text(&qualified, interfaces))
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

/// Reifies parsed variables back to their declared source names.
fn variable_names(vars: &HashMap<String, usize>) -> HashMap<usize, Type> {
    vars.iter()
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
        .collect()
}

/// Resolves module shorthand to a loaded module's same-named default type.
fn qualify_default_module_type_text(
    text: &str,
    interfaces: &HashMap<String, ModuleInterface>,
) -> String {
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
    let Some(mut parsed) = parse_trait_instance_from_text(text) else {
        return text.to_string();
    };
    if let Some(interface) = interfaces.get(&parsed.name) {
        if let Some(default_name) = parsed.name.rsplit('.').next().filter(|name| {
            interface.public_types.contains(*name) || interface.opaque_types.contains(*name)
        }) {
            parsed.name = format!("{}.{}", parsed.name, default_name);
        }
    }
    parsed.type_args = parsed
        .type_args
        .iter()
        .map(|arg| qualify_default_module_type_text(arg, interfaces))
        .collect();
    trait_instance_key(&parsed).unwrap_or_else(|| text.to_string())
}
