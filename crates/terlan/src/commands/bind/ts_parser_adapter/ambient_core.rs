//! Resolves names and generic defaults from the pinned standard JavaScript declarations.

use super::*;
use crate::commands::bind::ts_type_mapping::{map_ts_type_to_terlan, TsPrimitiveType};
use crate::support::js_binding_registry::bundled_type;
use graph_types::GenericParameters;
use std::sync::OnceLock;

const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../std/js/fixtures/lib.es5.d.ts"
));
const ITERABLE_LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../std/js/fixtures/lib.es2015.iterable.d.ts"
));
const HOST_ITERABLE: &str = "std.js.Iterable";

pub(super) fn is_primitive_constructor(name: &str) -> bool {
    matches!(
        name,
        "StringConstructor" | "NumberConstructor" | "BooleanConstructor"
    )
}

pub(super) fn primitive_constructor_call(
    name: &str,
) -> Option<(Vec<TsParameterDeclaration>, TsTypeRef)> {
    let name = name.strip_prefix("std.js.Callable.")?;
    if !is_primitive_constructor(name) {
        return None;
    }
    static CALLS: OnceLock<BTreeMap<String, (Vec<TsParameterDeclaration>, TsTypeRef)>> =
        OnceLock::new();
    CALLS
        .get_or_init(|| {
            parse_ts_declaration_file(LIBRARY)
                .expect("valid pinned core declarations")
                .declarations
                .into_iter()
                .filter_map(|declaration| {
                    let TsDeclaration::Interface(interface) = declaration else {
                        return None;
                    };
                    if !interface.namespace.is_empty() || !is_primitive_constructor(&interface.name)
                    {
                        return None;
                    }
                    let mut calls = interface.members.iter().filter_map(|member| match member {
                        TsInterfaceMember::Method(method)
                            if method.call_kind == TsCallKind::Call =>
                        {
                            Some(method)
                        }
                        _ => None,
                    });
                    let call = calls.next()?;
                    let [parameter] = call.params.as_slice() else {
                        return None;
                    };
                    if calls.next().is_some()
                        || !parameter.optional
                        || parameter.rest
                        || !matches!(
                            call.return_type,
                            TsTypeRef::Primitive(
                                TsPrimitiveType::String
                                    | TsPrimitiveType::Number
                                    | TsPrimitiveType::Boolean
                            )
                        )
                    {
                        return None;
                    }
                    // A generic used only as the input can be instantiated at unknown.
                    let accepts_unknown = match (call.type_params.as_slice(), &parameter.ty) {
                        ([], TsTypeRef::Any | TsTypeRef::Unknown) => true,
                        ([variable], TsTypeRef::Named(name)) => {
                            variable == name && call.type_constraints.iter().all(Option::is_none)
                        }
                        _ => false,
                    };
                    accepts_unknown.then(|| {
                        let input = TsParameterDeclaration {
                            ty: TsTypeRef::Unknown,
                            ..parameter.clone()
                        };
                        (
                            interface.name.clone(),
                            (vec![input], call.return_type.clone()),
                        )
                    })
                })
                .collect()
        })
        .get(name)
        .cloned()
}

struct CoreTypes {
    names: BTreeSet<String>,
    parameters: BTreeMap<String, GenericParameters>,
    dependencies: BTreeMap<String, BTreeSet<String>>,
    property_key: Option<TsTypeRef>,
    namespaces: Vec<TsDeclaration>,
}

pub(super) fn property_key(graph: &Graph, path: &Path, name: &str) -> Option<TsTypeRef> {
    if name != "PropertyKey"
        || !graph.resolve_ambient_core
        || !graph.has_unshadowed_standard_name(path, name)
    {
        return None;
    }
    core_types().property_key.clone()
}

