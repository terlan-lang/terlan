//! Keeps return-only generic witnesses at the checked consumer boundary.

use super::*;

/// Solves a result-position call using both its arguments and expected result.
/// This only annotates fully determined calls. The ordinary monomorphizer still
/// checks explicit arguments, rejects contradictions and owns the work budget.
pub(super) fn seed(
    value: &mut CoreExpr,
    expected: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) {
    // Erasure describes the consumer. It cannot bind an input of the
    // producer. Specialize that call from its own arguments before boxing.
    if matches!(expected, CoreType::Dynamic | CoreType::Term)
        || super::super::dynamic_return::is_open_field(expected)
    {
        return;
    }
    // A named function can be returned from a generic factory just as
    // it can be passed as an argument. Instantiate it before the generic
    // declaration is pruned, using the same lexical lookup in both places.
    if let CoreType::Arrow { params, .. } = expected {
        contextual_arguments::resolve_named_callback(
            value, 0, params, variables, templates, module, false,
        );
    }
    match value {
        CoreExpr::Var(name) => {
            if let Some(widened) = variables
                .get(name)
                .and_then(|own| stored_record::widen(value, own, expected, templates, module))
            {
                *value = widened;
            }
        }
        CoreExpr::RecordConstruct { name, fields } => {
            let signature = match expected {
                CoreType::Struct { .. } => Some(expected.clone()),
                CoreType::Named(_) | CoreType::Apply { .. } => {
                    let expanded = templates.pattern_type(expected, module);
                    if matches!(expanded, CoreType::Struct { .. }) {
                        Some(expanded)
                    } else {
                        let candidates = callable_templates(templates, module, name, fields.len());
                        let mut records = candidates.into_iter().flatten().filter(|candidate| {
                            candidate.clauses.is_empty()
                                && matches!(
                                    candidate.core_return_type,
                                    Some(CoreType::Struct { .. })
                                )
                        });
                        records.next().and_then(|record| {
                            if records.next().is_some() {
                                return None;
                            }
                            let values = match expected {
                                CoreType::Apply { args, .. } => record
                                    .generic_params
                                    .iter()
                                    .cloned()
                                    .zip(args.iter().cloned())
                                    .collect(),
                                _ => HashMap::new(),
                            };
                            Some(substitute(
                                record.core_return_type.as_ref()?,
                                &record.generic_params,
                                &values,
                            ))
                        })
                    }
                }
                _ => None,
            };
            if let Some(CoreType::Struct {
                fields: signature, ..
            }) = signature
            {
                for field in fields {
                    if let Some(expected) = signature.iter().find(|item| item.name == field.key) {
                        apply_contextual_argument_type(&mut field.value, &expected.ty);
                        seed(&mut field.value, &expected.ty, variables, templates, module);
                    }
                }
            }
        }
        CoreExpr::Call {
            function,
            args,
            type_args,
        } => seed_call(
            function, args, type_args, expected, variables, templates, module,
        ),
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            args,
            type_args,
        } => {
            let function = constructor_identity.as_deref().unwrap_or(constructor);
            if let ([argument], Some(payload)) = (
                args.as_mut_slice(),
                super::pattern_types::constructor_payload_type(expected, function).cloned(),
            ) {
                apply_contextual_argument_type(argument, &payload);
                seed(argument, &payload, variables, templates, module);
            }
            seed_call(
                function, args, type_args, expected, variables, templates, module,
            );
        }
        CoreExpr::Cast { expr, target_type } => {
            if contextual_type_specializes(target_type, expected) {
                *target_type = expected.clone();
            }
            seed(expr, target_type, variables, templates, module)
        }
        CoreExpr::Tuple(items) => {
            let Some(element_types) =
                super::super::collection_intrinsic_specialization::contextual_tuple_elements(
                    items, expected,
                )
            else {
                return;
            };
            for (item, expected) in items.iter_mut().zip(element_types) {
                seed(item, expected, variables, templates, module);
            }
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            for binding in bindings {
                let ty = infer_type(&binding.value, &locals, templates, module);
                clear_bindings(&binding.pattern, &mut locals);
                if let Some(ty) = ty {
                    pattern_types::bind_pattern_types_with_templates(
                        &binding.pattern,
                        &ty,
                        &mut locals,
                        templates,
                        module,
                    );
                }
            }
            seed(body, expected, &locals, templates, module);
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                seed(&mut clause.body, expected, variables, templates, module);
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type = infer_type(scrutinee, variables, templates, module);
            if let Some(source) = &scrutinee_type {
                super::propagation::specialize_fallback(
                    clauses, source, expected, templates, module,
                );
            }
            for clause in clauses {
                let mut locals = variables.clone();
                clear_bindings(&clause.pattern, &mut locals);
                if let Some(ty) = &scrutinee_type {
                    pattern_types::bind_pattern_types_with_templates(
                        &clause.pattern,
                        ty,
                        &mut locals,
                        templates,
                        module,
                    );
                }
                seed(&mut clause.body, expected, &locals, templates, module);
            }
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            if let CoreType::Arrow {
                params: expected_params,
                return_type,
            } = expected
            {
                if params.len() == expected_params.len() {
                    *parameter_types = expected_params.iter().cloned().map(Some).collect();
                    let mut locals = lambda_type_scope(params, parameter_types, variables);
                    for (pattern, ty) in params.iter().zip(expected_params) {
                        pattern_types::bind_pattern_types_with_templates(
                            pattern,
                            ty,
                            &mut locals,
                            templates,
                            module,
                        );
                    }
                    seed(body, return_type, &locals, templates, module);
                }
            }
        }
        _ => {}
    }
}

