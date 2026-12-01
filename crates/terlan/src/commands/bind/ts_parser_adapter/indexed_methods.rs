//! Projects the statically known keys of correlated TypeScript lookup signatures.

use std::collections::{BTreeMap, BTreeSet};

use super::graph_types::{flatten, join, substitute, walk};
use super::{
    TsCallKind, TsDeclaration, TsInterfaceDeclaration, TsInterfaceMember, TsMethodDeclaration,
    TsTypeRef,
};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::TsPrimitiveType;
use crate::support::js_binding_registry::{IndexedReceiverLookup, IndexedReceiverResult};

pub(super) fn project(declarations: &mut [TsDeclaration]) -> Vec<IndexedReceiverLookup> {
    let inventory = declaration_inventory(declarations);
    let mut lookups = BTreeSet::new();
    for declaration in declarations {
        match declaration {
            TsDeclaration::Interface(interface) => {
                lookups.extend(receiver_lookups(interface, &inventory, |method| {
                    Some((lookup_object(method)?, Vec::new(), false, None))
                }));
                let projected = project_members(&interface.members, &inventory);
                // Retain the original declaration so uncovered keys and call
                // forms stay visible in the skip manifest.
                interface
                    .members
                    .extend(projected.into_iter().map(TsInterfaceMember::Method));
            }
            TsDeclaration::TypeAlias(alias)
                if alias.type_params.is_empty()
                    && matches!(alias.ty, TsTypeRef::Generic { .. }) =>
            {
                if let Ok((members, _)) = flatten(&alias.ty, &inventory, &mut BTreeSet::new()) {
                    alias.indexed_methods = project_members(&members, &inventory);
                }
            }
            _ => {}
        }
    }
    lookups.into_iter().collect()
}

fn declaration_inventory(declarations: &[TsDeclaration]) -> BTreeMap<String, TsDeclaration> {
    declarations
        .iter()
        .filter_map(|declaration| {
            let (namespace, name) = match declaration {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                TsDeclaration::Unsupported(_) => return None,
            };
            Some((
                join(namespace, &terlan_type_name(name)),
                declaration.clone(),
            ))
        })
        .collect()
}

pub(super) fn conditional_receiver_lookups(
    declarations: &[TsDeclaration],
    result_cases: impl Fn(&str) -> Option<(Vec<IndexedReceiverResult>, bool)>,
    include_programs: bool,
) -> Vec<IndexedReceiverLookup> {
    let inventory = declaration_inventory(declarations);
    let mut lookups = BTreeSet::new();
    for declaration in declarations {
        let TsDeclaration::Interface(interface) = declaration else {
            continue;
        };
        lookups.extend(receiver_lookups(interface, &inventory, |method| {
            let TsTypeRef::Generic { name, args } = &method.return_type else {
                return None;
            };
            let [indexed] = args.as_slice() else {
                return None;
            };
            let object = lookup_indexed_object(method, indexed, |bound| {
                direct_key_object(bound).or_else(|| aliased_string_key_object(bound, &inventory))
            })?;
            let (cases, distributive) = result_cases(name)?;
            let program = include_programs.then(|| name.clone());
            (!cases.is_empty()).then_some((object, cases, distributive, program))
        }));
    }
    lookups.into_iter().collect()
}

fn receiver_lookups<'a>(
    interface: &'a TsInterfaceDeclaration,
    inventory: &'a BTreeMap<String, TsDeclaration>,
    lookup: impl Fn(
            &'a TsMethodDeclaration,
        ) -> Option<(
            &'a TsTypeRef,
            Vec<IndexedReceiverResult>,
            bool,
            Option<String>,
        )> + 'a,
) -> impl Iterator<Item = IndexedReceiverLookup> + 'a {
    interface
        .members
        .iter()
        .enumerate()
        .filter_map(move |(index, entry)| {
            let TsInterfaceMember::Method(method) = entry else {
                return None;
            };
            let (object, result_cases, distributive_result, result_program) = lookup(method)?;
            if method.optional || method.explicit_this {
                return None;
            }
            let has_fallback = interface.members[index + 1..].iter().any(|entry| {
                matches!(entry, TsInterfaceMember::Method(candidate)
                    if candidate.name == method.name && generic_string_fallback(candidate))
            });
            if has_fallback && (!result_cases.is_empty() || result_program.is_some()) {
                return None;
            }
            if !has_fallback
                && interface
                    .members
                    .iter()
                    .enumerate()
                    .any(|(position, entry)| {
                        position != index
                            && matches!(entry, TsInterfaceMember::Method(candidate)
                    if candidate.name == method.name)
                    })
            {
                return None;
            }
            let (record_parameter, static_keys) =
                lookup_receiver_argument(object, &interface.type_params, inventory)?;
            Some(IndexedReceiverLookup {
                receiver: join(&interface.namespace, &terlan_type_name(&interface.name)),
                js_name: method.name.clone(),
                record_parameter,
                static_keys,
                constrained_only: !has_fallback,
                distributive_result,
                result_cases,
                result_program,
            })
        })
}

