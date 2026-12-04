//! Resolves record property projections once the entry and field are known.

use crate::support::js_binding_registry::{self, RecordKeys, TypeScriptValueShape};
use crate::support::record_property_projection::{
    common_keys, indexed_types, indexed_write_type, infer_property, required_property_types,
    ProjectionField, ProjectionType,
};
use crate::terlan_typeck::{MapFieldType, Type};
use std::collections::{HashMap, HashSet};

pub(crate) fn is_indexed_receiver(ty: &Type) -> bool {
    let Type::Named {
        module: Some(module),
        name,
        ..
    } = ty
    else {
        return false;
    };
    let path = crate::terlan_hir::public_type_path(module, name);
    js_binding_registry::registry().is_ok_and(|registry| registry.has_indexed_receiver(&path))
}

pub(crate) fn has_declared_record_shape(ty: &Type) -> bool {
    match ty {
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.is_empty() => {
            let path = crate::terlan_hir::public_type_path(module, name);
            js_binding_registry::typescript_record_shape(&path).is_some()
        }
        Type::Union(arms) => arms.iter().any(has_declared_record_shape),
        _ => false,
    }
}

pub(super) fn project(arguments: &[Type]) -> Option<Type> {
    let [shape, key, Type::LiteralAtom(property)] = arguments else {
        return None;
    };
    let inferred = infer_property(shape, key, property, projection_type, field)?;
    Some(if inferred.is_empty() {
        dictionary(Type::Never)
    } else {
        super::normalize_union(inferred)
    })
}

pub(super) fn index(arguments: &[Type]) -> Option<Type> {
    index_with(arguments, field)
}

pub(super) fn read_index(arguments: &[Type]) -> Option<Type> {
    index_with(arguments, |shape, key| {
        field(shape, key).map(ProjectionField::for_read)
    })
}

pub(super) fn write_index(arguments: &[Type]) -> Option<Type> {
    let [shape, key] = arguments else {
        return None;
    };
    indexed_write_type(
        shape,
        key,
        projection_type,
        writable_field,
        |left, right| Type::Named {
            module: Some("std.js.Intersection".into()),
            name: "Intersection".into(),
            args: vec![left, right],
        },
    )
}

pub(crate) fn is_writable_key(shape: &Type, key: &Type) -> bool {
    indexed_types(shape, key, projection_type, writable_field)
        .is_some_and(|entries| !entries.is_empty())
}

fn index_with(
    arguments: &[Type],
    lookup: impl Fn(&Type, Option<&str>) -> Option<ProjectionField<Type>>,
) -> Option<Type> {
    let [shape, key] = arguments else {
        return None;
    };
    index_key_with(shape, key, lookup)
}

pub(crate) fn index_key_with(
    shape: &Type,
    key: &Type,
    lookup: impl Fn(&Type, Option<&str>) -> Option<ProjectionField<Type>>,
) -> Option<Type> {
    let mut values = Vec::new();
    for (value, required) in indexed_types(shape, key, projection_type, lookup)? {
        values.push(value);
        if !required {
            values.push(host_type("std.js.Undefined", "Undefined"));
        }
    }
    Some(super::normalize_union(values))
}

pub(super) fn key_of(arguments: &[Type]) -> Option<Type> {
    let [shape] = arguments else {
        return None;
    };
    if *shape == Type::Never {
        return Some(super::normalize_union(vec![
            Type::Binary,
            host_type("std.js.Number", "JsNumber"),
            host_type("std.js.Symbol", "Symbol"),
        ]));
    }
    Some(match common_keys(shape, projection_type, record_keys)? {
        RecordKeys::All => Type::Binary,
        RecordKeys::Finite(keys) => {
            super::normalize_union(keys.into_iter().map(Type::LiteralAtom).collect())
        }
    })
}

pub(super) fn infer_required(arguments: &[Type]) -> Option<Type> {
    let [shape, Type::LiteralAtom(property)] = arguments else {
        return None;
    };
    if *shape == Type::Never {
        return Some(host_type("std.js.Unknown", "Unknown"));
    }
    Some(super::normalize_union(required_property_types(
        shape,
        property,
        projection_type,
        field,
    )?))
}

fn host_type(module: &str, name: &str) -> Type {
    Type::Named {
        module: Some(module.into()),
        name: name.into(),
        args: vec![],
    }
}

fn record_keys(shape: &Type) -> Option<RecordKeys> {
    if matches!(field(shape, None), Some(ProjectionField::Index(_))) {
        return Some(RecordKeys::All);
    }
    match shape {
        Type::Map(fields) => Some(RecordKeys::Finite(
            fields
                .iter()
                .map(|field| serde_json::from_str(&field.key).unwrap_or_else(|_| field.key.clone()))
                .collect(),
        )),
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.is_empty() => {
            let path = crate::terlan_hir::public_type_path(module, name);
            js_binding_registry::typescript_record_key_domain(&path)
        }
        _ => None,
    }
}

