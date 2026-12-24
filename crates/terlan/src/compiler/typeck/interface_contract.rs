//! Type parameters and annotation checks shared by declarations and implementations.

use super::type_system::parser::parse_declared_type;
use super::*;
use crate::terlan_hir::syntax_module_output_to_interface;

/// Names which denote visible types rather than receiver binders.
pub(super) fn signature_type_names(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> HashSet<String> {
    let mut names = declared_type_names(module);
    names.extend(resolved.imported_types.keys().cloned());
    names.extend(resolved.imported_traits.keys().cloned());
    names
}

fn declared_type_names(module: &SyntaxModuleOutput) -> HashSet<String> {
    let mut names = collect_syntax_type_names(module);
    names.extend(
        module
            .declarations
            .iter()
            .filter_map(|declaration| match &declaration.payload {
                SyntaxDeclarationPayload::Trait { name, .. } => Some(name.clone()),
                _ => None,
            }),
    );
    names.extend(primitive_type_names());
    names.extend(
        [
            "Binary", "Number", "Atom", "Term", "Dynamic", "Never", "Text", "List", "Array",
            "Type", "Html", "Ast",
        ]
        .map(str::to_string),
    );
    names
}

/// Elaborate method-local binders before inheritance, interface projection
/// and checking. A trait parameter remains in its outer scope. Only an
/// explicit receiver can introduce new parameters, never an ordinary input.
pub(in crate::compiler) fn infer_trait_receiver_parameters(
    module: &mut SyntaxModuleOutput,
    imports: impl FnOnce() -> HashMap<String, String>,
) {
    if !module
        .declarations
        .iter()
        .any(|decl| matches!(decl.payload, SyntaxDeclarationPayload::Trait { .. }))
    {
        return;
    }
    let mut names = declared_type_names(module);
    names.extend(imports().into_keys());
    for declaration in &mut module.declarations {
        let SyntaxDeclarationPayload::Trait {
            params, methods, ..
        } = &mut declaration.payload
        else {
            continue;
        };
        for method in methods.iter_mut().filter(|method| method.has_receiver) {
            let Some(receiver) = method.params.first() else {
                continue;
            };
            let text = &receiver.annotation.text;
            let Some((head, _)) = split_named_type(text) else {
                continue;
            };
            if !names.contains(head) && !params.iter().any(|p| normalize_type_param_name(p) == head)
            {
                continue;
            }
            let mut bound = params.clone();
            bound.extend_from_slice(&method.generic_params);
            let inherited = receiver_parameters(text, &names, &bound);
            method.generic_params.splice(..0, inherited);
        }
    }
}

/// The full call signature starts with any omitted receiver parameters in
/// source order. Resolve these before alias expansion can reorder their uses.
/// Written parameters retain their order, including explicitly bounded ones.
pub(super) fn callable_parameters(
    receiver: Option<&str>,
    names: &HashSet<String>,
    written: &[String],
) -> Vec<String> {
    let Some(receiver) = receiver.filter(|text| text.contains('[')) else {
        return written.to_vec();
    };
    let mut parameters = receiver_parameters(receiver, names, written);
    parameters.extend_from_slice(written);
    parameters
}

/// Imported checking, CoreIR and exported observations use the same order.
pub(super) fn signature_parameters(
    signature: &crate::terlan_hir::FunctionSignature,
    names: &HashSet<String>,
) -> Vec<String> {
    callable_parameters(
        signature
            .params
            .first()
            .filter(|_| signature.receiver_method)
            .map(|param| param.annotation.as_str()),
        names,
        &signature.generic_params,
    )
}

/// Collect only names introduced by the annotation, in source order.
pub(in crate::compiler) fn receiver_parameters(
    receiver: &str,
    names: &HashSet<String>,
    generics: &[String],
) -> Vec<String> {
    let (mut vars, mut next) = generic_type_variables(generics);
    let _ = parse_type_expr(receiver, names, &mut vars, &mut next);
    let mut inherited = vars
        .into_iter()
        .filter(|(_, index)| *index >= generics.len())
        .collect::<Vec<_>>();
    inherited.sort_by_key(|(_, index)| *index);
    inherited.into_iter().map(|(name, _)| name).collect()
}

/// Keep validation and native lowering in the same implementation scope.
pub(super) fn syntax_method_parameters(
    contract: &[String],
    receiver: Option<&str>,
    method: &crate::terlan_syntax::SyntaxImplMethodOutput,
    owner: &[String],
    names: &HashSet<String>,
) -> Vec<String> {
    implementation_method_parameters(
        contract,
        receiver,
        &method.generic_params,
        owner,
        method
            .params
            .iter()
            .map(|p| p.annotation.text.as_str())
            .chain(std::iter::once(method.return_type.text.as_str())),
        names,
    )
}

/// Parse each receiver in its own scope. Trait methods can rename their
/// local parameters inside any type expression, including tuples and
/// callbacks. Conformance still checks the entire specialized receiver.
fn receiver_slots(
    text: &str,
    names: &HashSet<String>,
    binders: &[String],
) -> Vec<(TypeVarId, String)> {
    let (mut vars, mut next) = generic_type_variables(binders);
    let Some(ty) = parse_type_expr(text, names, &mut vars, &mut next) else {
        return Vec::new();
    };
    let mut order = Vec::new();
    collect_type_vars_in_order(&ty, &mut order);
    let mut by_id = vars
        .into_iter()
        .map(|(name, id)| (id, name))
        .collect::<HashMap<_, _>>();
    order
        .into_iter()
        .filter_map(|id| by_id.remove(&id).map(|name| (id, name)))
        .collect()
}

/// Recover only omitted binders in contract order. Receiver slots may
/// introduce local names. Other omissions must use the contract's name.
pub(super) fn implementation_method_parameters<'a>(
    contract: &[String],
    receiver: Option<&str>,
    written: &[String],
    owner: &[String],
    annotations: impl Iterator<Item = &'a str>,
    names: &HashSet<String>,
) -> Vec<String> {
    if contract.len() <= written.len() {
        return written.to_vec();
    }
    let bound = written.iter().chain(owner).cloned().collect::<Vec<_>>();
    let mut annotations = annotations.peekable();
    let mut positions = HashMap::new();
    if let Some((expected, actual)) = receiver.zip(annotations.peek()) {
        // Outer trait and implementation variables belong to different
        // scopes. Only method-local slots participate in this pairing.
        let formal = receiver_slots(expected, names, contract)
            .into_iter()
            .filter(|(id, _)| *id < contract.len());
        let local = receiver_slots(actual, names, &bound)
            .into_iter()
            .filter(|(id, _)| *id < written.len() || *id >= bound.len());
        positions.extend(
            formal
                .zip(local)
                .map(|((_, name), (_, value))| (name, value)),
        );
    }
    let mut free = annotations
        .flat_map(|text| receiver_parameters(text, names, &bound))
        .collect::<HashSet<_>>();
    // Reserve each local name for exactly one receiver slot, even if it
    // also happens to be the spelling of an earlier callback parameter.
    let mut inferred = HashMap::new();
    for name in contract {
        let formal = normalize_type_param_name(name);
        if let Some(actual) = positions.remove(&formal) {
            if free.remove(&actual) {
                inferred.insert(formal, actual);
            }
        }
    }
    let mut explicit = written.iter();
    let mut parameters = Vec::with_capacity(contract.len());
    for name in contract {
        let formal = normalize_type_param_name(name);
        if let Some(actual) = inferred.remove(&formal) {
            parameters.push(actual);
        } else if free.contains(&formal) {
            parameters.push(name.clone());
        } else if let Some(param) = explicit.next() {
            parameters.push(param.clone());
        } else {
            return written.to_vec();
        }
    }
    if explicit.next().is_some() {
        return written.to_vec();
    }
    parameters
}

