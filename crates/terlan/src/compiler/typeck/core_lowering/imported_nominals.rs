//! Preserve checked imported type identities before dependency discovery.

use super::*;

pub(super) fn qualify(
    core: &mut CoreModule,
    resolved: &ResolvedModule,
    imported_aliases: &HashMap<String, TypeAlias>,
) {
    use crate::support::js_binding_registry::{
        METHOD_APPLICATION_BOUND, RECORD_CONDITIONAL_FIELD_TYPE_BOUND, RECORD_FIELD_TYPE_BOUND,
        RECORD_KEY_DEPENDENT_FIELD_BOUND, RECORD_PROPERTY_TYPE_BOUND,
        RECORD_RECORD_PROPERTY_TYPE_BOUND, RECORD_STRING_KEY_BOUND, RECORD_WRITABLE_KEY_BOUND,
    };
    let binding_proof_traits = resolved
        .imported_traits
        .iter()
        .filter_map(|(local, item)| {
            [
                METHOD_APPLICATION_BOUND,
                RECORD_CONDITIONAL_FIELD_TYPE_BOUND,
                RECORD_FIELD_TYPE_BOUND,
                RECORD_KEY_DEPENDENT_FIELD_BOUND,
                RECORD_PROPERTY_TYPE_BOUND,
                RECORD_RECORD_PROPERTY_TYPE_BOUND,
                RECORD_STRING_KEY_BOUND,
                RECORD_WRITABLE_KEY_BOUND,
            ]
            .into_iter()
            .find(|bound| {
                bound
                    .strip_prefix(&item.source_module)
                    .and_then(|name| name.strip_prefix('.'))
                    == Some(item.source_name.as_str())
            })
            .map(|bound| (local, bound))
        })
        .collect::<HashMap<_, _>>();
    let singletons = singleton_types(imported_aliases);
    let declared_here = |name: &str| {
        resolved.interface.public_types.contains(name)
            || resolved.interface.private_types.contains(name)
            || resolved.interface.opaque_types.contains(name)
    };
    let mut names = resolved
        .imported_types
        .iter()
        .filter_map(|(local, imported)| {
            // A selected member can make its provider's owner type visible.
            // It must not rewrite a same-named declaration owned by this module.
            if declared_here(local) {
                return None;
            }
            let provider = resolved.interface_map.get(&imported.source_module)?;
            (provider.struct_fields.contains_key(&imported.source_name)
                || provider.opaque_types.contains(&imported.source_name)
                || (imported.source_module == "std.js.String"
                    && imported.source_name == "JsString")
                // A selected callback can share its leaf name with an unrelated
                // alias linked by another module. Preserve the resolved provider
                // so closure lifting gets the selected arrow signature.
                || imported_aliases.get(local).is_some_and(|alias| {
                    !alias.is_opaque
                        && (local != &imported.source_name
                            || matches!(alias.body, Type::Function { .. }))
                })
                || (!imported.source_module.starts_with("std.")
                    && provider.public_types.contains(&imported.source_name)))
            .then(|| {
                (
                    local.clone(),
                    format!("{}.{}", imported.source_module, imported.source_name),
                )
            })
        })
        .collect::<HashMap<_, _>>();
    for interface in resolved
        .interface_map
        .values()
        .chain(std::iter::once(&resolved.interface))
    {
        let Some(name) = interface.module.rsplit('.').next() else {
            continue;
        };
        if interface.public_types.contains(name) || interface.opaque_types.contains(name) {
            names.insert(
                interface.module.clone(),
                format!("{}.{name}", interface.module),
            );
        }
    }
    if declared_here("List") && resolved.name != "std.collections.List" {
        names.insert("List".into(), format!("{}.List", resolved.name));
    }
    // Resolve the callable constructor while lexical ownership is still
    // available. Native storage must never infer an arrow from a short name.
    // Generic binders take precedence in qualify_type.
    if !declared_here("Callable") && !resolved.imported_types.contains_key("Callable") {
        names.insert(
            "Callable".into(),
            crate::terlan_hir::CALLABLE_TYPE_PATH.into(),
        );
    }
    for declaration in &mut core.types {
        if let Some(body) = &mut declaration.core_body {
            qualify_type(body, &names, &singletons, &declaration.params);
        }
    }
    // Native call adapters copy the source declaration's parameters, including
    // the unpacked variadic element, independently of the constructor body.
    for constructor in &mut core.constructors {
        let Some(implementation) = &constructor.implementation else {
            continue;
        };
        for ty in constructor
            .params
            .iter_mut()
            .chain(constructor.vararg.iter_mut())
            .filter_map(|param| param.core_ty.as_mut())
            .chain(constructor.core_return_type.as_mut())
        {
            qualify_type(ty, &names, &singletons, &implementation.generic_params);
        }
    }
    // A module-level import in Core no longer carries the source alias.
    // Bind record patterns while the checked provider identity is available.
    let qualify_pattern = |pattern: &mut CorePattern| {
        pattern.visit_mut(&mut |node| {
            if let CorePattern::Record { name, .. } = node {
                if let Some(qualified) = names.get(name) {
                    name.clone_from(qualified);
                }
            }
        });
    };
    for function in &mut core.functions {
        for bound in &mut function.generic_bounds {
            if let CoreType::Apply { constructor, .. } = bound {
                if let Some(bound) = binding_proof_traits.get(constructor) {
                    *constructor = (*bound).to_owned();
                } else if resolved.imported_traits.contains_key(constructor) {
                    *constructor =
                        trait_provider_path(constructor, &resolved.name, &resolved.imported_traits);
                }
            }
            qualify_type(bound, &names, &singletons, &function.generic_params);
        }
        for ty in function
            .params
            .iter_mut()
            .filter_map(|param| param.core_ty.as_mut())
            .chain(function.core_return_type.as_mut())
        {
            qualify_type(ty, &names, &singletons, &function.generic_params);
        }
        for clause in &mut function.clauses {
            for pattern in clause.core_patterns.iter_mut().flatten() {
                qualify_pattern(pattern);
            }
            for expr in clause
                .guard
                .as_mut()
                .and_then(|guard| guard.core_expr.as_mut())
                .into_iter()
                .chain(clause.body.core_expr.as_mut())
            {
                crate::terlan_typeck::visit_core_expr_mut(expr, &mut |expr| {
                    expr.visit_patterns_mut(qualify_pattern);
                    let qualify = |ty: &mut CoreType| {
                        qualify_type(ty, &names, &singletons, &function.generic_params)
                    };
                    match expr {
                        CoreExpr::Lam {
                            parameter_types, ..
                        } => parameter_types.iter_mut().flatten().for_each(qualify),
                        CoreExpr::Call { type_args, .. }
                        | CoreExpr::RemoteCall { type_args, .. }
                        | CoreExpr::ConstructorCall { type_args, .. }
                        | CoreExpr::ConstructorChain { type_args, .. } => {
                            type_args.iter_mut().for_each(qualify)
                        }
                        CoreExpr::Cast { target_type, .. } => qualify(target_type),
                        CoreExpr::ListComprehension {
                            lift: Some(lift), ..
                        } => {
                            if let Some(qualified) = names.get(lift) {
                                *lift = qualified.clone();
                            }
                        }
                        CoreExpr::Intrinsic(call) => {
                            // Generated intrinsic results already carry their collection identity.
                            resolve_annotation(
                                &mut call.return_type,
                                None,
                                &singletons,
                                &function.generic_params,
                            );
                            call.return_type.visit_names_mut(&mut |name| {
                                if name.contains('.') {
                                    if let Some(qualified) = names.get(name) {
                                        *name = qualified.clone();
                                    }
                                }
                            })
                        }
                        _ => {}
                    }
                });
            }
        }
    }
}

