//! Lexical routing for structured cases into their bounded NativeIR matcher.

use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreFunction, CorePattern, CoreType};

use super::plain::closure_invocation_signature;
pub(super) use super::plain::lower_plain;
use super::type_support::type_excludes_pattern;
use super::{
    bind_values, bool_and, case_binding_type, core_expr_type, core_expr_type_with_constructors,
    extend_bindings, pattern_plan, validate_bindings,
};
use crate::compiler::native_ir::{
    infer_native_type_with_constructors, NativeConstructorLayouts, NativeExpr, NativeType,
};

#[path = "lowering_analysis.rs"]
mod analysis;
pub(crate) use analysis::contains_case;
use analysis::contains_indirect_call;
pub(in crate::compiler::native_ir) use analysis::structured_result_type;

const MAX_STRUCTURED_CASE_CLAUSES: usize = 256;

/// Application-wide callable and constructor knowledge used by case lowering.
#[derive(Clone, Copy)]
pub(crate) struct StructuredCaseEnvironment<'a> {
    pub(crate) functions: &'a HashMap<(String, usize), usize>,
    pub(crate) function_types: &'a HashMap<(String, usize), NativeType>,
    pub(crate) function_core_types: &'a super::super::NativeFunctionCoreTypes,
    pub(crate) constructors: &'a NativeConstructorLayouts,
}

