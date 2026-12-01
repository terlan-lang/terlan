use super::*;
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::{TsConstructorUtility, TsPrimitiveType};

#[derive(Default)]
pub(super) struct ReadonlyTables {
    names: BTreeMap<Reference, String>,
    occupied: BTreeSet<String>,
    pub(super) constants: Vec<TsDeclaration>,
}

pub(super) fn qualify(
    graph: &Graph,
    path: &Path,
    declaration: &mut TsDeclaration,
    nested_objects: &mut Vec<TsDeclaration>,
    readonly_tables: &mut ReadonlyTables,
) {
    let file = &graph.files[path];
    if let TsDeclaration::TypeAlias(alias) = declaration {
        if let Some(callable) = queried_callable(graph, path, alias) {
            *declaration = callable;
            return;
        }
    }
    match declaration {
        TsDeclaration::Interface(value) => {
            let scope = value.namespace.clone();
            for constraint in value.type_constraints.iter_mut().flatten() {
                resolve(graph, path, &scope, &value.type_params, constraint);
            }
            qualify_defaults(
                graph,
                path,
                &scope,
                &value.type_params,
                &mut value.type_defaults,
            );
            let reserved = value.type_params.iter().cloned().collect();
            for parent in &mut value.parents {
                resolve(graph, path, &scope, &value.type_params, parent);
            }
            for mut member in std::mem::take(&mut value.members) {
                if let TsInterfaceMember::Property(property) = &mut member {
                    if let Some(key) = property.computed_key.take() {
                        if let Some(name) = scope
                            .is_empty()
                            .then(|| graph.constant_key(path, &key, &mut BTreeSet::new()))
                            .flatten()
                        {
                            property.name = name;
                        } else {
                            member = TsInterfaceMember::Unsupported(computed_property_skip(
                                property.optional,
                            ));
                        }
                    }
                }
                if scope.is_empty() {
                    if let TsInterfaceMember::Property(property) = &member {
                        if let Some(methods) = queried_methods(graph, path, property, &reserved) {
                            value.members.extend(methods);
                            continue;
                        }
                    }
                }
                avoid_capture(&mut member, &reserved);
                transform_member(&mut member, &value.type_params, |bound, ty| {
                    resolve(graph, path, &scope, bound, ty);
                    if scope.is_empty() {
                        readonly_tables.project_class_queries(graph, path, ty);
                    }
                });
                if scope.is_empty() && value.type_params.is_empty() {
                    if let TsInterfaceMember::Property(property) = &mut member {
                        if let TsTypeRef::ValueQuery(name) = &property.ty {
                            if let Some(table) = readonly_tables.project(graph, path, name) {
                                property.ty = TsTypeRef::Named(table);
                            }
                        } else {
                            qualify_readonly_object(
                                graph,
                                path,
                                &value.name,
                                property,
                                nested_objects,
                                readonly_tables,
                            );
                        }
                    }
                }
                push_member(&mut value.members, member);
            }
            value.namespace = join(&file.namespace, &scope);
        }
        TsDeclaration::TypeAlias(value) => {
            let scope = value.namespace.clone();
            for constraint in value.type_constraints.iter_mut().flatten() {
                resolve(graph, path, &scope, &value.type_params, constraint);
            }
            qualify_defaults(
                graph,
                path,
                &scope,
                &value.type_params,
                &mut value.type_defaults,
            );
            if value.imported {
                let name = match &value.ty {
                    TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => name,
                    _ => "",
                };
                value.imported = graph
                    .lookup(path, &scope, name, &mut BTreeSet::new())
                    .is_none();
            }
            resolve(graph, path, &scope, &value.type_params, &mut value.ty);
            if scope.is_empty() {
                readonly_tables.project_class_queries(graph, path, &mut value.ty);
            }
            value.namespace = join(&file.namespace, &scope);
            if let TsTypeRef::BrandedPrimitive { name, .. } = &mut value.ty {
                *name = join(
                    &value.namespace,
                    &super::super::super::ts_dom_module_mapping::terlan_type_name(&value.name),
                );
            }
        }
        TsDeclaration::Unsupported(value) => value.source = join(&file.namespace, &value.source),
    }
}

impl ReadonlyTables {
    fn project_class_queries(&mut self, graph: &Graph, path: &Path, ty: &mut TsTypeRef) {
        if let TsTypeRef::ValueQuery(name) = ty {
            if let Some(qualified) = self.project_class(graph, path, name) {
                *ty = TsTypeRef::Named(qualified);
                return;
            }
        }
        ty.for_each_child_mut(|child| self.project_class_queries(graph, path, child));
    }

    fn project_class(&mut self, graph: &Graph, path: &Path, query: &str) -> Option<String> {
        let reference = graph.value_type_reference(graph.value_reference(
            path,
            query,
            false,
            &mut BTreeSet::new(),
        )?)?;
        let file = &graph.files[&reference.file];
        let mut members = file.class_values.get(&reference.name)?.clone();
        if let Some(name) = self.names.get(&reference) {
            return Some(name.clone());
        }
        let base = format!("{}Class", terlan_type_name(&reference.name));
        let name = self.claim_name(graph, &reference.file, &base);
        let qualified = join(&file.namespace, &name);
        self.names.insert(reference.clone(), qualified.clone());
        for member in &mut members {
            transform_member(member, &[], |bound, ty| {
                resolve(graph, &reference.file, "", bound, ty);
                self.project_class_queries(graph, &reference.file, ty);
            });
        }
        self.constants
            .push(readonly_table(file.namespace.clone(), name, None, members));
        Some(qualified)
    }

