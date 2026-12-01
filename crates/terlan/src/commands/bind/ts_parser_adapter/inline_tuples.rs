//! Gives inline tuples a checked JavaScript pack operation at value boundaries.

use super::graph_types::join;
use super::{TsDeclaration, TsInterfaceMember, TsMethodDeclaration, TsTypeAliasDeclaration};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::{TsTupleElement, TsTypeRef};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(declarations: &mut Vec<TsDeclaration>, root: &str) {
    let namespace = join(root, "tuples");
    let mut names = declarations
        .iter()
        .filter_map(|declaration| {
            let (owner, name) = match declaration {
                TsDeclaration::Interface(interface) => (&interface.namespace, &interface.name),
                TsDeclaration::TypeAlias(alias) => (&alias.namespace, &alias.name),
                TsDeclaration::Unsupported(_) => return None,
            };
            (owner == &namespace).then(|| terlan_type_name(name))
        })
        .collect::<BTreeSet<_>>();
    let mut aliases = BTreeMap::new();
    let mut value = |ty: &mut TsTypeRef| {
        project_value(ty, &namespace, &mut names, &mut aliases);
    };
    for declaration in declarations.iter_mut() {
        match declaration {
            TsDeclaration::Interface(interface) => {
                for member in &mut interface.members {
                    match member {
                        TsInterfaceMember::Property(property) => value(&mut property.ty),
                        TsInterfaceMember::Method(method) => project_method(method, &mut value),
                        TsInterfaceMember::Unsupported(_) => {}
                    }
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                // Named tuples already have a pack operation of their own.
                if !matches!(alias.ty, TsTypeRef::Tuple(_) | TsTypeRef::ReadonlyTuple(_)) {
                    value(&mut alias.ty);
                }
                if let Some(union) = &mut alias.closed_record_union {
                    value(union);
                }
                for field in alias
                    .record_fields
                    .iter_mut()
                    .chain(&mut alias.record_getters)
                    .chain(alias.specialized_record_fields.iter_mut().flatten())
                {
                    value(&mut field.ty);
                }
                for property in &mut alias.projected_properties {
                    value(&mut property.ty);
                }
                for method in &mut alias.indexed_methods {
                    project_method(method, &mut value);
                }
                if let Some(query) = &mut alias.method_query {
                    project_method(&mut query.method, &mut value);
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    declarations.extend(
        aliases
            .into_values()
            .map(|alias| TsDeclaration::TypeAlias(Box::new(alias))),
    );
}

fn project_method(method: &mut TsMethodDeclaration, value: &mut impl FnMut(&mut TsTypeRef)) {
    for parameter in &mut method.params {
        // A rest parameter still needs the declaration's argument positions.
        if !parameter.rest {
            value(&mut parameter.ty);
        }
    }
    value(&mut method.return_type);
}

fn project_value(
    ty: &mut TsTypeRef,
    namespace: &str,
    names: &mut BTreeSet<String>,
    aliases: &mut BTreeMap<bool, TsTypeAliasDeclaration>,
) {
    use TsTypeRef::*;
    let (elements, readonly) = match ty {
        Tuple(elements) => (elements, false),
        ReadonlyTuple(elements) => (elements, true),
        Union(_)
        | Record(_)
        | ProjectedRecord(_)
        | HostRecord(_)
        | Generic { .. }
        | Array(_)
        | ReadonlyArray(_)
        | Callback { .. }
        | MethodCallback { .. } => {
            ty.for_each_child_mut(|child| project_value(child, namespace, names, aliases));
            return;
        }
        _ => return,
    };
    let [prefix, tail] = elements.as_slice() else {
        return;
    };
    let Array(item) = &prefix.ty else {
        return;
    };
    if !prefix.rest || prefix.optional || tail.optional || tail.rest {
        return;
    }
    let alias = aliases.entry(readonly).or_insert_with(|| {
        let base = if readonly {
            "ReadonlyRestTail"
        } else {
            "RestTail"
        };
        let name = super::host_record_properties::fresh_name(base, |name| {
            names.contains(name) || names.contains(&format!("{name}Test"))
        });
        names.extend([name.clone(), format!("{name}Test")]);
        tuple_alias(namespace, name, readonly)
    });
    *ty = Generic {
        name: join(namespace, &alias.name),
        args: vec![item.as_ref().clone(), tail.ty.clone()],
    };
}

fn tuple_alias(namespace: &str, name: String, readonly: bool) -> TsTypeAliasDeclaration {
    let elements = vec![
        TsTupleElement {
            label: Some("prefix".into()),
            ty: TsTypeRef::Array(Box::new(TsTypeRef::Named("Item".into()))),
            optional: false,
            rest: true,
        },
        TsTupleElement {
            label: Some("tail".into()),
            ty: TsTypeRef::Named("Tail".into()),
            optional: false,
            rest: false,
        },
    ];
    TsTypeAliasDeclaration {
        dependent_record: false,
        query_record_constructor: false,
        specialized_record_fields: None,
        closed_record_union: None,
        open_exclusive_record: false,
        record_selection: false,
        record_fields: Vec::new(),
        record_getters: Vec::new(),
        imported: false,
        host_record: false,
        method_query: None,
        indexed_methods: Vec::new(),
        projected_properties: Vec::new(),
        type_constraints: vec![None; 2],
        namespace: namespace.into(),
        name,
        doc: Some("A JavaScript tuple with a homogeneous prefix and a final value.".into()),
        record_field_docs: Default::default(),
        type_params: vec!["Item".into(), "Tail".into()],
        type_defaults: vec![None; 2],
        ty: if readonly {
            TsTypeRef::ReadonlyTuple(elements)
        } else {
            TsTypeRef::Tuple(elements)
        },
    }
}