pub(crate) fn lower_structured_case(
    body: &CoreExpr,
    function: &CoreFunction,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<Option<NativeExpr>, crate::compiler::native_ir::NativeIrError> {
    if !contains_case(body) {
        return Ok(None);
    }
    let core_types = function
        .params
        .iter()
        .filter_map(|parameter| {
            parameter
                .core_ty
                .clone()
                .or_else(|| crate::terlan_typeck::core_type_from_text(&parameter.ty))
                .map(|ty| (parameter.name.clone(), ty))
        })
        .collect::<HashMap<_, _>>();
    if let Some(body) = super::boundary::lower_managed_result(
        body,
        function,
        params,
        param_types,
        &core_types,
        environment,
    )? {
        return Ok(Some(body));
    }
    Ok(Some(lower_containing_case(
        body,
        params,
        param_types,
        &core_types,
        environment,
    )?))
}
pub(super) fn lower_containing_case(
    expr: &CoreExpr,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    let StructuredCaseEnvironment {
        function_types,
        function_core_types,
        constructors,
        ..
    } = environment;
    match expr {
        CoreExpr::Case { scrutinee, clauses } => lower_case(
            scrutinee,
            clauses,
            params,
            param_types,
            core_types,
            environment,
        ),
        CoreExpr::Let { bindings, body } => {
            let mut locals = params.clone();
            let mut local_types = param_types.clone();
            let mut local_core_types = core_types.clone();
            let mut next_local = locals
                .values()
                .copied()
                .max()
                .map_or(0, |slot| slot.saturating_add(1));
            let mut lowered = Vec::with_capacity(bindings.len());
            for (binding_index, binding) in bindings.iter().enumerate() {
                let CorePattern::Var(name) = &binding.pattern else {
                    return Err(
                        "error[native_ir.structured_case_let_pattern]: structured case lexical prefix requires variable bindings".into(),
                    );
                };
                if binding_index + 1 == bindings.len() {
                    if let CoreExpr::Case {
                        scrutinee,
                        clauses,
                    } = body.as_ref()
                    {
                        if matches!(scrutinee.as_ref(), CoreExpr::Var(scrutinee) if scrutinee == name)
                        {
                            if let Some((items, item_core_types)) = tuple_scrutinee(
                                &binding.value,
                                &local_core_types,
                                function_core_types,
                            ) {
                                if clauses.iter().all(|clause| {
                                    matches!(&clause.pattern, CorePattern::Tuple(patterns) if patterns.len() == items.len())
                                        || matches!(clause.pattern, CorePattern::Wildcard)
                                }) {
                                    let case = lower_scalar_tuple_case(
                                        items,
                                        item_core_types,
                                        clauses,
                                        &locals,
                                        &local_types,
                                        &local_core_types,
                                        environment,
                                    )?;
                                    return Ok(if lowered.is_empty() {
                                        case
                                    } else {
                                        NativeExpr::Let {
                                            bindings: lowered,
                                            body: Box::new(case),
                                        }
                                    });
                                }
                            }
                        }
                    }
                }
                let structured = contains_case(&binding.value);
                let case_type = structured.then(|| {
                    case_binding_type(
                        &binding.value,
                        &local_core_types,
                        function_core_types,
                        constructors,
                    )
                }).flatten();
                let ty = if structured {
                    case_type.as_ref().map(|(_, native)| *native)
                    .or_else(|| {
                        structured_result_type(
                            &binding.value,
                            &local_types,
                            &local_core_types,
                            environment,
                        )
                        .ok()
                    })
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.structured_case_let_type]: cannot infer binding `{name}`"
                        )
                    })?
                } else {
                    infer_native_type_with_constructors(
                        &binding.value,
                        &local_types,
                        function_types,
                        constructors,
                    )
                    .or_else(|| {
                        core_expr_type(
                            &binding.value,
                            &local_core_types,
                            function_core_types,
                        )
                        .and_then(|ty| {
                            crate::compiler::native_ir::native_type_with_constructors(
                                Some(&ty),
                                &ty.contract_text(),
                                constructors,
                            )
                        })
                    })
                    .or_else(|| {
                        closure_invocation_signature(&binding.value, &local_core_types, constructors)
                            .map(|signature| signature.result)
                    })
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.structured_case_let_type]: cannot infer binding `{name}`"
                        )
                    })?
                };
                lowered.push(if structured {
                    lower_child(
                        &binding.value,
                        &locals,
                        &local_types,
                        &local_core_types,
                        environment,
                    )?
                } else {
                    lower_plain(
                        &binding.value,
                        &locals,
                        &local_types,
                        &local_core_types,
                        environment,
                    )?
                });
                locals.insert(name.clone(), next_local);
                local_types.insert(name.clone(), ty);
                if let Some(core_type) = case_type.map(|(core, _)| core).or_else(|| {
                    core_expr_type(&binding.value, &local_core_types, function_core_types)
                    .or_else(|| {
                        crate::compiler::native_ir::constructors::result_core_type_for_native(
                            ty,
                            constructors,
                        )
                    })
                    .map(|core_type| super::canonical_control_type(core_type, constructors))
                }) {
                    local_core_types.insert(name.clone(), core_type);
                }
                next_local = next_local.saturating_add(1);
            }
            let body = lower_child(
                body,
                &locals,
                &local_types,
                &local_core_types,
                environment,
            )?;
            Ok(if lowered.is_empty() {
                body
            } else {
                NativeExpr::Let {
                    bindings: lowered,
                    body: Box::new(body),
                }
            })
        }
        CoreExpr::If { clauses } if !clauses.is_empty() => Ok(NativeExpr::If {
            clauses: clauses
                .iter()
                .map(|clause| {
                    Ok((
                        lower_child(
                            &clause.condition,
                            params,
                            param_types,
                            core_types,
                            environment,
                        )?,
                        lower_child(
                            &clause.body,
                            params,
                            param_types,
                            core_types,
                            environment,
                        )?,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?,
        }),
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } if operator == "or" => Ok(NativeExpr::If {
            clauses: vec![
                (
                    lower_child(left, params, param_types, core_types, environment)?,
                    NativeExpr::Bool(true),
                ),
                (
                    NativeExpr::Bool(true),
                    lower_child(right, params, param_types, core_types, environment)?,
                ),
            ],
        }),
        CoreExpr::Cast { expr, target_type } => {
            let contextual =
                super::super::case_lowering::contextualize_control_result(
                    expr.as_ref().clone(),
                    target_type,
                );
            lower_child(
                &contextual,
                params,
                param_types,
                core_types,
                environment,
            )
        }
        _ => Err(
            "error[native_ir.structured_case_route]: structured case is nested in an unsupported expression"
                .into(),
        ),
    }
}
fn lower_case(
    scrutinee: &CoreExpr,
    clauses: &[crate::terlan_typeck::CoreCaseClause],
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    let StructuredCaseEnvironment {
        function_types,
        function_core_types,
        constructors,
        ..
    } = environment;
    if clauses.is_empty() || clauses.len() > MAX_STRUCTURED_CASE_CLAUSES {
        return Err(format!(
            "error[native_ir.structured_case_clauses]: structured case has {} clauses; limit is {MAX_STRUCTURED_CASE_CLAUSES}",
            clauses.len()
        ));
    }
    let result_core = core_expr_type_with_constructors(
        &CoreExpr::Case {
            scrutinee: Box::new(scrutinee.clone()),
            clauses: clauses.to_vec(),
        },
        core_types,
        function_core_types,
        constructors,
    )
    .map(|core_type| super::canonical_control_type(core_type, constructors));
    let managed_result_core = result_core.as_ref().filter(|result| {
        matches!(
            crate::compiler::native_ir::native_type_with_constructors(
                Some(result),
                &result.contract_text(),
                constructors,
            ),
            Some(NativeType::ManagedRef(_))
        )
    });
    // A literal empty list has no element witness. Decide its shape without
    // inventing a runtime element type or lowering unreachable head bindings.
    // Guards on matching clauses still run in source order.
    if matches!(scrutinee, CoreExpr::List(items) if items.is_empty())
        && clauses.iter().all(|clause| {
            matches!(
                clause.pattern,
                CorePattern::List(_) | CorePattern::ListCons { .. } | CorePattern::Wildcard
            )
        })
    {
        let mut selected = Vec::new();
        for clause in clauses {
            let matches = match &clause.pattern {
                CorePattern::List(items) => items.is_empty(),
                CorePattern::Wildcard => true,
                _ => false,
            };
            if !matches {
                continue;
            }
            let condition = clause
                .guard
                .as_ref()
                .map(|guard| lower_child(guard, params, param_types, core_types, environment))
                .transpose()?
                .unwrap_or(NativeExpr::Bool(true));
            let body = lower_child(&clause.body, params, param_types, core_types, environment)?;
            selected.push((condition, body));
            if clause.guard.is_none() {
                break;
            }
        }
        return Ok(NativeExpr::If { clauses: selected });
    }
    if let Some((items, item_core_types)) =
        tuple_scrutinee(scrutinee, core_types, function_core_types)
    {
        if clauses.iter().all(|clause| {
            matches!(&clause.pattern, CorePattern::Tuple(patterns) if patterns.len() == items.len())
                || matches!(clause.pattern, CorePattern::Wildcard)
        }) {
            return lower_scalar_tuple_case(
                items,
                item_core_types,
                clauses,
                params,
                param_types,
                core_types,
                environment,
            );
        }
    }
    let scrutinee_core =
        core_expr_type_with_constructors(scrutinee, core_types, function_core_types, constructors)
            .map(|ty| super::canonical_scrutinee_type(ty, constructors));
    let checked_scrutinee_type = || {
        scrutinee_core.as_ref().and_then(|ty| {
            crate::compiler::native_ir::native_type_with_constructors(
                Some(ty),
                &ty.contract_text(),
                constructors,
            )
        })
    };
    let inferred_scrutinee_type = || {
        infer_native_type_with_constructors(scrutinee, param_types, function_types, constructors)
    };
    let scrutinee_type = if contains_case(scrutinee) {
        checked_scrutinee_type().or_else(inferred_scrutinee_type)
    } else {
        inferred_scrutinee_type().or_else(checked_scrutinee_type)
    }
    .ok_or_else(|| {
        format!(
            "error[native_ir.structured_case_type]: unknown scrutinee type for `{}`",
            scrutinee.contract_text()
        )
    })?;
    let contextual_scrutinee = super::contextualize_managed_control_result(
        scrutinee,
        scrutinee_core.as_ref(),
        constructors,
    );
    let scrutinee = if contains_case(&contextual_scrutinee) {
        lower_containing_case(
            &contextual_scrutinee,
            params,
            param_types,
            core_types,
            environment,
        )?
    } else {
        lower_plain(
            &contextual_scrutinee,
            params,
            param_types,
            core_types,
            environment,
        )?
    };
    let scrutinee_slot = params
        .values()
        .copied()
        .max()
        .map_or(0, |slot| slot.saturating_add(1));
    let mut outer_slots = params.clone();
    let mut outer_types = param_types.clone();
    outer_slots.insert(
        "$native_structured_case_scrutinee".to_string(),
        scrutinee_slot,
    );
    outer_types.insert(
        "$native_structured_case_scrutinee".to_string(),
        scrutinee_type,
    );
    let scrutinee_value = NativeExpr::Param(scrutinee_slot);

    let mut native_clauses = Vec::with_capacity(clauses.len());
    let mut list_coverage = super::list_coverage::ListCoverage::default();
    for clause in clauses {
        if type_excludes_pattern(&clause.pattern, scrutinee_core.as_ref()) {
            continue;
        }
        let residual_core = list_coverage.residual(&clause.pattern, scrutinee_core.as_ref());
        let clause_core = residual_core.as_ref().or(scrutinee_core.as_ref());
        let clause_type = residual_core
            .as_ref()
            .and_then(|ty| crate::compiler::native_ir::native_type(Some(ty), &ty.contract_text()))
            .unwrap_or(scrutinee_type);
        let plan = pattern_plan(
            &clause.pattern,
            scrutinee_value.clone(),
            clause_type,
            clause_core,
            constructors,
            0,
        )?;
        validate_bindings(&plan.bindings)?;
        let (binding_slots, binding_types) = extend_bindings(
            &outer_slots,
            &outer_types,
            scrutinee_slot.saturating_add(1),
            &plan.bindings,
        );
        let binding_core_types =
            plan.bindings
                .iter()
                .fold(core_types.clone(), |mut types, binding| {
                    if let Some(core_ty) = &binding.core_ty {
                        types.insert(binding.name.clone(), core_ty.clone());
                    }
                    types
                });
        let guard = clause
            .guard
            .as_ref()
            .map(|guard| {
                lower_child(
                    guard,
                    &binding_slots,
                    &binding_types,
                    &binding_core_types,
                    environment,
                )
            })
            .transpose()?
            .unwrap_or(NativeExpr::Bool(true));
        let condition = bool_and(plan.predicate, bind_values(&plan.bindings, guard));
        let selected = if let Some(expected) = managed_result_core {
            lower_lexical_expr_as(
                &clause.body,
                expected,
                &binding_slots,
                &binding_types,
                &binding_core_types,
                environment,
            )?
        } else {
            lower_child(
                &clause.body,
                &binding_slots,
                &binding_types,
                &binding_core_types,
                environment,
            )?
        };
        native_clauses.push((condition, bind_values(&plan.bindings, selected)));
        list_coverage.record(&clause.pattern, clause.guard.is_some());
    }
    Ok(NativeExpr::Let {
        bindings: vec![scrutinee],
        body: Box::new(NativeExpr::If {
            clauses: native_clauses,
        }),
    })
}

fn tuple_scrutinee<'a>(
    expr: &'a CoreExpr,
    core_types: &HashMap<String, CoreType>,
    function_core_types: &super::super::NativeFunctionCoreTypes,
) -> Option<(&'a [CoreExpr], Vec<CoreType>)> {
    match expr {
        CoreExpr::Cast {
            expr,
            target_type: CoreType::Tuple(elements),
        } => {
            let CoreExpr::Tuple(items) = expr.as_ref() else {
                return None;
            };
            (items.len() == elements.len()).then(|| {
                (
                    items.as_slice(),
                    elements
                        .iter()
                        .map(|element| match element {
                            crate::terlan_typeck::CoreTupleTypeElem::Type(ty)
                            | crate::terlan_typeck::CoreTupleTypeElem::Field { ty, .. } => {
                                ty.clone()
                            }
                        })
                        .collect(),
                )
            })
        }
        CoreExpr::Tuple(items) => items
            .iter()
            .map(|item| core_expr_type(item, core_types, function_core_types))
            .collect::<Option<Vec<_>>>()
            .map(|types| (items.as_slice(), types)),
        _ => None,
    }
}
fn lower_scalar_tuple_case(
    items: &[CoreExpr],
    item_core_types: Vec<CoreType>,
    clauses: &[crate::terlan_typeck::CoreCaseClause],
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    let StructuredCaseEnvironment {
        function_types,
        constructors,
        ..
    } = environment;
    let item_types = items
        .iter()
        .zip(&item_core_types)
        .map(|(item, core_type)| {
            infer_native_type_with_constructors(item, param_types, function_types, constructors)
                .or_else(|| {
                    crate::compiler::native_ir::native_type(
                        Some(core_type),
                        &core_type.contract_text(),
                    )
                })
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.structured_tuple_item_type]: unknown tuple item type for `{}`",
                        item.contract_text()
                    )
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let lowered_items = items
        .iter()
        .map(|item| lower_plain(item, params, param_types, core_types, environment))
        .collect::<Result<Vec<_>, _>>()?;
    let first_item_slot = params
        .values()
        .copied()
        .max()
        .map_or(0, |slot| slot.saturating_add(1));
    let mut outer_slots = params.clone();
    let mut outer_types = param_types.clone();
    for (index, item_type) in item_types.iter().copied().enumerate() {
        let name = format!("$native_structured_tuple_item_{index}");
        outer_slots.insert(name.clone(), first_item_slot + index);
        outer_types.insert(name, item_type);
    }

    let mut native_clauses = Vec::with_capacity(clauses.len());
    for clause in clauses {
        let mut predicate = NativeExpr::Bool(true);
        let mut bindings = Vec::new();
        if let CorePattern::Tuple(patterns) = &clause.pattern {
            for (index, ((pattern, item_type), item_core_type)) in patterns
                .iter()
                .zip(item_types.iter().copied())
                .zip(item_core_types.iter())
                .enumerate()
            {
                let plan = pattern_plan(
                    pattern,
                    NativeExpr::Param(first_item_slot + index),
                    item_type,
                    Some(item_core_type),
                    constructors,
                    0,
                )?;
                predicate = bool_and(predicate, plan.predicate);
                bindings.extend(plan.bindings);
            }
        }
        validate_bindings(&bindings)?;
        let first_binding_slot = first_item_slot + items.len();
        let (binding_slots, binding_types) =
            extend_bindings(&outer_slots, &outer_types, first_binding_slot, &bindings);
        let binding_core_types = bindings
            .iter()
            .fold(core_types.clone(), |mut types, binding| {
                if let Some(core_ty) = &binding.core_ty {
                    types.insert(binding.name.clone(), core_ty.clone());
                }
                types
            });
        let guard = clause
            .guard
            .as_ref()
            .map(|guard| {
                lower_child(
                    guard,
                    &binding_slots,
                    &binding_types,
                    &binding_core_types,
                    environment,
                )
            })
            .transpose()?
            .unwrap_or(NativeExpr::Bool(true));
        let condition = bool_and(predicate, bind_values(&bindings, guard));
        let selected = lower_child(
            &clause.body,
            &binding_slots,
            &binding_types,
            &binding_core_types,
            environment,
        )?;
        native_clauses.push((condition, bind_values(&bindings, selected)));
    }
    Ok(NativeExpr::Let {
        bindings: lowered_items,
        body: Box::new(NativeExpr::If {
            clauses: native_clauses,
        }),
    })
}
fn lower_child(
    expr: &CoreExpr,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    if matches!(expr, CoreExpr::FunctionCall { .. }) {
        return lower_plain(expr, params, param_types, core_types, environment);
    }
    if contains_case(expr) || contains_indirect_call(expr) {
        lower_containing_case(expr, params, param_types, core_types, environment)
    } else {
        lower_plain(expr, params, param_types, core_types, environment)
    }
}

