//! Checked aggregate values and contextual collection elements.

use super::*;
use crate::compiler::native_ir::standard_abi;

/// Attempts type-directed lowering for one concrete aggregate or scalar value.
///
/// A checked expression can have a collection-shaped result without itself
/// being a literal collection value (for example, a `case` resumed after an
/// asynchronous capability call). Callers that can lower general structured
/// expressions need to distinguish that case from an invalid concrete value.
pub(in crate::compiler::native_ir) fn try_lower_typed_value(
    value: &CoreExpr,
    expected: &CoreType,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<Option<NativeExpr>, String> {
    // Control values need their checked join propagated to terminal branches.
    // Boxing the outer expression first sends normalized `let + if` shapes
    // through scalar lowering and loses that context.
    if super::super::structured_case::contains_case(value) || is_general_control_value(value) {
        return Ok(None);
    }
    if super::super::union_values::is_boxed(expected) {
        let cast = CoreExpr::Cast {
            expr: Box::new(value.clone()),
            target_type: expected.clone(),
        };
        return lower_expr_with_constructors(
            &cast,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map(Some);
    }
    if let Some(boxed) = super::super::dynamic_return::boxed_field(value, expected) {
        return lower_expr_with_constructors(
            &boxed,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map(Some);
    }
    if let Some(expr) = super::super::expression::collection_cast_source(
        value,
        expected,
        param_types,
        function_types,
        constructors,
    ) {
        return try_lower_typed_value(
            expr,
            expected,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        );
    }
    if let (CoreExpr::Binary(value), CoreType::Binary) = (value, expected) {
        let value = super::super::expression::core_string_runtime_value(value)?;
        let encoded = encode_binary_literal(value.as_bytes())
            .map_err(|error| format!("error[native_ir.binary_literal]: {error}"))?;
        return Ok(Some(NativeExpr::ManagedLiteral {
            encoded: encoded.into(),
        }));
    }
    if let CoreExpr::Let { bindings, body } = value {
        let retained = super::super::escape::retained_managed_bindings(bindings, body);
        let mut locals = params.clone();
        let mut local_types = param_types.clone();
        let mut next_local = locals
            .values()
            .copied()
            .max()
            .map_or(0, |index| index.saturating_add(1));
        let mut lowered = Vec::with_capacity(bindings.len());
        for (binding, retained) in bindings.iter().zip(retained) {
            if !retained {
                continue;
            }
            if is_general_control_value(&binding.value) {
                return Ok(None);
            }
            let CorePattern::Var(name) = &binding.pattern else {
                return Err(
                    "error[native_ir.typed_let_pattern]: typed aggregate let requires variable bindings"
                        .to_string(),
                );
            };
            let (binding_type, binding_value) = if let CoreExpr::Cast { target_type, .. } =
                &binding.value
            {
                // Lower the initializer with the same Option layout as its
                // local slot. A bare Some tuple otherwise keeps its atom in
                // field zero while later reads expect a discriminant.
                let canonical = super::super::structured_case::canonical_boundary_variant(
                    target_type,
                    constructors,
                );
                let target_type = canonical.as_ref().unwrap_or(target_type);
                let binding_type = NativeType::from_core_with_constructors(target_type, constructors)
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.typed_let_type]: cast prefix `{name}` has unsupported type `{}`",
                            target_type.contract_text()
                        )
                    })?;
                let binding_value = lower_typed_value(
                    &binding.value,
                    target_type,
                    &locals,
                    &local_types,
                    functions,
                    function_types,
                    constructors,
                )?;
                (binding_type, binding_value)
            } else {
                let binding_type = infer_native_type_with_constructors(
                    &binding.value,
                    &local_types,
                    function_types,
                    constructors,
                )
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.typed_let_type]: cannot infer aggregate prefix `{name}`"
                    )
                })?;
                let binding_value = lower_expr_with_constructors(
                    &binding.value,
                    &locals,
                    &local_types,
                    functions,
                    function_types,
                    constructors,
                )?;
                (binding_type, binding_value)
            };
            lowered.push(binding_value);
            locals.insert(name.clone(), next_local);
            local_types.insert(name.clone(), binding_type);
            next_local = next_local.saturating_add(1);
        }
        let Some(body) = try_lower_typed_value(
            body,
            expected,
            &locals,
            &local_types,
            functions,
            function_types,
            constructors,
        )?
        else {
            return Ok(None);
        };
        return Ok(Some(if lowered.is_empty() {
            body
        } else {
            NativeExpr::Let {
                bindings: lowered,
                body: Box::new(body),
            }
        }));
    }
    let none_constructor =
        is_none_option_value(value, expected).then(|| CoreExpr::ConstructorCall {
            type_args: Vec::new(),
            constructor: "None".to_string(),
            constructor_identity: Some("std.core.Option.None".to_string()),
            args: Vec::new(),
        });
    let tagged_constructor = structural_tagged_tuple_constructor(value, expected)
        .or_else(|| local_nullary_constructor(value, expected));
    let structural_value = none_constructor
        .as_ref()
        .or(tagged_constructor.as_ref())
        .unwrap_or(value);
    if let Some(value) = super::super::constructors::lower_structural_constructor_call(
        structural_value,
        expected,
        constructors,
        |field, field_type| {
            let ty = NativeType::from_core_with_constructors(field_type, constructors).ok_or_else(
                || {
                    format!(
                        "error[native_ir.collection_constructor_type]: `{}` is not a native field",
                        field_type.contract_text()
                    )
                },
            )?;
            let lowered = lower_typed_value(
                field,
                field_type,
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?;
            Ok((lowered, ty))
        },
    )? {
        return Ok(Some(value));
    }
    if let Some(value) = lower_collection_body(
        value,
        CollectionBoundary {
            expected,
            recursive_element: None,
        },
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )? {
        return Ok(Some(value));
    }
    let expected_native = NativeType::from_core_with_constructors(expected, constructors)
        .ok_or_else(|| {
            format!(
                "error[native_ir.collection_type]: `{}` is not a native collection field",
                expected.contract_text()
            )
        })?;
    // The checked Unit singleton and its literal share storage. An Atom
    // slot must still receive the interned atom, including the spelling "unit".
    if expected_native == NativeType::Unit
        && matches!(value, CoreExpr::Atom(name) if name == "unit")
    {
        return Ok(Some(NativeExpr::Unit));
    }
    let Some(actual) =
        infer_native_type_with_constructors(value, param_types, function_types, constructors)
    else {
        return Ok(None);
    };
    // A numeric collection has one layout even when each expression
    // independently supplies a concrete scalar. Use the same tagged cast
    // as a Number parameter, never a numeric conversion or an unchecked box.
    if expected == &CoreType::Number && matches!(actual, NativeType::Int | NativeType::Float) {
        let cast = CoreExpr::Cast {
            expr: Box::new(value.clone()),
            target_type: CoreType::Number,
        };
        return lower_expr_with_constructors(
            &cast,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map(Some);
    }
    if actual != expected_native
        && !transparent_union_accepts_native(expected, actual, constructors)
    {
        if let Some(converted) = super::super::union_values::lower_widening(
            actual,
            expected,
            expected_native,
            params,
            constructors,
            || {
                lower_expr_with_constructors(
                    value,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )
            },
        )? {
            return Ok(Some(converted));
        }
        return Err(format!(
            "error[native_ir.collection_value]: collection value type mismatch: expected {} as {expected_native:?}, found {actual:?} for {value:?}",
            expected.contract_text()
        ));
    }
    lower_expr_with_constructors(
        value,
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )
    .map(Some)
}

/// Reports whether one concrete native value is a declared transparent-union
/// variant and therefore requires no representation-changing cast.
pub(super) fn transparent_union_accepts_native(
    expected: &CoreType,
    actual: NativeType,
    constructors: &NativeConstructorLayouts,
) -> bool {
    let CoreType::Union(variants) = expected else {
        return false;
    };
    variants.iter().any(|variant| {
        NativeType::from_core_with_constructors(variant, constructors)
            .is_some_and(|native| native == actual)
    })
}

/// Reports whether a value requires the general control-flow lowerer.
pub(super) fn is_general_control_value(value: &CoreExpr) -> bool {
    match value {
        CoreExpr::Case { .. } | CoreExpr::If { .. } | CoreExpr::Try { .. } => true,
        CoreExpr::Let { bindings, body } => {
            bindings
                .iter()
                .any(|binding| is_general_control_value(&binding.value))
                || is_general_control_value(body)
        }
        CoreExpr::Cast { expr, .. } => is_general_control_value(expr),
        _ => false,
    }
}

/// Restores a structural Option/Result constructor after transparent alias expansion.
pub(super) fn structural_tagged_tuple_constructor(
    value: &CoreExpr,
    expected: &CoreType,
) -> Option<CoreExpr> {
    let CoreType::Apply { constructor, args } = expected else {
        return None;
    };
    if !standard_abi::tagged_application(constructor, args.len()) {
        return None;
    }
    let CoreExpr::Tuple(items) = value else {
        return None;
    };
    let tag = checked_atom_literal(items.first()?)?;
    Some(CoreExpr::ConstructorCall {
        type_args: Vec::new(),
        constructor: tagged_variant_name(tag)?,
        constructor_identity: None,
        args: items.iter().skip(1).cloned().collect(),
    })
}

/// A locally inferred tagged union need not occur in any function signature.
/// Emit its nullary layout alongside the valued arms so immediate atoms can
/// be validated against the same semantic identity at a continuation boundary.
fn local_nullary_constructor(value: &CoreExpr, expected: &CoreType) -> Option<CoreExpr> {
    let CoreType::Union(variants) = expected else {
        return None;
    };
    let tag = checked_atom_literal(value)?;
    if !variants
        .iter()
        .any(|ty| matches!(ty, CoreType::AtomLiteral(atom) if atom == tag))
        || !variants.iter().any(|ty| matches!(ty, CoreType::Tuple(_)))
    {
        return None;
    }
    Some(CoreExpr::ConstructorCall {
        type_args: Vec::new(),
        constructor: tagged_variant_name(tag)?,
        constructor_identity: None,
        args: Vec::new(),
    })
}

pub(super) fn lower_typed_values(
    values: &[CoreExpr],
    expected: &CoreType,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<Vec<NativeExpr>, String> {
    values
        .iter()
        .map(|value| {
            lower_typed_value(
                value,
                expected,
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )
        })
        .collect()
}