fn qualify_type(
    ty: &mut CoreType,
    names: &HashMap<String, String>,
    singletons: &HashMap<String, CoreType>,
    parameters: &[String],
) {
    ty.visit_names_mut(&mut |name| {
        if !parameters
            .iter()
            .any(|parameter| normalize_type_param_name(parameter) == *name)
        {
            if let Some(qualified) = names.get(name) {
                *name = qualified.clone();
            }
        }
    });
    // The text reader does not know which constructor owns List[T].
    // Reconcile it with the same lexical bindings as other applications.
    let list_owner = if parameters
        .iter()
        .any(|p| normalize_type_param_name(p) == "List")
    {
        Some("List")
    } else {
        names
            .get("List")
            .map(String::as_str)
            .filter(|name| *name != "std.collections.List.List")
    };
    resolve_annotation(ty, list_owner, singletons, parameters);
}

/// Retain the checked physical shape of imported singleton aliases. Their
/// declarations need not be linked when the application only uses their values.
fn singleton_types(aliases: &HashMap<String, TypeAlias>) -> HashMap<String, CoreType> {
    let mut singletons = HashMap::new();
    for (name, alias) in aliases {
        if alias.is_opaque || !alias.params.is_empty() {
            continue;
        }
        if let Type::LiteralAtom(atom) = expand_type_aliases(&alias.body, aliases) {
            let ty = CoreType::AtomLiteral(atom);
            singletons.insert(name.clone(), ty.clone());
            if let Some((module, leaf)) = name.rsplit_once('.') {
                singletons.insert(crate::terlan_hir::public_type_path(module, leaf), ty);
            }
        }
    }
    singletons
}

