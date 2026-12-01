//! Exposes readonly TypeScript tables and their callable intersections.

use super::graph_types::join;
use super::{
    TsCallKind, TsDeclaration, TsInterfaceDeclaration, TsInterfaceMember, TsMethodDeclaration,
    TsParameterDeclaration, TsPropertyDeclaration, TsTypeAliasDeclaration, TsTypeRef,
};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField};
use std::collections::BTreeSet;

/// Preserves callable objects and dictionaries with additional declared fields.
pub(super) fn project_explicit_intersections(declarations: &mut Vec<TsDeclaration>, root: &str) {
    let mut occupied = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(value) => Some((&value.namespace, &value.name)),
            TsDeclaration::TypeAlias(value) => Some((&value.namespace, &value.name)),
            TsDeclaration::Unsupported(_) => None,
        })
        .map(|(namespace, name)| join(namespace, &terlan_type_name(name)))
        .collect::<BTreeSet<_>>();
    let mut nested = Vec::new();
    let private_prefix = format!("{root}.declarations.");
    let view_namespace = join(root, "records");
    for declaration in declarations.iter_mut() {
        let TsDeclaration::TypeAlias(alias) = declaration else {
            continue;
        };
        if alias.imported || !alias.type_params.is_empty() {
            continue;
        }
        let TsTypeRef::Intersection(parts) = &alias.ty else {
            continue;
        };
        let [left, right] = parts.as_slice() else {
            continue;
        };
        let Some((mut members, fields)) =
            [(left, right), (right, left)]
                .into_iter()
                .find_map(|(carrier, record)| {
                    let fields = record.record_fields().filter(|fields| !fields.is_empty())?;
                    Some((vec![intersection_carrier(carrier)?], fields))
                })
        else {
            continue;
        };
        let mut view = alias.clone();
        if alias.namespace.starts_with(&private_prefix) {
            view.namespace.clone_from(&view_namespace);
            view.name = available_view_name(
                &view.namespace,
                &terlan_type_name(&alias.name),
                &mut occupied,
            );
        }
        members.extend(view_properties(
            fields,
            &view,
            &terlan_type_name(&view.name),
            &mut occupied,
            &mut nested,
        ));
        let projected = interface(&view, view.name.clone(), view.doc.clone(), members);
        if view.namespace == alias.namespace {
            *declaration = projected;
        } else {
            alias.ty = TsTypeRef::Named(join(&view.namespace, &view.name));
            nested.push(projected);
        }
    }
    declarations.extend(nested);
}

fn intersection_carrier(value: &TsTypeRef) -> Option<TsInterfaceMember> {
    let member = match value {
        TsTypeRef::Callback {
            params,
            return_type,
        } => call(params, return_type.as_ref().clone()),
        TsTypeRef::RestCallback {
            rest, return_type, ..
        } => {
            let TsTypeRef::Tuple(params) = rest.as_ref() else {
                return None;
            };
            if params.iter().any(|param| param.rest) {
                return None;
            }
            call_signature(
                params
                    .iter()
                    .enumerate()
                    .map(|(index, param)| TsParameterDeclaration {
                        name: param
                            .label
                            .clone()
                            .unwrap_or_else(|| format!("argument_{}", index + 1)),
                        optional: param.optional,
                        rest: false,
                        ty: param.ty.clone(),
                    })
                    .collect(),
                return_type.as_ref().clone(),
                None,
            )
        }
        TsTypeRef::StringRecord(value) => readonly_index(value.as_ref().clone()),
        TsTypeRef::Generic { name, args } if name == "std.js.Record" && args.len() == 1 => {
            // Arbitrary writes cannot preserve the more specific fields.
            readonly_index(args[0].clone())
        }
        _ => return None,
    };
    Some(member)
}

fn view_properties(
    fields: &[TsRecordField],
    alias: &TsTypeAliasDeclaration,
    owner: &str,
    occupied: &mut BTreeSet<String>,
    nested: &mut Vec<TsDeclaration>,
) -> Vec<TsInterfaceMember> {
    fields
        .iter()
        .filter_map(|field| {
            let key = field.string_name()?;
            let mut ty = field.ty.clone();
            if let Some(fields) = ty.record_fields() {
                let base = super::host_record_properties::field_type_name(owner, key);
                let name = available_view_name(&alias.namespace, &base, occupied);
                let path = join(&alias.namespace, &name);
                let members = view_properties(fields, alias, &name, occupied, nested);
                nested.push(interface(alias, name, None, members));
                ty = TsTypeRef::Named(path);
            }
            Some(TsInterfaceMember::Property(TsPropertyDeclaration {
                name: field.name.clone(),
                computed_key: None,
                doc: None,
                readonly: true,
                optional: field.optional,
                ty,
            }))
        })
        .collect()
}