pub(crate) fn projection_type(ty: &Type) -> ProjectionType<'_, Type> {
    match ty {
        Type::LiteralAtom(key) => ProjectionType::LiteralKey(key),
        Type::Binary => ProjectionType::String,
        Type::Union(arms) => ProjectionType::Union(arms),
        Type::Never => ProjectionType::Never,
        Type::Bool
        | Type::Int
        | Type::Float
        | Type::Number
        | Type::LiteralBool(_)
        | Type::LiteralInt(_)
        | Type::List(_)
        | Type::Tuple(_)
        | Type::Map(_)
        | Type::Array { .. }
        | Type::Function { .. }
        | Type::Callable { .. } => ProjectionType::NonNullish,
        Type::Named {
            module: Some(module),
            name,
            ..
        } => {
            let path = crate::terlan_hir::public_type_path(module, name);
            match path.as_str() {
                "std.js.Undefined" => ProjectionType::Undefined,
                "std.js.Null" => ProjectionType::Null,
                "std.js.Unknown" => ProjectionType::Unknown,
                _ if js_binding_registry::is_declared_non_nullish_type(&path) => {
                    ProjectionType::NonNullish
                }
                _ => ProjectionType::Other,
            }
        }
        _ => ProjectionType::Other,
    }
}

pub(crate) fn field(shape: &Type, key: Option<&str>) -> Option<ProjectionField<Type>> {
    field_for_access(shape, key, false)
}

fn writable_field(shape: &Type, key: Option<&str>) -> Option<ProjectionField<Type>> {
    field_for_access(shape, key, true)
}

fn field_for_access(shape: &Type, key: Option<&str>, write: bool) -> Option<ProjectionField<Type>> {
    if let Some((value, readonly)) = dictionary_type(shape) {
        return (!write || !readonly).then_some(ProjectionField::Index(value));
    }
    match shape {
        Type::Map(fields) => Some(
            match fields.iter().find(|field| {
                key.is_some_and(|key| js_binding_registry::record_key_matches(&field.key, key))
            }) {
                Some(field) if write && field.readonly => return None,
                Some(field) => ProjectionField::Named {
                    value: field.value.clone(),
                    required: field.required,
                },
                _ if fields.is_empty() => ProjectionField::EmptyRecord,
                _ => ProjectionField::Missing,
            },
        ),
        Type::Named {
            module: Some(module),
            name,
            args,
        } => {
            if !args.is_empty() {
                return None;
            }
            let path = crate::terlan_hir::public_type_path(module, name);
            let shape = js_binding_registry::typescript_record_shape(&path)?;
            Some(
                match shape.iter().find(|field| Some(field.key.as_str()) == key) {
                    Some(field) if write && field.readonly => return None,
                    Some(field) => ProjectionField::Named {
                        value: declared_type(&field.value)?,
                        required: field.required,
                    },
                    None if shape.is_empty() => ProjectionField::EmptyRecord,
                    None => ProjectionField::Missing,
                },
            )
        }
        _ => None,
    }
}

pub(crate) fn dictionary_type(ty: &Type) -> Option<(Type, bool)> {
    let Type::Named {
        module: Some(module),
        name,
        args,
    } = ty
    else {
        return None;
    };
    if matches!(
        (module.as_str(), name.as_str()),
        ("std.js.Record", "Record")
            | ("std.js.ReadonlyRecord", "ReadonlyRecord")
            | ("std.js", "Record" | "ReadonlyRecord")
    ) {
        let [value] = args.as_slice() else {
            return None;
        };
        return Some((value.clone(), name == "ReadonlyRecord"));
    }
    if !args.is_empty() {
        return None;
    }
    let path = crate::terlan_hir::public_type_path(module, name);
    let (element, readonly) =
        js_binding_registry::typescript_dictionary_shape(&path)?.dictionary_element()?;
    Some((declared_type(element)?, readonly))
}

fn dictionary(value: Type) -> Type {
    Type::Named {
        module: Some("std.js.Record".into()),
        name: "Record".into(),
        args: vec![value],
    }
}

