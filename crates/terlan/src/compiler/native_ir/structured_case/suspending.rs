//! Suspension-aware lowering for structured case clauses.

use std::collections::HashSet;

use super::type_support::type_excludes_pattern;
use crate::terlan_typeck::{CoreExpr, CoreIfClause, CoreLetBinding, CorePattern};

use super::{
    bind_values, bool_and, canonical_control_type, core_expr_type_with_constructors,
    extend_bindings,
    lowering::{contains_case, lower_containing_case, lower_plain, StructuredCaseEnvironment},
    pattern_plan, validate_bindings, NativeExpr,
};
use crate::compiler::native_ir::{
    control,
    control::{YieldLoweringEnvironment, YieldLoweringScope, YieldLoweringState},
    expr_calls_suspending, infer_native_type_with_constructors, NativeContinuation,
};

const MAX_SUSPENDING_CASE_CLAUSES: usize = 256;

/// Evaluates the scrutinee once before matching. The selected clause may
/// suspend independently of the scrutinee.
pub(crate) fn lower_suspending_case(
    mut expr: CoreExpr,
    scope: YieldLoweringScope<'_>,
    environment: &YieldLoweringEnvironment<'_>,
    state: &mut YieldLoweringState<'_>,
) -> Result<(NativeExpr, Vec<NativeContinuation>), String> {
    let YieldLoweringScope {
        params,
        param_types,
        param_core_types,
        completion,
        ..
    } = scope;
    let YieldLoweringEnvironment {
        functions,
        function_types,
        function_core_types,
        constructors,
        suspending_functions,
        terminal_profiles,
        dynamic_profiles,
        module,
        function,
        arity,
        return_type,
    } = *environment;
    // A conditional call cannot be lifted out of its branch. Join the
    // whole scrutinee as a lexical value, then resume pattern matching.
    if let CoreExpr::Case { scrutinee, .. } = &mut expr {
        if expr_calls_suspending(scrutinee, suspending_functions)
            || super::super::contains_process_yield(scrutinee)
        {
            let name = format!("$native_case_input_{}", state.ordinal);
            let value = std::mem::replace(scrutinee.as_mut(), CoreExpr::Var(name.clone()));
            return control::lower_owned_expr_with_yields(
                CoreExpr::Let {
                    bindings: vec![CoreLetBinding {
                        pattern: CorePattern::Var(name),
                        value,
                    }],
                    body: Box::new(expr),
                },
                scope,
                environment,
                state,
            );
        }
    }
    let ordinal = &mut *state.ordinal;
    let stable_ids = &mut *state.stable_ids;
    let CoreExpr::Case { scrutinee, clauses } = &expr else {
        return Err(
            "error[native_ir.suspending_case_route]: expected a top-level structured case"
                .to_string(),
        );
    };
    if clauses.is_empty() || clauses.len() > MAX_SUSPENDING_CASE_CLAUSES {
        return Err(format!(
            "error[native_ir.suspending_case_clauses]: structured case has {} clauses; limit is {MAX_SUSPENDING_CASE_CLAUSES}",
            clauses.len()
        ));
    }
    let result_core = core_expr_type_with_constructors(
        &expr,
        param_core_types,
        function_core_types,
        constructors,
    )
    .map(|core_type| canonical_control_type(core_type, constructors));
    let managed_result_core = result_core.as_ref().filter(|result| {
        matches!(
            crate::compiler::native_ir::native_type(Some(result), &result.contract_text(),),
            Some(crate::compiler::native_ir::NativeType::ManagedRef(_))
        )
    });
    let scrutinee_core = core_expr_type_with_constructors(
        scrutinee,
        param_core_types,
        function_core_types,
        constructors,
    )
    .map(|core_type| canonical_control_type(core_type, constructors));
    let scrutinee_type = scrutinee_core
        .as_ref()
        .and_then(|core_type| {
            crate::compiler::native_ir::native_type_with_constructors(
                Some(core_type),
                &core_type.contract_text(),
                constructors,
            )
        })
        .or_else(|| {
            infer_native_type_with_constructors(
                scrutinee,
                param_types,
                function_types,
                constructors,
            )
        })
        .ok_or_else(|| {
            format!(
                "error[native_ir.suspending_case_type]: unknown scrutinee type for `{}`",
                scrutinee.contract_text()
            )
        })?;
    let structured_environment = StructuredCaseEnvironment {
        functions,
        function_types,
        function_core_types,
        constructors,
    };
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
            param_core_types,
            structured_environment,
        )?
    } else {
        lower_plain(
            &contextual_scrutinee,
            params,
            param_types,
            param_core_types,
            structured_environment,
        )?
    };
    let scrutinee_slot = params
        .values()
        .copied()
        .max()
        .map_or(0, |slot| slot.saturating_add(1));
    let mut outer_slots = params.clone();
    let mut outer_types = param_types.clone();
    let mut outer_core_types = param_core_types.clone();
    let scrutinee_name = "$native_suspending_case_scrutinee".to_string();
    outer_slots.insert(scrutinee_name.clone(), scrutinee_slot);
    outer_types.insert(scrutinee_name.clone(), scrutinee_type);
    if let Some(core_type) = scrutinee_core.clone() {
        outer_core_types.insert(scrutinee_name.clone(), core_type);
    }
    let scrutinee_value = NativeExpr::Param(scrutinee_slot);

    let mut continuations = Vec::new();
    let mut native_clauses = Vec::with_capacity(clauses.len());
    let mut list_coverage = super::list_coverage::ListCoverage::default();
    for (clause_index, clause) in clauses.iter().enumerate() {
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
                .fold(outer_core_types.clone(), |mut types, binding| {
                    if let Some(core_type) = &binding.core_ty {
                        types.insert(binding.name.clone(), core_type.clone());
                    }
                    types
                });
        let guard_suspends = clause.guard.as_ref().is_some_and(|guard| {
            expr_calls_suspending(guard, suspending_functions)
                || super::super::contains_process_yield(guard)
        });
        let condition = if guard_suspends {
            plan.predicate
        } else {
            let guard = clause
                .guard
                .as_ref()
                .map(|guard| {
                    lower_plain(
                        guard,
                        &binding_slots,
                        &binding_types,
                        &binding_core_types,
                        StructuredCaseEnvironment {
                            functions,
                            function_types,
                            function_core_types,
                            constructors,
                        },
                    )
                })
                .transpose()?
                .unwrap_or(NativeExpr::Bool(true));
            bool_and(plan.predicate, bind_values(&plan.bindings, guard))
        };
        let mut clause_names = binding_slots
            .iter()
            .map(|(name, slot)| (*slot, name.clone()))
            .collect::<Vec<_>>();
        clause_names.sort_by_key(|(slot, _)| *slot);
        let clause_names = clause_names
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>();
        let selected_core = if guard_suspends {
            let mut guarded = vec![CoreIfClause {
                condition: clause
                    .guard
                    .clone()
                    .expect("suspending guard was established"),
                body: clause.body.clone(),
            }];
            if clause_index + 1 < clauses.len() {
                guarded.push(CoreIfClause {
                    condition: CoreExpr::Atom("true".to_string()),
                    body: CoreExpr::Case {
                        scrutinee: Box::new(CoreExpr::Var(scrutinee_name.clone())),
                        clauses: clauses[clause_index + 1..].to_vec(),
                    },
                });
            }
            CoreExpr::If { clauses: guarded }
        } else {
            clause.body.clone()
        };
        let selected_core = managed_result_core.map_or(selected_core.clone(), |expected| {
            super::super::case_lowering::contextualize_control_result(selected_core, expected)
        });
        let (selected, mut selected_continuations) = control::lower_owned_expr_with_yields(
            selected_core,
            YieldLoweringScope {
                param_names: &clause_names,
                params: &binding_slots,
                param_types: &binding_types,
                param_core_types: &binding_core_types,
                completion,
            },
            &YieldLoweringEnvironment {
                functions,
                function_types,
                function_core_types,
                constructors,
                suspending_functions,
                terminal_profiles,
                dynamic_profiles,
                module,
                function,
                arity,
                return_type,
            },
            &mut YieldLoweringState {
                ordinal,
                stable_ids,
            },
        )?;
        let suspending_native = suspending_functions
            .iter()
            .filter_map(|identity| functions.get(identity).copied())
            .collect::<HashSet<_>>();
        if super::super::has_uncomposed_suspending_call(&selected, &suspending_native) {
            return Err(format!(
                "error[native_ir.suspending_case_body]: structured-case clause retained an ordinary suspending call; profiled targets {:?}; functions {:?}; while lowering {:#?}",
                terminal_profiles.keys().collect::<Vec<_>>(),
                functions,
                clause.body,
            ));
        }
        continuations.append(&mut selected_continuations);
        native_clauses.push((condition, bind_values(&plan.bindings, selected)));
        list_coverage.record(&clause.pattern, clause.guard.is_some());
    }
    Ok((
        NativeExpr::Let {
            bindings: vec![scrutinee],
            body: Box::new(NativeExpr::If {
                clauses: native_clauses,
            }),
        },
        continuations,
    ))
}