/// Rejects unknown names and arities in declared signatures rather
/// than interpreting a misspelled declared type as an inferred variable.
pub(super) fn check_interface_annotations(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> Vec<Diagnostic> {
    let is_interface = module.source_kind == crate::terlan_syntax::SyntaxSourceKind::Interface;
    let names = signature_type_names(module, resolved);
    let owners = imported_type_names_for_module(module, resolved);
    let mut arities = names
        .iter()
        .map(|name| (name.clone(), 0))
        .collect::<HashMap<_, _>>();
    arities.insert("List".to_string(), 1);
    arities.insert("Array".to_string(), 2);
    arities.insert("Html".to_string(), 1);
    arities.insert("Ast".to_string(), 1);
    let own = syntax_module_output_to_interface(module);
    let traits = crate::terlan_hir::local_trait_signatures(module, &own);
    for interface in resolved.interface_map.values().chain(std::iter::once(&own)) {
        for name in &interface.public_types {
            for path in [
                format!("{}.{}", interface.module, name),
                crate::terlan_hir::public_type_path(&interface.module, name),
            ] {
                arities.insert(path, interface.type_params.get(name).map_or(0, Vec::len));
            }
        }
    }
    for (alias, provider) in
        super::import_maps::collect_syntax_module_aliases(module, &resolved.interface_map)
    {
        if let Some(interface) = resolved.interface_map.get(&provider) {
            for name in &interface.public_types {
                arities.insert(
                    format!("{alias}.{name}"),
                    interface.type_params.get(name).map_or(0, Vec::len),
                );
            }
        }
    }
    for (name, imported) in &resolved.imported_types {
        if let Some(arity) = arities
            .get(&format!(
                "{}.{}",
                imported.source_module, imported.source_name
            ))
            .copied()
        {
            arities.insert(name.clone(), arity);
        }
    }
    for name in &names {
        if let Some(params) = own.type_params.get(name) {
            arities.insert(name.clone(), params.len());
        }
    }
    for declaration in &module.declarations {
        let declared = match &declaration.payload {
            SyntaxDeclarationPayload::Type { name, params, .. }
            | SyntaxDeclarationPayload::Trait { name, params, .. } => Some((name, params)),
            SyntaxDeclarationPayload::Struct {
                name,
                generic_params,
                ..
            } => Some((name, generic_params)),
            _ => None,
        };
        if let Some((name, params)) = declared {
            arities.insert(name.clone(), params.len());
        }
    }
    let mut diagnostics = if is_interface {
        check_interface_imports(module, resolved)
    } else {
        Vec::new()
    };
    for declaration in &module.declarations {
        let mut annotations = Vec::new();
        let mut generics = Vec::new();
        match &declaration.payload {
            SyntaxDeclarationPayload::Function {
                generic_params,
                params,
                return_type,
                ..
            }
            | SyntaxDeclarationPayload::Method {
                generic_params,
                params,
                return_type,
                ..
            } => {
                generics.extend(generic_params.iter().cloned());
                annotations.extend(params.iter().map(|param| &param.annotation));
                annotations.push(return_type);
                if let SyntaxDeclarationPayload::Method { receiver, .. } = &declaration.payload {
                    annotations.push(&receiver.annotation);
                    if let Some((owner, _)) = split_named_type(&receiver.annotation.text) {
                        if names.contains(owner) || arities.contains_key(owner) {
                            let inherited =
                                receiver_parameters(&receiver.annotation.text, &names, &generics);
                            generics.extend(inherited);
                        }
                    }
                }
            }
            SyntaxDeclarationPayload::Type {
                params, variants, ..
            } => {
                generics.extend(params.iter().cloned());
                annotations.extend(variants);
            }
            SyntaxDeclarationPayload::Struct {
                generic_params,
                fields,
                ..
            } => {
                generics.extend(generic_params.iter().cloned());
                annotations.extend(fields.iter().map(|field| &field.annotation));
            }
            SyntaxDeclarationPayload::Constant { annotation, .. } => annotations.push(annotation),
            SyntaxDeclarationPayload::ConstFunction {
                params,
                return_type,
                ..
            } => {
                annotations.extend(params.iter().map(|param| &param.annotation));
                annotations.push(return_type);
            }
            SyntaxDeclarationPayload::Constructor {
                params, clauses, ..
            } => {
                for clause in clauses {
                    let binders = super::declarations::constructor_binders(params, clause);
                    let types = clause
                        .params
                        .iter()
                        .map(|p| &p.annotation)
                        .chain(std::iter::once(&clause.return_type))
                        .collect();
                    validate_annotations(
                        types,
                        &binders,
                        &names,
                        &owners,
                        &arities,
                        &mut diagnostics,
                    );
                }
            }
            SyntaxDeclarationPayload::Trait {
                params,
                methods,
                constants,
                ..
            } => {
                generics.extend(params.iter().cloned());
                for method in methods {
                    let mut params = params.clone();
                    params.extend(method.generic_params.iter().cloned());
                    let mut types = method
                        .params
                        .iter()
                        .map(|param| &param.annotation)
                        .collect::<Vec<_>>();
                    types.push(&method.return_type);
                    validate_annotations(
                        types,
                        &params,
                        &names,
                        &owners,
                        &arities,
                        &mut diagnostics,
                    );
                }
                annotations.extend(constants.iter().map(|constant| &constant.annotation));
            }
            SyntaxDeclarationPayload::TraitImpl {
                generic_params,
                for_type,
                trait_ref,
                methods,
                ..
            } => {
                generics.extend(generic_params.iter().cloned());
                annotations.push(for_type);
                // Implementation heads bind their free type parameters, just as
                // receiver patterns do. The declared trait and target roots still
                // resolve through the ordinary type environment.
                let mut head_vars = HashMap::new();
                let mut next = 0;
                for head in [trait_ref, for_type] {
                    let _ =
                        parse_declared_type(&head.text, &names, &owners, &mut head_vars, &mut next);
                }
                generics.extend(head_vars.into_keys());
                let root = split_named_type(&trait_ref.text)
                    .map_or(trait_ref.text.as_str(), |(name, _)| name);
                for method in methods {
                    let mut method_generics = generics.clone();
                    if let Some(signature) =
                        implementation_trait_method(root, &method.name, &traits, resolved)
                    {
                        method_generics.extend(syntax_method_parameters(
                            &signature.generic_params,
                            signature
                                .params
                                .first()
                                .filter(|_| signature.has_receiver)
                                .map(|p| p.annotation.as_str()),
                            method,
                            &generics,
                            &names,
                        ));
                    } else {
                        method_generics.extend(method.generic_params.iter().cloned());
                    }
                    let mut types = method
                        .params
                        .iter()
                        .map(|param| &param.annotation)
                        .collect::<Vec<_>>();
                    types.push(&method.return_type);
                    validate_annotations(
                        types,
                        &method_generics,
                        &names,
                        &owners,
                        &arities,
                        &mut diagnostics,
                    );
                }
            }
            _ => {}
        }
        validate_annotations(
            annotations,
            &generics,
            &names,
            &owners,
            &arities,
            &mut diagnostics,
        );
    }
    diagnostics
}

/// Keep the same set of inherited method binders in validation and CoreIR.
pub(super) fn implementation_trait_method<'a>(
    root: &str,
    method: &str,
    own: &'a HashMap<String, crate::terlan_hir::TraitSignature>,
    resolved: &'a ResolvedModule,
) -> Option<&'a crate::terlan_hir::TraitMethodSignature> {
    let signature = own.get(root).or_else(|| {
        let imported = resolved.imported_traits.get(root)?;
        resolved
            .interface_map
            .get(&imported.source_module)?
            .traits
            .get(&imported.source_name)
    })?;
    find_trait_method(signature, method, own, resolved, &mut HashSet::new())
}

