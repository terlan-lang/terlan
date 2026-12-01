//! Generates operations for records with open JavaScript property key domains.

use super::*;
use crate::commands::bind::ts_type_mapping::TsRecordField;
use crate::support::js_binding_registry::BindingShape;

pub(super) fn project(
    alias: &TsTypeAliasDeclaration,
    module_path: &str,
    declarations: &BTreeMap<String, &TsDeclaration>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<(Vec<DomMemberPlan>, Option<RecordVariant>)> {
    if alias.type_constraints.iter().any(Option::is_some) {
        return None;
    }
    let (keys, value, fields) = shape(&alias.ty, declarations)?;
    keys.index_key_domains()?;
    if !record_variants::recursive_unions::is_raw_generic_value(
        value,
        declarations,
        &alias.type_params,
    ) {
        return None;
    }
    let receiver = TsTypeRef::Named(module_path.into());
    let index = TsMethodDeclaration::index(
        "[key]".into(),
        keys.clone(),
        value.clone(),
        !fields.is_empty(),
        None,
    );
    let mut members = map_index_members(&alias.name, &receiver, &index, skipped);
    for field in &fields {
        let property = TsPropertyDeclaration {
            name: field.name.clone(),
            computed_key: None,
            doc: None,
            readonly: true,
            optional: field.optional,
            ty: field.ty.clone(),
        };
        if let Some(property) = map_property(
            &alias.name,
            &alias.type_params,
            &receiver,
            &property,
            declarations,
            skipped,
        ) {
            members.push(DomMemberPlan::Property(property));
        }
    }
    let empty = fields
        .iter()
        .all(|field| field.optional)
        .then(|| RecordVariant {
            name: "empty".into(),
            object_bounds: Vec::new(),
            record_bounds: Vec::new(),
            fields: Vec::new(),
            partial: false,
            shape: Some(BindingShape::Object(Vec::new())),
        });
    Some((members, empty))
}

pub(super) fn shape<'a>(
    ty: &'a TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<(&'a TsTypeRef, &'a TsTypeRef, Vec<TsRecordField>)> {
    if let TsTypeRef::KeyedRecord { keys, value } = ty {
        return Some((keys, value, Vec::new()));
    }
    let TsTypeRef::Intersection(parts) = ty else {
        return None;
    };
    let mut index = None;
    let mut fields = BTreeMap::new();
    for part in parts {
        if let TsTypeRef::KeyedRecord { keys, value } = part {
            // A refinement can specialize individual properties of an
            // unknown-valued dictionary. Keep dynamic indexes read-only.
            let unknown = matches!(value.as_ref(), TsTypeRef::Unknown)
                || matches!(value.as_ref(), TsTypeRef::Named(name) if name == "std.js.Unknown");
            if !unknown || index.replace((keys, value)).is_some() {
                return None;
            }
        } else {
            for field in refinement_fields(part, declarations)? {
                if fields.get(&field.name).is_some_and(|known| *known != field) {
                    return None;
                }
                fields.insert(field.name.clone(), field);
            }
        }
    }
    let (keys, value) = index?;
    Some((keys, value, fields.into_values().collect()))
}

fn refinement_fields(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<TsRecordField>> {
    if let Some(fields) = ty.record_fields() {
        return fields
            .iter()
            .all(|field| !field.private_symbol)
            .then(|| fields.to_vec());
    }
    let TsTypeRef::Named(name) = ty else {
        return None;
    };
    let TsDeclaration::Interface(interface) = declarations.get(name)? else {
        return None;
    };
    if !interface.type_params.is_empty() || !interface.parents.is_empty() {
        return None;
    }
    interface
        .members
        .iter()
        .map(|member| {
            let TsInterfaceMember::Property(property) = member else {
                return None;
            };
            Some(TsRecordField {
                private_symbol: false,
                name: property.name.clone(),
                optional: property.optional,
                readonly: property.readonly,
                ty: property.ty.clone(),
            })
        })
        .collect()
}