    fn project(&mut self, graph: &Graph, path: &Path, query: &str) -> Option<String> {
        let (provider, name, fields) = graph.queried_readonly_object(path, query)?;
        let key = Reference {
            file: provider.into(),
            name: name.into(),
        };
        if let Some(existing) = self.names.get(&key) {
            return Some(existing.clone());
        }
        let file = &graph.files[provider];
        let name = self.claim_name(graph, provider, &terlan_type_name(name));
        let members = fields
            .iter()
            .map(|field| {
                let mut ty = field.ty.clone();
                resolve(graph, provider, "", &[], &mut ty);
                TsInterfaceMember::Property(TsPropertyDeclaration {
                    name: field.name.clone(),
                    computed_key: None,
                    doc: None,
                    readonly: true,
                    optional: field.optional,
                    ty,
                })
            })
            .collect();
        let qualified = join(&file.namespace, &name);
        self.constants
            .push(readonly_table(file.namespace.clone(), name, None, members));
        self.names.insert(key, qualified.clone());
        Some(qualified)
    }

    fn claim_name(&mut self, graph: &Graph, path: &Path, base: &str) -> String {
        let namespace = &graph.files[path].namespace;
        let declared = graph
            .files
            .iter()
            .filter(|(_, file)| &file.namespace == namespace)
            .flat_map(|(path, _)| readonly_names(graph, path))
            .collect::<BTreeSet<_>>();
        let name = std::iter::once(base.to_owned())
            .chain((2..).map(|index| format!("{base}{index}")))
            .find(|candidate| {
                [candidate.clone(), format!("{candidate}Test")]
                    .iter()
                    .all(|name| {
                        !declared.contains(name) && !self.occupied.contains(&join(namespace, name))
                    })
            })
            .expect("readonly tables have unbounded numeric suffixes");
        self.occupied.extend([
            join(namespace, &name),
            join(namespace, &format!("{name}Test")),
        ]);
        name
    }
}

fn queried_callable(
    graph: &Graph,
    path: &Path,
    alias: &TsTypeAliasDeclaration,
) -> Option<TsDeclaration> {
    let TsTypeRef::ValueQuery(name) = &alias.ty else {
        return None;
    };
    if !alias.namespace.is_empty() || !alias.type_params.is_empty() {
        return None;
    }
    let (provider, signatures) = graph.queried_function(path, name)?;
    let members = signatures
        .into_iter()
        .map(|mut signature| {
            signature.name = "call_signature".into();
            signature.call_kind = TsCallKind::Call;
            let mut member = TsInterfaceMember::Method(signature);
            transform_member(&mut member, &[], |bound, ty| {
                resolve(graph, &provider, "", bound, ty)
            });
            member
        })
        .collect();
    Some(TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
        parents: Vec::new(),
        plain_record: false,
        implicit_index_signatures: false,
        structural_record: false,
        partial_projection: None,
        constructor_object_bounds: Vec::new(),
        type_constraints: Vec::new(),
        raw_record_constructor: false,
        alias: Some(TsInterfaceAlias::Callable {
            fallback: TsParseError {
                reason: "ts_bindgen.unsupported_type",
                message: "queried function has no supported call signature".into(),
            },
            optional_callback: None,
        }),
        namespace: graph.files[path].namespace.clone(),
        name: alias.name.clone(),
        doc: alias.doc.clone(),
        type_params: Vec::new(),
        type_defaults: Vec::new(),
        members,
    })))
}

fn queried_methods(
    graph: &Graph,
    path: &Path,
    property: &TsPropertyDeclaration,
    reserved: &BTreeSet<String>,
) -> Option<Vec<TsInterfaceMember>> {
    let TsTypeRef::ValueQuery(name) = &property.ty else {
        return None;
    };
    if property.optional {
        return None;
    }
    let (provider, signatures) = graph.queried_function(path, name)?;
    Some(
        signatures
            .into_iter()
            .map(|mut signature| {
                signature.name.clone_from(&property.name);
                signature.doc.clone_from(&property.doc);
                let mut method = TsInterfaceMember::Method(signature);
                avoid_capture(&mut method, reserved);
                transform_member(&mut method, &[], |bound, ty| {
                    resolve(graph, &provider, "", bound, ty)
                });
                method
            })
            .collect(),
    )
}

/// Readonly tables retain their declared member names on the JavaScript object.
fn qualify_readonly_object(
    graph: &Graph,
    path: &Path,
    owner: &str,
    property: &mut TsPropertyDeclaration,
    nested_objects: &mut Vec<TsDeclaration>,
    readonly_tables: &mut ReadonlyTables,
) {
    if !property.readonly || property.optional {
        return;
    }
    let Some(fields) =
        super::readonly_objects::object(&property.ty).and_then(TsTypeRef::record_fields)
    else {
        return;
    };
    let reserved = BTreeSet::new();
    let mut methods_found = false;
    let mut members = Vec::new();
    for field in fields.iter().filter(|field| !field.private_symbol) {
        let field = TsPropertyDeclaration {
            name: field.name.clone(),
            computed_key: None,
            doc: None,
            readonly: true,
            optional: field.optional,
            ty: field.ty.clone(),
        };
        if let Some(methods) = queried_methods(graph, path, &field, &reserved) {
            methods_found = true;
            members.extend(methods);
        } else {
            members.push(TsInterfaceMember::Property(field));
        }
    }
    if !methods_found {
        return;
    }
    let file = &graph.files[path];
    let base = format!(
        "{}{}",
        terlan_type_name(owner),
        terlan_type_name(&property.name)
    );
    let name = readonly_tables.claim_name(graph, path, &base);
    property.ty = TsTypeRef::Named(join(&file.namespace, &name));
    nested_objects.push(readonly_table(
        file.namespace.clone(),
        name,
        property.doc.clone(),
        members,
    ));
}

