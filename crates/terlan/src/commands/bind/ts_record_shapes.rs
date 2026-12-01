//! Retains the original field types of closed TypeScript records for bound checking.

use super::*;
use crate::support::js_binding_registry::{
    TypeScriptRecordField, TypeScriptRecordShape, TypeScriptValueShape,
};

pub(super) fn closed_records(
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> BTreeMap<String, TypeScriptRecordShape> {
    declarations
        .iter()
        .filter_map(|(path, declaration)| Some((path.clone(), closed_record(declaration)?)))
        .collect()
}

pub(super) fn property_key_records(
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> BTreeSet<String> {
    declarations
        .iter()
        .filter(|(_, declaration)| match declaration {
            TsDeclaration::TypeAlias(alias) => {
                alias.ty.record_fields().is_some()
                    || matches!(&alias.ty, TsTypeRef::KeyedRecord { keys, .. }
                        if keys.index_key_domains().is_some())
                    || super::indexed_records::shape(&alias.ty, declarations)
                        .is_some_and(|(keys, _, _)| has_all_key_domains(keys))
            }
            TsDeclaration::Interface(interface) => {
                interface.implicit_index_signatures
                    || has_explicit_property_key_indexes(&interface.members)
            }
            TsDeclaration::Unsupported(_) => false,
        })
        .map(|(path, _)| path.clone())
        .collect()
}

fn has_explicit_property_key_indexes(members: &[TsInterfaceMember]) -> bool {
    let domains = members
        .iter()
        .filter_map(|member| match member {
            TsInterfaceMember::Method(index)
                if matches!(index.call_kind, TsCallKind::Index { .. }) =>
            {
                let [key] = index.params.as_slice() else {
                    return None;
                };
                key.ty.index_key_domains()
            }
            _ => None,
        })
        .flat_map(BTreeMap::into_keys)
        .collect::<BTreeSet<_>>();
    // A broad string index also covers JavaScript's numeric property keys.
    domains.contains("string") && domains.contains("symbol")
}

fn has_all_key_domains(keys: &TsTypeRef) -> bool {
    keys.index_key_domains()
        .is_some_and(|domains| domains.len() == 3)
}

pub(super) fn dictionaries(
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> BTreeMap<String, TypeScriptValueShape> {
    declarations
        .iter()
        .filter_map(|(path, declaration)| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            if !interface.type_params.is_empty() || !interface.parents.is_empty() {
                return None;
            }
            let [TsInterfaceMember::Method(index)] = interface.members.as_slice() else {
                return None;
            };
            let TsCallKind::Index { readonly } = index.call_kind else {
                return None;
            };
            let [key] = index.params.as_slice() else {
                return None;
            };
            if key.ty != TsTypeRef::Primitive(TsPrimitiveType::String) {
                return None;
            }
            let item = Box::new(value(&index.return_type)?);
            let dictionary = if readonly {
                TypeScriptValueShape::ReadonlyDictionary(item)
            } else {
                TypeScriptValueShape::Dictionary(item)
            };
            Some((path.clone(), dictionary))
        })
        .collect()
}

pub(super) fn closed_record(declaration: &TsDeclaration) -> Option<TypeScriptRecordShape> {
    match declaration {
        TsDeclaration::TypeAlias(alias) if alias.type_params.is_empty() => {
            shape_fields(alias.ty.record_fields()?, value)
        }
        TsDeclaration::Interface(interface)
            if interface.type_params.is_empty()
                && (interface.plain_record || interface.structural_record) =>
        {
            interface
                .members
                .iter()
                .map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    if property.computed_key.is_some() {
                        return None;
                    }
                    Some(TypeScriptRecordField {
                        key: property.name.clone(),
                        required: !property.optional,
                        readonly: property.readonly,
                        value: value(&property.ty)?,
                    })
                })
                .collect()
        }
        _ => None,
    }
}

fn shape_fields(
    fields: &[TsRecordField],
    convert: impl Fn(&TsTypeRef) -> Option<TypeScriptValueShape>,
) -> Option<TypeScriptRecordShape> {
    fields
        .iter()
        .map(|field| {
            let key = field.string_name()?;
            Some(TypeScriptRecordField {
                key: key.into(),
                required: !field.optional,
                readonly: field.readonly,
                value: convert(&field.ty)?,
            })
        })
        .collect()
}

