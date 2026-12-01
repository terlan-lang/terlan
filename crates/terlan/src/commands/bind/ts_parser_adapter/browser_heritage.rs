//! Inheritance and dictionary evidence from the pinned TypeScript browser library.

use super::super::declarations::{
    parse_ts_declaration_file, TsDeclaration, TsInterfaceMember, TsPropertyDeclaration,
    TsTypeAliasDeclaration,
};
use super::graph_types::{transform_member, walk};
use crate::commands::bind::ts_type_mapping::{TsRecordField, TsTypeRef};
pub(super) use crate::support::js_dom_heritage::extends;
use crate::support::js_dom_heritage::LIBRARY;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[derive(Default)]
struct Dictionaries {
    records: BTreeMap<String, Vec<TsInterfaceMember>>,
    literals: BTreeMap<String, TsTypeAliasDeclaration>,
    interfaces: BTreeMap<String, BrowserInterface>,
}

struct BrowserInterface {
    parents: Vec<String>,
    members: Vec<TsInterfaceMember>,
    generic: bool,
}

pub(super) fn dictionary(name: &str) -> Option<&'static [TsInterfaceMember]> {
    name.strip_prefix("std.js.Dom.")?;
    dictionaries().records.get(name).map(Vec::as_slice)
}

pub(super) fn literal_type(name: &str) -> Option<String> {
    let qualified = format!("std.js.Dom.{name}");
    dictionaries()
        .literals
        .contains_key(&qualified)
        .then_some(qualified)
}

/// Looks up one exact string key without claiming the whole DOM interface is
/// an application-owned record. The inner None proves the key is absent.
pub(super) fn property(owner: &str, key: &str) -> Option<Option<TsRecordField>> {
    let owner = owner.strip_prefix("std.js.Dom.")?;
    let mut seen = BTreeSet::new();
    let mut result = property_in(owner, key, &mut seen)?;
    if let Some(field) = &mut result {
        if !qualify_browser_value(&mut field.ty, &dictionaries().literals) {
            return None;
        }
    }
    Some(result)
}

/// Preserves the flags and type of a directly declared browser property.
pub(super) fn direct_property(owner: &str, key: &str) -> Option<TsPropertyDeclaration> {
    let owner = owner.strip_prefix("std.js.Dom.")?;
    let dictionaries = dictionaries();
    let interface = dictionaries.interfaces.get(owner)?;
    if interface.generic || !interface.parents.is_empty() {
        return None;
    }
    let mut properties = interface.members.iter().filter_map(|member| match member {
        TsInterfaceMember::Property(property)
            if property.name == key && property.computed_key.is_none() =>
        {
            Some(property.clone())
        }
        _ => None,
    });
    let mut property = properties.next()?;
    if properties.next().is_some() {
        return None;
    }
    let scope = owner.rsplit_once('.').map_or("", |(scope, _)| scope);
    let mut supported = true;
    walk(&mut property.ty, &mut |name| {
        let scoped = (!scope.is_empty())
            .then(|| crate::support::js_binding_registry::browser_type(&format!("{scope}.{name}")))
            .flatten();
        let core = format!("std.js.{name}");
        if let Some(qualified) = scoped
            .or_else(|| crate::support::js_binding_registry::browser_type(name))
            .or_else(|| crate::support::js_binding_registry::bundled_type(&core).then_some(core))
        {
            *name = qualified;
        } else if !name.starts_with("std.js.") {
            supported = false;
        }
    });
    supported.then_some(property)
}

/// Lists candidates for exact property lookup across the known inheritance graph.
pub(super) fn property_names(owner: &str) -> BTreeSet<String> {
    let Some(owner) = owner.strip_prefix("std.js.Dom.") else {
        return BTreeSet::new();
    };
    let mut names = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut pending = vec![owner];
    let interfaces = &dictionaries().interfaces;
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        if let Some(interface) = interfaces.get(name).filter(|interface| !interface.generic) {
            pending.extend(interface.parents.iter().map(String::as_str));
            names.extend(interface.members.iter().filter_map(|member| match member {
                TsInterfaceMember::Property(field) if field.computed_key.is_none() => {
                    Some(field.name.clone())
                }
                _ => None,
            }));
        }
    }
    names
}