fn readonly_names(graph: &Graph, path: &Path) -> BTreeSet<String> {
    let file = &graph.files[path];
    let mut occupied = graph
        .public_names(path, &mut BTreeSet::new())
        .iter()
        .map(|name| terlan_type_name(name))
        .collect::<BTreeSet<_>>();
    occupied.extend(file.declarations.iter().filter_map(|declaration| {
        let (namespace, name) = match declaration {
            TsDeclaration::Interface(value) => (&value.namespace, &value.name),
            TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
            _ => return None,
        };
        (namespace.is_empty() || namespace == &file.namespace).then(|| terlan_type_name(name))
    }));
    occupied
}

fn readonly_table(
    namespace: String,
    name: String,
    doc: Option<String>,
    members: Vec<TsInterfaceMember>,
) -> TsDeclaration {
    TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
        parents: Vec::new(),
        plain_record: false,
        implicit_index_signatures: false,
        structural_record: false,
        partial_projection: None,
        constructor_object_bounds: Vec::new(),
        type_constraints: Vec::new(),
        raw_record_constructor: false,
        alias: Some(TsInterfaceAlias::Object {
            fallback: TsParseError {
                reason: "ts_bindgen.unsupported_type",
                message: "readonly table type queries require declaration graph resolution".into(),
            },
        }),
        namespace,
        name,
        doc,
        type_params: Vec::new(),
        type_defaults: Vec::new(),
        members,
    }))
}

fn push_member(members: &mut Vec<TsInterfaceMember>, member: TsInterfaceMember) {
    if let TsInterfaceMember::Method(method) = &member {
        if matches!(method.call_kind, TsCallKind::Index { .. }) {
            if let Some(domains) = method.params[0].ty.index_key_domains() {
                members.extend(domains.into_iter().map(|(domain, key)| {
                    let mut method = method.clone();
                    method.name = format!("[{domain}]");
                    method.params[0].ty = key.clone();
                    TsInterfaceMember::Method(method)
                }));
                return;
            }
        }
    }
    members.push(member);
}

pub(super) fn qualify_defaults(
    graph: &Graph,
    path: &Path,
    scope: &str,
    parameters: &[String],
    defaults: &mut [Option<TsTypeRef>],
) {
    for (index, default) in defaults.iter_mut().enumerate() {
        if let Some(default) = default {
            resolve(graph, path, scope, &parameters[..index], default);
        }
    }
}

pub(super) fn join(left: &str, right: &str) -> String {
    if right.is_empty() {
        left.into()
    } else {
        format!("{left}.{right}")
    }
}

pub(super) fn resolve(
    graph: &Graph,
    path: &Path,
    scope: &str,
    bound: &[String],
    ty: &mut TsTypeRef,
) {
    resolve_standard_utilities(graph, path, bound, ty);
    mark_distributive_conditionals(ty, bound);
    qualify_references(graph, path, scope, bound, ty);
}

fn qualify_references(
    graph: &Graph,
    path: &Path,
    scope: &str,
    bound: &[String],
    ty: &mut TsTypeRef,
) {
    let constant_keys = match ty {
        TsTypeRef::KeyOf(value) if scope.is_empty() => match value.as_ref() {
            TsTypeRef::ValueQuery(name) => graph.queried_constant_keys(path, name),
            _ => None,
        },
        _ => None,
    };
    if let Some(keys) = constant_keys {
        *ty = keys;
        return;
    }
    if let TsTypeRef::Record(fields) = ty {
        for field in fields.iter_mut().filter(|field| field.private_symbol) {
            if !scope.is_empty() || !graph.files[path].private_symbols.contains(&field.name) {
                *ty = TsTypeRef::Deferred {
                    reason: "ts_bindgen.unsupported_property_key",
                    detail: "computed record keys require a proven private unique symbol".into(),
                };
                return;
            }
            let file = path.strip_prefix(&graph.root).unwrap_or(path);
            field.name = format!("{}#{}", file.display(), field.name);
        }
    }
    if let TsTypeRef::ImportType {
        specifier,
        name,
        args,
    } = ty
    {
        let target = graph.files[path]
            .inline_imports
            .get(specifier)
            .and_then(|file| graph.export(file, name, &mut BTreeSet::new()));
        *ty = match target {
            Some(target) if args.is_empty() => TsTypeRef::Named(target),
            Some(target) => {
                for argument in args.iter_mut() {
                    qualify_references(graph, path, scope, bound, argument);
                }
                TsTypeRef::Generic {
                    name: target,
                    args: std::mem::take(args),
                }
            }
            None => TsTypeRef::Deferred {
                reason: "ts_bindgen.unresolved_import_type",
                detail: format!("cannot resolve exported type {name} from {specifier:?}"),
            },
        };
        return;
    }
    if let TsTypeRef::MethodQuery { receiver, args, .. } = ty {
        let file = &graph.files[path];
        if let TsTypeRef::Named(name) = receiver.as_ref() {
            **receiver = file
                .ambient_receivers
                .get(name)
                .cloned()
                .unwrap_or_else(|| TsTypeRef::Deferred {
                    reason: "ts_bindgen.unresolved_type_query",
                    detail: format!("{name} needs an annotated ambient const declaration"),
                });
            resolve(graph, path, "", &[], receiver);
        }
        for argument in args {
            qualify_references(graph, path, scope, bound, argument);
        }
        return;
    }
    let mut bundled = false;
    let plain_reference = matches!(ty, TsTypeRef::Named(_));
    if let TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } = ty {
        if !bound.contains(name) && name != "$this" && name != "std.js.Symbol" {
            if let Some(found) = graph
                .lookup(path, scope, name, &mut BTreeSet::new())
                .or_else(|| graph.browser_type(path, scope, name))
            {
                *name = found;
            } else if let Some(found) = ambient_core::resolve(graph, path, scope, name) {
                *name = found;
                bundled = true;
            } else if let Some(key) = plain_reference
                .then(|| ambient_core::property_key(graph, path, name))
                .flatten()
            {
                *ty = key;
                return;
            } else if matches!(
                name.as_str(),
                "Date" | "PromiseLike" | "RegExp" | "Map" | "ReadonlyMap" | "Set"
            ) && graph.has_unshadowed_standard_name(path, name)
            {
                *name = format!("std.js.{name}");
            } else if !(matches!(
                name.as_str(),
                "Array" | "ReadonlyArray" | "Promise" | "Readonly"
            ) && graph.has_unshadowed_standard_name(path, name))
            {
                // Keep an unresolved reference in its declaring file's scope.
                *name = format!("{}.unresolved.{name}", graph.files[path].namespace);
            }
        }
    }
    scoped_children(ty, bound, |bound, child| {
        qualify_references(graph, path, scope, bound, child)
    });
    if bundled {
        ambient_core::complete_default(graph, ty);
    }
}