/// A checked literal opposite a generic call may lack the cast that a
/// monomorphic signature supplies. Seed its constructors before rewriting
/// their names, then infer the actual layout again. Never retag a stored value.
pub(super) fn comparison_type(
    value: &mut CoreExpr,
    own: &CoreType,
    peer: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    match (&*value, own, peer) {
        (CoreExpr::Var(_), _, _) => {
            *value = stored_record::widen(value, own, peer, templates, module)?;
        }
        (CoreExpr::Tuple(items), CoreType::Tuple(_), CoreType::Union(arms)) => {
            let CoreExpr::Atom(tag) = items.first()? else {
                return None;
            };
            let mut matches = arms.iter().filter(|arm| {
                let CoreType::Tuple(elements) = arm else {
                    return false;
                };
                elements.len() == items.len()
                    && matches!(
                        elements.first(),
                        Some(crate::terlan_typeck::CoreTupleTypeElem::Type(
                            CoreType::AtomLiteral(candidate)
                        )) if candidate == tag
                    )
            });
            let variant = matches.next()?;
            if matches.next().is_some() || contains_implicit_generic_type(variant) {
                return None;
            }
            seed(value, variant, variables, templates, module);
        }
        (
            CoreExpr::Call {
                function,
                type_args,
                ..
            },
            CoreType::Apply { constructor, .. },
            CoreType::Apply {
                constructor: expected,
                ..
            },
        ) if constructor == expected
            && type_args.is_empty()
            && function
                .rsplit('.')
                .next()?
                .starts_with("$constructor_call_")
            && own != peer
            && !contains_implicit_generic_type(peer) =>
        {
            seed(value, peer, variables, templates, module);
        }
        _ => return None,
    }
    infer_type(value, variables, templates, module)
}

fn seed_call(
    function: &str,
    args: &mut [CoreExpr],
    type_args: &mut Vec<CoreType>,
    expected: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) {
    let symbolic =
        callable_templates(templates, module, function, args.len()).is_some_and(|candidates| {
            candidates.iter().any(|candidate| {
                type_args
                    .iter()
                    .any(|ty| contains_generic_parameter(ty, &candidate.generic_params))
            })
        });
    if type_args.is_empty() || symbolic {
        if let Some(inferred) = infer(function, args, expected, variables, templates, module) {
            *type_args = inferred;
        }
    }
}

fn clear_bindings(pattern: &CorePattern, variables: &mut HashMap<String, CoreType>) {
    for name in super::super::expression::free_variable_analysis::pattern_bound_names(pattern) {
        variables.remove(&name);
    }
}

fn infer(
    function: &str,
    arguments: &[CoreExpr],
    expected: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<Vec<CoreType>> {
    let candidates = callable_templates(templates, module, function, arguments.len())?;
    let mut matching = candidates.iter().filter_map(|template| {
        // Context can supply missing source arguments. Native storage slots
        // must always come from the actual values at specialization time.
        let declared = super::super::dynamic_return::declared_parameters(&template.generic_params);
        if declared.is_empty() || template.params.len() != arguments.len() {
            return None;
        }
        let mut bindings = HashMap::new();
        unify(
            template.core_return_type.as_ref()?,
            expected,
            &template.generic_params,
            &mut bindings,
        )
        .ok()?;
        let contextual_type_args = declared
            .iter()
            .map(|name| bindings.get(name).cloned())
            .collect::<Option<Vec<_>>>();
        let evidence = infer_generic_argument_types(
            template,
            inference::Arguments::Inspect(arguments),
            contextual_type_args.as_deref().unwrap_or_default(),
            variables,
            templates,
            module,
            None,
        )
        .ok()?;
        // A consumer can supply only some of the return parameters. Check
        // its requirement against the solved call without re-inferring any
        // argument or discarding witnesses obtained through trait bounds.
        let mut bindings = evidence.substitution;
        unify(
            template.core_return_type.as_ref()?,
            expected,
            &template.generic_params,
            &mut bindings,
        )
        .ok()?;
        declared
            .iter()
            .map(|name| {
                let ty = bindings.get(name)?;
                (!contains_implicit_generic_type(ty)).then(|| ty.clone())
            })
            .collect::<Option<Vec<_>>>()
    });
    let inferred = matching.next()?;
    matching.next().is_none().then_some(inferred)
}

#[cfg(test)]
#[path = "contextual_result_test.rs"]
mod tests;
