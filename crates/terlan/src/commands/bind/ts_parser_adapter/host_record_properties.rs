//! Projects property values that already have their JavaScript representation.

use std::collections::{BTreeMap, BTreeSet};

use super::conditional_types::is_raw_record_key;
use super::graph_types::{join, substitute};
use super::{
    TsCallKind, TsDeclaration, TsInterfaceDeclaration, TsInterfaceMember, TsMethodDeclaration,
    TsParameterDeclaration, TsPropertyDeclaration, TsTypeAliasDeclaration, TsTypeRef,
};
use crate::commands::bind::ts_dom_module_mapping::{raw_host_value, terlan_type_name};
use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField};
use crate::terlan_hir::source_name_to_terlan_identifier;

pub(super) fn project(
    declarations: &mut Vec<TsDeclaration>,
    root: &str,
    readonly_dictionary: Option<&str>,
) {
    let inventory = declarations
        .iter()
        .filter_map(|declaration| {
            let (namespace, name) = match declaration {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                TsDeclaration::Unsupported(_) => return None,
            };
            Some((join(namespace, &terlan_type_name(name)), declaration))
        })
        .collect::<BTreeMap<_, _>>();
    let named_record_unions = inventory
        .iter()
        .filter_map(|(name, declaration)| match declaration {
            TsDeclaration::TypeAlias(alias)
                if !alias.imported
                    && alias.type_params.is_empty()
                    && has_optional_record_union(&alias.ty) =>
            {
                Some((name, &alias.ty))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let namespace = join(root, "records");
    let prefix = format!("{namespace}.");
    let mut occupied = inventory
        .keys()
        .filter_map(|path| path.strip_prefix(&prefix).map(str::to_owned))
        .collect::<BTreeSet<_>>();
    let empty_name = fresh_name("EmptyRecord", |name| occupied.contains(name));
    occupied.extend([empty_name.clone(), format!("{empty_name}Test")]);
    let empty_path = join(&namespace, &empty_name);
    let mut projections = Vec::new();
    let mut method_projections = Vec::new();
    let mut factory_projections = Vec::new();
    let mut factory_records: Vec<(Vec<TsRecordField>, TsTypeRef)> = Vec::new();
    let mut callback_record_types: Vec<(Vec<String>, Vec<TsRecordField>, TsTypeRef)> = Vec::new();
    let mut aliases = Vec::new();
    let mut alias_constructors = Vec::new();
    let mut generated = Vec::new();
    let mut uses_empty = false;
    for (interface_index, declaration) in declarations.iter().enumerate() {
        if let TsDeclaration::TypeAlias(alias) = declaration {
            let supported = if alias.type_params.is_empty() {
                alias.specialized_record_fields.is_some()
                    || has_record_dictionary(&alias.ty)
                    || has_private_keys(&alias.ty)
                    || has_optional_record_union(&alias.ty)
            } else {
                open_optional_record_union(alias)
            };
            if !supported {
                continue;
            }
            let mut projection = Projection {
                inventory: &inventory,
                type_params: &alias.type_params,
                type_constraints: &alias.type_constraints,
                namespace: &namespace,
                occupied: &occupied,
                empty_path: &empty_path,
                changed: false,
                uses_empty: false,
                owned: true,
                generated: Vec::new(),
            };
            let name = terlan_type_name(&alias.name);
            if let Some(fields) = &alias.specialized_record_fields {
                let mut fields = fields.clone();
                if !fields.iter_mut().all(|field| {
                    if !alias.dependent_record && !has_optional_record_union(&field.ty) {
                        return true;
                    }
                    // A declared alias of this exact union lets callers reuse
                    // its constructors when supplying the field.
                    if let Some((name, _)) =
                        named_record_unions.iter().find(|(_, ty)| **ty == field.ty)
                    {
                        field.ty = TsTypeRef::Named((*name).clone());
                        return true;
                    }
                    let Some(ty) =
                        projection.value(&field.ty, &field_type_name(&name, &field.name))
                    else {
                        return false;
                    };
                    field.ty = ty;
                    true
                }) {
                    continue;
                }
                alias_constructors.push((interface_index, fields));
            } else {
                let Some(ty) = projection.value(&alias.ty, &name) else {
                    continue;
                };
                aliases.push((interface_index, ty));
            }
            uses_empty |= projection.uses_empty;
            for record in projection.generated {
                occupied.extend([record.name.clone(), format!("{}Test", record.name)]);
                generated.push(TsDeclaration::Interface(Box::new(record)));
            }
            continue;
        }
        let TsDeclaration::Interface(interface) = declaration else {
            continue;
        };
        for (member_index, member) in interface.members.iter().enumerate() {
            if let TsInterfaceMember::Method(method) = member {
                if let Some(ClosedFactoryRecord {
                    parameter,
                    result,
                    source,
                    fields,
                }) = closed_factory_record(method, &inventory)
                {
                    let bound = if let Some((_, bound)) =
                        factory_records.iter().find(|(shape, _)| *shape == fields)
                    {
                        Some(bound.clone())
                    } else {
                        let mut projection = Projection {
                            inventory: &inventory,
                            type_params: &[],
                            type_constraints: &[],
                            namespace: &namespace,
                            occupied: &occupied,
                            empty_path: &empty_path,
                            changed: false,
                            uses_empty: false,
                            owned: true,
                            generated: Vec::new(),
                        };
                        let name = format!(
                            "{}FactoryResult",
                            source.rsplit('.').next().unwrap_or(&source)
                        );
                        let bound = projection.record(&fields, &name);
                        if let Some(bound) = &bound {
                            uses_empty |= projection.uses_empty;
                            for view in projection.generated {
                                occupied.extend([view.name.clone(), format!("{}Test", view.name)]);
                                generated.push(TsDeclaration::Interface(Box::new(view)));
                            }
                            factory_records.push((fields, bound.clone()));
                        }
                        bound
                    };
                    if let Some(bound) = bound {
                        let mut projected = method.clone();
                        let result_parameter = "TFactoryResult".to_owned();
                        rewrite_factory_result(
                            &mut projected.params[parameter].ty,
                            &result,
                            &result_parameter,
                        );
                        projected.type_params.push(result_parameter);
                        projected.type_defaults.push(None);
                        projected.type_constraints.push(Some(bound));
                        factory_projections.push((interface_index, projected));
                    }
                }
                for (parameter_index, parameter) in method.params.iter().enumerate() {
                    let Some(fields) = partial_callback_fields(parameter, method) else {
                        continue;
                    };
                    let existing = callback_record_types
                        .iter()
                        .find(|(params, shape, _)| {
                            *params == method.type_params && *shape == fields
                        })
                        .map(|(_, _, ty)| ty.clone());
                    let ty = if let Some(ty) = existing {
                        ty
                    } else {
                        let mut projection = Projection {
                            inventory: &inventory,
                            type_params: &method.type_params,
                            type_constraints: &vec![None; method.type_params.len()],
                            namespace: &namespace,
                            occupied: &occupied,
                            empty_path: &empty_path,
                            changed: false,
                            uses_empty: false,
                            owned: true,
                            generated: Vec::new(),
                        };
                        let name =
                            field_type_name(&terlan_type_name(&interface.name), &parameter.name);
                        let Some(ty) = projection.record(&fields, &name) else {
                            continue;
                        };
                        uses_empty |= projection.uses_empty;
                        for record in projection.generated {
                            occupied.extend([record.name.clone(), format!("{}Test", record.name)]);
                            generated.push(TsDeclaration::Interface(Box::new(record)));
                        }
                        callback_record_types.push((
                            method.type_params.clone(),
                            fields,
                            ty.clone(),
                        ));
                        ty
                    };
                    method_projections.push((interface_index, member_index, parameter_index, ty));
                }
                continue;
            }
            let TsInterfaceMember::Property(property) = member else {
                continue;
            };
            let simplified = omit_redundant_record_arms(&property.ty, &named_record_unions);
            let ty = simplified.as_ref().unwrap_or(&property.ty);
            let optional_record_union = has_optional_record_union(ty);
            // Keep the nested object's JavaScript identity and adapt each
            // optional property at its own getter.
            let dictionary_record =
                readonly_dictionary.is_some_and(|path| references_dictionary(ty, path));
            match ty {
                TsTypeRef::Record(_) | TsTypeRef::HostRecord(_) => {}
                TsTypeRef::Null | TsTypeRef::Undefined if !property.optional => {}
                ty if is_empty_record(ty) => {}
                _ if optional_record_union || dictionary_record => {}
                _ => {
                    if let Some(ty) = simplified {
                        projections.push((interface_index, member_index, ty));
                    }
                    continue;
                }
            }
            let mut projection = Projection {
                inventory: &inventory,
                type_params: &interface.type_params,
                type_constraints: &[],
                namespace: &namespace,
                occupied: &occupied,
                empty_path: &empty_path,
                changed: simplified.is_some(),
                uses_empty: false,
                owned: optional_record_union || dictionary_record,
                generated: Vec::new(),
            };
            let name = field_type_name(&terlan_type_name(&interface.name), &property.name);
            let ty = if matches!(ty, TsTypeRef::Union(_)) {
                projection.property_union(ty, &name)
            } else {
                projection.value(ty, &name)
            };
            if let Some(ty) = ty {
                if projection.changed {
                    projections.push((interface_index, member_index, ty));
                    uses_empty |= projection.uses_empty;
                    for record in projection.generated {
                        occupied.extend([record.name.clone(), format!("{}Test", record.name)]);
                        generated.push(TsDeclaration::Interface(Box::new(record)));
                    }
                }
            }
        }
    }
    for (index, fields) in alias_constructors {
        let TsDeclaration::TypeAlias(alias) = &mut declarations[index] else {
            unreachable!();
        };
        if alias.dependent_record {
            alias.record_getters.clone_from(&fields);
        }
        alias.specialized_record_fields = Some(fields);
    }
    for (index, ty) in aliases {
        let TsDeclaration::TypeAlias(alias) = &mut declarations[index] else {
            unreachable!();
        };
        alias.ty = ty;
    }
    for (interface_index, member_index, ty) in projections {
        let TsDeclaration::Interface(interface) = &mut declarations[interface_index] else {
            unreachable!()
        };
        let TsInterfaceMember::Property(property) = &mut interface.members[member_index] else {
            unreachable!()
        };
        property.ty = ty;
    }
    for (interface_index, member_index, parameter_index, ty) in method_projections {
        let TsDeclaration::Interface(interface) = &mut declarations[interface_index] else {
            unreachable!();
        };
        let TsInterfaceMember::Method(method) = &mut interface.members[member_index] else {
            unreachable!();
        };
        method.params[parameter_index].ty = ty;
    }
    for (index, method) in factory_projections {
        let TsDeclaration::Interface(interface) = &mut declarations[index] else {
            unreachable!();
        };
        interface.members.push(TsInterfaceMember::Method(method));
    }
    if uses_empty {
        generated.push(TsDeclaration::Interface(Box::new(record_interface(
            &namespace,
            empty_name,
            &[],
            Vec::new(),
            false,
        ))));
    }
    declarations.extend(generated);
}

struct ClosedFactoryRecord {
    parameter: usize,
    result: TsTypeRef,
    source: String,
    fields: Vec<TsRecordField>,
}

// Keep the existing default callable for nominal values and link functions.
// A second signature checks structural factory results against the closed record.
fn closed_factory_record(
    method: &TsMethodDeclaration,
    inventory: &BTreeMap<String, &TsDeclaration>,
) -> Option<ClosedFactoryRecord> {
    if method.call_kind != TsCallKind::Method || !method.partial || !method.type_params.is_empty() {
        return None;
    }
    for (index, argument) in method.params.iter().enumerate() {
        let Some(result) = factory_result(&argument.ty) else {
            continue;
        };
        let arms = match result {
            TsTypeRef::Union(arms) => arms.as_slice(),
            value => std::slice::from_ref(value),
        };
        for arm in arms {
            let TsTypeRef::Generic { name, args } = arm else {
                continue;
            };
            let Some(TsDeclaration::Interface(source)) = inventory.get(name) else {
                continue;
            };
            if !source.structural_record
                || !source.parents.is_empty()
                || source.alias.is_some()
                || source.type_params.len() != args.len()
            {
                continue;
            }
            let replacements = source
                .type_params
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect();
            let fields = source
                .members
                .iter()
                .map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    if property.computed_key.is_some() {
                        return None;
                    }
                    let mut ty = property.ty.clone();
                    substitute(&mut ty, &replacements);
                    erase_closed_no_infer(&mut ty);
                    Some(TsRecordField {
                        name: property.name.clone(),
                        private_symbol: false,
                        optional: property.optional,
                        readonly: property.readonly,
                        ty,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            return Some(ClosedFactoryRecord {
                parameter: index,
                result: result.clone(),
                source: name.clone(),
                fields,
            });
        }
    }
    None
}

fn erase_closed_no_infer(ty: &mut TsTypeRef) {
    while let TsTypeRef::NoInfer(value) = ty {
        *ty = std::mem::replace(value.as_mut(), TsTypeRef::Never);
    }
    ty.for_each_child_mut(erase_closed_no_infer);
}

fn factory_result(ty: &TsTypeRef) -> Option<&TsTypeRef> {
    match ty {
        TsTypeRef::Generic { name, args } if name == "std.js.Callable.VariadicFunction" => {
            let [TsTypeRef::Named(domain), result] = args.as_slice() else {
                return None;
            };
            (domain == "std.js.Callable.NeverArguments").then_some(result)
        }
        TsTypeRef::Array(element) => factory_result(element),
        TsTypeRef::Union(arms) => arms.iter().find_map(factory_result),
        _ => None,
    }
}

fn rewrite_factory_result(ty: &mut TsTypeRef, expected: &TsTypeRef, parameter: &str) {
    if factory_result(ty).is_some_and(|result| result == expected) {
        if let TsTypeRef::Generic { args, .. } = ty {
            args[1] = TsTypeRef::Named(parameter.to_owned());
            return;
        }
    }
    ty.for_each_child_mut(|child| rewrite_factory_result(child, expected, parameter));
}

fn partial_callback_fields(
    parameter: &TsParameterDeclaration,
    method: &TsMethodDeclaration,
) -> Option<Vec<TsRecordField>> {
    let TsTypeRef::Record(fields) = &parameter.ty else {
        return None;
    };
    if !parameter.optional || parameter.rest {
        return None;
    }
    let mut fields = fields.clone();
    let mut found = false;
    for field in &mut fields {
        let (TsTypeRef::Callback { return_type, .. }
        | TsTypeRef::MethodCallback { return_type, .. }) = &mut field.ty
        else {
            continue;
        };
        let TsTypeRef::Partial(shape) = return_type.as_ref() else {
            continue;
        };
        let TsTypeRef::Named(name) = shape.as_ref() else {
            return None;
        };
        let index = method
            .type_params
            .iter()
            .position(|candidate| candidate == name)?;
        let constraint = method.type_constraints.get(index)?.as_ref()?;
        if !matches!(constraint, TsTypeRef::KeyedRecord { keys, value }
            if keys.index_key_domains().is_some_and(|domains| domains.len() == 3)
                && (value.as_ref() == &TsTypeRef::Unknown
                    || matches!(value.as_ref(), TsTypeRef::Named(name) if name == "std.js.Unknown")))
        {
            return None;
        }
        **return_type = TsTypeRef::Generic {
            name: "std.js.Record.Partial".into(),
            args: vec![shape.as_ref().clone()],
        };
        found = true;
    }
    found.then_some(fields)
}

pub(super) fn has_optional_method_record_union(ty: &TsTypeRef) -> bool {
    has_optional_record_union_matching(ty, |value| {
        matches!(
            value,
            TsTypeRef::MethodCallback { .. }
                | TsTypeRef::RestCallback {
                    bivariant: true,
                    ..
                }
        )
    })
}

fn has_optional_record_union(ty: &TsTypeRef) -> bool {
    has_optional_record_union_matching(ty, |_| true)
}

pub(super) fn open_optional_record_union(alias: &TsTypeAliasDeclaration) -> bool {
    !alias.type_params.is_empty()
        && has_optional_record_union(&alias.ty)
        && alias.type_constraints.iter().flatten().all(
            |bound| matches!(bound, TsTypeRef::Primitive(kind) if *kind != TsPrimitiveType::Void),
        )
}

// An exact record already included in a named union uses that union's constructor.
fn omit_redundant_record_arms(
    ty: &TsTypeRef,
    aliases: &[(&String, &TsTypeRef)],
) -> Option<TsTypeRef> {
    let TsTypeRef::Union(arms) = ty else {
        return None;
    };
    if !arms.iter().any(|arm| arm.record_fields().is_some()) {
        return None;
    }
    let mut retained = arms
        .iter()
        .filter(|arm| {
            if arm.record_fields().is_none() {
                return true;
            }
            !aliases.iter().any(|(name, alias)| {
                let referenced = arms.iter().any(|candidate| {
                    matches!(candidate, TsTypeRef::Named(reference) if reference == *name)
                });
                referenced
                    && matches!(alias, TsTypeRef::Union(candidates) if candidates.contains(arm))
            })
        })
        .cloned()
        .collect::<Vec<_>>();
    (retained.len() != arms.len()).then(|| {
        if retained.len() == 1 {
            retained.pop().unwrap()
        } else {
            TsTypeRef::Union(retained)
        }
    })
}

fn has_optional_record_union_matching(
    ty: &TsTypeRef,
    matches_value: impl Fn(&TsTypeRef) -> bool,
) -> bool {
    matches!(ty, TsTypeRef::Union(arms)
        if arms.iter().any(|arm| arm.record_fields().is_some_and(|fields| {
            fields.iter().any(|field| field.optional && matches_value(&field.ty))
        }))
            && arms.iter().any(|arm| matches!(arm,
                TsTypeRef::Primitive(_) | TsTypeRef::Named(_) | TsTypeRef::BrandedPrimitive { .. }
                    | TsTypeRef::StringLiteral(_) | TsTypeRef::NumberLiteral(_) | TsTypeRef::BooleanLiteral(_))))
}

pub(super) fn has_private_keys(ty: &TsTypeRef) -> bool {
    ty.record_fields()
        .is_some_and(|fields| fields.iter().any(|field| field.private_symbol))
}

pub(super) fn has_record_dictionary(ty: &TsTypeRef) -> bool {
    matches!(ty, TsTypeRef::Record(fields) if fields.iter().any(|field| {
        matches!(&field.ty, TsTypeRef::StringRecord(value) if value.record_fields().is_some())
            || has_record_dictionary(&field.ty)
    }))
}

pub(super) fn fresh_name(base: &str, occupied: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_string())
        .chain((2..).map(|index| format!("{base}_{index}")))
        .find(|name| !occupied(name) && !occupied(&format!("{name}Test")))
        .expect("host record modules have unbounded suffixes")
}

pub(super) fn field_type_name(owner: &str, name: &str) -> String {
    let field = source_name_to_terlan_identifier(name);
    let mut type_name = owner.to_string();
    type_name.extend(field.split('_').map(terlan_type_name));
    type_name
}

fn record_interface(
    namespace: &str,
    name: String,
    type_params: &[String],
    fields: Vec<TsRecordField>,
    owned: bool,
) -> TsInterfaceDeclaration {
    let empty = fields.is_empty();
    TsInterfaceDeclaration {
        parents: Vec::new(),
        plain_record: empty,
        implicit_index_signatures: false,
        structural_record: empty || owned,
        partial_projection: None,
        constructor_object_bounds: Vec::new(),
        type_constraints: Vec::new(),
        raw_record_constructor: owned,
        alias: None,
        namespace: namespace.into(),
        name,
        doc: empty.then(|| "JavaScript object with no declared fields.".into()),
        type_params: type_params.to_vec(),
        type_defaults: vec![None; type_params.len()],
        members: fields
            .into_iter()
            .map(|field| {
                TsInterfaceMember::Property(TsPropertyDeclaration {
                    name: field.name,
                    computed_key: None,
                    doc: None,
                    readonly: true,
                    optional: field.optional,
                    ty: field.ty,
                })
            })
            .collect(),
    }
}

fn is_empty_record(value: &TsTypeRef) -> bool {
    matches!(value, TsTypeRef::Record(fields) | TsTypeRef::HostRecord(fields) | TsTypeRef::ProjectedRecord(fields)
        if fields.is_empty())
        || super::readonly_objects::object(value).is_some_and(is_empty_record)
}

fn references_dictionary(ty: &TsTypeRef, path: &str) -> bool {
    match ty {
        TsTypeRef::Generic { name, .. } => name == path,
        TsTypeRef::Record(fields)
        | TsTypeRef::ProjectedRecord(fields)
        | TsTypeRef::HostRecord(fields) => fields
            .iter()
            .any(|field| references_dictionary(&field.ty, path)),
        TsTypeRef::Union(arms) => arms.iter().any(|arm| references_dictionary(arm, path)),
        _ => false,
    }
}

struct Projection<'a> {
    inventory: &'a BTreeMap<String, &'a TsDeclaration>,
    type_params: &'a [String],
    type_constraints: &'a [Option<TsTypeRef>],
    namespace: &'a str,
    occupied: &'a BTreeSet<String>,
    empty_path: &'a str,
    changed: bool,
    uses_empty: bool,
    owned: bool,
    generated: Vec<TsInterfaceDeclaration>,
}

impl Projection<'_> {
    // The property binding still needs the outer nullish alternatives to map absence.
    fn property_union(&mut self, value: &TsTypeRef, name: &str) -> Option<TsTypeRef> {
        let TsTypeRef::Union(arms) = value else {
            return None;
        };
        Some(TsTypeRef::Union(
            arms.iter()
                .map(|arm| match arm {
                    TsTypeRef::Null | TsTypeRef::Undefined => Some(arm.clone()),
                    _ => self.value(arm, name),
                })
                .collect::<Option<_>>()?,
        ))
    }

    fn value(&mut self, value: &TsTypeRef, name: &str) -> Option<TsTypeRef> {
        use TsTypeRef::*;
        Some(match value {
            Null | Undefined => {
                self.changed = true;
                Named(
                    if matches!(value, Null) {
                        "std.js.Null"
                    } else {
                        "std.js.Undefined"
                    }
                    .into(),
                )
            }
            value if is_empty_record(value) => {
                self.changed = true;
                self.uses_empty = true;
                Named(self.empty_path.into())
            }
            Record(fields) | HostRecord(fields)
                if self.owned || fields.iter().all(|field| !field.optional) =>
            {
                self.record(fields, name)?
            }
            ProjectedRecord(fields) if self.owned => self.record(fields, name)?,
            StringRecord(item) if self.owned => Generic {
                name: "std.js.Record".into(),
                args: vec![self.value(item, name)?],
            },
            Union(arms) => Union(
                arms.iter()
                    .map(|arm| self.value(arm, name))
                    .collect::<Option<_>>()?,
            ),
            Array(item) => Array(Box::new(self.value(item, name)?)),
            ReadonlyArray(item) => Generic {
                name: "std.js.ReadonlyArray".into(),
                args: vec![self.value(item, name)?],
            },
            _ => raw_host_value(value, self.inventory, self.type_params)?,
        })
    }

    fn record(&mut self, fields: &[TsRecordField], name: &str) -> Option<TsTypeRef> {
        if fields
            .iter()
            .any(|field| field.private_symbol && (!self.owned || !field.optional))
        {
            return None;
        }
        // Only a named record constructor authoring a new object can omit
        // inaccessible optional symbol fields while keeping the type nominal.
        let fields = fields
            .iter()
            .filter(|field| !field.private_symbol)
            .map(|field| {
                Some(TsRecordField {
                    private_symbol: false,
                    name: field.name.clone(),
                    optional: field.optional,
                    readonly: field.readonly,
                    ty: self.value(&field.ty, &field_type_name(name, &field.name))?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        if !self.owned && fields.iter().all(is_raw_record_key) {
            return Some(TsTypeRef::HostRecord(fields));
        }
        let name = fresh_name(name, |name| {
            self.occupied.contains(name)
                || self
                    .generated
                    .iter()
                    .any(|record| record.name == name || format!("{}Test", record.name) == name)
        });
        let path = join(self.namespace, &name);
        self.changed = true;
        let type_params = if self.owned && !self.type_params.is_empty() {
            let mut names = BTreeSet::new();
            for field in &fields {
                super::graph_types::walk(&mut field.ty.clone(), &mut |name| {
                    names.insert(name.clone());
                });
            }
            self.type_params
                .iter()
                .filter(|param| names.contains(*param))
                .cloned()
                .collect()
        } else {
            self.type_params.to_vec()
        };
        let mut record = record_interface(self.namespace, name, &type_params, fields, self.owned);
        record.type_constraints = self
            .type_params
            .iter()
            .zip(self.type_constraints)
            .filter(|(name, _)| type_params.contains(name))
            .map(|(_, constraint)| constraint.clone())
            .collect();
        self.generated.push(record);
        Some(if type_params.is_empty() {
            TsTypeRef::Named(path)
        } else {
            TsTypeRef::Generic {
                name: path,
                args: type_params.into_iter().map(TsTypeRef::Named).collect(),
            }
        })
    }
}
