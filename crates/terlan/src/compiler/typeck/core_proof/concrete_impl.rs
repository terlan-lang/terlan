//! Preserve concrete trait bodies and canonical call identities for static selection.

use super::super::interface_contract::{
    implementation_trait_method, receiver_parameters, signature_type_names,
};
use super::*;

#[cfg(test)]
#[path = "concrete_impl_test.rs"]
mod tests;

/// Materializes checked, non-generic impl declarations as ordinary typed functions,
/// retaining generic parameters and bounds declared by individual methods.
/// The trait identity is metadata, never inferred from the generated symbol.
pub(crate) fn core_syntax_concrete_impl_functions(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    receiver_methods: &HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
) -> Vec<CoreFunction> {
    let mut functions = Vec::new();
    let type_refs = trait_type_refs(resolved);
    let mut names = None;
    for (index, declaration) in module.declarations.iter().enumerate() {
        let SyntaxDeclarationPayload::TraitImpl {
            trait_ref,
            generic_params,
            is_negative: false,
            is_public,
            methods,
            ..
        } = &declaration.payload
        else {
            continue;
        };
        if !generic_params.is_empty() {
            continue;
        }
        let Some(type_args) = trait_type_arguments(&trait_ref.text, &type_refs, generic_params)
        else {
            continue;
        };
        let head = trait_ref.text.split('[').next().unwrap_or_default().trim();
        let trait_name = canonical_trait_name(head, resolved);
        for method in methods {
            let mut parameters = method.generic_params.clone();
            // The implementation can omit binders supplied by the trait,
            // including callback outputs absent from the receiver itself.
            if let Some(signature) =
                implementation_trait_method(head, &method.name, &resolved.interface, resolved)
                    .filter(|signature| !signature.generic_params.is_empty())
            {
                let names = names.get_or_insert_with(|| signature_type_names(module, resolved));
                let free = method
                    .params
                    .iter()
                    .map(|param| &param.annotation)
                    .chain(std::iter::once(&method.return_type))
                    .flat_map(|annotation| {
                        receiver_parameters(&annotation.text, names, &method.generic_params)
                    })
                    .collect::<HashSet<_>>();
                parameters.extend(
                    signature
                        .generic_params
                        .iter()
                        .filter(|name| free.contains(&normalize_type_param_name(name)))
                        .cloned(),
                );
            }
            let Some(generic_bounds) =
                core_generic_bounds_from_texts(&method.generic_bounds, &parameters)
            else {
                continue;
            };
            let locals = function_value_parameter_names(&method.params);
            let identity = CoreTraitMethodIdentity {
                trait_name: trait_name.clone(),
                type_args: type_args.clone(),
                method: method.name.clone(),
            };
            let internal_return =
                method
                    .params
                    .first()
                    .map_or(method.return_type.text.as_str(), |receiver| {
                        crate::terlan_typeck::declarations::mutable_receiver_internal_return_type(
                            receiver,
                            &method.return_type,
                        )
                    });
            functions.push(CoreFunction {
                name: format!("__terlan_concrete_impl_{index}_{}", method.name),
                source: Some(crate::terlan_typeck::CoreFunctionSource {
                    module: resolved.name.clone(),
                    function: format!("{}.{}", identity.dispatch_owner(), method.name),
                    arity: method.params.len(),
                    overload: None,
                    declaration_span: Some(method.span.into()),
                }),
                receiver_method: false,
                receiver_mutable: false,
                receiver_command: false,
                trait_method: Some(identity),
                arity: method.params.len(),
                public: *is_public,
                generic_params: parameters,
                generic_bounds,
                native_operation: None,
                params: method
                    .params
                    .iter()
                    .map(|parameter| CoreParam {
                        name: parameter.name.clone(),
                        ty: parameter.annotation.text.clone(),
                        core_ty: core_type_from_text(&parameter.annotation.text),
                    })
                    .collect(),
                return_type: internal_return.to_string(),
                core_return_type: core_type_from_text(internal_return),
                clauses: method
                    .clauses
                    .iter()
                    .map(|clause| core_function_clause_summary(clause, receiver_methods, &locals))
                    .collect(),
            });
        }
    }
    functions
}