fn scoped_children(
    ty: &mut TsTypeRef,
    bound: &[String],
    mut visit: impl FnMut(&[String], &mut TsTypeRef),
) {
    if let TsTypeRef::MappedRecord {
        key,
        keys,
        remap,
        value,
        ..
    } = ty
    {
        visit(bound, keys);
        let mut value_scope = bound.to_vec();
        value_scope.push(key.clone());
        if let Some(remap) = remap {
            visit(&value_scope, remap);
        }
        visit(&value_scope, value);
        return;
    }
    if let TsTypeRef::Conditional(conditional) = ty {
        let captures = conditional.inferred_names();
        if !captures.is_empty() {
            visit(bound, &mut conditional.check);
            visit(bound, &mut conditional.constraint);
            visit(bound, &mut conditional.else_type);
            let mut then_scope = bound.to_vec();
            then_scope.extend(captures);
            visit(&then_scope, &mut conditional.then_type);
            return;
        }
    }
    ty.for_each_child_mut(|child| visit(bound, child));
}

fn resolve_standard_utilities(graph: &Graph, path: &Path, bound: &[String], ty: &mut TsTypeRef) {
    if matches!(ty, TsTypeRef::JsonParseResult)
        && graph.has_unshadowed_standard_name(path, "ReturnType")
        && graph.has_unshadowed_standard_name(path, "JSON")
    {
        // The standard declaration's JSON.parse result is `any`. Preserve
        // that fact for type relations without mapping it to a binding value.
        *ty = TsTypeRef::Any;
    }
    if let TsTypeRef::Generic { name, args } = ty {
        use super::super::super::ts_type_mapping::TsPrimitiveType;
        if !bound.contains(name)
            && matches!(
                name.as_str(),
                "Pick"
                    | "Omit"
                    | "Partial"
                    | "Awaited"
                    | "NonNullable"
                    | "NoInfer"
                    | "ReturnType"
                    | "Extract"
                    | "Exclude"
                    | "Record"
                    | "Array"
                    | "ReadonlyArray"
            )
            && graph.has_unshadowed_standard_name(path, name)
        {
            let utility = match (name.as_str(), args.as_slice()) {
                ("Pick", [object, keys]) => Some(TsTypeRef::Pick {
                    object: Box::new(object.clone()),
                    keys: Box::new(keys.clone()),
                }),
                ("Omit", [object, keys]) => Some(TsTypeRef::Omit {
                    object: Box::new(object.clone()),
                    keys: Box::new(keys.clone()),
                }),
                ("Partial", [object]) => Some(TsTypeRef::Partial(Box::new(object.clone()))),
                ("Awaited", [value]) => Some(TsTypeRef::Awaited(Box::new(value.clone()))),
                ("NonNullable", [value]) => Some(TsTypeRef::NonNullable(Box::new(value.clone()))),
                ("NoInfer", [value]) => Some(TsTypeRef::NoInfer(Box::new(value.clone()))),
                ("ReturnType", [value]) => Some(TsTypeRef::ReturnType(Box::new(value.clone()))),
                (
                    "Extract",
                    [TsTypeRef::KeyOf(object), TsTypeRef::Primitive(TsPrimitiveType::String)],
                ) => Some(TsTypeRef::StringKeys(object.clone())),
                ("Extract" | "Exclude", [members, constraint]) => Some(TsTypeRef::UnionFilter {
                    members: Box::new(members.clone()),
                    constraint: Box::new(constraint.clone()),
                    keep_matches: name == "Extract",
                }),
                ("Array", [value]) => Some(TsTypeRef::Array(Box::new(value.clone()))),
                ("ReadonlyArray", [value]) => {
                    Some(TsTypeRef::ReadonlyArray(Box::new(value.clone())))
                }
                ("Record", [TsTypeRef::Primitive(TsPrimitiveType::String), value]) => {
                    Some(TsTypeRef::StringRecord(Box::new(value.clone())))
                }
                ("Record", [keys, value]) => Some(TsTypeRef::KeyedRecord {
                    keys: Box::new(keys.clone()),
                    value: Box::new(value.clone()),
                }),
                _ => None,
            };
            if let Some(utility) = utility {
                *ty = utility;
                ty.for_each_child_mut(|child| {
                    resolve_standard_utilities(graph, path, bound, child)
                });
                return;
            }
        }
        let utility = match name.as_str() {
            "ConstructorParameters" => Some(TsConstructorUtility::Parameters),
            "InstanceType" => Some(TsConstructorUtility::Instance),
            _ => None,
        };
        if let Some(utility) = utility {
            if args.len() == 1
                && !bound.contains(name)
                && graph.has_unshadowed_standard_name(path, name)
            {
                *ty = TsTypeRef::ConstructorUtility(utility, Box::new(args.pop().unwrap()));
            }
        }
    }
    scoped_children(ty, bound, |bound, child| {
        resolve_standard_utilities(graph, path, bound, child)
    });
}

