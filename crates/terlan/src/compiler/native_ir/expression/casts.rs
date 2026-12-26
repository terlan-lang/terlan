//! Representation-safe checked casts and compiler-owned existential boundaries.

use std::collections::HashMap;

use crate::runtime::native_image::managed::{
    encode_erased_value_box_operation, encode_erased_value_is_type_operation,
    encode_erased_value_unbox_operation, managed_erased_value_semantic_id,
};
use crate::terlan_typeck::{CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CoreType};

use super::{
    infer_native_type_for_lowering, lower_expected_field, lower_expr_with_constructors,
    lower_structural_constructor_call, ExpectedFieldContext, NativeConstructorLayouts, NativeExpr,
    NativeType,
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
    let expected = NativeType::from_core(expected).ok_or_else(|| {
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
    // Scalar case normalization can introduce a let for the scrutinee.
    // Preserve every binding and guard, and cast only value-producing leaves.
    let control = match expr {
        CoreExpr::If { clauses } => !clauses.is_empty(),
        CoreExpr::Case { clauses, .. } => !clauses.is_empty(),
        CoreExpr::Let { .. } => true,
        _ => false,
    };
    if control {
        let contextual =
            super::super::case_lowering::contextualize_control_result(expr.clone(), target_type);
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
    let target = NativeType::from_core(target_type);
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
    let target = NativeType::from_core(target_type)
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
    use super::super::collection_values::{
        collection_literal_matches, transparent_collection_variant,
    };

    // Missing or deferred types cannot establish a representation match,
    // even when both sides contain the same unresolved slot.
    let target = NativeType::from_core_with_constructors(target_type, constructors)?;
    let erased = super::type_mapping::erased_reference()?;
    if target == erased {
        return None;
    }
    if expected != target_type {
        let destination = NativeType::from_core_with_constructors(expected, constructors)?;
        if destination == erased {
            return None;
        }
        // Only a new literal can be rebuilt under a wider result contract.
        // For recursive unions the provisional cast must itself be a
        // collection of the literal's kind. A unique alternative alone
        // cannot justify throwing away a conversion.
        let contextual = || {
            (collection_literal_matches(expr, target_type)
                && transparent_collection_variant(expected, expr).is_some())
                || (matches!(
                    (target_type, expected),
                    (CoreType::List(_), CoreType::List(_)) | (CoreType::Map(_), CoreType::Map(_))
                ) && super::open_literal(expr, expected))
                || super::contextual_literal(value, expected)
        };
        if destination != target
            && !super::super::structured_case::control_types_equivalent(target_type, expected)
            && !contextual()
        {
            return None;
        }
    }
    // A literal has no pre-existing envelope. Stored values and calls
    // can require a checked unbox even when the target matches the slot.
    if !matches!(
        expr.as_ref(),
        CoreExpr::List(_) | CoreExpr::Tuple(_) | CoreExpr::Map(_)
    ) && super::infer_native_type_with_constructors(expr, variables, functions, constructors)
        == Some(erased)
    {
        return None;
    }
    Some(expr)
}