/// Proves absence across known properties, methods, and inherited keys.
pub(super) fn excludes_string_keys(owner: &str, matches: impl Fn(&str) -> bool) -> bool {
    let Some(owner) = owner.strip_prefix("std.js.Dom.") else {
        return false;
    };
    let interfaces = &dictionaries().interfaces;
    let mut visited = BTreeSet::new();
    let mut pending = vec![owner];
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let Some(interface) = interfaces.get(name).filter(|interface| !interface.generic) else {
            return false;
        };
        if interface.members.iter().any(|member| match member {
            TsInterfaceMember::Property(field) => {
                field.computed_key.is_some() || matches(&field.name)
            }
            TsInterfaceMember::Method(method) => {
                matches!(method.call_kind, super::TsCallKind::Index { .. }) || matches(&method.name)
            }
            TsInterfaceMember::Unsupported(member) => {
                matches!(
                    member.source.as_str(),
                    "property" | "method" | "index_signature"
                ) || matches(&member.source)
            }
        }) {
            return false;
        }
        pending.extend(interface.parents.iter().map(String::as_str));
    }
    true
}

/// Proves that a browser interface and all its bases lack call signatures.
pub(super) fn non_callable(owner: &str) -> bool {
    let Some(owner) = owner.strip_prefix("std.js.Dom.") else {
        return false;
    };
    let interfaces = &dictionaries().interfaces;
    let mut visited = BTreeSet::new();
    let mut pending = vec![owner];
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let Some(interface) = interfaces.get(name) else {
            return false;
        };
        if interface.members.iter().any(|member| match member {
            TsInterfaceMember::Method(method) => method.call_kind == super::TsCallKind::Call,
            TsInterfaceMember::Unsupported(member) => member.source == "call_signature",
            TsInterfaceMember::Property(_) => false,
        }) {
            return false;
        }
        pending.extend(interface.parents.iter().map(String::as_str));
    }
    true
}

fn property_in<'a>(
    owner: &'a str,
    key: &str,
    seen: &mut BTreeSet<&'a str>,
) -> Option<Option<TsRecordField>> {
    if !seen.insert(owner) {
        return None;
    }
    let interface = dictionaries()
        .interfaces
        .get(owner)
        .filter(|interface| !interface.generic)?;
    let result = find_property(interface, key, seen);
    seen.remove(owner);
    result
}

fn find_property<'a>(
    interface: &'a BrowserInterface,
    key: &str,
    seen: &mut BTreeSet<&'a str>,
) -> Option<Option<TsRecordField>> {
    let mut property = None;
    let mut setter = false;
    for member in &interface.members {
        match member {
            TsInterfaceMember::Property(field)
                if field.name == key && field.computed_key.is_none() =>
            {
                if property.is_some() {
                    return None;
                }
                property = Some(TsRecordField {
                    private_symbol: false,
                    name: key.into(),
                    optional: field.optional,
                    readonly: field.readonly,
                    ty: field.ty.clone(),
                });
            }
            TsInterfaceMember::Property(field) if field.computed_key.is_some() => return None,
            TsInterfaceMember::Method(method)
                if method.name == key
                    || matches!(method.call_kind, super::TsCallKind::Index { .. }) =>
            {
                return None;
            }
            TsInterfaceMember::Unsupported(member)
                if member.source == key
                    && member.reason == "ts_bindgen.unsupported_property_setter" =>
            {
                // Indexed property types use the getter's read type. A setter
                // alone supplies no read-type evidence for this lookup.
                setter = true;
            }
            TsInterfaceMember::Unsupported(member)
                if member.source == key
                    || matches!(
                        member.source.as_str(),
                        "property" | "method" | "index_signature"
                    ) =>
            {
                return None;
            }
            _ => {}
        }
    }
    if property.is_some() {
        return Some(property);
    }
    if setter {
        return None;
    }
    for parent in &interface.parents {
        if let Some(field) = property_in(parent, key, seen)? {
            if property.as_ref().is_some_and(|previous| previous != &field) {
                return None;
            }
            property = Some(field);
        }
    }
    Some(property)
}

fn dictionaries() -> &'static Dictionaries {
    static DICTIONARIES: OnceLock<Dictionaries> = OnceLock::new();
    DICTIONARIES.get_or_init(parse_dictionaries)
}

