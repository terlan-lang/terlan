//! Specialize checked control flow while preserving lexical bindings.

use crate::terlan_typeck::{CoreCaseClause, CoreIfClause, CoreLetBinding, CorePattern};

use super::{
    apply_contextual_argument_type, bind_pattern_types_with_templates,
    contains_implicit_generic_type, infer_type, lambda_type_scope, module, rewrite_expr,
    CallableTemplates, CoreExpr, CoreFunction, CoreType, HashMap,
};

pub(super) fn generic_cast_target(
    base: &CoreExpr,
    target_type: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    match base {
        CoreExpr::Call { function, args, .. } => {
            super::generic_template(templates, module, function, args.len())
                .filter(|template| {
                    super::contains_generic_parameter(target_type, &template.generic_params)
                })
                .and_then(|template| {
                    infer_type(base, variables, templates, module).filter(|inferred| {
                        !super::contains_generic_parameter(inferred, &template.generic_params)
                    })
                })
        }
        _ => None,
    }
}

/// The early collection pass may have recorded the source type of a
/// scrutinee before a generic producer chose its storage. Preserve real
/// conversions and require exact agreement on every nested source type.
pub(super) fn refine_cast_target(
    base: &CoreExpr,
    target: &mut CoreType,
    cache: &module::Specializations,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) {
    if !target.any_type(|ty| matches!(ty, CoreType::Term | CoreType::Dynamic)) {
        return;
    }
    let result = cache
        .result(base)
        .cloned()
        .or_else(|| infer_type(base, variables, templates, module));
    if let Some(storage) =
        result.filter(|ty| super::super::dynamic_return::matches_scalar_storage(target, ty))
    {
        *target = storage;
    }
}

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
                let binding_type = cache
                    .result(&binding.value)
                    .cloned()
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
        CoreExpr::BinaryOp { .. } => {
            if matches!(expr, CoreExpr::BinaryOp { operator, .. } if operator == "and") {
                Guards {
                    scope: variables,
                    templates,
                    module,
                }
                .condition(expr, &mut Vec::new());
            }
            if let CoreExpr::BinaryOp { left, right, .. } = expr {
                rewrite_expr(left, variables, templates, cache, generated, module, budget)?;
                rewrite_expr(
                    right, variables, templates, cache, generated, module, budget,
                )?;
            } else {
                rewrite_expr(expr, variables, templates, cache, generated, module, budget)?;
            }
        }
        CoreExpr::If { clauses } => {
            let guards = Guards {
                scope: variables,
                templates,
                module,
            };
            specialize_arms(
                clauses,
                |clause| guards.arm(&mut clause.condition, &mut clause.body),
                resume_if,
            );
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
            let scrutinee_type = cache
                .result(scrutinee)
                .cloned()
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
            specialize_arms(
                clauses,
                |clause| {
                    let Some(guard) = &mut clause.guard else {
                        return Reach::Possible;
                    };
                    let mut scope = variables.clone();
                    clause.pattern.visit_bindings(|name, _| {
                        scope.remove(name);
                    });
                    if let Some(ty) = &scrutinee_type {
                        bind_pattern_types_with_templates(
                            &clause.pattern,
                            ty,
                            &mut scope,
                            templates,
                            module,
                        );
                    }
                    Guards {
                        scope: &scope,
                        templates,
                        module,
                    }
                    .arm(guard, &mut clause.body)
                },
                resume_case,
            );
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
            let protected = infer_type(body, variables, templates, module);
            for (clauses, subject) in [(of_clauses, protected.as_ref()), (catch_clauses, None)] {
                for clause in clauses {
                    let mut locals = variables.clone();
                    clause.pattern.visit_bindings(|name, _| {
                        locals.remove(name);
                    });
                    if let Some(ty) = subject {
                        bind_pattern_types_with_templates(
                            &clause.pattern,
                            ty,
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

/// A known mismatch cuts off only the unexecuted suffix. Calls and
/// potentially trapping computations in the prefix must still run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Possible,
    Excluded,
    EvaluatePrefix,
}

fn specialize_arms<T>(
    clauses: &mut Vec<T>,
    mut inspect: impl FnMut(&mut T) -> Reach,
    resume: impl FnOnce(&mut T, Vec<T>),
) {
    let mut remaining = clauses.len();
    let mut resume_at = None;
    let mut kept = 0;
    clauses.retain_mut(|clause| {
        if resume_at.is_none() && remaining > 1 {
            match inspect(clause) {
                Reach::Excluded => {
                    remaining -= 1;
                    return false;
                }
                Reach::EvaluatePrefix if kept + 1 < remaining => resume_at = Some(kept),
                _ => {}
            }
        }
        kept += 1;
        true
    });
    if let Some(index) = resume_at {
        let rest = clauses.split_off(index + 1);
        resume(&mut clauses[index], rest);
    }
}

fn sequence(value: CoreExpr, body: CoreExpr) -> CoreExpr {
    CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Wildcard,
            value,
        }],
        body: Box::new(body),
    }
}

fn resume_if(clause: &mut CoreIfClause, clauses: Vec<CoreIfClause>) {
    let prefix = std::mem::replace(&mut clause.condition, CoreExpr::Atom("true".into()));
    clause.body = sequence(prefix, CoreExpr::If { clauses });
}

/// Match the original pattern before evaluating its guard. Capture the
/// scrutinee once, outside that pattern's scope, for the remaining arms.
fn resume_case(clause: &mut CoreCaseClause, clauses: Vec<CoreCaseClause>) {
    let name = "$guard_subject";
    let subject = || CoreExpr::Var(name.into());
    let pattern = std::mem::replace(&mut clause.pattern, CorePattern::Var(name.into()));
    let guard = clause
        .guard
        .take()
        .expect("only guarded arms have a residual prefix");
    let prefix = if matches!(pattern, CorePattern::Var(_) | CorePattern::Wildcard) {
        CoreExpr::Let {
            bindings: vec![CoreLetBinding {
                pattern,
                value: subject(),
            }],
            body: Box::new(guard),
        }
    } else {
        CoreExpr::Case {
            scrutinee: Box::new(subject()),
            clauses: vec![
                CoreCaseClause {
                    pattern,
                    guard: None,
                    binding_success: false,
                    body: guard,
                },
                CoreCaseClause {
                    pattern: CorePattern::Wildcard,
                    guard: None,
                    binding_success: false,
                    body: CoreExpr::Atom("false".into()),
                },
            ],
        }
    };
    clause.body = sequence(
        prefix,
        CoreExpr::Case {
            scrutinee: Box::new(subject()),
            clauses,
        },
    );
}

struct Guards<'a> {
    scope: &'a HashMap<String, CoreType>,
    templates: &'a CallableTemplates,
    module: &'a str,
}

