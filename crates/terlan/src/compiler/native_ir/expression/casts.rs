//! Representation-safe checked casts and compiler-owned existential boundaries.

use std::collections::HashMap;

use crate::runtime::native_image::managed::{
    encode_erased_value_box_operation, encode_erased_value_is_type_operation,
    encode_erased_value_unbox_operation, managed_erased_value_semantic_id,
};
use crate::terlan_typeck::{
    CoreCaseClause, CoreExpr, CoreIfClause, CoreIntrinsicCall, CoreIntrinsicId, CoreType,
};

use super::{
    infer_native_type_for_lowering, lower_expected_field, lower_expr_with_constructors,
    lower_structural_constructor_call, native_type, ExpectedFieldContext, NativeConstructorLayouts,
    NativeExpr, NativeType,
};

/// Queries a checked existential without treating a bad envelope as a type miss.
pub(super) fn lower_type_query(
    call: &CoreIntrinsicCall,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> super::super::NativeIrResult<NativeExpr> {
    let (CoreIntrinsicId::ErasedValueIs(expected), [value]) = (&call.id, call.args.as_slice())
    else {
        return Err("error[native_ir.erased_query]: expected one boxed argument".into());
    };
    let erased = NativeType::ManagedRef(
        managed_erased_value_semantic_id().map_err(|error| error.to_string())?,
    );
    if call.return_type != CoreType::Bool
        || super::infer_native_type_with_constructors(
            value,
            param_types,
            function_types,
            constructors,
        ) != Some(erased)
    {
        return Err("error[native_ir.erased_query]: expected a boxed value and Bool result".into());
    }
    let expected = native_type(Some(expected), &expected.contract_text()).ok_or_else(|| {
        "error[native_ir.erased_query]: expected type is not concrete".to_string()
    })?;
    let encoded = encode_erased_value_is_type_operation(&expected.boundary_type())
        .map_err(|error| error.to_string())?;
    Ok(NativeExpr::ManagedOperation {
        encoded: encoded.into(),
        args: vec![lower_expr_with_constructors(
            value,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )?],
    })
}

/// Lowers a cast only when its checked storage representation is supported.
pub(super) fn lower_cast(
    expr: &CoreExpr,
    target_type: &CoreType,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> super::super::NativeIrResult<NativeExpr> {
    // Alias expansion can spell the same checked tagged union with or without
    // constructor field labels. Managed identity includes those labels, so all
    // compiler-inserted casts must use the constructor registry's canonical
    // spelling rather than allocating an equivalent second representation.
    let canonical_target =
        super::super::structured_case::canonical_control_type(target_type.clone(), constructors);
    // Message.wrap disappears during specialization. A contextual cast can
    // still name Message[T], but a literal must be laid out using T itself.
    let mut target_type = &canonical_target;
    while let CoreType::Apply { constructor, args } = target_type {
        let [payload] = args.as_slice() else { break };
        if !super::super::standard_abi::message(constructor) {
            break;
        }
        target_type = payload;
    }
    // A checked conditional may join distinct constructor representations.
    // Apply its expected type to each result, never to the guard expressions.
    if let CoreExpr::If { clauses } = expr {
        if !clauses.is_empty() {
            let contextual = CoreExpr::If {
                clauses: clauses
                    .iter()
                    .map(|clause| CoreIfClause {
                        condition: clause.condition.clone(),
                        body: CoreExpr::Cast {
                            expr: Box::new(clause.body.clone()),
                            target_type: target_type.clone(),
                        },
                    })
                    .collect(),
            };
            let core_types = super::core_types_from_native(param_types, constructors);
            let function_core_types = super::core_types_from_native(function_types, constructors)
                .into_iter()
                .map(|(identity, core_type)| (identity, std::sync::Arc::new(core_type)))
                .collect();
            return super::super::structured_case::lower_lexical_expr(
                &contextual,
                params,
                param_types,
                &core_types,
                super::super::structured_case::StructuredCaseEnvironment {
                    functions,
                    function_types,
                    function_core_types: &function_core_types,
                    constructors,
                },
            )
            .map_err(Into::into);
        }
    }
    // A checked case has the same contextual join requirement as an if. Each
    // selected body must construct the exact managed identity established by
    // type checking, even when its constructor is otherwise underconstrained.
    if let CoreExpr::Case { scrutinee, clauses } = expr {
        if !clauses.is_empty() {
            let contextual = CoreExpr::Case {
                scrutinee: scrutinee.clone(),
                clauses: clauses
                    .iter()
                    .map(|clause| CoreCaseClause {
                        binding_success: clause.binding_success,
                        pattern: clause.pattern.clone(),
                        guard: clause.guard.clone(),
                        body: CoreExpr::Cast {
                            expr: Box::new(clause.body.clone()),
                            target_type: target_type.clone(),
                        },
                    })
                    .collect(),
            };
            let core_types = super::core_types_from_native(param_types, constructors);
            let function_core_types = super::core_types_from_native(function_types, constructors)
                .into_iter()
                .map(|(identity, core_type)| (identity, std::sync::Arc::new(core_type)))
                .collect();
            return super::super::structured_case::lower_lexical_expr(
                &contextual,
                params,
                param_types,
                &core_types,
                super::super::structured_case::StructuredCaseEnvironment {
                    functions,
                    function_types,
                    function_core_types: &function_core_types,
                    constructors,
                },
            )
            .map_err(Into::into);
        }
    }
    if let Some(value) = super::super::union_values::lower(
        expr,
        target_type,
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )? {
        return Ok(value);
    }
    let erased = NativeType::ManagedRef(
        managed_erased_value_semantic_id().map_err(|error| error.to_string())?,
    );
    let target = native_type(Some(target_type), &target_type.contract_text());
    if let Some(target) = target {
        if let Some(value) = super::super::constructors::lower_zero_field_managed_variant(
            expr,
            target,
            constructors,
        )? {
            return Ok(value);
        }
    }
    let source =
        super::infer_native_type_with_constructors(expr, param_types, function_types, constructors);
    if target == Some(erased) || source == Some(erased) {
        let source = source.ok_or_else(|| {
            "error[native_ir.erased_source]: boxed input must have a concrete native type"
                .to_string()
        })?;
        let target = target.ok_or_else(|| {
            "error[native_ir.erased_target]: unboxed output must have a concrete native type"
                .to_string()
        })?;
        let value = lower_expr_with_constructors(
            expr,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )?;
        if source == target {
            return Ok(value);
        }
        let encoded = if target == erased {
            encode_erased_value_box_operation(&source.boundary_type())
        } else {
            encode_erased_value_unbox_operation(&target.boundary_type())
        }
        .map_err(|error| format!("error[native_ir.erased_type]: {error}"))?;
        return Ok(NativeExpr::ManagedOperation {
            encoded: encoded.into(),
            args: vec![value],
        });
    }
    if matches!(expr, CoreExpr::Binary(_)) && matches!(target_type, CoreType::Binary) {
        return super::super::collection_values::lower_typed_value(
            expr,
            target_type,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map_err(Into::into);
    }
    if super::super::collection_values::is_none_option_value(expr, target_type) {
        return super::super::collection_values::lower_typed_value(
            expr,
            target_type,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map_err(Into::into);
    }
    if matches!(
        expr,
        CoreExpr::List(_) | CoreExpr::Tuple(_) | CoreExpr::Map(_)
    ) {
        return super::super::collection_values::lower_boundary_collection_value(
            expr,
            Some(target_type),
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )?
        .ok_or_else(|| {
            format!(
                "error[native_ir.cast_collection]: cast target `{}` is not a concrete native collection",
                target_type.contract_text()
            )
        }).map_err(Into::into);
    }
    if matches!(
        expr,
        CoreExpr::ConstructorCall { constructor, .. }
            if (crate::compiler::native_ir::standard_abi::list(constructor) || crate::compiler::native_ir::standard_abi::map(constructor))
    ) {
        return super::super::collection_values::lower_typed_value(
            expr,
            target_type,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map_err(Into::into);
    }
    if let Some(lowered) = super::super::collection_values::lower_boundary_collection_value(
        expr,
        Some(target_type),
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )? {
        return Ok(lowered);
    }
    let field_context = ExpectedFieldContext {
        params,
        param_types,
        functions,
        function_types,
        constructors,
    };
    if let Some(lowered) = lower_structural_constructor_call(
        expr,
        target_type,
        constructors,
        |field, expected_core| {
            lower_expected_field(
                field,
                expected_core,
                "native_ir.structural_constructor_field_type",
                &field_context,
            )
        },
    )? {
        return Ok(lowered);
    }
    let source = infer_native_type_for_lowering(expr, param_types, function_types, constructors)?
        .ok_or_else(|| {
        format!("error[native_ir.cast_source]: cannot infer cast source for {expr:?}")
    })?;
    let target = native_type(Some(target_type), &target_type.contract_text())
        .ok_or_else(|| "error[native_ir.cast_target]: unsupported cast target".to_string())?;
    if source != target {
        if let Some(value) = super::super::union_values::lower_widening(
            source,
            target_type,
            target,
            params,
            constructors,
            || {
                lower_expr_with_constructors(
                    expr,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )
            },
        )? {
            return Ok(value);
        }
        return Err(format!(
            "error[native_ir.cast_check]: cast changes native representation from {source:?} to {target:?} for {expr:?} -> {}",
            target_type.contract_text()
        ).into());
    }
    lower_expr_with_constructors(
        expr,
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )
    .map_err(|error| {
        format!(
            "{error}; while preserving cast target `{}`",
            target_type.contract_text()
        )
        .into()
    })
}

/// Exposes contextual collection casts without discarding executable type checks.
pub(in crate::compiler::native_ir) fn collection_cast_source<'a>(
    value: &'a CoreExpr,
    expected: &CoreType,
    variables: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Option<&'a CoreExpr> {
    let CoreExpr::Cast { expr, target_type } = value else {
        return None;
    };
    let target = super::super::native_type_with_constructors(
        Some(target_type),
        &target_type.contract_text(),
        constructors,
    );
    let source =
        super::infer_native_type_with_constructors(expr, variables, functions, constructors);
    let erased = managed_erased_value_semantic_id()
        .ok()
        .map(NativeType::ManagedRef);
    if target == erased || source == erased {
        return None;
    }
    let expected_native = super::super::native_type_with_constructors(
        Some(expected),
        &expected.contract_text(),
        constructors,
    );
    // Branch literals may carry a provisional layout from before the join.
    // Rebuild their fields under the covering type just as specialization does.
    (target_type == expected
        || expected_native == target
        || super::contextual_literal(value, expected))
    .then_some(expr)
}