/// Lowers one checked expression with its complete lexical type environment.
///
/// Suspension-aware control prefixes use this entry point for values that can
/// include indirect closure calls or nested structured cases before the
/// continuation boundary is assembled.
pub(in crate::compiler::native_ir) fn lower_lexical_expr(
    expr: &CoreExpr,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    lower_child(expr, params, param_types, core_types, environment)
}

/// Lowers a checked lexical control value while retaining its joined result type.
///
/// Ordinary expression lowering has no contextual type for a control arm. A
/// destructured product can therefore lose the nested Option/Result identity
/// established by type checking. Control-prefix owners use this entry point
/// after recovering that checked join so every selected arm constructs the
/// same aggregate representation.
pub(in crate::compiler::native_ir) fn lower_lexical_expr_as(
    expr: &CoreExpr,
    expected: &CoreType,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    if matches!(expr, CoreExpr::Case { .. } | CoreExpr::Let { .. }) {
        let contextual =
            super::super::case_lowering::contextualize_control_result(expr.clone(), expected);
        return lower_child(&contextual, params, param_types, core_types, environment);
    }
    let CoreExpr::If { clauses } = expr else {
        return if matches!(
            expr,
            CoreExpr::Tuple(_)
                | CoreExpr::List(_)
                | CoreExpr::ListCons { .. }
                | CoreExpr::Map(_)
                | CoreExpr::RecordConstruct { .. }
                | CoreExpr::ConstructorCall { .. }
                | CoreExpr::Cast { .. }
        ) {
            super::super::collection_values::lower_typed_value(
                expr,
                expected,
                params,
                param_types,
                environment.functions,
                environment.function_types,
                environment.constructors,
            )
        } else {
            lower_child(expr, params, param_types, core_types, environment)
        };
    };
    if clauses.is_empty() {
        return Err("error[native_ir.typed_control]: if has no clauses".into());
    }
    Ok(NativeExpr::If {
        clauses: clauses
            .iter()
            .map(|clause| {
                let condition = lower_child(
                    &clause.condition,
                    params,
                    param_types,
                    core_types,
                    environment,
                )?;
                let body = match &clause.body {
                    CoreExpr::If { .. } | CoreExpr::Case { .. } | CoreExpr::Let { .. } => {
                        lower_lexical_expr_as(
                            &clause.body,
                            expected,
                            params,
                            param_types,
                            core_types,
                            environment,
                        )?
                    }
                    CoreExpr::Cast {
                        expr: inner,
                        target_type,
                    } if matches!(
                        inner.as_ref(),
                        CoreExpr::If { .. } | CoreExpr::Case { .. } | CoreExpr::Let { .. }
                    ) =>
                    {
                        lower_lexical_expr_as(
                            inner,
                            target_type,
                            params,
                            param_types,
                            core_types,
                            environment,
                        )?
                    }
                    _ => super::super::collection_values::lower_typed_value(
                        &clause.body,
                        expected,
                        params,
                        param_types,
                        environment.functions,
                        environment.function_types,
                        environment.constructors,
                    )?,
                };
                Ok((condition, body))
            })
            .collect::<Result<Vec<_>, String>>()?,
    })
}