impl Guards<'_> {
    fn arm(&self, condition: &mut CoreExpr, body: &mut CoreExpr) -> Reach {
        let mut bindings = Vec::new();
        let reach = self.condition(condition, &mut bindings);
        if reach == Reach::Possible {
            bind_narrowed(body, &bindings);
        }
        reach
    }

    fn condition(&self, condition: &mut CoreExpr, bindings: &mut Vec<CoreLetBinding>) -> Reach {
        if let CoreExpr::Cast {
            expr,
            target_type: CoreType::Bool,
        } = condition
        {
            return self.condition(expr, bindings);
        }
        if let CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } = condition
        {
            if operator != "and" {
                return Reach::Possible;
            }
            let start = bindings.len();
            let left_reach = self.condition(left, bindings);
            if left_reach != Reach::Possible {
                *condition = std::mem::replace(left.as_mut(), CoreExpr::Atom("false".into()));
                return left_reach;
            }
            let end = bindings.len();
            let right_reach = self.condition(right, bindings);
            bind_narrowed(right, &bindings[start..end]);
            if right_reach == Reach::Excluded && discardable(left, self.scope) {
                *condition = CoreExpr::Atom("false".into());
                return Reach::Excluded;
            }
            return if right_reach == Reach::Possible {
                Reach::Possible
            } else {
                Reach::EvaluatePrefix
            };
        }
        let Some((name, target)) = type_predicate(condition, self.scope) else {
            return Reach::Possible;
        };
        let Some(ty) = self.scope.get(name) else {
            return Reach::Possible;
        };
        if super::super::dynamic_return::scalar_tags(ty).is_some_and(|tags| tags.contains(&target))
        {
            let binding = CoreLetBinding {
                pattern: CorePattern::Var(name.to_owned()),
                value: CoreExpr::Cast {
                    expr: Box::new(CoreExpr::Var(name.to_owned())),
                    target_type: target,
                },
            };
            if !bindings.contains(&binding) {
                bindings.push(binding);
            }
            return Reach::Possible;
        }
        if self.excludes(ty, &target) {
            *condition = CoreExpr::Atom("false".into());
            return Reach::Excluded;
        }
        Reach::Possible
    }

    fn excludes(&self, ty: &CoreType, target: &CoreType) -> bool {
        if ty == target || *target == CoreType::Dynamic {
            return false;
        }
        match ty {
            CoreType::AtomLiteral(_) => *target != CoreType::Atom,
            CoreType::Int | CoreType::Float => *target != CoreType::Number,
            CoreType::Bool
            | CoreType::String
            | CoreType::Atom
            | CoreType::Number
            | CoreType::Tuple(_)
            | CoreType::List(_)
            | CoreType::Map(_)
            | CoreType::Arrow { .. } => true,
            CoreType::Named(name) if CoreType::is_unit_name(name) => true,
            CoreType::Struct { name, .. } => name != "Type",
            CoreType::Named(_) | CoreType::Apply { .. } => {
                matches!(self.templates.pattern_type(ty, self.module), CoreType::Struct { name, .. } if name != "Type")
            }
            _ => false,
        }
    }
}

fn discardable(expr: &CoreExpr, scope: &HashMap<String, CoreType>) -> bool {
    match expr {
        CoreExpr::Atom(_) | CoreExpr::Var(_) => true,
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } if operator == "and" => discardable(left, scope) && discardable(right, scope),
        _ => type_predicate(expr, scope).is_some(),
    }
}

fn type_predicate<'a>(
    condition: &'a CoreExpr,
    scope: &HashMap<String, CoreType>,
) -> Option<(&'a str, CoreType)> {
    use crate::terlan_typeck::{CoreIntrinsicId, CorePrimitiveIntrinsic};
    let CoreExpr::Intrinsic(call) = condition else {
        return None;
    };
    let [CoreExpr::Var(name), CoreExpr::Var(expected)] = call.args.as_slice() else {
        return None;
    };
    if !matches!(
        call.id,
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::IsType)
    ) || scope.contains_key(expected)
        || !crate::terlan_typeck::is_implicit_type_value_name(expected)
    {
        return None;
    }
    Some((name, crate::terlan_typeck::core_type_from_text(expected)?))
}

fn bind_narrowed(expr: &mut CoreExpr, narrowed: &[CoreLetBinding]) {
    // Both specialization rounds visit retained generic bodies.
    if narrowed.is_empty()
        || matches!(expr, CoreExpr::Let { bindings, .. } if bindings.starts_with(narrowed))
    {
        return;
    }
    let body = std::mem::replace(expr, CoreExpr::Int(0));
    *expr = CoreExpr::Let {
        bindings: narrowed.to_vec(),
        body: Box::new(body),
    };
}