pub(in crate::commands::bind) fn value(ty: &TsTypeRef) -> Option<TypeScriptValueShape> {
    value_with_string_literals(ty, false)
}

pub(in crate::commands::bind) fn runtime_value(ty: &TsTypeRef) -> Option<TypeScriptValueShape> {
    value_with_string_literals(ty, true)
}

fn value_with_string_literals(ty: &TsTypeRef, js_strings: bool) -> Option<TypeScriptValueShape> {
    use TypeScriptValueShape::{Application, Dictionary, ReadonlyDictionary, Record, Type, Union};
    let value = |ty: &TsTypeRef| value_with_string_literals(ty, js_strings);
    match ty {
        TsTypeRef::Record(items)
        | TsTypeRef::ProjectedRecord(items)
        | TsTypeRef::HostRecord(items) => Some(Record(shape_fields(items, value)?)),
        TsTypeRef::StringRecord(item) => Some(Dictionary(Box::new(value(item)?))),
        TsTypeRef::Generic { name, args } if name == "Readonly" => {
            let [object] = args.as_slice() else {
                return None;
            };
            match value(object)? {
                Dictionary(item) | ReadonlyDictionary(item) => Some(ReadonlyDictionary(item)),
                Record(mut fields) => {
                    for field in &mut fields {
                        field.readonly = true;
                    }
                    Some(Record(fields))
                }
                _ => None,
            }
        }
        TsTypeRef::Generic { name, args }
            if matches!(name.as_str(), "std.js.Record" | "std.js.ReadonlyRecord") =>
        {
            let [item] = args.as_slice() else {
                return None;
            };
            let item = Box::new(value(item)?);
            Some(if name == "std.js.ReadonlyRecord" {
                ReadonlyDictionary(item)
            } else {
                Dictionary(item)
            })
        }
        TsTypeRef::Union(arms) => Some(Union(arms.iter().map(value).collect::<Option<Vec<_>>>()?)),
        TsTypeRef::Intersection(arms) if js_strings => {
            let (last, first) = arms.split_last()?;
            first.iter().rev().try_fold(value(last)?, |right, left| {
                Some(Application {
                    constructor: "std.js.Intersection.Intersection".into(),
                    arguments: vec![value(left)?, right],
                })
            })
        }
        TsTypeRef::Callback {
            params,
            return_type,
        } if js_strings => Some(TypeScriptValueShape::Function {
            parameters: params.iter().map(value).collect::<Option<_>>()?,
            result: Box::new(value(return_type)?),
        }),
        TsTypeRef::Null => Some(Type("std.js.Null".into())),
        TsTypeRef::Undefined => Some(Type("std.js.Undefined".into())),
        TsTypeRef::StringLiteral(text) => {
            let atom = format!("Atom[{}]", serde_json::to_string(text).ok()?);
            Some(Type(if js_strings {
                format!("std.js.String.Literal[{atom}]")
            } else {
                atom
            }))
        }
        TsTypeRef::BooleanLiteral(value) => Some(Type(value.to_string())),
        TsTypeRef::NumberLiteral(number) => Some(Type(number.json_number()?.as_i64()?.to_string())),
        _ if !has_nested_conversion(&mut ty.clone()) => {
            map_ts_type_to_terlan(ty).terlan_type.map(Type)
        }
        TsTypeRef::Generic { name, args } if name.contains('.') => {
            let constructor = map_ts_type_to_terlan(&TsTypeRef::Named(name.clone())).terlan_type?;
            let arguments = args.iter().map(value).collect::<Option<_>>()?;
            Some(Application {
                constructor,
                arguments,
            })
        }
        _ => None,
    }
}

fn has_nested_conversion(ty: &mut TsTypeRef) -> bool {
    if matches!(
        ty,
        TsTypeRef::StringLiteral(_)
            | TsTypeRef::NumberLiteral(_)
            | TsTypeRef::BooleanLiteral(_)
            | TsTypeRef::Null
            | TsTypeRef::Undefined
            | TsTypeRef::Record(_)
            | TsTypeRef::HostRecord(_)
            | TsTypeRef::ProjectedRecord(_)
    ) {
        return true;
    }
    let mut converted = false;
    ty.for_each_child_mut(|child| converted |= has_nested_conversion(child));
    converted
}