fn mark_distributive_conditionals(ty: &mut TsTypeRef, bound: &[String]) {
    if let TsTypeRef::Conditional(conditional) = ty {
        if let TsTypeRef::Named(name) = &conditional.check {
            if bound.contains(name) {
                conditional.distribute_over = Some(name.clone());
            }
        }
    }
    scoped_children(ty, bound, |bound, child| {
        mark_distributive_conditionals(child, bound)
    });
}

pub(super) fn walk(ty: &mut TsTypeRef, visit: &mut impl FnMut(&mut String)) {
    match ty {
        TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => visit(name),
        _ => {}
    }
    ty.for_each_child_mut(|child| walk(child, visit));
}

pub(super) fn transform_member(
    member: &mut TsInterfaceMember,
    bound: &[String],
    mut visit: impl FnMut(&[String], &mut TsTypeRef),
) {
    match member {
        TsInterfaceMember::Property(value) => visit(bound, &mut value.ty),
        TsInterfaceMember::Method(value) => {
            let outer_count = bound.len();
            let mut bound = bound.to_vec();
            bound.extend(value.type_params.clone());
            for (index, default) in value.type_defaults.iter_mut().enumerate() {
                if let Some(default) = default {
                    visit(&bound[..outer_count + index], default);
                }
            }
            for constraint in value.type_constraints.iter_mut().flatten() {
                visit(&bound, constraint);
            }
            for param in &mut value.params {
                visit(&bound, &mut param.ty);
            }
            visit(&bound, &mut value.return_type);
        }
        TsInterfaceMember::Unsupported(_) => {}
    }
}

fn avoid_capture(member: &mut TsInterfaceMember, reserved: &BTreeSet<String>) {
    let TsInterfaceMember::Method(method) = member else {
        return;
    };
    let mut renames = BTreeMap::new();
    let mut used = reserved
        .iter()
        .chain(&method.type_params)
        .cloned()
        .collect::<BTreeSet<_>>();
    for parameter in &mut method.type_params {
        if reserved.contains(parameter) {
            let mut replacement = format!("{parameter}Method");
            while !used.insert(replacement.clone()) {
                replacement.push('_');
            }
            renames.insert(parameter.clone(), TsTypeRef::Named(replacement.clone()));
            *parameter = replacement;
        }
    }
    for param in &mut method.params {
        substitute(&mut param.ty, &renames);
    }
    for constraint in method.type_constraints.iter_mut().flatten() {
        substitute(constraint, &renames);
    }
    for default in method.type_defaults.iter_mut().flatten() {
        substitute(default, &renames);
    }
    substitute(&mut method.return_type, &renames);
}

pub(super) fn substitute(ty: &mut TsTypeRef, arguments: &BTreeMap<String, TsTypeRef>) {
    if let TsTypeRef::Named(name) = ty {
        if let Some(argument) = arguments.get(name) {
            *ty = argument.clone();
            return;
        }
    }
    if let TsTypeRef::Conditional(conditional) = ty {
        if let Some((name, argument)) = conditional
            .distribute_over
            .as_ref()
            .and_then(|name| arguments.get(name).map(|argument| (name.clone(), argument)))
        {
            match argument {
                TsTypeRef::Never => {
                    *ty = TsTypeRef::Never;
                    return;
                }
                TsTypeRef::Union(members) => {
                    let mut replacements = arguments.clone();
                    conditional.distribute_over = None;
                    let members = members
                        .iter()
                        .map(|member| {
                            replacements.insert(name.clone(), member.clone());
                            let mut branch = TsTypeRef::Conditional(conditional.clone());
                            substitute(&mut branch, &replacements);
                            branch
                        })
                        .collect();
                    *ty = TsTypeRef::Union(members);
                    return;
                }
                TsTypeRef::Named(new_name) if !new_name.contains('.') => {
                    conditional.distribute_over = Some(new_name.clone());
                }
                // A named alias can still resolve to a union. Keep the
                // distributivity marker until the evaluator sees its shape.
                TsTypeRef::Named(_) | TsTypeRef::Generic { .. } => {}
                _ => conditional.distribute_over = None,
            }
        }
    }
    scoped_children(ty, &[], |bound, child| {
        if bound.iter().any(|name| arguments.contains_key(name)) {
            let mut unshadowed = arguments.clone();
            for name in bound {
                unshadowed.remove(name);
            }
            substitute(child, &unshadowed);
        } else {
            substitute(child, arguments);
        }
    });
}

pub(super) type GenericParameters = Vec<(String, Option<TsTypeRef>)>;