fn available_view_name(namespace: &str, base: &str, occupied: &mut BTreeSet<String>) -> String {
    let name = super::host_record_properties::fresh_name(base, |name| {
        occupied.contains(&join(namespace, name))
    });
    occupied.extend([
        join(namespace, &name),
        join(namespace, &format!("{name}Test")),
    ]);
    name
}

pub(super) fn project(
    declarations: &mut Vec<TsDeclaration>,
    dictionary_value: impl Fn(&TsTypeRef) -> TsTypeRef,
) {
    let mut occupied = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(value) => Some((&value.namespace, &value.name)),
            TsDeclaration::TypeAlias(value) => Some((&value.namespace, &value.name)),
            TsDeclaration::Unsupported(_) => None,
        })
        .map(|(namespace, name)| join(namespace, &terlan_type_name(name)))
        .collect::<BTreeSet<_>>();
    let mut results = Vec::new();
    for declaration in declarations.iter_mut() {
        let TsDeclaration::TypeAlias(alias) = declaration else {
            continue;
        };
        if alias.imported || !alias.type_params.is_empty() {
            continue;
        }
        let (mut fields, callbacks) = match &alias.ty {
            TsTypeRef::Intersection(parts) => {
                let Some((fields, callbacks)) = callable_parts(parts) else {
                    continue;
                };
                (fields, callbacks)
            }
            ty => match members(ty) {
                Some(fields) => (fields, Vec::new()),
                None => continue,
            },
        };
        if callbacks.is_empty() {
            if let [TsInterfaceMember::Method(method)] = fields.as_mut_slice() {
                if matches!(method.call_kind, TsCallKind::Index { readonly: true }) {
                    method.return_type = dictionary_value(&method.return_type);
                }
            }
        }
        for (params, result) in callbacks {
            let result = if let Some(members) = members(result) {
                let base = format!("{}CallResult", terlan_type_name(&alias.name));
                let (name, path) = (1..)
                    .map(|index| {
                        let name = format!("{base}{index}");
                        let path = join(&alias.namespace, &name);
                        (name, path)
                    })
                    .find(|(_, path)| occupied.insert(path.clone()))
                    .expect("readonly result modules have unbounded numeric suffixes");
                results.push(interface(alias, name, None, members));
                TsTypeRef::Named(path)
            } else {
                result.clone()
            };
            fields.push(call(params, result));
        }
        *declaration = interface(alias, alias.name.clone(), alias.doc.clone(), fields);
    }
    declarations.extend(results);
}

type Callback<'a> = (&'a [TsTypeRef], &'a TsTypeRef);

fn callable_parts(parts: &[TsTypeRef]) -> Option<(Vec<TsInterfaceMember>, Vec<Callback<'_>>)> {
    let mut table = None;
    let mut methods = Vec::new();
    for part in parts {
        match part {
            TsTypeRef::Callback {
                params,
                return_type,
            } => {
                methods.push((params.as_slice(), return_type.as_ref()));
            }
            _ if table.is_none() => table = Some(members(part)?),
            _ => return None,
        }
    }
    Some((table?, methods))
}

pub(in crate::commands::bind) fn object(ty: &TsTypeRef) -> Option<&TsTypeRef> {
    match ty {
        TsTypeRef::Generic { name, args } if name == "Readonly" => match args.as_slice() {
            [object] => Some(object),
            _ => None,
        },
        _ => None,
    }
}

/// Gives inline readonly dictionaries a shared host type with no index setter.
/// Run after TypeScript computes the record's key domain and value type.
pub(super) fn project_inline_dictionaries(
    declarations: &mut Vec<TsDeclaration>,
    root: &str,
) -> Option<String> {
    let namespace = join(root, "records");
    let occupied: BTreeSet<_> = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(value) if value.namespace == namespace => Some(&value.name),
            TsDeclaration::TypeAlias(value) if value.namespace == namespace => Some(&value.name),
            _ => None,
        })
        .map(|name| terlan_type_name(name))
        .collect();
    let name = super::host_record_properties::fresh_name("ReadonlyDictionary", |name| {
        occupied.contains(name)
    });
    let path = join(&namespace, &name);
    let mut used = false;
    for declaration in declarations.iter_mut() {
        match declaration {
            TsDeclaration::Interface(interface) => {
                for member in &mut interface.members {
                    if let TsInterfaceMember::Property(property) = member {
                        used |= project_dictionary_value(&mut property.ty, &path);
                    }
                }
            }
            TsDeclaration::TypeAlias(alias) if !alias.imported => {
                used |= project_dictionary_value(&mut alias.ty, &path);
                if let Some(shape) = &mut alias.closed_record_union {
                    used |= project_dictionary_value(shape, &path);
                }
                for field in alias
                    .record_getters
                    .iter_mut()
                    .chain(&mut alias.record_fields)
                {
                    used |= project_dictionary_value(&mut field.ty, &path);
                }
                for property in &mut alias.projected_properties {
                    used |= project_dictionary_value(&mut property.ty, &path);
                }
            }
            _ => {}
        }
    }
    if !used {
        return None;
    }
    declarations.push(TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
        parents: Vec::new(),
        plain_record: false,
        implicit_index_signatures: true,
        structural_record: false,
        partial_projection: None,
        constructor_object_bounds: Vec::new(),
        type_constraints: vec![None],
        raw_record_constructor: false,
        alias: None,
        namespace,
        name,
        doc: Some("A read-only view of a JavaScript string-keyed dictionary.".into()),
        type_params: vec!["Value".into()],
        type_defaults: vec![None],
        members: vec![readonly_index(TsTypeRef::Named("Value".into()))],
    })));
    Some(path)
}