/// Resolves trait aliases without selecting an implementation by name or arity.
/// Typed application lowering selects the concrete parameter vector later.
pub(crate) fn rewrite_concrete_trait_calls(
    functions: &mut [CoreFunction],
    resolved: &ResolvedModule,
) {
    let mut traits = resolved
        .interface
        .traits
        .keys()
        .map(|name| (name.clone(), format!("{}.{}", resolved.name, name)))
        .chain(resolved.imported_traits.values().map(|imported| {
            (
                imported.local_name.clone(),
                format!("{}.{}", imported.source_module, imported.source_name),
            )
        }))
        .collect::<HashMap<_, _>>();
    for canonical in traits.values().cloned().collect::<Vec<_>>() {
        traits.insert(canonical.clone(), canonical);
    }
    let type_refs = trait_type_refs(resolved);
    for function in functions {
        for clause in &mut function.clauses {
            if let Some(guard) = &mut clause.guard {
                rewrite_trait_summary(guard, &traits, &type_refs, &function.generic_params);
            }
            rewrite_trait_summary(
                &mut clause.body,
                &traits,
                &type_refs,
                &function.generic_params,
            );
        }
    }
}

/// Uses resolver identities for both declaration and call-site trait arguments.
pub(super) fn trait_type_refs(resolved: &ResolvedModule) -> HashMap<String, String> {
    let mut refs = imported_type_text_refs(&imported_type_names(resolved));
    let primitives = primitive_type_names();
    for name in resolved.local_type_names.keys() {
        if !primitives.contains(name) {
            refs.insert(
                name.clone(),
                crate::terlan_hir::public_type_path(&resolved.name, name),
            );
        }
    }
    refs
}

pub(super) fn trait_type_arguments(
    reference: &str,
    refs: &HashMap<String, String>,
    generic_params: &[String],
) -> Option<Vec<CoreType>> {
    match core_type_from_text(&crate::terlan_hir::qualify_syntax_type_text_with_binders(
        reference,
        refs,
        generic_params,
    ))? {
        CoreType::Apply { args, .. } => Some(args),
        CoreType::Named(_) => Some(Vec::new()),
        _ => None,
    }
}

pub(super) fn canonical_trait_name(head: &str, resolved: &ResolvedModule) -> String {
    resolved.imported_traits.get(head).map_or_else(
        || {
            if head.contains('.') {
                head.to_string()
            } else {
                crate::terlan_hir::public_type_path(&resolved.name, head)
            }
        },
        |imported| {
            crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name)
        },
    )
}

fn rewrite_trait_summary(
    summary: &mut CoreExprSummary,
    traits: &HashMap<String, String>,
    refs: &HashMap<String, String>,
    generic_params: &[String],
) {
    if let Some(expr) = &mut summary.core_expr {
        let mut changed = false;
        crate::terlan_typeck::visit_core_expr_mut(expr, &mut |expr| {
            let CoreExpr::RemoteCall {
                module,
                function,
                type_args,
                args,
            } = expr
            else {
                return;
            };
            let head = module.split('[').next().unwrap_or(module).trim();
            let Some(trait_name) = traits.get(head) else {
                return;
            };
            let Some(instance_args) = trait_type_arguments(module, refs, generic_params) else {
                return;
            };
            let identity = CoreTraitMethodIdentity {
                trait_name: trait_name.clone(),
                type_args: instance_args,
                method: function.clone(),
            };
            *expr = CoreExpr::Call {
                function: format!("{}.{}", identity.dispatch_owner(), identity.method),
                type_args: std::mem::take(type_args),
                args: std::mem::take(args),
            };
            changed = true;
        });
        if changed {
            summary.remote = None;
            summary.checked_preservation_evidence = core_expr_checked_preservation_evidence(expr);
        }
    }
    for child in &mut summary.children {
        rewrite_trait_summary(child, traits, refs, generic_params);
    }
}