fn generic_string_fallback(method: &TsMethodDeclaration) -> bool {
    method.call_kind == TsCallKind::Method
        && !method.optional
        && !method.explicit_this
        && matches!(method.params.as_slice(), [key] if !key.optional
            && !key.rest && key.ty == TsTypeRef::Primitive(TsPrimitiveType::String))
        && method.type_constraints.iter().all(Option::is_none)
        && matches!(method.type_params.as_slice(), [result]
            if matches!(&method.return_type, TsTypeRef::Named(name) if name == result))
}

fn lookup_receiver_argument(
    object: &TsTypeRef,
    parameters: &[String],
    inventory: &BTreeMap<String, TsDeclaration>,
) -> Option<(usize, BTreeSet<String>)> {
    let parts = match object {
        TsTypeRef::Intersection(parts) => parts.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut argument = None;
    let mut static_keys = BTreeSet::new();
    for part in parts {
        if let TsTypeRef::Named(name) = part {
            if let Some(position) = parameters.iter().position(|parameter| parameter == name) {
                if argument.replace(position).is_some() {
                    return None;
                }
                continue;
            }
        }
        let (members, _) = flatten(part, inventory, &mut BTreeSet::new()).ok()?;
        for member in members {
            match member {
                TsInterfaceMember::Property(property) => {
                    static_keys.insert(property.name);
                }
                TsInterfaceMember::Method(method)
                    if matches!(
                        method.call_kind,
                        TsCallKind::Method | TsCallKind::Predicate { .. }
                    ) =>
                {
                    static_keys.insert(method.name);
                }
                // A string index or an unresolved member could also cover the
                // key, so the open record alone cannot prove the result.
                _ => return None,
            }
        }
    }
    Some((argument?, static_keys))
}

fn project_members(
    members: &[TsInterfaceMember],
    inventory: &BTreeMap<String, TsDeclaration>,
) -> Vec<TsMethodDeclaration> {
    let mut projected = Vec::new();
    for (position, member) in members.iter().enumerate() {
        let TsInterfaceMember::Method(method) = member else {
            continue;
        };
        let Some((object, key_index)) =
            leading_key_object(method, &method.return_type, direct_key_object)
        else {
            continue;
        };
        if method.params.len() > 1
            && members[..position].iter().any(|earlier| {
                matches!(earlier, TsInterfaceMember::Method(earlier)
                    if earlier.name == method.name && earlier.call_kind == method.call_kind
                        && earlier.params.len() == method.params.len()
                        && !earlier.params.iter().zip(&method.params).take(key_index).any(|(left, right)|
                            matches!((&left.ty, &right.ty),
                                (TsTypeRef::StringLiteral(left), TsTypeRef::StringLiteral(right)) if left != right)))
            })
        {
            // Earlier overloads of the same arity may claim the key.
            continue;
        }
        let mut fields = BTreeMap::new();
        collect_fields(object, inventory, &mut BTreeSet::new(), &mut fields);
        for (key, result) in fields {
            let mut operation = method.clone();
            operation.fixed_key = Some(key);
            operation.fixed_key_prefix = method.params[..key_index]
                .iter()
                .filter_map(|parameter| match &parameter.ty {
                    TsTypeRef::StringLiteral(value) => Some(value.clone()),
                    _ => None,
                })
                .collect();
            operation.type_params.clear();
            operation.type_constraints.clear();
            operation.type_defaults.clear();
            operation.params.drain(..=key_index);
            operation.return_type = result;
            projected.push(operation);
        }
    }
    projected
}

pub(in crate::commands::bind) fn lookup_object(method: &TsMethodDeclaration) -> Option<&TsTypeRef> {
    lookup_indexed_object(method, &method.return_type, direct_key_object)
}

fn direct_key_object(ty: &TsTypeRef) -> Option<&TsTypeRef> {
    match ty {
        TsTypeRef::KeyOf(object) | TsTypeRef::StringKeys(object) => Some(object),
        _ => None,
    }
}

fn aliased_string_key_object<'a>(
    ty: &'a TsTypeRef,
    declarations: &BTreeMap<String, TsDeclaration>,
) -> Option<&'a TsTypeRef> {
    let TsTypeRef::Generic { name, args } = ty else {
        return None;
    };
    let [argument] = args.as_slice() else {
        return None;
    };
    let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
        return None;
    };
    let [parameter] = alias.type_params.as_slice() else {
        return None;
    };
    if !matches!(
        alias.type_constraints.as_slice(),
        [None | Some(TsTypeRef::Object | TsTypeRef::ObjectBound)]
    ) {
        return None;
    }
    let TsTypeRef::StringKeys(object) = &alias.ty else {
        return None;
    };
    matches!(object.as_ref(), TsTypeRef::Named(name) if name == parameter).then_some(argument)
}