fn find_trait_method<'a>(
    signature: &'a crate::terlan_hir::TraitSignature,
    method: &str,
    own: &'a HashMap<String, crate::terlan_hir::TraitSignature>,
    resolved: &'a ResolvedModule,
    visited: &mut HashSet<String>,
) -> Option<&'a crate::terlan_hir::TraitMethodSignature> {
    if !visited.insert(signature.name.clone()) {
        return None;
    }
    if let Some(method) = signature.methods.get(method) {
        return Some(method);
    }
    for parent in &signature.super_traits {
        let root = split_named_type(parent).map_or(parent.as_str(), |(name, _)| name);
        let parent = own
            .get(root)
            .or_else(|| {
                let imported = resolved.imported_traits.get(root)?;
                resolved
                    .interface_map
                    .get(&imported.source_module)?
                    .traits
                    .get(&imported.source_name)
            })
            .or_else(|| {
                let (provider, name) = root.rsplit_once('.')?;
                resolved.interface_map.get(provider)?.traits.get(name)
            });
        if let Some(found) =
            parent.and_then(|parent| find_trait_method(parent, method, own, resolved, visited))
        {
            return Some(found);
        }
    }
    None
}

/// Bodyless declarations still need valid imports. Ordinary function-call
/// checking cannot diagnose a missing callable when no body uses it yet.
fn check_interface_imports(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import {
            import_kind: crate::terlan_syntax::SyntaxImportKind::Module,
            module_name,
            items,
            ..
        } = &declaration.payload
        else {
            continue;
        };
        for item in items {
            let child_module = format!("{module_name}.{}", item.name);
            let exists = resolved.interface_map.contains_key(&child_module)
                || resolved
                    .interface_map
                    .get(module_name)
                    .is_some_and(|interface| {
                        item.name == "*"
                            || interface.public_types.contains(&item.name)
                            || interface.traits.contains_key(&item.name)
                            || (interface.constants.contains_key(&item.name)
                                || interface
                                    .const_functions
                                    .keys()
                                    .any(|(name, _)| name == &item.name)
                                || interface
                                    .expression_macros
                                    .keys()
                                    .any(|(name, _)| name == &item.name)
                                || interface.shapes.contains_key(&item.name)
                                || interface.constructors.get(&item.name).is_some_and(
                                    |signatures| {
                                        signatures.iter().any(|signature| signature.public)
                                    },
                                )
                                || interface.function_overloads.iter().any(
                                    |((name, _), signatures)| {
                                        name == &item.name
                                            && signatures.iter().any(|signature| signature.public)
                                    },
                                )
                                || interface.functions.iter().any(|((name, _), signature)| {
                                    name == &item.name && signature.public
                                }))
                    })
                || (item.name == "*"
                    && resolved
                        .interface_map
                        .keys()
                        .any(|name| name.starts_with(&format!("{module_name}."))));
            if !exists {
                diagnostics.push(Diagnostic {
                    span: item.span.into(),
                    message: format!(
                        "cannot find public import `{module_name}.{}` in interface",
                        item.name
                    ),
                    severity: DiagSeverity::Error,
                });
            }
        }
    }
    diagnostics
}

