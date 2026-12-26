use super::*;

/// Derives a bulk constructor's schema from its checked list operand, including
/// lists returned by generic source callables rather than only list literals.
pub(in crate::compiler::native_ir) fn collection_from_list_type(
    intrinsic: &CorePrimitiveIntrinsic,
    operand: &CoreType,
) -> Option<CoreType> {
    let element = list_element(operand)?;
    match intrinsic {
        CorePrimitiveIntrinsic::MapFromEntries => {
            let (key, value) = tuple_elements(element)?;
            Some(CoreType::Apply {
                constructor: "Map".to_string(),
                args: vec![key.clone(), value.clone()],
            })
        }
        CorePrimitiveIntrinsic::SetFromList => Some(CoreType::Apply {
            constructor: "Set".to_string(),
            args: vec![element.clone()],
        }),
        _ => None,
    }
}

/// Resolves a typed receiver through the same contracts in every specialization pass.
pub(in crate::compiler::native_ir) fn typed_receiver_intrinsic(
    receiver: &CoreType,
    method: &str,
    arity: usize,
) -> Option<(CorePrimitiveIntrinsic, CoreType)> {
    let (intrinsic, result) = if let Some(element) = list_element(receiver) {
        let intrinsic = list_receiver_intrinsic(method, arity)?;
        let result = list_intrinsic_return_type(element, &intrinsic);
        (intrinsic, result)
    } else if map_elements(receiver).is_some() {
        let intrinsic = map_receiver_intrinsic(method, arity)?;
        let result = map_intrinsic_return_type(&intrinsic, receiver);
        (intrinsic, result)
    } else if set_element(receiver).is_some() {
        let intrinsic = set_receiver_intrinsic(method, arity)?;
        let result = set_intrinsic_return_type(&intrinsic, receiver);
        (intrinsic, result)
    } else if is_bytes(receiver) {
        let intrinsic = bytes_receiver_intrinsic(method, arity)?;
        let result = bytes_intrinsic_return_type(&intrinsic);
        (intrinsic, result)
    } else if is_bitstring(receiver) {
        let intrinsic = bitstring_receiver_intrinsic(method, arity)?;
        let result = bitstring_intrinsic_return_type(&intrinsic);
        (intrinsic, result)
    } else {
        let intrinsic =
            crate::terlan_typeck::core_intrinsic_lowering::core_typed_receiver_intrinsic(
                receiver, method, arity,
            )?;
        let result = core_primitive_intrinsic_return_type(&intrinsic);
        (intrinsic, result)
    };
    Some((intrinsic, result))
}

pub(super) fn map_receiver_intrinsic(method: &str, arity: usize) -> Option<CorePrimitiveIntrinsic> {
    match (method, arity) {
        ("is_empty", 1) => Some(CorePrimitiveIntrinsic::MapIsEmpty),
        ("size", 1) => Some(CorePrimitiveIntrinsic::MapSize),
        ("get", 2) => Some(CorePrimitiveIntrinsic::MapGet),
        ("take", 2) => Some(CorePrimitiveIntrinsic::MapTake),
        ("contains_key", 2) => Some(CorePrimitiveIntrinsic::MapContainsKey),
        ("iterator", 1) => Some(CorePrimitiveIntrinsic::MapIterator),
        ("put", 3) => Some(CorePrimitiveIntrinsic::MapPut),
        ("remove", 2) => Some(CorePrimitiveIntrinsic::MapRemove),
        ("clear", 1) => Some(CorePrimitiveIntrinsic::MapClear),
        _ => None,
    }
}

pub(super) fn set_receiver_intrinsic(method: &str, arity: usize) -> Option<CorePrimitiveIntrinsic> {
    match (method, arity) {
        ("is_empty", 1) => Some(CorePrimitiveIntrinsic::SetIsEmpty),
        ("size", 1) => Some(CorePrimitiveIntrinsic::SetSize),
        ("contains", 2) => Some(CorePrimitiveIntrinsic::SetContains),
        ("iterator", 1) => Some(CorePrimitiveIntrinsic::SetIterator),
        ("add", 2) => Some(CorePrimitiveIntrinsic::SetAdd),
        ("remove", 2) => Some(CorePrimitiveIntrinsic::SetRemove),
        ("clear", 1) => Some(CorePrimitiveIntrinsic::SetClear),
        _ => None,
    }
}