pub(super) fn resolve(graph: &Graph, path: &Path, scope: &str, name: &str) -> Option<String> {
    let root = name.split('.').next().unwrap_or(name);
    if !graph.resolve_ambient_core {
        return None;
    }
    let unshadowed = if root == name {
        graph.has_unshadowed_standard_name(path, root)
    } else {
        graph.has_unshadowed_standard_namespace(path, scope, root)
    };
    if !unshadowed {
        return None;
    }
    let qualified = graph_types::join("std.js", name);
    if !has_host_type(&qualified) {
        return None;
    }
    core_types().names.contains(&qualified).then_some(qualified)
}

fn has_host_type(name: &str) -> bool {
    name == HOST_ITERABLE || bundled_type(name)
}

pub(super) fn namespace_declarations(enabled: bool) -> &'static [TsDeclaration] {
    if enabled {
        &core_types().namespaces
    } else {
        &[]
    }
}

pub(super) fn complete_default(graph: &Graph, ty: &mut TsTypeRef) {
    let (name, supplied) = match ty {
        TsTypeRef::Named(name) if name.starts_with("std.js.") => (name, 0),
        TsTypeRef::Generic { name, args } if name.starts_with("std.js.") => (name, args.len()),
        _ => return,
    };
    let types = core_types();
    let Some(parameters) = types.parameters.get(name) else {
        return;
    };
    if supplied >= parameters.len() {
        return;
    }
    if let Some(augmented) = types.dependencies[name].iter().find(|name| {
        graph
            .files
            .values()
            .any(|file| file.ambient_bindings.contains(*name))
    }) {
        *ty = TsTypeRef::UnresolvedGenericArguments(format!(
            "{name} default requires the bundled declaration of {augmented}"
        ));
        return;
    }
    graph_types::apply_defaults(ty, &types.parameters, &mut BTreeSet::new());
}

fn core_types() -> &'static CoreTypes {
    static TYPES: OnceLock<CoreTypes> = OnceLock::new();
    TYPES.get_or_init(|| {
        let mut declarations = qualified_library();
        let definitions = declarations
            .iter()
            .filter_map(|declaration| match declaration {
                TsDeclaration::Interface(interface) => Some((
                    graph_types::join(&interface.namespace, &interface.name),
                    declaration,
                )),
                TsDeclaration::TypeAlias(alias) => Some((
                    graph_types::join(&alias.namespace, &alias.name),
                    declaration,
                )),
                TsDeclaration::Unsupported(_) => None,
            })
            .collect::<BTreeMap<_, _>>();
        let mut parameters = BTreeMap::new();
        let property_key = definitions
            .get("std.js.PropertyKey")
            .and_then(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                (alias.ty.index_key_domains()?.len() == 3).then(|| alias.ty.clone())
            });
        let mut dependencies = BTreeMap::new();
        let mut slots = Vec::new();
        let mut values = Vec::new();
        for (name, declaration) in &definitions {
            let TsDeclaration::Interface(interface) = declaration else {
                continue;
            };
            if !has_host_type(name) || interface.type_defaults.iter().all(Option::is_none) {
                continue;
            }
            let mut referenced = BTreeSet::new();
            for (index, default) in interface.type_defaults.iter().enumerate() {
                let Some(default) = default else { continue };
                referenced.extend(declaration_dependencies(default, &definitions));
                slots.push((name.clone(), index));
                values.push(default.clone());
            }
            parameters.insert(
                name.clone(),
                interface
                    .type_params
                    .iter()
                    .cloned()
                    .map(|name| (name, None))
                    .collect::<GenericParameters>(),
            );
            dependencies.insert(name.clone(), referenced);
        }
        let namespace_names = definitions
            .keys()
            .filter(|name| {
                name.strip_prefix("std.js.")
                    .is_some_and(|name| name.contains('.'))
            })
            .filter(|name| bundled_type(name))
            .cloned()
            .collect::<Vec<_>>();
        let namespaces = declarations
            .iter()
            .filter(|decl| match decl {
                TsDeclaration::Interface(value) => value.namespace != "std.js",
                TsDeclaration::TypeAlias(value) => value.namespace != "std.js",
                TsDeclaration::Unsupported(_) => false,
            })
            .cloned()
            .collect();
        drop(definitions);
        conditional_types::normalize_declarations(
            &mut declarations,
            &BTreeSet::new(),
            &mut values,
            &[],
            &mut Vec::new(),
            None,
        );
        for ((name, index), mut value) in slots.into_iter().zip(values) {
            let parameters = parameters
                .get_mut(&name)
                .expect("a known ambient interface");
            if name == HOST_ITERABLE && value == TsTypeRef::Any {
                value = TsTypeRef::Named("std.js.Unknown".into());
            }
            let mut supported = map_ts_type_to_terlan(&value).terlan_type.is_some();
            graph_types::walk(&mut value.clone(), &mut |name| {
                supported &= has_host_type(name)
                    || name == "std.js.Unknown"
                    || parameters.iter().any(|(param, _)| param == name);
            });
            if supported {
                parameters[index].1 = Some(value);
            }
        }
        let names = parameters
            .keys()
            .cloned()
            .chain(namespace_names)
            .chain(
                dependencies
                    .values()
                    .flatten()
                    .map(|name| graph_types::join("std.js", name))
                    .filter(|name| bundled_type(name)),
            )
            .collect();
        CoreTypes {
            names,
            parameters,
            dependencies,
            property_key,
            namespaces,
        }
    })
}

