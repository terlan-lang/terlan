//! Maps directly declared string dictionaries in the bundled TypeScript libraries.

use super::{TsDeclaration, TsDeclarationFile};
use crate::commands::bind::ts_parser_adapter::TsTypeAliasDeclaration;
use crate::commands::bind::ts_type_mapping::{TsMappedOptionality, TsPrimitiveType, TsTypeRef};
use std::collections::BTreeSet;

pub(super) fn project(files: &mut [(&str, TsDeclarationFile)]) {
    let mut standard = 0;
    let mut shadows = BTreeSet::new();
    for (namespace, file) in files.iter() {
        for declaration in &file.declarations {
            match declaration {
                TsDeclaration::TypeAlias(alias) if alias.name == "Record" => {
                    if *namespace == "std.js" && standard_record(alias) {
                        standard += 1;
                    } else {
                        shadows.insert(alias.namespace.clone());
                    }
                }
                TsDeclaration::Interface(interface) if interface.name == "Record" => {
                    shadows.insert(interface.namespace.clone());
                }
                _ => {}
            }
        }
    }
    if standard != 1 || shadows.contains("") {
        return;
    }
    for (_, file) in files {
        for declaration in &mut file.declarations {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            if alias.type_params.iter().any(|name| name == "Record")
                || shadows.iter().any(|scope| {
                    &alias.namespace == scope
                        || alias
                            .namespace
                            .strip_prefix(scope)
                            .is_some_and(|tail| tail.starts_with('.'))
                })
            {
                continue;
            }
            let TsTypeRef::Generic { name, args } = &mut alias.ty else {
                continue;
            };
            if name == "Record"
                && matches!(
                    args.as_slice(),
                    [TsTypeRef::Primitive(TsPrimitiveType::String), _]
                )
            {
                *name = "std.js.Record".into();
                args.remove(0);
            }
        }
    }
}

fn standard_record(alias: &TsTypeAliasDeclaration) -> bool {
    let (
        [key, value],
        TsTypeRef::MappedRecord {
            keys,
            remap: None,
            value: mapped_value,
            optionality: TsMappedOptionality::Preserve,
            inherits_optional: false,
            ..
        },
    ) = (alias.type_params.as_slice(), &alias.ty)
    else {
        return false;
    };
    alias.namespace.is_empty()
        && matches!(keys.as_ref(), TsTypeRef::Named(name) if name == key)
        && matches!(mapped_value.as_ref(), TsTypeRef::Named(name) if name == value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::bind::ts_parser_adapter::parse_ts_declaration_file;

    #[test]
    fn uses_the_standard_dictionary_without_rewriting_a_shadowed_alias() {
        let mut files = [
            (
                "std.js",
                parse_ts_declaration_file("type Record<K extends keyof any, T> = { [P in K]: T };")
                    .unwrap(),
            ),
            (
                "std.js.Dom",
                parse_ts_declaration_file(
                    r#"
                    declare namespace Host {
                        type Values = Record<string, number>;
                        type Flags = Record<"ready", boolean>;
                        namespace Shadowed {
                            type Record<K, V> = { key: K; value: V };
                            type Values = Record<string, number>;
                        }
                    }
                    "#,
                )
                .unwrap(),
            ),
        ];
        project(&mut files);
        let references = files[1]
            .1
            .declarations
            .iter()
            .filter_map(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                let TsTypeRef::Generic { name, args } = &alias.ty else {
                    return None;
                };
                Some((
                    alias.namespace.as_str(),
                    alias.name.as_str(),
                    name.as_str(),
                    args.len(),
                ))
            })
            .collect::<Vec<_>>();
        assert!(references.contains(&("Host", "Values", "std.js.Record", 1)));
        assert!(references.contains(&("Host", "Flags", "Record", 2)));
        assert!(references.contains(&("Host.Shadowed", "Values", "Record", 2)));
    }
}