pub(super) fn list_receiver_intrinsic(
    method: &str,
    arity: usize,
) -> Option<CorePrimitiveIntrinsic> {
    crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
        "std.collections.List",
        method,
        arity,
    )
    .filter(|intrinsic| *intrinsic != CorePrimitiveIntrinsic::ListNew)
}

pub(super) fn bytes_receiver_intrinsic(
    method: &str,
    arity: usize,
) -> Option<CorePrimitiveIntrinsic> {
    crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
        "std.vm.Bytes",
        method,
        arity,
    )
    .filter(|intrinsic| {
        !matches!(
            intrinsic,
            CorePrimitiveIntrinsic::VmBytesFromList
                | CorePrimitiveIntrinsic::VmBytesFromUtf8
                | CorePrimitiveIntrinsic::VmBytesUtf8Prefix
        )
    })
}

pub(super) fn bitstring_receiver_intrinsic(
    method: &str,
    arity: usize,
) -> Option<CorePrimitiveIntrinsic> {
    match (method, arity) {
        ("to_utf8_scalar", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUtf8Scalar),
        ("to_utf16_be_scalar", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUtf16BeScalar),
        ("to_utf16_le_scalar", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUtf16LeScalar),
        ("to_utf32_be_scalar", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUtf32BeScalar),
        ("to_utf32_le_scalar", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUtf32LeScalar),
        ("bit_length", 1) => Some(CorePrimitiveIntrinsic::VmBitStringBitLength),
        ("byte_length", 1) => Some(CorePrimitiveIntrinsic::VmBitStringByteLength),
        ("is_byte_aligned", 1) => Some(CorePrimitiveIntrinsic::VmBitStringIsByteAligned),
        ("slice", 3) => Some(CorePrimitiveIntrinsic::VmBitStringSlice),
        ("concat", 2) => Some(CorePrimitiveIntrinsic::VmBitStringConcat),
        ("to_bytes", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToBytes),
        ("to_uint_be", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUintBe),
        ("to_int_be", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToIntBe),
        ("to_uint_le", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToUintLe),
        ("to_int_le", 1) => Some(CorePrimitiveIntrinsic::VmBitStringToIntLe),
        _ => None,
    }
}

pub(super) fn bitstring_intrinsic_return_type(intrinsic: &CorePrimitiveIntrinsic) -> CoreType {
    match intrinsic {
        CorePrimitiveIntrinsic::VmBitStringBitLength
        | CorePrimitiveIntrinsic::VmBitStringByteLength
        | CorePrimitiveIntrinsic::VmBitStringToUtf8Scalar
        | CorePrimitiveIntrinsic::VmBitStringToUtf16BeScalar
        | CorePrimitiveIntrinsic::VmBitStringToUtf16LeScalar
        | CorePrimitiveIntrinsic::VmBitStringToUtf32BeScalar
        | CorePrimitiveIntrinsic::VmBitStringToUtf32LeScalar
        | CorePrimitiveIntrinsic::VmBitStringToUintBe
        | CorePrimitiveIntrinsic::VmBitStringToIntBe
        | CorePrimitiveIntrinsic::VmBitStringToUintLe
        | CorePrimitiveIntrinsic::VmBitStringToIntLe => CoreType::Int,
        CorePrimitiveIntrinsic::VmBitStringIsByteAligned => CoreType::Bool,
        CorePrimitiveIntrinsic::VmBitStringToBytes => CoreType::Named("Bytes".to_string()),
        _ => CoreType::Named("BitString".to_string()),
    }
}