fn validate_annotations(
    annotations: Vec<&crate::terlan_syntax::SyntaxTypeOutput>,
    generics: &[String],
    names: &HashSet<String>,
    owners: &HashMap<String, QualifiedTypeName>,
    arities: &HashMap<String, usize>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let declared = generics
        .iter()
        .map(|param| normalize_type_param_name(param))
        .collect::<HashSet<_>>();
    for annotation in annotations {
        let mut vars = declared
            .iter()
            .enumerate()
            .map(|(id, name)| (name.clone(), id))
            .collect::<HashMap<_, _>>();
        let mut next = vars.len();
        let parsed = parse_declared_type(&annotation.text, names, owners, &mut vars, &mut next);
        let mut errors = vars
            .keys()
            .filter(|name| !declared.contains(*name))
            .map(|name| format!("unknown type `{name}` in signature"))
            .collect::<Vec<_>>();
        if let Some(ty) = parsed {
            check_named_type(&ty, names, arities, &mut errors);
        } else {
            errors.push(format!("invalid interface type `{}`", annotation.text));
        }
        errors.sort();
        errors.dedup();
        diagnostics.extend(errors.into_iter().map(|message| Diagnostic {
            span: annotation.span.into(),
            message,
            severity: DiagSeverity::Error,
        }));
    }
}

