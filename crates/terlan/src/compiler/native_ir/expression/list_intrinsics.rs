//! Direct-AOT lowering for the typed list inspection surface.

use std::collections::HashMap;

use crate::runtime::native_image::managed::{
    encode_list_append_operation, encode_list_clear_operation, encode_list_concat_operation,
    encode_list_empty_operation, encode_list_first_option_operation, encode_list_get_operation,
    encode_list_is_empty_operation, encode_list_length_operation,
    encode_list_rest_option_operation, encode_list_subtract_operation, SemanticTypeId,
};
use crate::terlan_typeck::{CoreIntrinsicCall, CoreIntrinsicId, CorePrimitiveIntrinsic};

use super::{
    infer_native_type_with_constructors, lower_expr_with_constructors, NativeConstructorLayouts,
    NativeExpr, NativeType,
};

pub(super) fn lower_list_intrinsic(
    call: &CoreIntrinsicCall,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<NativeExpr, String> {
    let CoreIntrinsicId::Primitive(intrinsic) = &call.id else {
        return Err("error[native_ir.list_intrinsic]: expected primitive intrinsic".to_string());
    };
    if *intrinsic == CorePrimitiveIntrinsic::ListNew && call.args.is_empty() {
        let semantic = managed_semantic_from_type(&call.return_type)?;
        return Ok(NativeExpr::ManagedOperation {
            encoded: encode_list_empty_operation(semantic).into(),
            args: Vec::new(),
        });
    }
    if *intrinsic == CorePrimitiveIntrinsic::ListGet && call.args.len() == 2 {
        let list_semantic = match infer_native_type_with_constructors(
            &call.args[0],
            param_types,
            function_types,
            constructors,
        ) {
            Some(NativeType::ManagedRef(semantic)) => semantic,
            _ => {
                return Err(
                    "error[native_ir.list_intrinsic]: list operand type is not managed".to_string(),
                )
            }
        };
        let lowered = call
            .args
            .iter()
            .map(|argument| {
                lower_expr_with_constructors(
                    argument,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let result_is_reference = matches!(
            NativeType::from_core(&call.return_type),
            Some(NativeType::ManagedRef(_))
        );
        return Ok(NativeExpr::ManagedOperation {
            encoded: encode_list_get_operation(list_semantic, result_is_reference).into(),
            args: lowered,
        });
    }
    if matches!(
        intrinsic,
        CorePrimitiveIntrinsic::ListPush
            | CorePrimitiveIntrinsic::ListConcat
            | CorePrimitiveIntrinsic::ListSubtract
    ) && call.args.len() == 2
    {
        let list_semantic = match infer_native_type_with_constructors(
            &call.args[0],
            param_types,
            function_types,
            constructors,
        ) {
            Some(NativeType::ManagedRef(semantic)) => semantic,
            _ => {
                return Err(
                    "error[native_ir.list_intrinsic]: push receiver is not managed".to_string(),
                )
            }
        };
        let args = call
            .args
            .iter()
            .map(|argument| {
                lower_expr_with_constructors(
                    argument,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let encoded = match intrinsic {
            CorePrimitiveIntrinsic::ListPush => encode_list_append_operation(list_semantic),
            CorePrimitiveIntrinsic::ListConcat => encode_list_concat_operation(list_semantic),
            CorePrimitiveIntrinsic::ListSubtract => encode_list_subtract_operation(list_semantic),
            _ => unreachable!("closed two-argument list intrinsic"),
        };
        return Ok(NativeExpr::ManagedOperation {
            encoded: encoded.into(),
            args,
        });
    }
    if call.args.len() != 1 {
        return Err("error[native_ir.list_intrinsic]: invalid intrinsic arity".to_string());
    }
    let list_semantic = match infer_native_type_with_constructors(
        &call.args[0],
        param_types,
        function_types,
        constructors,
    ) {
        Some(NativeType::ManagedRef(semantic)) => semantic,
        _ => {
            return Err(
                "error[native_ir.list_intrinsic]: list operand type is not managed".to_string(),
            )
        }
    };
    let operand = lower_expr_with_constructors(
        &call.args[0],
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )?;
    if *intrinsic == CorePrimitiveIntrinsic::ListIterator {
        return Ok(operand);
    }
    let encoded = match intrinsic {
        CorePrimitiveIntrinsic::ListIsEmpty => encode_list_is_empty_operation(list_semantic),
        CorePrimitiveIntrinsic::ListLength => encode_list_length_operation(list_semantic),
        CorePrimitiveIntrinsic::ListFirst => encode_list_first_option_operation(
            list_semantic,
            managed_semantic_from_type(&call.return_type)?,
        ),
        CorePrimitiveIntrinsic::ListRest => encode_list_rest_option_operation(
            list_semantic,
            managed_semantic_from_type(&call.return_type)?,
        ),
        CorePrimitiveIntrinsic::ListClear => encode_list_clear_operation(list_semantic),
        _ => {
            return Err(
                "error[native_ir.list_intrinsic]: unsupported typed list intrinsic".to_string(),
            )
        }
    };
    Ok(NativeExpr::ManagedOperation {
        encoded: encoded.into(),
        args: vec![operand],
    })
}

pub(super) fn infer_list_intrinsic_type(call: &CoreIntrinsicCall) -> Option<NativeType> {
    match call.id {
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListIsEmpty) => Some(NativeType::Bool),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListLength) => Some(NativeType::Int),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListGet) => {
            NativeType::from_core(&call.return_type)
        }
        CoreIntrinsicId::Primitive(
            CorePrimitiveIntrinsic::ListNew
            | CorePrimitiveIntrinsic::ListConcat
            | CorePrimitiveIntrinsic::ListSubtract
            | CorePrimitiveIntrinsic::ListFirst
            | CorePrimitiveIntrinsic::ListRest
            | CorePrimitiveIntrinsic::ListIterator
            | CorePrimitiveIntrinsic::ListPush
            | CorePrimitiveIntrinsic::ListClear,
        ) => NativeType::from_core(&call.return_type),
        _ => None,
    }
}

fn managed_semantic_from_type(
    ty: &crate::terlan_typeck::CoreType,
) -> Result<SemanticTypeId, String> {
    let NativeType::ManagedRef(semantic) = NativeType::from_core(ty)
        .ok_or_else(|| "error[native_ir.list_intrinsic]: unsupported managed result".to_string())?
    else {
        return Err("error[native_ir.list_intrinsic]: result is not managed".to_string());
    };
    Ok(semantic)
}