pub(super) fn bytes_intrinsic_return_type(intrinsic: &CorePrimitiveIntrinsic) -> CoreType {
    match intrinsic {
        CorePrimitiveIntrinsic::VmBytesToList => CoreType::List(Box::new(CoreType::Int)),
        CorePrimitiveIntrinsic::VmBytesStartsWith | CorePrimitiveIntrinsic::VmBytesContains => {
            CoreType::Bool
        }
        CorePrimitiveIntrinsic::VmBytesLength
        | CorePrimitiveIntrinsic::VmBytesFirstNonAsciiWhitespace
        | CorePrimitiveIntrinsic::VmBytesReadUintBe
        | CorePrimitiveIntrinsic::VmBytesReadIntBe
        | CorePrimitiveIntrinsic::VmBytesReadUintLe
        | CorePrimitiveIntrinsic::VmBytesReadIntLe => CoreType::Int,
        _ => CoreType::Named("Bytes".to_string()),
    }
}

/// Project an element constraint back through a list operation. Only a
/// proven empty operand can adopt this layout without converting elements.
pub(super) fn list_result_element<'a>(
    intrinsic: &CorePrimitiveIntrinsic,
    result: &'a CoreType,
) -> Option<&'a CoreType> {
    use CorePrimitiveIntrinsic as P;
    match intrinsic {
        P::ListFirst => option_element(result),
        P::ListRest => list_element(option_element(result)?),
        P::ListIterator => iterator_element(result),
        P::ListGet => Some(result),
        _ => None,
    }
}

pub(crate) fn list_intrinsic_return_type(
    element: &CoreType,
    intrinsic: &CorePrimitiveIntrinsic,
) -> CoreType {
    match intrinsic {
        CorePrimitiveIntrinsic::ListIsEmpty => CoreType::Bool,
        CorePrimitiveIntrinsic::ListLength => CoreType::Int,
        CorePrimitiveIntrinsic::ListGet => element.clone(),
        CorePrimitiveIntrinsic::ListFirst => CoreType::Apply {
            constructor: "Option".to_string(),
            args: vec![element.clone()],
        },
        CorePrimitiveIntrinsic::ListRest => CoreType::Apply {
            constructor: "Option".to_string(),
            args: vec![CoreType::List(Box::new(element.clone()))],
        },
        CorePrimitiveIntrinsic::ListIterator => CoreType::Apply {
            constructor: "Iterator".to_string(),
            args: vec![element.clone()],
        },
        _ => CoreType::List(Box::new(element.clone())),
    }
}

pub(super) fn map_intrinsic_return_type(
    intrinsic: &CorePrimitiveIntrinsic,
    map: &CoreType,
) -> CoreType {
    let Some((key, value)) = map_elements(map) else {
        return map.clone();
    };
    match intrinsic {
        CorePrimitiveIntrinsic::MapIsEmpty | CorePrimitiveIntrinsic::MapContainsKey => {
            CoreType::Bool
        }
        CorePrimitiveIntrinsic::MapSize => CoreType::Int,
        CorePrimitiveIntrinsic::MapGet => option(value.clone()),
        CorePrimitiveIntrinsic::MapTake => CoreType::Tuple(vec![
            crate::terlan_typeck::CoreTupleTypeElem::Type(option(value.clone())),
            crate::terlan_typeck::CoreTupleTypeElem::Type(map.clone()),
        ]),
        CorePrimitiveIntrinsic::MapIterator => CoreType::Apply {
            constructor: "Iterator".to_string(),
            args: vec![CoreType::Tuple(vec![
                crate::terlan_typeck::CoreTupleTypeElem::Type(key.clone()),
                crate::terlan_typeck::CoreTupleTypeElem::Type(value.clone()),
            ])],
        },
        _ => map.clone(),
    }
}

pub(super) fn set_intrinsic_return_type(
    intrinsic: &CorePrimitiveIntrinsic,
    set: &CoreType,
) -> CoreType {
    let Some(element) = set_element(set) else {
        return set.clone();
    };
    match intrinsic {
        CorePrimitiveIntrinsic::SetIsEmpty | CorePrimitiveIntrinsic::SetContains => CoreType::Bool,
        CorePrimitiveIntrinsic::SetSize => CoreType::Int,
        CorePrimitiveIntrinsic::SetIterator => CoreType::Apply {
            constructor: "Iterator".to_string(),
            args: vec![element.clone()],
        },
        _ => set.clone(),
    }
}

