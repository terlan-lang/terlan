//! Completes bundled alias references with declared finite generic defaults.

use super::{qualified_input_namespace, terlan_type_name, TsDeclaration, TsDeclarationFile};
use crate::commands::bind::ts_parser_adapter::TsInterfaceMember;
use crate::commands::bind::ts_type_mapping::TsTypeRef;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(files: &mut [(&str, TsDeclarationFile)]) {
    let mut declarations = BTreeMap::new();
    for (root, file) in files.iter() {
        for declaration in &file.declarations {
            let (scope, name) = match declaration {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                TsDeclaration::Unsupported(_) => continue,
            };
            let qualified = qualified_name(root, scope, name);
            declarations
                .entry(qualified)
                .and_modify(|value| *value = None)
                .or_insert(Some(declaration));
        }
    }
    let mut defaults = BTreeMap::new();
    let mut key_aliases = BTreeMap::new();
    for (root, file) in files.iter() {
        for declaration in &file.declarations {
            let TsDeclaration::Interface(interface) = declaration else {
                continue;
            };
            let name = qualified_name(root, &interface.namespace, &interface.name);
            if interface.type_defaults.is_empty()
                || declarations.get(&name).is_none_or(Option::is_none)
            {
                continue;
            }
            let arguments = interface
                .type_defaults
                .iter()
                .map(|default| {
                    let TsTypeRef::Named(alias) = default.as_ref()? else {
                        return None;
                    };
                    let path = qualified_name(root, &interface.namespace, alias);
                    let Some(TsDeclaration::TypeAlias(declaration)) = declarations.get(&path)?
                    else {
                        return None;
                    };
                    let keys =
                        finite_keys(&declaration.ty, root, &declaration.namespace, &declarations)?;
                    Some((path, keys))
                })
                .collect::<Option<Vec<_>>>();
            let Some(arguments) = arguments else {
                continue;
            };
            defaults.insert(
                name,
                arguments
                    .iter()
                    .map(|(path, _)| TsTypeRef::Named(path.clone()))
                    .collect::<Vec<_>>(),
            );
            key_aliases.extend(arguments);
        }
    }
    drop(declarations);
    for (root, file) in files {
        for declaration in &mut file.declarations {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            if !alias.type_params.is_empty() {
                continue;
            }
            let name = qualified_name(root, &alias.namespace, &alias.name);
            if let Some(keys) = key_aliases.remove(&name) {
                alias.ty = keys;
            } else {
                complete(&mut alias.ty, root, &alias.namespace, &defaults);
            }
        }
    }
}

fn qualified_name(root: &str, scope: &str, name: &str) -> String {
    format!(
        "{}.{}",
        qualified_input_namespace(root, scope),
        terlan_type_name(name)
    )
}

fn finite_keys(
    ty: &TsTypeRef,
    root: &str,
    scope: &str,
    declarations: &BTreeMap<String, Option<&TsDeclaration>>,
) -> Option<TsTypeRef> {
    let TsTypeRef::KeyOf(operand) = ty else {
        return None;
    };
    let TsTypeRef::Named(name) = operand.as_ref() else {
        return None;
    };
    let Some(TsDeclaration::Interface(interface)) =
        declarations.get(&qualified_name(root, scope, name))?
    else {
        return None;
    };
    if !interface.type_params.is_empty()
        || !interface.parents.is_empty()
        || interface.members.is_empty()
    {
        return None;
    }
    let names = interface
        .members
        .iter()
        .map(|member| match member {
            TsInterfaceMember::Property(property)
                if property.computed_key.is_none()
                    && !property.name.starts_with(|ch: char| ch.is_ascii_digit()) =>
            {
                Some(property.name.as_str())
            }
            _ => None,
        })
        .collect::<Option<BTreeSet<_>>>()?;
    let keys = names
        .into_iter()
        .map(|name| {
            Some(TsTypeRef::Generic {
                name: "Atom".into(),
                args: vec![TsTypeRef::Named(serde_json::to_string(name).ok()?)],
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(TsTypeRef::Union(keys))
}

fn complete(
    ty: &mut TsTypeRef,
    root: &str,
    scope: &str,
    defaults: &BTreeMap<String, Vec<TsTypeRef>>,
) {
    match ty {
        TsTypeRef::Named(name) => {
            if let Some(args) = defaults.get(&qualified_name(root, scope, name)) {
                *ty = TsTypeRef::Generic {
                    name: name.clone(),
                    args: args.clone(),
                };
            }
        }
        TsTypeRef::Generic { args, .. } | TsTypeRef::Union(args) => {
            for argument in args {
                complete(argument, root, scope, defaults);
            }
        }
        TsTypeRef::Array(element) | TsTypeRef::ReadonlyArray(element) => {
            complete(element, root, scope, defaults);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::bind::ts_parser_adapter::parse_ts_declaration_file;
    use crate::commands::bind::ts_type_mapping::map_ts_type_to_terlan;

    #[test]
    fn keeps_scoped_finite_defaults_and_leaves_explicit_arguments_alone() {
        let input = parse_ts_declaration_file(
            r#"
            declare namespace Host {
                interface KeyMap { Upper: number; lower: number; }
                type Key = keyof KeyMap;
                interface Value<T extends Key = Key> { }
                type Export = Value;
                type Explicit = Value<"lower">;
            }
            "#,
        )
        .unwrap();
        let mut files = [("std.js.Dom", input)];
        project(&mut files);
        let aliases = files[0]
            .1
            .declarations
            .iter()
            .filter_map(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                Some((alias.name.as_str(), &alias.ty))
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            map_ts_type_to_terlan(aliases["Key"]).terlan_type.as_deref(),
            Some(r#"Atom["Upper"] | Atom["lower"]"#),
        );
        assert_eq!(
            map_ts_type_to_terlan(aliases["Export"])
                .terlan_type
                .as_deref(),
            Some("Value[std.js.Dom.Host.Key]"),
        );
        assert!(
            matches!(aliases["Explicit"], TsTypeRef::Generic { args, .. }
            if args == &[TsTypeRef::StringLiteral("lower".into())])
        );
    }
}
