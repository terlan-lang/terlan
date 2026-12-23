use super::core_expr_lowering::core_expr_from_syntax;
use super::*;

/// Converts a ready syntax-output SQL raw macro into a CoreIR query payload.
///
/// Inputs:
/// - `expr`: syntax-output raw macro expression, expected to be `sql[Row]`.
///
/// Output:
/// - `Some(CoreExpr::SqlQuery)` when the SQL form has a wrapper plan.
/// - `None` for non-SQL raw macros or SQL forms blocked by wrapper readiness.
///
/// Transformation:
/// - Reuses SQL wrapper analysis to preserve row type, bound SQL, parameter
///   expressions, query kind, transaction requirement, cardinality, result
///   type, and simple projection fields at the backend-neutral CoreIR boundary
///   without emitting backend code.
pub fn sql_query_core_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    let plan =
        crate::terlan_typeck::sql_forms::build_sql_wrapper_plan(expr, expr.sql_parameter_count())
            .ok()
            .flatten()?;
    let parameters = expr
        .children
        .iter()
        .map(core_expr_from_syntax)
        .collect::<Option<Vec<_>>>()?;
    debug_assert_eq!(expr.sql_parameter_count(), plan.parameter_count);

    // The wrapper text is for display. Resolve built-in owners here so a
    // consumer's short-name imports cannot change the capability payload.
    use crate::terlan_typeck::sql_forms::SqlCardinality;
    let row = || crate::terlan_typeck::core_type_from_text(&plan.row_type);
    let value = match plan.cardinality {
        SqlCardinality::OptionalOne => CoreType::Apply {
            constructor: "std.core.Option.Option".into(),
            args: vec![row()?],
        },
        SqlCardinality::ManyRows => CoreType::List(Box::new(row()?)),
        SqlCardinality::AffectedRows => CoreType::Int,
        SqlCardinality::Ambiguous => return None,
    };
    Some(CoreExpr::SqlQuery {
        row_type: plan.row_type,
        bound_sql: plan.bound_sql,
        has_target: expr.has_sql_target(),
        parameters,
        query_kind: plan.query_kind.as_diagnostic_label().to_string(),
        transaction_requirement: plan
            .transaction_requirement
            .as_diagnostic_label()
            .to_string(),
        cardinality: plan.cardinality.as_diagnostic_label().to_string(),
        result_core_type: CoreType::standard_result(value),
        result_type: plan.result_type,
        projection_fields: plan.projection_fields.unwrap_or_default(),
    })
}
