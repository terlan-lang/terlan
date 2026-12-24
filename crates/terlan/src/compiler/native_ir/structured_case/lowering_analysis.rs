//! Shape and result analysis for structured NativeIR cases.

use std::collections::HashMap;

use crate::compiler::native_ir::{infer_native_type_with_constructors, NativeExpr, NativeType};
use crate::terlan_typeck::{CoreExpr, CorePattern, CoreType};

use super::{
    control_binding_type, core_expr_type_with_constructors, pattern_plan, type_excludes_pattern,
    StructuredCaseEnvironment,
};

impl StructuredCaseEnvironment<'_> {
    /// Carry lexical evidence and its native representation together. Native
    /// operands alone cannot resolve fields of a retained generic record.
    pub(in crate::compiler::native_ir) fn lexical_types(
        self,
        expr: &CoreExpr,
        types: &HashMap<String, NativeType>,
        core_types: &HashMap<String, CoreType>,
    ) -> Option<(Option<CoreType>, NativeType)> {
        let core = core_expr_type_with_constructors(
            expr,
            core_types,
            self.function_core_types,
            self.constructors,
        );
        let native = infer_native_type_with_constructors(
            expr,
            types,
            self.function_types,
            self.constructors,
        )
        .or_else(|| NativeType::from_core_with_constructors(core.as_ref()?, self.constructors))
        .or_else(|| {
            super::closure_invocation_signature(expr, core_types, self.constructors)
                .map(|signature| signature.result)
        })?;
        Some((core, native))
    }

    /// Keep analysis and emission on the same side of each control join.
    pub(super) fn binding_types(
        self,
        expr: &CoreExpr,
        types: &HashMap<String, NativeType>,
        core_types: &HashMap<String, CoreType>,
        structured: bool,
    ) -> Option<(Option<CoreType>, NativeType)> {
        let (core, native) = if structured {
            if let Some((core, native)) = control_binding_type(
                expr,
                core_types,
                self.function_core_types,
                self.constructors,
            ) {
                return Some((Some(core), native));
            }
            let native = structured_result_type(expr, types, core_types, self).ok()?;
            let core = core_expr_type_with_constructors(
                expr,
                core_types,
                self.function_core_types,
                self.constructors,
            );
            (core, native)
        } else {
            self.lexical_types(expr, types, core_types)?
        };
        let core = core
            .or_else(|| {
                crate::compiler::native_ir::constructors::result_core_type_for_native(
                    native,
                    self.constructors,
                )
            })
            .map(|ty| super::super::canonical_control_type(ty, self.constructors));
        Some((core, native))
    }
}

