//! Direct-AOT lowering for actor-owned immutable byte sequences.

use std::collections::HashMap;

use crate::runtime::native_image::managed::{
    encode_bytes_concat_operation, encode_bytes_contains_operation,
    encode_bytes_first_non_ascii_whitespace_operation, encode_bytes_from_list_operation,
    encode_bytes_from_utf8_operation, encode_bytes_length_operation,
    encode_bytes_read_int_be_operation, encode_bytes_read_int_le_operation,
    encode_bytes_read_uint_be_operation, encode_bytes_read_uint_le_operation,
    encode_bytes_slice_operation, encode_bytes_starts_with_operation,
    encode_bytes_to_list_operation, encode_bytes_utf8_prefix_operation,
    encode_list_from_elements_operation, SemanticTypeId,
};
use crate::terlan_typeck::{CoreIntrinsicCall, CoreIntrinsicId, CorePrimitiveIntrinsic, CoreType};

use super::{lower_expr_with_constructors, NativeConstructorLayouts, NativeExpr, NativeType};

#[cfg(test)]
#[path = "bytes_intrinsics_test.rs"]
mod tests;

pub(super) fn lower_bytes_intrinsic(
    call: &CoreIntrinsicCall,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<NativeExpr, String> {
    let CoreIntrinsicId::Primitive(intrinsic) = &call.id else {
        return Err("error[native_ir.bytes_intrinsic]: expected primitive intrinsic".to_string());
    };
    let list_type = CoreType::List(Box::new(CoreType::Int));
    let list_semantic = SemanticTypeId::from_canonical(&list_type.contract_text())
        .map_err(|error| format!("error[native_ir.bytes_intrinsic]: {error}"))?;
    let mut lowered = Vec::with_capacity(call.args.len());
    for (index, argument) in call.args.iter().enumerate() {
        let value = if index == 0 && *intrinsic == CorePrimitiveIntrinsic::VmBytesFromList {
            let literal = if is_empty_list(argument) {
                Some(NativeExpr::ManagedOperation {
                    encoded: encode_list_from_elements_operation(list_semantic).into(),
                    args: Vec::new(),
                })
            } else {
                super::super::collection_values::lower_boundary_collection_value(
                    argument,
                    Some(&list_type),
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?
            };
            if let Some(literal) = literal {
                literal
            } else {
                lower_expr_with_constructors(
                    argument,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?
            }
        } else {
            lower_expr_with_constructors(
                argument,
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?
        };
        lowered.push(value);
    }
    let encoded = match intrinsic {
        CorePrimitiveIntrinsic::VmBytesUtf8Prefix => {
            let Some(NativeType::ManagedRef(pair)) = NativeType::from_core(&call.return_type)
            else {
                return Err("error[native_ir.bytes_intrinsic]: missing UTF-8 prefix layout".into());
            };
            encode_bytes_utf8_prefix_operation(pair)
        }
        CorePrimitiveIntrinsic::VmBytesFromUtf8 => encode_bytes_from_utf8_operation(),
        CorePrimitiveIntrinsic::VmBytesFromList => encode_bytes_from_list_operation(list_semantic),
        CorePrimitiveIntrinsic::VmBytesToList => encode_bytes_to_list_operation(list_semantic),
        CorePrimitiveIntrinsic::VmBytesLength => encode_bytes_length_operation(list_semantic),
        CorePrimitiveIntrinsic::VmBytesStartsWith => {
            encode_bytes_starts_with_operation(list_semantic)
        }
        CorePrimitiveIntrinsic::VmBytesContains => encode_bytes_contains_operation(list_semantic),
        CorePrimitiveIntrinsic::VmBytesFirstNonAsciiWhitespace => {
            encode_bytes_first_non_ascii_whitespace_operation(list_semantic)
        }
        CorePrimitiveIntrinsic::VmBytesConcat => encode_bytes_concat_operation(list_semantic),
        CorePrimitiveIntrinsic::VmBytesSlice => encode_bytes_slice_operation(list_semantic),
        CorePrimitiveIntrinsic::VmBytesReadUintBe => {
            encode_bytes_read_uint_be_operation(list_semantic)
        }
        CorePrimitiveIntrinsic::VmBytesReadIntBe => {
            encode_bytes_read_int_be_operation(list_semantic)
        }
        CorePrimitiveIntrinsic::VmBytesReadUintLe => {
            encode_bytes_read_uint_le_operation(list_semantic)
        }
        CorePrimitiveIntrinsic::VmBytesReadIntLe => {
            encode_bytes_read_int_le_operation(list_semantic)
        }
        _ => {
            return Err("error[native_ir.bytes_intrinsic]: unsupported bytes intrinsic".to_string())
        }
    };
    Ok(NativeExpr::ManagedOperation {
        encoded: encoded.into(),
        args: lowered,
    })
}

fn is_empty_list(value: &crate::terlan_typeck::CoreExpr) -> bool {
    match value {
        crate::terlan_typeck::CoreExpr::List(items) => items.is_empty(),
        crate::terlan_typeck::CoreExpr::Intrinsic(call) => {
            call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew)
                && call.args.is_empty()
        }
        crate::terlan_typeck::CoreExpr::Cast { expr, .. } => is_empty_list(expr),
        _ => false,
    }
}

pub(super) fn infer_bytes_intrinsic_type(call: &CoreIntrinsicCall) -> Option<NativeType> {
    match call.id {
        CoreIntrinsicId::Primitive(
            CorePrimitiveIntrinsic::VmBytesFromUtf8
            | CorePrimitiveIntrinsic::VmBytesUtf8Prefix
            | CorePrimitiveIntrinsic::VmBytesFromList
            | CorePrimitiveIntrinsic::VmBytesToList
            | CorePrimitiveIntrinsic::VmBytesLength
            | CorePrimitiveIntrinsic::VmBytesStartsWith
            | CorePrimitiveIntrinsic::VmBytesContains
            | CorePrimitiveIntrinsic::VmBytesFirstNonAsciiWhitespace
            | CorePrimitiveIntrinsic::VmBytesConcat
            | CorePrimitiveIntrinsic::VmBytesSlice
            | CorePrimitiveIntrinsic::VmBytesReadUintBe
            | CorePrimitiveIntrinsic::VmBytesReadIntBe
            | CorePrimitiveIntrinsic::VmBytesReadUintLe
            | CorePrimitiveIntrinsic::VmBytesReadIntLe,
        ) => NativeType::from_core(&call.return_type),
        _ => None,
    }
}