pub(crate) fn declared_type(shape: &TypeScriptValueShape) -> Option<Type> {
    match shape {
        TypeScriptValueShape::Type(text) if text == "std.js.Null" => {
            Some(host_type("std.js.Null", "Null"))
        }
        TypeScriptValueShape::Type(text) if text == "std.js.Undefined" => {
            Some(host_type("std.js.Undefined", "Undefined"))
        }
        TypeScriptValueShape::Type(text) => {
            static BUILTIN_TYPES: std::sync::LazyLock<HashSet<String>> =
                std::sync::LazyLock::new(|| HashSet::from(["Unit".into()]));
            let mut vars = HashMap::new();
            let ty = super::parse_type_expr(text, &BUILTIN_TYPES, &mut vars, &mut 0)?;
            vars.is_empty().then_some(ty)
        }
        TypeScriptValueShape::Application {
            constructor,
            arguments,
        } => {
            let (module, name) = constructor.rsplit_once('.')?;
            Some(Type::Named {
                module: Some(module.into()),
                name: name.into(),
                args: arguments.iter().map(declared_type).collect::<Option<_>>()?,
            })
        }
        TypeScriptValueShape::Function { parameters, result } => Some(Type::Function {
            params: parameters
                .iter()
                .map(declared_type)
                .collect::<Option<_>>()?,
            ret: Box::new(declared_type(result)?),
        }),
        TypeScriptValueShape::Record(fields) => fields
            .iter()
            .map(|field| {
                Some(MapFieldType {
                    key: field.key.clone(),
                    value: declared_type(&field.value)?,
                    required: field.required,
                    readonly: field.readonly,
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(Type::Map),
        TypeScriptValueShape::Dictionary(value) => Some(dictionary(declared_type(value)?)),
        TypeScriptValueShape::ReadonlyDictionary(value) => Some(Type::Named {
            module: Some("std.js.ReadonlyRecord".into()),
            name: "ReadonlyRecord".into(),
            args: vec![declared_type(value)?],
        }),
        TypeScriptValueShape::Union(arms) => arms
            .iter()
            .map(declared_type)
            .collect::<Option<Vec<_>>>()
            .map(Type::Union),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_index_reads_account_for_missing_dictionary_entries() {
        let args = [dictionary(Type::Bool), Type::Binary];
        let undefined = host_type("std.js.Undefined", "Undefined");
        assert_eq!(index(&args), Some(Type::Bool));
        assert_eq!(
            read_index(&args),
            Some(super::super::normalize_union(vec![Type::Bool, undefined])),
        );
        let args = [
            record("ready", Type::Bool, true),
            Type::LiteralAtom("ready".into()),
        ];
        assert_eq!(read_index(&args), Some(Type::Bool));
    }

    #[test]
    fn projected_write_requires_every_selected_field_to_be_writable() {
        let mut locked = property("locked", Type::Bool, true);
        locked.readonly = true;
        let shape = Type::Map(vec![locked, property("edit", Type::Bool, true)]);
        let locked = Type::LiteralAtom("locked".into());
        let edit = Type::LiteralAtom("edit".into());
        let both = Type::Union(vec![locked.clone(), edit.clone()]);

        assert_eq!(
            read_index(&[shape.clone(), locked.clone()]),
            Some(Type::Bool)
        );
        assert!(!is_writable_key(&shape, &locked));
        assert!(is_writable_key(&shape, &edit));
        assert!(!is_writable_key(&shape, &both));
        assert!(write_index(&[shape, both]).is_none());
    }

    fn property(key: &str, value: Type, required: bool) -> MapFieldType {
        MapFieldType {
            key: key.into(),
            value,
            required,
            readonly: false,
        }
    }

    fn record(key: &str, value: Type, required: bool) -> Type {
        Type::Map(vec![property(key, value, required)])
    }

    #[test]
    fn evaluates_required_entries_and_uses_the_fallback_for_absent_fields_or_optional_entries() {
        let params = record("id", Type::Binary, true);
        let present = record("params", params.clone(), false);
        for (entry, required, expected) in [
            (present.clone(), true, params),
            (present, false, dictionary(Type::Never)),
            (Type::Map(Vec::new()), true, dictionary(Type::Never)),
        ] {
            let routes = record(r#""nested.details""#, entry, required);
            assert_eq!(
                project(&[
                    routes,
                    Type::LiteralAtom("nested.details".into()),
                    Type::LiteralAtom("params".into())
                ]),
                Some(expected),
            );
        }
    }

    #[test]
    fn infers_from_the_full_indexed_union_before_combining_value_types() {
        let left = record("first", Type::Binary, true);
        let right = record("second", Type::Bool, true);
        let left_entry = record("params", left.clone(), true);
        let right_entry = record("params", right.clone(), false);
        let keys = Type::Union(vec![
            Type::LiteralAtom("left".into()),
            Type::LiteralAtom("right".into()),
        ]);
        let property_name = Type::LiteralAtom("params".into());
        let both = super::super::normalize_union(vec![left.clone(), right]);
        for (second, expected) in [
            (property("right", right_entry.clone(), true), both.clone()),
            (property("right", Type::Map(vec![]), true), left.clone()),
            (
                property("right", record("resolves", left.clone(), true), true),
                dictionary(Type::Never),
            ),
            (
                property("right", right_entry.clone(), false),
                dictionary(Type::Never),
            ),
        ] {
            let routes = Type::Map(vec![property("left", left_entry.clone(), true), second]);
            assert_eq!(
                project(&[routes, keys.clone(), property_name.clone()]),
                Some(expected),
            );
        }
        assert_eq!(
            project(&[
                record(
                    "left",
                    Type::Union(vec![left_entry.clone(), right_entry]),
                    true
                ),
                Type::LiteralAtom("left".into()),
                property_name.clone(),
            ]),
            Some(both),
        );
        assert_eq!(
            project(&[dictionary(left_entry), Type::Binary, property_name]),
            Some(left),
        );
    }
}