fn resolve_annotation(
    ty: &mut CoreType,
    list_owner: Option<&str>,
    singletons: &HashMap<String, CoreType>,
    parameters: &[String],
) {
    // Capture source arity before singleton aliases and tuple-valued
    // arguments acquire their storage shapes. Unit means no inputs, but
    // {Unit}, Atom["unit"] and a type variable are each one input.
    if let CoreType::Apply { constructor, args } = ty {
        if let (
            crate::terlan_hir::CALLABLE_MODULE | crate::terlan_hir::CALLABLE_TYPE_PATH,
            [domain, _, _],
        ) = (constructor.as_str(), args.as_mut_slice())
        {
            match domain {
                CoreType::Tuple(_) => {}
                CoreType::Named(name)
                    if CoreType::is_unit_name(name)
                        && !parameters
                            .iter()
                            .any(|p| normalize_type_param_name(p) == *name) =>
                {
                    *domain = CoreType::Tuple(Vec::new());
                }
                ty => {
                    let arg = std::mem::replace(ty, CoreType::Tuple(Vec::new()));
                    *ty = CoreType::Tuple(vec![CoreTupleTypeElem::Type(arg)]);
                }
            }
        }
    }
    match ty {
        CoreType::Named(name) => {
            if !parameters
                .iter()
                .any(|parameter| normalize_type_param_name(parameter) == *name)
            {
                if let Some(singleton) = singletons.get(name) {
                    *ty = singleton.clone();
                }
            }
        }
        CoreType::Apply { args, .. } | CoreType::Union(args) => {
            for arg in args {
                resolve_annotation(arg, list_owner, singletons, parameters);
            }
        }
        CoreType::List(item) => {
            resolve_annotation(item, list_owner, singletons, parameters);
            if let Some(owner) = list_owner {
                let element = std::mem::replace(item.as_mut(), CoreType::Never);
                *ty = CoreType::Apply {
                    constructor: owner.to_owned(),
                    args: vec![element],
                };
            }
        }
        CoreType::Tuple(items) => {
            for item in items {
                let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = item;
                resolve_annotation(ty, list_owner, singletons, parameters);
            }
        }
        CoreType::Struct { fields, .. } => {
            for field in std::sync::Arc::make_mut(fields) {
                resolve_annotation(&mut field.ty, list_owner, singletons, parameters);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                resolve_annotation(&mut field.value, list_owner, singletons, parameters);
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for param in params {
                resolve_annotation(param, list_owner, singletons, parameters);
            }
            resolve_annotation(return_type, list_owner, singletons, parameters);
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "imported_nominals_test.rs"]
mod tests;
