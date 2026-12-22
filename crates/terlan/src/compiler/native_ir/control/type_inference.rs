//! Checked native and semantic identity recovery for lexical control values.

use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreType};

use super::{NativeType, YieldLoweringEnvironment};

/// Recover the expression's layout and its semantic type together. Prefix
/// values are built using this same contract before a later call suspends.
/// A positional variant must never escape into the continuation signature
/// when its constructor is emitted using the enclosing union layout.
pub(super) fn lexical_result_type(
    expr: &CoreExpr,
    native_types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: &YieldLoweringEnvironment<'_>,
) -> Option<(NativeType, Option<CoreType>)> {
    use super::super::structured_case;
    let constructors = environment.constructors;
    let core = structured_case::core_expr_type_with_constructors(
        expr,
        core_types,
        environment.function_core_types,
        constructors,
    )
    .map(|ty| structured_case::canonical_control_type(ty, constructors));
    let from_core = || {
        let ty = core.as_ref()?;
        super::super::native_type(Some(ty), &ty.contract_text())
    };
    let direct = || {
        super::super::infer_native_type_with_constructors(
            expr,
            native_types,
            environment.function_types,
            constructors,
        )
    };
    let native = if structured_case::contains_case(expr) {
        from_core().or_else(direct).or_else(|| {
            structured_case::structured_result_type(
                expr,
                native_types,
                core_types,
                structured_case::StructuredCaseEnvironment {
                    functions: environment.functions,
                    function_types: environment.function_types,
                    function_core_types: environment.function_core_types,
                    constructors,
                },
            )
            .ok()
        })
    } else {
        // Keep the specialization of already allocated values and calls.
        direct().or_else(from_core)
    }?;
    let core = core.or_else(|| {
        super::super::constructors::result_core_type_for_native(native, constructors)
            .map(|ty| structured_case::canonical_control_type(ty, constructors))
    });
    Some((native, core))
}

/// Constructor literals already use the expected layout. Completed calls
/// and lexical variables may instead carry a narrower, allocated sum.
pub(super) fn widen_completed_value(
    expr: &CoreExpr,
    target: &CoreType,
    scope: super::YieldLoweringScope<'_>,
    environment: &YieldLoweringEnvironment<'_>,
) -> Option<CoreExpr> {
    let value = match expr {
        CoreExpr::Cast { expr, target_type } if target_type == target => expr.as_ref(),
        other => other,
    };
    if !matches!(
        value,
        CoreExpr::Var(_) | CoreExpr::Call { .. } | CoreExpr::FunctionCall { .. }
    ) {
        return None;
    }
    let source = super::super::structured_case::core_expr_type_with_constructors(
        value,
        scope.param_core_types,
        environment.function_core_types,
        environment.constructors,
    )?;
    super::super::structured_case::widen_control_value(value, &source, target)
}