fn lookup_indexed_object<'a, 'b>(
    method: &'b TsMethodDeclaration,
    indexed: &'a TsTypeRef,
    key_object: impl FnOnce(&'b TsTypeRef) -> Option<&'b TsTypeRef>,
) -> Option<&'a TsTypeRef> {
    if method.call_kind != TsCallKind::Method || method.params.len() != 1 {
        return None;
    }
    leading_key_object(method, indexed, key_object).map(|(object, _)| object)
}

fn leading_key_object<'a, 'b>(
    method: &'b TsMethodDeclaration,
    indexed: &'a TsTypeRef,
    key_object: impl FnOnce(&'b TsTypeRef) -> Option<&'b TsTypeRef>,
) -> Option<(&'a TsTypeRef, usize)> {
    if !matches!(
        method.call_kind,
        TsCallKind::Method | TsCallKind::ModuleFunction
    ) {
        return None;
    }
    let [key] = method.type_params.as_slice() else {
        return None;
    };
    let [Some(bound)] = method.type_constraints.as_slice() else {
        return None;
    };
    let bound = key_object(bound)?;
    let TsTypeRef::Indexed { object, index } = indexed else {
        return None;
    };
    let key_index = method.params.iter().position(|parameter| {
        parameter.optional || parameter.rest || !matches!(parameter.ty, TsTypeRef::StringLiteral(_))
    })?;
    let parameter = &method.params[key_index];
    if parameter.optional
        || parameter.rest
        || object.as_ref() != bound
        || index.as_ref() != &parameter.ty
    {
        return None;
    }
    // The literal prefix and key are supplied by the adapter. The remaining
    // argument types must hold for every projected key.
    if method.params[key_index + 1..].iter().any(|parameter| {
        let mut dependent = false;
        walk(&mut parameter.ty.clone(), &mut |name| {
            dependent |= name == key
        });
        dependent
    }) {
        return None;
    }
    matches!(index.as_ref(), TsTypeRef::Named(name) if name == key).then_some((object, key_index))
}

fn collect_fields(
    object: &TsTypeRef,
    inventory: &BTreeMap<String, TsDeclaration>,
    seen: &mut BTreeSet<String>,
    fields: &mut BTreeMap<String, TsTypeRef>,
) {
    let (name, arguments) = match object {
        TsTypeRef::Intersection(parts) => {
            for part in parts {
                collect_fields(part, inventory, seen, fields);
            }
            return;
        }
        TsTypeRef::Record(record) => {
            for field in record {
                if let Some(key) = field.string_name() {
                    insert_field(fields, key, field.ty.clone(), field.optional);
                }
            }
            return;
        }
        TsTypeRef::Named(name) => (name, &[][..]),
        TsTypeRef::Generic { name, args } => (name, args.as_slice()),
        _ => return,
    };
    let Some(declaration) = inventory.get(name) else {
        if arguments.is_empty() {
            for key in super::browser_heritage::property_names(name) {
                if let Some(property) = super::browser_heritage::direct_property(name, &key) {
                    insert_field(fields, &key, property.ty, property.optional);
                }
            }
        }
        return;
    };
    if !seen.insert(name.clone()) {
        return;
    }
    match declaration {
        TsDeclaration::Interface(value) if value.type_params.len() == arguments.len() => {
            let replacements = value
                .type_params
                .iter()
                .cloned()
                .zip(arguments.iter().cloned())
                .collect();
            for member in &value.members {
                if let TsInterfaceMember::Property(property) = member {
                    let mut ty = property.ty.clone();
                    substitute(&mut ty, &replacements);
                    insert_field(fields, &property.name, ty, property.optional);
                }
            }
        }
        TsDeclaration::TypeAlias(value)
            if value.type_params.len() == arguments.len()
                && value.type_constraints.iter().all(Option::is_none) =>
        {
            let replacements = value
                .type_params
                .iter()
                .cloned()
                .zip(arguments.iter().cloned())
                .collect();
            let mut ty = value.ty.clone();
            substitute(&mut ty, &replacements);
            collect_fields(&ty, inventory, seen, fields);
        }
        _ => {}
    }
    seen.remove(name);
}

fn insert_field(
    fields: &mut BTreeMap<String, TsTypeRef>,
    name: &str,
    ty: TsTypeRef,
    optional: bool,
) {
    let ty = if optional {
        TsTypeRef::Union(vec![ty, TsTypeRef::Undefined])
    } else {
        ty
    };
    fields
        .entry(name.into())
        .and_modify(|previous| {
            if *previous != ty {
                *previous = TsTypeRef::Intersection(vec![previous.clone(), ty.clone()]);
            }
        })
        .or_insert(ty);
}