fn check_named_type(
    ty: &Type,
    names: &HashSet<String>,
    arities: &HashMap<String, usize>,
    errors: &mut Vec<String>,
) {
    match ty {
        Type::Named { module, name, args } => {
            let key = module
                .as_ref()
                .map_or_else(|| name.clone(), |module| format!("{module}.{name}"));
            let compiler_effect_row = module.as_deref()
                == Some(crate::terlan_typeck::types::CALLABLE_MODULE)
                && matches!(name.as_str(), "EmptyEffects" | "Effects");
            if compiler_effect_row {
                if name == "EmptyEffects" && !args.is_empty() {
                    errors.push(format!(
                        "interface type `{key}` expects 0 argument(s), found {}",
                        args.len()
                    ));
                }
            } else if let Some(arity) = arities.get(&key) {
                if !args.is_empty() && args.len() != *arity {
                    errors.push(format!(
                        "interface type `{key}` expects {arity} argument(s), found {}",
                        args.len()
                    ));
                }
            } else if !names.contains(&key) {
                errors.push(format!("unknown type `{key}` in signature"));
            }
            for arg in args {
                check_named_type(arg, names, arities, errors);
            }
        }
        Type::List(ty) | Type::Existential { body: ty, .. } | Type::Array { elem: ty, .. } => {
            check_named_type(ty, names, arities, errors)
        }
        Type::Tuple(types) | Type::Union(types) | Type::Apply { args: types, .. } => {
            for ty in types {
                check_named_type(ty, names, arities, errors);
            }
        }
        Type::Map(fields) => {
            for field in fields {
                check_named_type(&field.value, names, arities, errors);
            }
        }
        Type::Function { params, ret } => {
            for ty in params {
                check_named_type(ty, names, arities, errors);
            }
            check_named_type(ret, names, arities, errors);
        }
        Type::Callable {
            params,
            ret,
            effects,
        } => {
            for ty in params {
                check_named_type(ty, names, arities, errors);
            }
            check_named_type(ret, names, arities, errors);
            check_named_type(effects, names, arities, errors);
        }
        _ => {}
    }
}
