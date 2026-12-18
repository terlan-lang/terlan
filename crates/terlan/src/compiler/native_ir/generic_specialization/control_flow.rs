//! Specialize checked control flow while preserving lexical bindings.

use super::{
    apply_contextual_argument_type, bind_pattern_types_with_templates,
    contains_implicit_generic_type, infer_type, lambda_type_scope, module, rewrite_expr,
    CallableTemplates, CoreExpr, CoreFunction, CoreType, HashMap,
};

pub(super) fn rewrite(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    cache: &mut module::Specializations,
    generated: &mut Vec<CoreFunction>,
    module: &str,
    budget: &mut super::super::specialization_budget::SpecializationBudget,
) -> Result<(), String> {
    match expr {
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let locals = lambda_type_scope(params, parameter_types, variables);
            rewrite_expr(body, &locals, templates, cache, generated, module, budget)?;
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            for binding in bindings {
                let binding_type_before = infer_type(&binding.value, &locals, templates, module);
                rewrite_expr(
                    &mut binding.value,
                    &locals,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                // A specialized call is more authoritative than the open
                // result inferred before rewriting. Generic parameters may
                // have descriptive names such as `Handler`, so the legacy
                // single-letter heuristic cannot reliably identify them.
                let generated_type = match &binding.value {
                    CoreExpr::Call { function, .. } => generated
                        .iter()
                        .rev()
                        .find(|generated| generated.name == *function)
                        .and_then(|generated| generated.core_return_type.clone()),
                    _ => None,
                };
                let binding_type = generated_type
                    .or_else(|| infer_type(&binding.value, &locals, templates, module))
                    .or(binding_type_before);
                if let Some(ty) = binding_type {
                    // Native aggregate lowering needs the checked record layout
                    // before a let-bound key reaches its collection or receiver.
                    let needs_layout = match (&binding.value, &ty) {
                        (CoreExpr::RecordConstruct { .. }, CoreType::Apply { .. }) => true,
                        // A local tagged product needs storage even when only an
                        // equality expression supplies its enclosing union later.
                        (CoreExpr::Tuple(items), CoreType::Tuple(_)) => {
                            matches!(items.first(), Some(CoreExpr::Atom(_)))
                                && !contains_implicit_generic_type(&ty)
                        }
                        (CoreExpr::List(_), CoreType::List(element)) => {
                            matches!(element.as_ref(), CoreType::Map(_))
                        }
                        _ => false,
                    };
                    if matches!(ty, CoreType::Map(_)) {
                        retain_record_layout(&mut binding.value, &ty);
                    } else if needs_layout {
                        apply_contextual_argument_type(&mut binding.value, &ty);
                    }
                    bind_pattern_types_with_templates(
                        &binding.pattern,
                        &ty,
                        &mut locals,
                        templates,
                        module,
                    );
                }
            }
            rewrite_expr(body, &locals, templates, cache, generated, module, budget)?;
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                rewrite_expr(
                    &mut clause.condition,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                rewrite_expr(
                    &mut clause.body,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type_before = infer_type(scrutinee, variables, templates, module);
            rewrite_expr(
                scrutinee, variables, templates, cache, generated, module, budget,
            )?;
            // Rewritten generic calls carry their fully specialized result.
            // Prefer that result over inference from the original template:
            // descriptive parameters such as `Output` are not distinguishable
            // from nominal types by the legacy implicit-generic heuristic.
            let generated_type = match scrutinee.as_ref() {
                CoreExpr::Call { function, .. } => generated
                    .iter()
                    .rev()
                    .find(|generated| generated.name == *function)
                    .and_then(|generated| generated.core_return_type.clone()),
                _ => None,
            };
            let scrutinee_type = generated_type
                .or_else(|| {
                    infer_type(scrutinee, variables, templates, module)
                        .filter(|ty| !contains_implicit_generic_type(ty))
                })
                .or(scrutinee_type_before);
            if let Some(ty) = scrutinee_type
                .as_ref()
                .filter(|ty| !contains_implicit_generic_type(ty))
            {
                apply_contextual_argument_type(scrutinee, ty);
            }
            // A grouped binding shares its fallbacks with other scrutinees.
            // Specialize a fallback only where its payload can be bound.
            if clauses.first().is_some_and(|clause| clause.binding_success) {
                clauses.retain(|clause| {
                    clause.binding_success
                        || !super::super::structured_case::type_excludes_pattern(
                            &clause.pattern,
                            scrutinee_type.as_ref(),
                        )
                });
            }
            // A specialized input may make a guarded arm impossible. Resolve
            // this before inferring the join or introducing payload casts.
            if let Some(ty) = &scrutinee_type {
                refine_type_guards(clauses, ty);
            }
            for clause in clauses {
                let mut locals = variables.clone();
                if let Some(scrutinee_type) = scrutinee_type.as_ref() {
                    bind_pattern_types_with_templates(
                        &clause.pattern,
                        scrutinee_type,
                        &mut locals,
                        templates,
                        module,
                    );
                }
                if let Some(guard) = &mut clause.guard {
                    rewrite_expr(guard, &locals, templates, cache, generated, module, budget)?;
                }
                rewrite_expr(
                    &mut clause.body,
                    &locals,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            rewrite_expr(body, variables, templates, cache, generated, module, budget)?;
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                if let Some(guard) = &mut clause.guard {
                    rewrite_expr(
                        guard, variables, templates, cache, generated, module, budget,
                    )?;
                }
                rewrite_expr(
                    &mut clause.body,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
            if let Some(after) = after_clause {
                rewrite_expr(
                    &mut after.trigger,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                rewrite_expr(
                    &mut after.body,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        _ => unreachable!("only control-flow expressions are dispatched here"),
    }
    Ok(())
}

/// Keep each literal's checked layout in its own lexical scope. Casting
/// a whole case would hide suspension sites in its scrutinee and arms.
fn retain_record_layout(value: &mut CoreExpr, ty: &CoreType) {
    match value {
        CoreExpr::Map(fields) if fields.iter().all(|field| field.required) => {
            apply_contextual_argument_type(value, ty);
        }
        CoreExpr::Let { body, .. } => retain_record_layout(body, ty),
        CoreExpr::If { clauses } => {
            for clause in clauses {
                retain_record_layout(&mut clause.body, ty);
            }
        }
        CoreExpr::Case { clauses, .. } => {
            for clause in clauses {
                retain_record_layout(&mut clause.body, ty);
            }
        }
        _ => {}
    }
}

/// Only a direct variable test is pure enough to discard. The case retains
/// its scrutinee and all earlier predicates in the original evaluation order.
fn refine_type_guards(clauses: &mut Vec<crate::terlan_typeck::CoreCaseClause>, ty: &CoreType) {
    use crate::terlan_typeck::{
        CoreIntrinsicId, CoreLetBinding, CorePattern, CorePrimitiveIntrinsic,
    };
    let mut remaining = clauses.len();
    clauses.retain_mut(|clause| {
        let CorePattern::Var(name) = &clause.pattern else {
            return true;
        };
        let Some(CoreExpr::Intrinsic(call)) = &clause.guard else {
            return true;
        };
        let [CoreExpr::Var(value), CoreExpr::Var(expected)] = call.args.as_slice() else {
            return true;
        };
        if name != value
            || !matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::IsType)
            )
            || !crate::terlan_typeck::is_implicit_type_value_name(expected)
        {
            return true;
        }
        let Some(target) = crate::terlan_typeck::core_type_from_text(expected) else {
            return true;
        };
        if *ty == CoreType::Number && matches!(target, CoreType::Int | CoreType::Float) {
            let narrowed = CoreLetBinding {
                pattern: clause.pattern.clone(),
                value: CoreExpr::Cast {
                    expr: Box::new(CoreExpr::Var(name.clone())),
                    target_type: target,
                },
            };
            // Both specialization rounds visit retained generic bodies.
            if let CoreExpr::Let { bindings, .. } = &clause.body {
                if bindings.first() == Some(&narrowed) {
                    return true;
                }
            }
            let body = std::mem::replace(&mut clause.body, CoreExpr::Int(0));
            clause.body = CoreExpr::Let {
                bindings: vec![narrowed],
                body: Box::new(body),
            };
            return true;
        }
        let scalar = matches!(
            ty,
            CoreType::Int | CoreType::Float | CoreType::Bool | CoreType::String | CoreType::Atom
        );
        let numeric = target == CoreType::Number && matches!(ty, CoreType::Int | CoreType::Float);
        if remaining > 1 && scalar && ty != &target && target != CoreType::Dynamic && !numeric {
            remaining -= 1;
            return false;
        }
        true
    });
}