/// Infers the native result type of a structured expression in its lexical environment.
pub(in crate::compiler::native_ir) fn structured_result_type(
    expr: &CoreExpr,
    types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeType, String> {
    let StructuredCaseEnvironment {
        function_types,
        constructors,
        ..
    } = environment;
    match expr {
        CoreExpr::Let { bindings, body } => {
            let mut local_types = types.clone();
            let mut local_core_types = core_types.clone();
            for binding in bindings {
                let CorePattern::Var(name) = &binding.pattern else {
                    return Err(
                        "error[native_ir.structured_case_result_pattern]: result binding must be a variable"
                            .into(),
                    );
                };
                let structured = contains_case(&binding.value);
                let (core_type, ty) = environment.binding_types(
                    &binding.value, &local_types, &local_core_types, structured,
                ).ok_or_else(|| {
                    format!("error[native_ir.structured_case_result_type]: cannot infer binding `{name}`")
                })?;
                local_types.insert(name.clone(), ty);
                local_core_types.remove(name);
                if let Some(core_type) = core_type {
                    local_core_types.insert(name.clone(), core_type);
                }
            }
            structured_result_type(body, &local_types, &local_core_types, environment)
        }
        CoreExpr::Case { scrutinee, clauses } if !clauses.is_empty() => {
            let (scrutinee_core, scrutinee_type) = environment
                .lexical_types(scrutinee, types, core_types)
                .ok_or_else(|| {
                    format!("error[native_ir.structured_case_result_scrutinee]: unknown type for {scrutinee:?}")
                })?;
            let mut result = None;
            for clause in clauses {
                if type_excludes_pattern(&clause.pattern, scrutinee_core.as_ref()) {
                    continue;
                }
                let plan = pattern_plan(
                    &clause.pattern,
                    NativeExpr::Param(0),
                    scrutinee_type,
                    scrutinee_core.as_ref(),
                    constructors,
                    0,
                )?;
                let clause_types =
                    plan.bindings
                        .iter()
                        .fold(types.clone(), |mut types, binding| {
                            types.insert(binding.name.clone(), binding.ty);
                            types
                        });
                let clause_core_types = super::extend_core_bindings(core_types, &plan.bindings);
                let ty = structured_result_type(
                    &clause.body,
                    &clause_types,
                    &clause_core_types,
                    environment,
                )?;
                if result.is_some_and(|expected| expected != ty) {
                    return Err(
                        "error[native_ir.structured_case_result_type]: case clauses have different native types"
                            .into(),
                    );
                }
                result = Some(ty);
            }
            result.ok_or_else(|| {
                "error[native_ir.structured_case_result_type]: case has no result".into()
            })
        }
        CoreExpr::If { clauses } if !clauses.is_empty() => {
            let mut result = None;
            for clause in clauses {
                let ty = structured_result_type(&clause.body, types, core_types, environment)?;
                if result.is_some_and(|expected| expected != ty) {
                    return Err(
                        "error[native_ir.structured_case_result_type]: if clauses have different native types"
                            .into(),
                    );
                }
                result = Some(ty);
            }
            result.ok_or_else(|| {
                "error[native_ir.structured_case_result_type]: if has no result".into()
            })
        }
        CoreExpr::FunctionCall { args, .. } => super::closure_invocation_signature(
            expr, core_types, constructors,
        ).filter(|signature| signature.parameters.len() == args.len())
        .map(|signature| signature.result)
        .ok_or_else(|| "error[native_ir.structured_case_closure]: indirect call has no matching checked arrow type".to_string()),
        _ => infer_native_type_with_constructors(expr, types, function_types, constructors)
            .ok_or_else(|| {
                format!(
                    "error[native_ir.structured_case_result_type]: cannot infer result for {expr:?}"
                )
            }),
    }
}

pub(crate) fn contains_case(expr: &CoreExpr) -> bool {
    needs_control(expr, false)
}

/// An indirect call itself lowers plainly. Only its enclosing control flow
/// needs the structured route to preserve lexical type information.
pub(super) fn structured_child(expr: &CoreExpr) -> bool {
    !matches!(expr, CoreExpr::FunctionCall { .. }) && needs_control(expr, true)
}

fn needs_control(expr: &CoreExpr, indirect: bool) -> bool {
    match expr {
        CoreExpr::Case { .. } => true,
        CoreExpr::FunctionCall { .. } => indirect,
        // Casts pass through cases but own their callback invocation.
        CoreExpr::Cast { expr, .. } => contains_case(expr),
        CoreExpr::Let { .. } | CoreExpr::If { .. } | CoreExpr::BinaryOp { .. } => {
            crate::compiler::native_ir::application_calls::any_child(expr, |child| {
                needs_control(child, indirect)
            })
        }
        _ => false,
    }
}

#[test]
fn structured_routes_keep_callback_cast_boundaries() {
    let invoke = CoreExpr::FunctionCall {
        callee: Box::new(CoreExpr::Var("callback".into())),
        args: vec![],
    };
    let cast = |expr| CoreExpr::Cast {
        expr: Box::new(expr),
        target_type: CoreType::Bool,
    };
    let branch = |body| CoreExpr::If {
        clauses: vec![crate::terlan_typeck::CoreIfClause {
            condition: CoreExpr::Var("flag".into()),
            body,
        }],
    };
    assert!(!structured_child(&invoke));
    assert!(!contains_case(&branch(invoke.clone())));
    assert!(structured_child(&branch(invoke.clone())));
    assert!(!structured_child(&branch(cast(invoke.clone()))));
    let case = cast(CoreExpr::Case {
        scrutinee: Box::new(invoke),
        clauses: vec![],
    });
    assert!(contains_case(&case));
    assert!(structured_child(&branch(case.clone())));
    assert!(!structured_child(&CoreExpr::Tuple(vec![case])));
}