fn qualified_library() -> Vec<TsDeclaration> {
    let path = PathBuf::from("lib.es5.d.ts");
    let mut declarations = parse_ts_declaration_file(LIBRARY)
        .expect("valid pinned core declarations")
        .declarations;
    let iterables = parse_ts_declaration_file(ITERABLE_LIBRARY)
        .expect("valid pinned iterable declarations")
        .declarations;
    declarations.extend(iterables.into_iter().filter(|entry| {
        matches!(entry, TsDeclaration::Interface(interface) if interface.name == "Iterable")
    }));
    let graph = Graph {
        resolve_ambient_core: false,
        root: PathBuf::new(),
        prefix: "std.js".into(),
        explicit: BTreeMap::new(),
        pins: BTreeMap::new(),
        files: BTreeMap::from([(
            path.clone(),
            File {
                namespace: "std.js".into(),
                declarations,
                ..File::default()
            },
        )]),
        inputs: Vec::new(),
        declaration_segments: BTreeMap::new(),
    };
    let mut declarations = graph.files[&path].declarations.clone();
    let mut nested = Vec::new();
    let mut readonly_tables = graph_types::ReadonlyTables::default();
    for declaration in &mut declarations {
        graph_types::qualify(
            &graph,
            &path,
            declaration,
            &mut nested,
            &mut readonly_tables,
        );
    }
    declarations.extend(nested);
    declarations.extend(readonly_tables.constants);
    declarations
}

fn declaration_dependencies(
    value: &TsTypeRef,
    definitions: &BTreeMap<String, &TsDeclaration>,
) -> BTreeSet<String> {
    let mut pending = vec![value.clone()];
    let mut visited = BTreeSet::new();
    while let Some(mut value) = pending.pop() {
        graph_types::walk(&mut value, &mut |name| {
            let Some(declaration) = definitions.get(name) else {
                return;
            };
            if !visited.insert(name.clone()) {
                return;
            }
            match declaration {
                TsDeclaration::TypeAlias(alias) => pending.push(alias.ty.clone()),
                TsDeclaration::Interface(interface) => {
                    pending.extend(interface.parents.iter().cloned());
                    pending.extend(interface.members.iter().filter_map(|member| match member {
                        TsInterfaceMember::Property(property) => Some(property.ty.clone()),
                        _ => None,
                    }));
                }
                TsDeclaration::Unsupported(_) => {}
            }
        });
    }
    visited
        .into_iter()
        .filter_map(|name| name.strip_prefix("std.js.").map(str::to_owned))
        .collect()
}