/// Recover result identities from the same operand projection used by
/// specialization. At this stage the source owner still matters to overloads.
/// Checked widening is intentional even if the operand has narrower storage.
pub(in crate::compiler::native_ir) fn overload_result(
    call: &CoreIntrinsicCall,
    arguments: &[Option<CoreType>],
) -> CoreType {
    use super::super::task_values;
    let declared = &call.return_type;
    let CoreIntrinsicId::Primitive(intrinsic) = &call.id else {
        return declared.clone();
    };
    if matches!(intrinsic, CorePrimitiveIntrinsic::TaskDone) {
        if task_values::element(declared)
            .is_some_and(|ty| matches!(ty, CoreType::Number | CoreType::Dynamic | CoreType::Term))
        {
            return declared.clone();
        }
        return task_values::intrinsic_result(&call.id, arguments, task_values::nominal)
            .unwrap_or_else(|| declared.clone());
    }
    specialized_result(intrinsic, declared, || arguments.first()?.as_ref())
        .filter(|result| !result.contains_deferred())
        .unwrap_or_else(|| declared.clone())
}

/// The checker uses Binary for both String and Binary. A collection operation
/// must therefore wait for the producer's layout before it can contextualize
/// its consumers. Keep the checked result in Core while the operand is open.
/// Other primitives have an independent result and never need this traversal.
pub(in crate::compiler::native_ir) fn specialized_result<T: std::borrow::Borrow<CoreType>>(
    intrinsic: &CorePrimitiveIntrinsic,
    declared: &CoreType,
    operand: impl FnOnce() -> Option<T>,
) -> Option<CoreType> {
    use CorePrimitiveIntrinsic as P;
    Some(match intrinsic {
        // Indexing a fixed array also lowers to ListGet. Keep its checked
        // element without making other list operations accept arrays.
        P::ListGet => indexed_element(operand()?.borrow())?.clone(),
        P::VmEffectRun => {
            // The checked intrinsic proves this is the standard runner.
            // Source signatures can still use the short owner here. Once
            // expanded, the effect pass solves the descriptor union.
            if let Some(receiver) = operand() {
                if let CoreType::Apply { constructor, args } = receiver.borrow() {
                    if super::super::standard_abi::effect(constructor) && args.len() == 1 {
                        return args.first().cloned();
                    }
                }
            }
            declared.clone()
        }
        P::TaskResult => {
            use super::super::task_values;
            let receiver = operand()?;
            task_values::result(task_values::element(receiver.borrow())?.clone())
        }
        P::ListFirst
        | P::ListRest
        | P::ListIterator
        | P::ListConcat
        | P::ListSubtract
        | P::ListPush
        | P::ListClear => list_intrinsic_return_type(list_element(operand()?.borrow())?, intrinsic),
        P::MapFromEntries | P::SetFromList => {
            collection_from_list_type(intrinsic, operand()?.borrow())?
        }
        P::MapGet | P::MapTake | P::MapIterator | P::MapPut | P::MapRemove | P::MapClear => {
            let operand = operand()?;
            map_elements(operand.borrow())?;
            map_intrinsic_return_type(intrinsic, operand.borrow())
        }
        P::SetIterator | P::SetAdd | P::SetRemove | P::SetClear => {
            let operand = operand()?;
            set_element(operand.borrow())?;
            set_intrinsic_return_type(intrinsic, operand.borrow())
        }
        P::IteratorNext => {
            let operand = operand()?;
            let iterator = operand.borrow();
            let element = iterator_element(iterator)?;
            option(CoreType::Map(vec![
                crate::terlan_typeck::CoreMapTypeField {
                    key: "value".to_string(),
                    operator: ":".to_string(),
                    readonly: false,
                    value: element.clone(),
                },
                crate::terlan_typeck::CoreMapTypeField {
                    key: "next".to_string(),
                    operator: ":".to_string(),
                    readonly: false,
                    value: iterator.clone(),
                },
            ]))
        }
        _ => declared.clone(),
    })
}
