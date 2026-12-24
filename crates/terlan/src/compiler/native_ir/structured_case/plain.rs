//! Lexical literals and indirect calls shared by ordinary and suspending cases.

use super::super::{call_composition::DynamicCallSignature, NativeConstructorLayouts};
use super::{core_expr_type_with_constructors, lowering::StructuredCaseEnvironment};
use crate::compiler::native_ir::{lower_expr_with_constructors, NativeExpr, NativeType};
use crate::terlan_typeck::{CoreExpr, CoreType};
use std::collections::HashMap;

pub(super) fn lower_plain(
    expr: &CoreExpr,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: StructuredCaseEnvironment<'_>,
) -> Result<NativeExpr, String> {
    let StructuredCaseEnvironment {
        functions,
        function_types,
        function_core_types,
        constructors,
    } = environment;
    // A lexical prefix can end in a managed branch or literal even without
    // a case. Keep its Core types until the last value has been constructed.
    if let CoreExpr::Let { body, .. } = expr {
        if matches!(
            body.as_ref(),
            CoreExpr::If { .. }
                | CoreExpr::Tuple(_)
                | CoreExpr::List(_)
                | CoreExpr::ListCons { .. }
                | CoreExpr::Map(_)
        ) {
            return super::lowering::lower_containing_case(
                expr,
                params,
                param_types,
                core_types,
                environment,
            );
        }
    }
    if matches!(expr, CoreExpr::If { .. }) {
        if let Some(expected) =
            core_expr_type_with_constructors(expr, core_types, function_core_types, constructors)
        {
            if matches!(
                NativeType::from_core_with_constructors(&expected, constructors),
                Some(NativeType::ManagedRef(_))
            ) {
                return super::lowering::lower_lexical_expr_as(
                    expr,
                    &expected,
                    params,
                    param_types,
                    core_types,
                    environment,
                );
            }
        }
    }
    if matches!(
        expr,
        CoreExpr::Tuple(_) | CoreExpr::List(_) | CoreExpr::ListCons { .. } | CoreExpr::Map(_)
    ) {
        // A literal in a lifted closure can project from a captured generic
        // struct. Recover those fields from the concrete constructor layout.
        if let Some(core_type) =
            core_expr_type_with_constructors(expr, core_types, function_core_types, constructors)
        {
            if let Some(lowered) =
                crate::compiler::native_ir::collection_values::lower_boundary_collection_value(
                    expr,
                    Some(&core_type),
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?
            {
                return Ok(lowered);
            }
        }
    }
    if let CoreExpr::FunctionCall { callee, args } = expr {
        let DynamicCallSignature {
            parameters: parameter_types,
            result: result_type,
        } = closure_invocation_signature(expr, core_types, constructors).ok_or_else(|| {
            "error[native_ir.structured_case_closure]: indirect call has no checked arrow type"
                .to_string()
        })?;
        if parameter_types.len() != args.len() {
            return Err(
                "error[native_ir.structured_case_closure]: indirect call arity mismatch".into(),
            );
        }
        return Ok(NativeExpr::InvokeClosure {
            callee: Box::new(lower_expr_with_constructors(
                callee,
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?),
            args: args
                .iter()
                .map(|arg| {
                    lower_expr_with_constructors(
                        arg,
                        params,
                        param_types,
                        functions,
                        function_types,
                        constructors,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
            parameter_types,
            result_type,
        });
    }
    let checked_type =
        core_expr_type_with_constructors(expr, core_types, function_core_types, constructors)
            .map(|ty| ty.contract_text())
            .unwrap_or_else(|| "unknown".to_string());
    lower_expr_with_constructors(
        expr,
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )
    .map_err(|error| {
        format!("{error}; while lowering lexical expression with checked type `{checked_type}`")
    })
}

pub(super) fn closure_invocation_signature(
    expr: &CoreExpr,
    core_types: &HashMap<String, CoreType>,
    constructors: &NativeConstructorLayouts,
) -> Option<DynamicCallSignature> {
    let CoreExpr::FunctionCall { callee, .. } = expr else {
        return None;
    };
    let CoreExpr::Var(name) = callee.as_ref() else {
        return None;
    };
    let CoreType::Arrow {
        params,
        return_type,
    } = core_types.get(name)?
    else {
        return None;
    };
    DynamicCallSignature::resolve(params, return_type, constructors).ok()
}