fn parse_dictionaries() -> Dictionaries {
    let source = parse_ts_declaration_file(LIBRARY).expect("valid pinned browser declarations");
    let mut dictionaries = Dictionaries::default();
    let mut interface_counts = BTreeMap::<String, usize>::new();
    for declaration in &source.declarations {
        match declaration {
            TsDeclaration::TypeAlias(alias)
                if alias.namespace.is_empty()
                    && alias.type_params.is_empty()
                    && alias.ty.string_literals().is_some() =>
            {
                let mut alias = alias.as_ref().clone();
                alias.namespace = "std.js.Dom".into();
                dictionaries
                    .literals
                    .insert(format!("std.js.Dom.{}", alias.name), alias);
            }
            TsDeclaration::Interface(interface) => {
                let name = browser_name(&interface.namespace, &interface.name);
                *interface_counts.entry(name).or_default() += 1;
            }
            _ => {}
        }
    }
    for declaration in source.declarations {
        let TsDeclaration::Interface(interface) = declaration else {
            continue;
        };
        let name = browser_name(&interface.namespace, &interface.name);
        if interface_counts.get(&name) != Some(&1) {
            continue;
        }
        if let Some(parents) = interface
            .parents
            .iter()
            .map(|parent| match parent {
                TsTypeRef::Named(name) => {
                    let scoped = browser_name(&interface.namespace, name);
                    Some(if interface_counts.contains_key(&scoped) {
                        scoped
                    } else {
                        name.clone()
                    })
                }
                _ => None,
            })
            .collect()
        {
            dictionaries.interfaces.insert(
                name.clone(),
                BrowserInterface {
                    parents,
                    members: interface.members.clone(),
                    generic: !interface.type_params.is_empty(),
                },
            );
        }
        if !interface.namespace.is_empty()
            || !interface.type_params.is_empty()
            || !interface.parents.is_empty()
            || interface.members.is_empty()
            || !interface
                .members
                .iter()
                .all(|member| matches!(member, TsInterfaceMember::Property(_)))
        {
            continue;
        }
        let mut members = interface.members;
        let mut supported = true;
        for member in &mut members {
            transform_member(member, &[], |_, ty| {
                supported &= qualify_browser_value(ty, &dictionaries.literals);
            });
        }
        if supported {
            dictionaries
                .records
                .insert(format!("std.js.Dom.{}", interface.name), members);
        }
    }
    dictionaries
}

fn browser_name(scope: &str, name: &str) -> String {
    if scope.is_empty() {
        name.into()
    } else {
        format!("{scope}.{name}")
    }
}

fn qualify_browser_value(
    ty: &mut TsTypeRef,
    literals: &BTreeMap<String, TsTypeAliasDeclaration>,
) -> bool {
    let mut supported = true;
    walk(ty, &mut |name| {
        let literal = format!("std.js.Dom.{name}");
        if literals.contains_key(&literal) {
            *name = literal;
        } else if let Some(qualified) = crate::support::js_binding_registry::browser_type(name) {
            *name = qualified;
        } else if matches!(name.as_str(), "Array" | "ReadonlyArray" | "Promise") {
            *name = format!("std.js.{name}");
        } else if !name.starts_with("std.js.") {
            supported = false;
        }
    });
    supported
}

/// A consumer that references a browser dictionary needs the finite string types
/// of its inherited fields even if the standard DOM profile omitted those types.
pub(super) fn preserve_referenced_literals(declarations: &mut Vec<TsDeclaration>) {
    let mut names = BTreeSet::new();
    let mut present = BTreeSet::new();
    for declaration in declarations.iter_mut() {
        let mut preserve = |name: &mut String| collect_literals(name, &mut names);
        match declaration {
            TsDeclaration::Interface(interface) => {
                for member in &mut interface.members {
                    transform_member(member, &interface.type_params, |_, ty| {
                        walk(ty, &mut preserve)
                    });
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                if alias.namespace == "std.js.Dom" {
                    present.insert(format!("std.js.Dom.{}", alias.name));
                }
                walk(&mut alias.ty, &mut preserve);
                for field in &mut alias.record_fields {
                    walk(&mut field.ty, &mut preserve);
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    declarations.extend(
        names
            .difference(&present)
            .map(|name| TsDeclaration::TypeAlias(Box::new(dictionaries().literals[name].clone()))),
    );
}

fn collect_literals(name: &str, names: &mut BTreeSet<String>) {
    if !name.starts_with("std.js.Dom.") {
        return;
    }
    if dictionaries().literals.contains_key(name) {
        names.insert(name.into());
    } else if let Some(members) = dictionary(name) {
        for member in members {
            let TsInterfaceMember::Property(property) = member else {
                continue;
            };
            walk(&mut property.ty.clone(), &mut |name| {
                if dictionaries().literals.contains_key(name) {
                    names.insert(name.clone());
                }
            });
        }
    }
}
