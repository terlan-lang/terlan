//! Names closed object views that cross a JavaScript callback boundary.

use super::super::{graph_types::flatten, readonly_objects, TsCallKind, TsInterfaceDeclaration};
use super::{
    join, reference, terlan_type_name, transform_member, ActiveAliases, Evaluator, TsDeclaration,
    TsInterfaceMember, TsPropertyDeclaration, TsTypeRef,
};
use crate::terlan_hir::source_name_to_terlan_identifier;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(declarations: &mut Vec<TsDeclaration>, evaluator: &Evaluator) {
    if !declarations.iter().any(|declaration| {
        matches!(declaration, TsDeclaration::TypeAlias(alias)
            if alias.dependent_record && alias.specialized_record_fields.is_some())
    }) {
        return;
    }
    let inventory: BTreeMap<_, _> = declarations
        .iter()
        .filter_map(|declaration| {
            let (namespace, name) = match declaration {
                TsDeclaration::Interface(interface) => (&interface.namespace, &interface.name),
                TsDeclaration::TypeAlias(alias) => (&alias.namespace, &alias.name),
                TsDeclaration::Unsupported(_) => return None,
            };
            Some((
                join(namespace, &terlan_type_name(name)),
                declaration.clone(),
            ))
        })
        .collect();
    let mut projector = Projector {
        evaluator,
        inventory: &inventory,
        occupied: inventory.keys().cloned().collect(),
        views: Vec::new(),
        declarations: Vec::new(),
    };
    for decl in declarations.iter_mut() {
        let TsDeclaration::TypeAlias(alias) = decl else {
            continue;
        };
        if !alias.dependent_record || !alias.type_params.is_empty() {
            continue;
        }
        if let Some(fields) = &mut alias.specialized_record_fields {
            let namespace = join(&alias.namespace, "bindings");
            for field in fields {
                projector.visit(
                    &mut field.ty,
                    &namespace,
                    &type_name(&alias.name, &field.name),
                    false,
                );
            }
        }
    }
    declarations.extend(
        projector
            .declarations
            .into_iter()
            .map(|interface| TsDeclaration::Interface(Box::new(interface))),
    );
}

struct Projector<'a> {
    evaluator: &'a Evaluator,
    inventory: &'a BTreeMap<String, TsDeclaration>,
    occupied: BTreeSet<String>,
    views: Vec<(String, TsTypeRef, String)>,
    declarations: Vec<TsInterfaceDeclaration>,
}