fn project_dictionary_value(ty: &mut TsTypeRef, path: &str) -> bool {
    if let Some(TsTypeRef::Generic { name, args }) = object(ty) {
        if name == "std.js.Record" && args.len() == 1 {
            let mut args = args.clone();
            project_dictionary_value(&mut args[0], path);
            *ty = TsTypeRef::Generic {
                name: path.into(),
                args,
            };
            return true;
        }
    }
    let mut changed = false;
    if matches!(
        ty,
        TsTypeRef::Union(_)
            | TsTypeRef::Record(_)
            | TsTypeRef::HostRecord(_)
            | TsTypeRef::ProjectedRecord(_)
    ) {
        ty.for_each_child_mut(|child| changed |= project_dictionary_value(child, path));
    }
    changed
}

pub(super) fn members(ty: &TsTypeRef) -> Option<Vec<TsInterfaceMember>> {
    let object = object(ty)?;
    let value = match object {
        TsTypeRef::StringRecord(value) => value.as_ref(),
        TsTypeRef::Generic { name, args } if name == "std.js.Record" && args.len() == 1 => &args[0],
        object => {
            return Some(
                object
                    .record_fields()?
                    .iter()
                    .map(|field| {
                        TsInterfaceMember::Property(TsPropertyDeclaration {
                            name: field.name.clone(),
                            computed_key: None,
                            doc: None,
                            readonly: true,
                            optional: field.optional,
                            ty: field.ty.clone(),
                        })
                    })
                    .collect(),
            );
        }
    };
    Some(vec![readonly_index(value.clone())])
}

fn readonly_index(value: TsTypeRef) -> TsInterfaceMember {
    TsInterfaceMember::Method(TsMethodDeclaration::index(
        "[string]".into(),
        TsTypeRef::Primitive(TsPrimitiveType::String),
        value,
        true,
        None,
    ))
}

fn interface(
    alias: &TsTypeAliasDeclaration,
    name: String,
    doc: Option<String>,
    members: Vec<TsInterfaceMember>,
) -> TsDeclaration {
    let implicit_index_signatures = members.iter().all(|member| {
        matches!(member, TsInterfaceMember::Property(_))
            || matches!(member, TsInterfaceMember::Method(method)
                if matches!(method.call_kind, TsCallKind::Index { .. }))
    });
    TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
        parents: Vec::new(),
        plain_record: false,
        implicit_index_signatures,
        structural_record: false,
        partial_projection: None,
        constructor_object_bounds: Vec::new(),
        type_constraints: Vec::new(),
        raw_record_constructor: false,
        alias: None,
        namespace: alias.namespace.clone(),
        name,
        doc,
        type_params: Vec::new(),
        type_defaults: Vec::new(),
        members,
    }))
}

fn call(params: &[TsTypeRef], return_type: TsTypeRef) -> TsInterfaceMember {
    let (fixed_key, params) = match params {
        [TsTypeRef::StringLiteral(key), rest @ ..] => (Some(key.clone()), rest),
        _ => (None, params),
    };
    call_signature(
        params
            .iter()
            .enumerate()
            .map(|(index, ty)| TsParameterDeclaration {
                name: format!("argument_{}", index + 1),
                optional: false,
                rest: false,
                ty: ty.clone(),
            })
            .collect(),
        return_type,
        fixed_key,
    )
}

fn call_signature(
    params: Vec<TsParameterDeclaration>,
    return_type: TsTypeRef,
    fixed_key: Option<String>,
) -> TsInterfaceMember {
    TsInterfaceMember::Method(TsMethodDeclaration {
        call_kind: TsCallKind::Call,
        explicit_this: false,
        const_type_params: Vec::new(),
        fixed_key,
        fixed_key_prefix: Vec::new(),
        partial: false,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        type_defaults: Vec::new(),
        name: "call_signature".into(),
        doc: None,
        optional: false,
        params,
        return_type,
    })
}
