//! Closed native-function admission diagnostics.

use crate::terlan_typeck::{CoreExpr, CoreExprSummary, CoreFunction, CorePattern};

use super::super::{
    expr_is_native_control, native_control_gap, native_return_type_with_constructors,
    native_type_with_constructors,
};

/// Collects syntax-output node kinds that did not preserve executable CoreIR.
fn missing_core_kinds(summary: &CoreExprSummary, missing: &mut Vec<String>) {
    if summary.core_expr.is_none() {
        let identity = format!(
            "{}[text={},remote={}]",
            summary.kind,
            summary.text.as_deref().unwrap_or("-"),
            summary.remote.as_deref().unwrap_or("-"),
        );
        if !missing.contains(&identity) {
            missing.push(identity);
        }
    }
    for child in &summary.children {
        missing_core_kinds(child, missing);
    }
}

/// Check the same normalized body as call validation. Only rejections need diagnostic text.
pub(super) fn candidate_admission_gap(
    function: &CoreFunction,
    constructors: &super::super::constructors::NativeConstructorLayouts,
    normalized_body: Option<&CoreExpr>,
) -> Option<String> {
    let parameters = function.params.iter().all(|param| {
        native_type_with_constructors(param.core_ty.as_ref(), &param.ty, constructors).is_some()
    });
    let clause = matches!(function.clauses.as_slice(), [clause]
    if clause.guard.is_none()
        && clause.core_patterns.len() == function.params.len()
        && clause.core_patterns.iter().zip(&function.params).all(|(pattern, param)| {
            matches!(pattern, Some(CorePattern::Var(name)) if name == &param.name)
        }));
    let result = native_return_type_with_constructors(function, constructors).is_some();
    let body = normalized_body.is_some_and(expr_is_native_control);
    if function.native_operation.is_none() && parameters && result && clause && body {
        return None;
    }
    let body_gap = if body {
        "none".to_string()
    } else {
        normalized_body
            .map(|body| native_control_gap(body).unwrap_or(body).contract_text())
            .unwrap_or_else(|| "missing".to_string())
    };
    let mut missing = Vec::new();
    if let Some(clause) = function.clauses.first() {
        missing_core_kinds(&clause.body, &mut missing);
    }
    Some(format!(
        "native-operation={}, parameters={parameters}, result={result}, clause={clause}, body={body}, body-gap={body_gap}, missing-core={}",
        function.native_operation.is_none(),
        if missing.is_empty() {
            "none".to_string()
        } else {
            missing.join(",")
        },
    ))
}