impl Projector<'_> {
    fn visit(&mut self, ty: &mut TsTypeRef, namespace: &str, base: &str, argument: bool) {
        let mut active = ActiveAliases::default();
        let resolved = if argument || readonly_objects::object(ty).is_some() {
            self.evaluator.operand(ty, &mut active)
        } else {
            ty.clone()
        };
        let needs_view = readonly_objects::object(&resolved).is_some()
            || (argument
                && matches!(
                    &resolved,
                    TsTypeRef::Record(_)
                        | TsTypeRef::ProjectedRecord(_)
                        | TsTypeRef::Pick { .. }
                        | TsTypeRef::Omit { .. }
                        | TsTypeRef::Intersection(_)
                ));
        if argument && ty == &resolved {
            if let TsTypeRef::Record(fields) = &resolved {
                if fields.iter().all(|field| {
                    super::is_raw_record_key(field)
                        && self.evaluator.is_host_record_value(&field.ty)
                }) {
                    return;
                }
            }
        }
        if needs_view {
            if let Some(path) = self.view(&resolved, namespace, base, &mut active) {
                *ty = TsTypeRef::Named(path);
                return;
            }
        }
        match ty {
            TsTypeRef::Callback {
                params,
                return_type,
            }
            | TsTypeRef::MethodCallback {
                params,
                return_type,
            } => {
                for (index, param) in params.iter_mut().enumerate() {
                    self.visit(
                        param,
                        namespace,
                        &format!("{base}Argument{}", index + 1),
                        true,
                    );
                }
                self.visit(return_type, namespace, &format!("{base}Result"), false);
            }
            TsTypeRef::Record(fields)
            | TsTypeRef::ProjectedRecord(fields)
            | TsTypeRef::HostRecord(fields) => {
                for field in fields {
                    self.visit(
                        &mut field.ty,
                        namespace,
                        &type_name(base, &field.name),
                        argument,
                    );
                }
            }
            TsTypeRef::Union(arms) => {
                for arm in arms {
                    self.visit(arm, namespace, base, argument);
                }
            }
            TsTypeRef::StringRecord(value) => self.visit(value, namespace, base, argument),
            TsTypeRef::Generic { name, args } if name == "std.js.Record" && args.len() == 1 => {
                self.visit(&mut args[0], namespace, base, argument);
            }
            _ => {}
        }
    }

    fn view(
        &mut self,
        ty: &TsTypeRef,
        namespace: &str,
        base: &str,
        active: &mut ActiveAliases,
    ) -> Option<String> {
        if let Some((_, _, path)) = self
            .views
            .iter()
            .find(|(owner, shape, _)| owner == namespace && shape == ty)
        {
            return Some(path.clone());
        }
        let mut members = self.members(ty, active)?;
        let name = std::iter::once(base.to_owned())
            .chain((2..).map(|suffix| format!("{base}{suffix}")))
            .find(|name| {
                !self.occupied.contains(&join(namespace, name))
                    && !self
                        .occupied
                        .contains(&join(namespace, &format!("{name}Test")))
            })?;
        let path = join(namespace, &name);
        self.occupied
            .extend([path.clone(), join(namespace, &format!("{name}Test"))]);
        self.views
            .push((namespace.into(), ty.clone(), path.clone()));
        for member in &mut members {
            let Some(member_name) = member_name(member).map(str::to_owned) else {
                continue;
            };
            transform_member(member, &[], |_, ty| {
                self.evaluator.normalize(ty, active);
                self.evaluator.project_js_references(ty, active);
                self.visit(ty, namespace, &type_name(&name, &member_name), true);
            });
        }
        self.declarations.push(TsInterfaceDeclaration {
            parents: Vec::new(),
            plain_record: false,
            implicit_index_signatures: false,
            structural_record: false,
            partial_projection: None,
            constructor_object_bounds: Vec::new(),
            type_constraints: Vec::new(),
            raw_record_constructor: false,
            alias: None,
            namespace: namespace.into(),
            name,
            doc: None,
            type_params: Vec::new(),
            type_defaults: Vec::new(),
            members,
        });
        Some(path)
    }

    fn members(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<Vec<TsInterfaceMember>> {
        match ty {
            TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields) => fields
                .iter()
                .map(|field| {
                    Some(TsInterfaceMember::Property(TsPropertyDeclaration {
                        name: field.string_name()?.into(),
                        computed_key: None,
                        doc: None,
                        readonly: true,
                        optional: field.optional,
                        ty: field.ty.clone(),
                    }))
                })
                .collect(),
            TsTypeRef::Pick { object, keys } | TsTypeRef::Omit { object, keys } => {
                let object = self.evaluator.operand(object, active);
                let keys = self.evaluator.record_keys(keys, active)?;
                let mut members = self.members(&object, active)?;
                let all = members
                    .iter()
                    .filter_map(member_name)
                    .collect::<BTreeSet<_>>();
                let pick = matches!(ty, TsTypeRef::Pick { .. });
                if pick && keys.iter().any(|key| !all.contains(key.as_str())) {
                    return None;
                }
                members.retain(|member| {
                    member_name(member).is_some_and(|name| keys.contains(name) == pick)
                });
                Some(members)
            }
            TsTypeRef::Intersection(parts) => {
                let mut combined = Vec::new();
                let mut names = BTreeSet::new();
                for part in parts {
                    let members = self.members(part, active)?;
                    let part_names = members
                        .iter()
                        .map(|member| member_name(member).map(str::to_owned))
                        .collect::<Option<BTreeSet<_>>>()?;
                    if !part_names.is_disjoint(&names) {
                        return None;
                    }
                    names.extend(part_names);
                    combined.extend(members);
                }
                Some(combined)
            }
            ty if readonly_objects::object(ty).is_some() => {
                if let Some(members) = readonly_objects::members(ty) {
                    return Some(members);
                }
                let object = self
                    .evaluator
                    .operand(readonly_objects::object(ty)?, active);
                let mut members = self.members(&object, active)?;
                for member in &mut members {
                    match member {
                        TsInterfaceMember::Property(property) => property.readonly = true,
                        TsInterfaceMember::Method(method) => {
                            if let TsCallKind::Index { readonly } = &mut method.call_kind {
                                *readonly = true;
                            }
                        }
                        _ => {}
                    }
                }
                Some(members)
            }
            _ => {
                let (name, args) = reference(ty)?;
                let TsDeclaration::Interface(interface) = self.inventory.get(name)? else {
                    return None;
                };
                if interface.type_params.len() != args.len() {
                    return None;
                }
                let replacements = interface
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                self.evaluator
                    .satisfies_bounds(
                        &interface.type_params,
                        &interface.type_constraints,
                        &replacements,
                        active,
                    )
                    .then(|| {
                        let (mut members, _) =
                            flatten(ty, self.inventory, &mut BTreeSet::new()).ok()?;
                        members.extend(
                            self.evaluator
                                .project_string_keyed_methods(ty)
                                .into_iter()
                                .map(TsInterfaceMember::Method),
                        );
                        Some(members)
                    })
                    .flatten()
            }
        }
    }
}

fn member_name(member: &TsInterfaceMember) -> Option<&str> {
    match member {
        TsInterfaceMember::Property(property) => Some(&property.name),
        TsInterfaceMember::Method(method) if method.call_kind == TsCallKind::Method => {
            Some(&method.name)
        }
        TsInterfaceMember::Unsupported(member) => Some(&member.source),
        _ => None,
    }
}

fn type_name(owner: &str, field: &str) -> String {
    let mut name = owner.to_owned();
    name.extend(
        source_name_to_terlan_identifier(field)
            .split('_')
            .map(terlan_type_name),
    );
    name
}