pub(super) fn apply_generic_defaults(declarations: &mut [TsDeclaration]) {
    let mut inventory = BTreeMap::<String, GenericParameters>::new();
    for declaration in &*declarations {
        let (namespace, name, parameters, defaults) = match declaration {
            TsDeclaration::Interface(value) => (
                &value.namespace,
                &value.name,
                &value.type_params,
                &value.type_defaults,
            ),
            TsDeclaration::TypeAlias(value) => (
                &value.namespace,
                &value.name,
                &value.type_params,
                &value.type_defaults,
            ),
            TsDeclaration::Unsupported(_) => continue,
        };
        let name = join(
            namespace,
            &super::super::super::ts_dom_module_mapping::terlan_type_name(name),
        );
        let merged = inventory.entry(name).or_insert_with(|| {
            parameters
                .iter()
                .cloned()
                .map(|parameter| (parameter, None))
                .collect()
        });
        for ((_, existing), default) in merged.iter_mut().zip(defaults) {
            if existing.is_none() {
                *existing = default.clone();
            }
        }
    }

    let apply = |ty: &mut TsTypeRef| apply_defaults(ty, &inventory, &mut BTreeSet::new());
    for declaration in declarations {
        match declaration {
            TsDeclaration::Interface(value) => {
                for constraint in value.type_constraints.iter_mut().flatten() {
                    apply(constraint);
                }
                for parent in &mut value.parents {
                    apply(parent);
                }
                for member in &mut value.members {
                    transform_member(member, &value.type_params, |_, ty| apply(ty));
                }
            }
            TsDeclaration::TypeAlias(value) => {
                for constraint in value.type_constraints.iter_mut().flatten() {
                    apply(constraint);
                }
                apply(&mut value.ty);
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
}

pub(super) fn apply_defaults(
    ty: &mut TsTypeRef,
    inventory: &BTreeMap<String, GenericParameters>,
    expanding: &mut BTreeSet<String>,
) {
    let (name, arguments) = match ty {
        TsTypeRef::Named(name) => (name, None),
        TsTypeRef::Generic { name, args } => {
            for argument in args.iter_mut() {
                apply_defaults(argument, inventory, expanding);
            }
            (name, Some(args))
        }
        _ => return ty.for_each_child_mut(|child| apply_defaults(child, inventory, expanding)),
    };
    let Some(parameters) = inventory.get(name) else {
        return;
    };
    let supplied = arguments.as_ref().map_or(0, |arguments| arguments.len());
    if supplied == parameters.len() {
        return;
    }
    *ty = if supplied > parameters.len() || !expanding.insert(name.clone()) {
        TsTypeRef::UnresolvedGenericArguments(format!(
            "cannot apply {supplied} type arguments to {name}"
        ))
    } else {
        let arguments = arguments.map(std::mem::take).unwrap_or_default();
        let result = append_defaults(name, arguments, parameters, inventory, expanding);
        expanding.remove(name);
        result
    };
}

fn append_defaults(
    name: &str,
    mut arguments: Vec<TsTypeRef>,
    parameters: &[(String, Option<TsTypeRef>)],
    inventory: &BTreeMap<String, GenericParameters>,
    expanding: &mut BTreeSet<String>,
) -> TsTypeRef {
    let mut supplied = parameters
        .iter()
        .map(|(name, _)| name.clone())
        .zip(arguments.iter().cloned())
        .collect::<BTreeMap<_, _>>();
    for (parameter, default) in &parameters[arguments.len()..] {
        let Some(mut default) = default.clone() else {
            return TsTypeRef::UnresolvedGenericArguments(format!(
                "{name} requires a type argument for {parameter}"
            ));
        };
        substitute(&mut default, &supplied);
        apply_defaults(&mut default, inventory, expanding);
        supplied.insert(parameter.clone(), default.clone());
        arguments.push(default);
    }
    TsTypeRef::Generic {
        name: name.into(),
        args: arguments,
    }
}

pub(super) fn inherit(declarations: &mut Vec<TsDeclaration>) {
    let mut merged = Vec::new();
    let mut indexes = BTreeMap::new();
    for declaration in std::mem::take(declarations) {
        if let TsDeclaration::Interface(value) = declaration {
            let name = join(&value.namespace, &value.name);
            if let Some(index) = indexes.get(&name).copied() {
                let TsDeclaration::Interface(target) = &mut merged[index] else {
                    unreachable!()
                };
                target.plain_record &= value.plain_record;
                target.structural_record &= value.structural_record;
                target.implicit_index_signatures &= value.implicit_index_signatures;
                if target.type_params != value.type_params {
                    target.members.push(failure(format!(
                        "incompatible merged type parameters for {name}"
                    )));
                } else {
                    target.members.extend(value.members);
                    target.parents.extend(value.parents);
                }
            } else {
                indexes.insert(name, merged.len());
                merged.push(TsDeclaration::Interface(value));
            }
        } else {
            merged.push(declaration);
        }
    }
    *declarations = merged;
    let inventory = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::Interface(value) => Some((
                join(
                    &value.namespace,
                    &super::super::super::ts_dom_module_mapping::terlan_type_name(&value.name),
                ),
                declaration.clone(),
            )),
            TsDeclaration::TypeAlias(value) => Some((
                join(
                    &value.namespace,
                    &super::super::super::ts_dom_module_mapping::terlan_type_name(&value.name),
                ),
                declaration.clone(),
            )),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    for declaration in declarations {
        let TsDeclaration::Interface(value) = declaration else {
            continue;
        };
        let name = join(
            &value.namespace,
            &super::super::super::ts_dom_module_mapping::terlan_type_name(&value.name),
        );
        let (members, structural_record) = flatten(
            &TsTypeRef::Named(name.clone()),
            &inventory,
            &mut BTreeSet::new(),
        )
        .unwrap_or_else(|reason| (vec![failure(reason)], false));
        value.members = members;
        value.structural_record = structural_record;
        let this = if value.type_params.is_empty() {
            TsTypeRef::Named(name)
        } else {
            TsTypeRef::Generic {
                name,
                args: value
                    .type_params
                    .iter()
                    .cloned()
                    .map(TsTypeRef::Named)
                    .collect(),
            }
        };
        let substitutions = BTreeMap::from([("$this".into(), this)]);
        for member in &mut value.members {
            transform_member(member, &[], |_, ty| substitute(ty, &substitutions));
        }
    }
}

fn failure(reason: String) -> TsInterfaceMember {
    TsInterfaceMember::Unsupported(TsUnsupportedMember {
        source: "extends".into(),
        optional_property: false,
        reason: "ts_bindgen.unresolved_heritage",
        detail: reason,
    })
}

pub(super) fn flatten(
    ty: &TsTypeRef,
    inventory: &BTreeMap<String, TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Result<(Vec<TsInterfaceMember>, bool), String> {
    let (name, args) = match ty {
        TsTypeRef::StringRecord(value) => {
            return Ok((
                vec![TsInterfaceMember::Method(TsMethodDeclaration::index(
                    "[string]".into(),
                    TsTypeRef::Primitive(TsPrimitiveType::String),
                    value.as_ref().clone(),
                    false,
                    None,
                ))],
                false,
            ));
        }
        TsTypeRef::Named(name) => (name, &[][..]),
        TsTypeRef::Generic { name, args } => (name, args.as_slice()),
        TsTypeRef::UnresolvedGenericArguments(reason) => return Err(reason.clone()),
        TsTypeRef::Record(fields) => {
            let properties = fields
                .iter()
                .map(|field| {
                    let name = field
                        .string_name()
                        .ok_or("base record has a non-string key")?;
                    Ok(TsInterfaceMember::Property(TsPropertyDeclaration {
                        name: name.into(),
                        computed_key: None,
                        doc: None,
                        // Record fields do not retain mutability.
                        readonly: true,
                        optional: field.optional,
                        ty: field.ty.clone(),
                    }))
                })
                .collect::<Result<Vec<_>, String>>()?;
            return Ok((properties, true));
        }
        TsTypeRef::Intersection(parts) if parts.contains(&TsTypeRef::Object) => {
            let mut records = parts.iter().filter(|part| **part != TsTypeRef::Object);
            if let (Some(record @ TsTypeRef::Record(_)), None) = (records.next(), records.next()) {
                return flatten(record, inventory, seen);
            }
            return Err("base intersection does not describe a single record".into());
        }
        TsTypeRef::Pick { object, keys } | TsTypeRef::Omit { object, keys } => {
            return project_base_members(
                object,
                keys,
                matches!(ty, TsTypeRef::Pick { .. }),
                inventory,
                seen,
            );
        }
        TsTypeRef::Partial(object) => return partial_base_members(object, inventory, seen),
        _ => return Err("base declaration is not a named type".into()),
    };
    if !seen.insert(name.clone()) {
        return Err(format!("cyclic base declaration {name}"));
    }
    let Some(declaration) = inventory.get(name) else {
        seen.remove(name);
        if args.is_empty() {
            if let Some(members) = super::browser_heritage::dictionary(name) {
                return Ok((members.to_vec(), true));
            }
        }
        return Err(format!("unavailable base declaration {name}"));
    };
    let (params, parents, mut members, mut structural_record, composition) = match declaration {
        TsDeclaration::Interface(value) => (
            &value.type_params,
            value.parents.clone(),
            value.members.clone(),
            value.structural_record,
            matches!(value.alias, Some(TsInterfaceAlias::Object { .. })),
        ),
        TsDeclaration::TypeAlias(value) => (
            &value.type_params,
            vec![value.ty.clone()],
            Vec::new(),
            true,
            false,
        ),
        _ => unreachable!(),
    };
    let arguments = params
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect::<BTreeMap<_, _>>();
    let mut reserved = params.iter().cloned().collect::<BTreeSet<_>>();
    for argument in args {
        walk(&mut argument.clone(), &mut |name| {
            reserved.insert(name.clone());
        });
    }
    for member in &mut members {
        avoid_capture(member, &reserved);
    }
    let own = members
        .iter()
        .filter_map(|member| {
            if composition {
                member_key(member)
            } else {
                match member {
                    TsInterfaceMember::Property(property) => Some(property.name.as_str()),
                    TsInterfaceMember::Method(method)
                        if matches!(method.call_kind, TsCallKind::Index { .. }) =>
                    {
                        None
                    }
                    TsInterfaceMember::Method(method) => Some(method.name.as_str()),
                    TsInterfaceMember::Unsupported(_) => None,
                }
            }
        })
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    let own_indexes = members
        .iter()
        .filter_map(|member| match member {
            TsInterfaceMember::Method(method)
                if matches!(method.call_kind, TsCallKind::Index { .. }) =>
            {
                Some(method.name.clone())
            }
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut occupied = own.clone();
    let mut overlaps = BTreeSet::new();
    for mut parent in parents {
        substitute(&mut parent, &arguments);
        match flatten(&parent, inventory, &mut seen.clone()) {
            Ok((inherited, parent_record)) => {
                structural_record &= parent_record;
                if composition {
                    let keys = inherited
                        .iter()
                        .filter_map(member_key)
                        .map(str::to_owned)
                        .collect::<BTreeSet<_>>();
                    overlaps.extend(occupied.intersection(&keys).cloned());
                    occupied.extend(keys);
                    members.extend(inherited);
                } else {
                    members.extend(inherited.into_iter().filter(|member| match member {
                        TsInterfaceMember::Property(property) => !own.contains(&property.name),
                        TsInterfaceMember::Method(method)
                            if matches!(method.call_kind, TsCallKind::Index { .. }) =>
                        {
                            !own_indexes.contains(&method.name)
                        }
                        TsInterfaceMember::Method(method) => !own.contains(&method.name),
                        TsInterfaceMember::Unsupported(_) => true,
                    }));
                }
            }
            Err(reason) => {
                structural_record = false;
                members.push(failure(reason));
            }
        }
    }
    members.retain(|member| member_key(member).is_none_or(|name| !overlaps.contains(name)));
    members.extend(overlaps.into_iter().map(|source| {
        TsInterfaceMember::Unsupported(TsUnsupportedMember {
            source,
            optional_property: false,
            reason: "ts_bindgen.unsupported_intersected_member",
            detail:
                "member contracts from multiple intersection operands require a combined signature"
                    .into(),
        })
    }));
    for member in &mut members {
        transform_member(member, &[], |bound, ty| {
            let substitutions = arguments
                .iter()
                .filter(|(name, _)| !bound.contains(name))
                .map(|(name, ty)| (name.clone(), ty.clone()))
                .collect();
            substitute(ty, &substitutions);
        });
    }
    Ok((members, structural_record))
}

fn partial_base_members(
    object: &TsTypeRef,
    inventory: &BTreeMap<String, TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Result<(Vec<TsInterfaceMember>, bool), String> {
    let (mut members, structural_record) = flatten(object, inventory, seen)?;
    let receiver = BTreeMap::from([("$this".into(), object.clone())]);
    for member in &mut members {
        match member {
            TsInterfaceMember::Property(property) => {
                property.optional = true;
                substitute(&mut property.ty, &receiver);
            }
            TsInterfaceMember::Method(method) => {
                *member = TsInterfaceMember::Unsupported(TsUnsupportedMember {
                    source: method.name.clone(),
                    optional_property: true,
                    reason: "ts_bindgen.unsupported_partial_member",
                    detail: "partial base method needs an optional JavaScript value representation"
                        .into(),
                });
            }
            TsInterfaceMember::Unsupported(_) => {}
        }
    }
    Ok((members, structural_record))
}

/// Mapped members retain the receiver type from the source of the projection.
fn project_base_members(
    object: &TsTypeRef,
    keys: &TsTypeRef,
    pick: bool,
    inventory: &BTreeMap<String, TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Result<(Vec<TsInterfaceMember>, bool), String> {
    let keys = projection_keys(keys, inventory, &mut BTreeSet::new())
        .ok_or_else(|| "object projection requires known string keys".to_owned())?;
    let (mut members, structural_record) = flatten(object, inventory, seen)?;
    members.retain(|member| {
        member_key(member).is_some_and(|name| keys.contains(name) == pick)
            || matches!(member, TsInterfaceMember::Unsupported(value) if value.source == "extends")
    });
    if pick {
        let unresolved = keys
            .into_iter()
            .filter(|key| !members.iter().any(|member| member_key(member) == Some(key)))
            .map(|source| {
                TsInterfaceMember::Unsupported(TsUnsupportedMember {
                    source,
                    optional_property: false,
                    reason: "ts_bindgen.unresolved_projected_member",
                    detail: "the selected key has no named member in the declaration graph".into(),
                })
            })
            .collect::<Vec<_>>();
        members.extend(unresolved);
    }
    let source = BTreeMap::from([("$this".into(), object.clone())]);
    for member in &mut members {
        transform_member(member, &[], |_, ty| substitute(ty, &source));
    }
    Ok((members, structural_record))
}

fn member_key(member: &TsInterfaceMember) -> Option<&str> {
    match member {
        TsInterfaceMember::Property(value) => Some(&value.name),
        TsInterfaceMember::Method(value)
            if matches!(
                value.call_kind,
                TsCallKind::Method | TsCallKind::Predicate { .. }
            ) =>
        {
            Some(&value.name)
        }
        TsInterfaceMember::Method(_) => None,
        TsInterfaceMember::Unsupported(value)
            if value.reason != "ts_bindgen.unsupported_class_static_or_constructor"
                && !matches!(
                    value.source.as_str(),
                    "call_signature" | "construct_signature"
                ) =>
        {
            Some(&value.source)
        }
        TsInterfaceMember::Unsupported(_) => None,
    }
}

fn projection_keys(
    keys: &TsTypeRef,
    inventory: &BTreeMap<String, TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Option<BTreeSet<String>> {
    match keys {
        TsTypeRef::StringLiteral(key) => Some(BTreeSet::from([key.clone()])),
        TsTypeRef::Never => Some(BTreeSet::new()),
        TsTypeRef::Union(keys) => {
            let mut selected = BTreeSet::new();
            for key in keys {
                selected.extend(projection_keys(key, inventory, seen)?);
            }
            Some(selected)
        }
        TsTypeRef::Named(name) if seen.insert(name.clone()) => {
            let result = match inventory.get(name) {
                Some(TsDeclaration::TypeAlias(alias)) if alias.type_params.is_empty() => {
                    projection_keys(&alias.ty, inventory, seen)
                }
                _ => None,
            };
            seen.remove(name);
            result
        }
        _ => None,
    }
}
