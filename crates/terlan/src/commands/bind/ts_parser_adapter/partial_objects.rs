//! Projects constructible JavaScript values for closed partial object declarations.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    graph_types::{join, transform_member},
    TsCallKind, TsDeclaration, TsInterfaceDeclaration, TsInterfaceMember, TsPropertyDeclaration,
    TsTypeRef, TsUnsupportedMember,
};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;

pub(super) fn project(declarations: &mut Vec<TsDeclaration>) {
    let mut projector = Projector::default();
    for declaration in declarations.iter() {
        let (namespace, name) = match declaration {
            TsDeclaration::Interface(interface) => {
                let path = join(&interface.namespace, &terlan_type_name(&interface.name));
                if interface.type_params.is_empty()
                    && interface
                        .members
                        .iter()
                        .any(|member| matches!(member, TsInterfaceMember::Method(_)))
                {
                    projector
                        .interfaces
                        .insert(path, interface.as_ref().clone());
                }
                (&interface.namespace, &interface.name)
            }
            TsDeclaration::TypeAlias(alias) => (&alias.namespace, &alias.name),
            TsDeclaration::Unsupported(_) => continue,
        };
        projector
            .occupied
            .insert(join(namespace, &terlan_type_name(name)));
    }

    for declaration in declarations.iter_mut() {
        match declaration {
            TsDeclaration::Interface(interface) => {
                for member in &mut interface.members {
                    transform_member(member, &interface.type_params, |_, ty| {
                        projector.project_type(ty)
                    });
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                projector.project_type(&mut alias.ty);
                for method in &mut alias.indexed_methods {
                    projector.project_type(&mut method.return_type);
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    declarations.extend(
        projector
            .generated
            .into_values()
            .map(|interface| TsDeclaration::Interface(Box::new(interface))),
    );
}

#[derive(Default)]
struct Projector {
    interfaces: BTreeMap<String, TsInterfaceDeclaration>,
    occupied: BTreeSet<String>,
    names: BTreeMap<String, String>,
    generated: BTreeMap<String, TsInterfaceDeclaration>,
}

impl Projector {
    fn project_type(&mut self, ty: &mut TsTypeRef) {
        ty.for_each_child_mut(|child| self.project_type(child));
        match ty {
            TsTypeRef::Partial(object) => {
                if let TsTypeRef::Named(source) = object.as_ref() {
                    if let Some(name) = self.partial(source) {
                        *ty = TsTypeRef::Named(name);
                    }
                }
            }
            TsTypeRef::StringRecord(value) => {
                if matches!(value.as_ref(), TsTypeRef::Named(name) if self.generated.contains_key(name))
                {
                    *ty = TsTypeRef::Generic {
                        name: "std.js.Record".into(),
                        args: vec![value.as_ref().clone()],
                    };
                }
            }
            _ => {}
        }
    }

    fn partial(&mut self, source: &str) -> Option<String> {
        if let Some(name) = self.names.get(source) {
            return Some(name.clone());
        }
        let original = self.interfaces.get(source)?;
        let name = format!("Partial{}", terlan_type_name(&original.name));
        let path = join(&original.namespace, &name);
        if !self.occupied.insert(path.clone()) {
            return None;
        }
        let (members, narrowed) = optional_members(original);
        let projection = TsInterfaceDeclaration {
            parents: Vec::new(),
            plain_record: false,
            implicit_index_signatures: false,
            structural_record: true,
            partial_projection: Some(narrowed),
            constructor_object_bounds: Vec::new(),
            type_constraints: Vec::new(),
            raw_record_constructor: false,
            alias: None,
            namespace: original.namespace.clone(),
            name,
            doc: Some(format!(
                "Optional fields of the TypeScript {} declaration.",
                original.name
            )),
            type_params: Vec::new(),
            type_defaults: Vec::new(),
            members,
        };
        self.names.insert(source.into(), path.clone());
        self.generated.insert(path.clone(), projection);
        Some(path)
    }
}

fn optional_members(original: &TsInterfaceDeclaration) -> (Vec<TsInterfaceMember>, bool) {
    let mut counts = BTreeMap::<&str, usize>::new();
    for member in &original.members {
        if let Some(name) = value_member_name(member) {
            *counts.entry(name).or_default() += 1;
        }
    }
    let mut narrowed = false;
    let members = original
        .members
        .iter()
        .filter_map(|member| {
            let name = value_member_name(member)?;
            if counts[name] == 1 {
                match member {
                    TsInterfaceMember::Property(property) => {
                        let mut property = property.clone();
                        property.optional = true;
                        return Some(TsInterfaceMember::Property(property));
                    }
                    TsInterfaceMember::Method(method)
                        if !method.explicit_this
                            && method.type_params.is_empty()
                            && !method.params.iter().any(|param| param.rest) =>
                    {
                        let required = method
                            .params
                            .iter()
                            .take_while(|param| !param.optional)
                            .count();
                        if method.params[required..].iter().all(|param| param.optional) {
                            narrowed |= required != method.params.len();
                            return Some(TsInterfaceMember::Property(TsPropertyDeclaration {
                                name: name.into(),
                                computed_key: None,
                                doc: method.doc.clone(),
                                readonly: false,
                                optional: true,
                                ty: TsTypeRef::Callback {
                                    params: method.params[..required]
                                        .iter()
                                        .map(|param| param.ty.clone())
                                        .collect(),
                                    return_type: Box::new(method.return_type.clone()),
                                },
                            }));
                        }
                    }
                    _ => {}
                }
            }
            Some(TsInterfaceMember::Unsupported(TsUnsupportedMember {
                source: name.into(),
                optional_property: true,
                reason: "ts_bindgen.unsupported_partial_member",
                detail: "the optional field still requires a JavaScript value representation"
                    .into(),
            }))
        })
        .collect();
    (members, narrowed)
}

fn value_member_name(member: &TsInterfaceMember) -> Option<&str> {
    match member {
        TsInterfaceMember::Property(property) => Some(&property.name),
        TsInterfaceMember::Method(method)
            if method.call_kind == TsCallKind::Method && method.fixed_key.is_none() =>
        {
            Some(&method.name)
        }
        TsInterfaceMember::Unsupported(member)
            if member.reason != "ts_bindgen.unsupported_class_static_or_constructor" =>
        {
            Some(&member.source)
        }
        _ => None,
    }
}
