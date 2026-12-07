use super::*;

pub(in crate::compiler::native_ir::self_host_adapter) fn managed_instruction_operands(
    instruction: &IrInstruction,
    values: &ValueCatalog,
) -> Result<Option<Vec<NativeExpr>>, String> {
    if !matches!(
        instruction.opcode.as_str(),
        "put-array"
            | "put-list"
            | "put-list-cons"
            | "put-tuple"
            | "put-variant"
            | "get-tuple-element"
    ) {
        return Ok(None);
    }
    if instruction.operand_types.len() != instruction.operands.len() {
        return Err(adapter_error(
            "managed_operand_types",
            format!(
                "opcode `{}` requires one ABI-1.3 type slot per operand",
                instruction.opcode
            ),
        ));
    }
    let mut args = Vec::with_capacity(instruction.operands.len());
    for (index, operand) in instruction.operands.iter().enumerate() {
        if instruction.opcode == "put-variant" && index == 0 {
            if instruction.operand_types[index].is_some() || operand.trim().is_empty() {
                return Err(adapter_error(
                    "variant_constructor",
                    "put-variant constructor metadata must be nonempty and untyped",
                ));
            }
            continue;
        }
        if instruction.opcode == "get-tuple-element" && index == 1 {
            let value = operand.parse::<i64>().map_err(|_| {
                adapter_error(
                    "tuple_projection_index",
                    format!("tuple index `{operand}` is not a non-negative integer"),
                )
            })?;
            if value < 0 {
                return Err(adapter_error(
                    "tuple_projection_index",
                    format!("tuple index `{operand}` is negative"),
                ));
            }
            args.push(NativeExpr::Int(value));
            continue;
        }
        let (value, actual_type) = value_operand(operand, values)?;
        let expected_type = instruction.operand_types[index]
            .as_deref()
            .ok_or_else(|| {
                adapter_error(
                    "managed_operand_type",
                    format!(
                        "opcode `{}` operand {index} has no resolved type",
                        instruction.opcode
                    ),
                )
            })
            .and_then(native_type)?;
        if actual_type != expected_type {
            return Err(adapter_error(
                "managed_operand_type",
                format!(
                    "opcode `{}` operand {index} type evidence disagrees with its SSA producer",
                    instruction.opcode
                ),
            ));
        }
        args.push(value);
    }
    Ok(Some(args))
}

pub(in crate::compiler::native_ir::self_host_adapter) fn closure_type(
    parameters: &[NativeType],
    result: NativeType,
) -> Result<NativeType, String> {
    let parameters = parameters
        .iter()
        .copied()
        .map(NativeType::boundary_type)
        .collect::<Vec<_>>();
    ManagedClosureDescriptor::semantic_id_for_signature(&parameters, &[result.boundary_type()])
        .map(NativeType::ManagedRef)
        .map_err(|error| adapter_error("closure_signature", error.to_string()))
}

pub(in crate::compiler::native_ir::self_host_adapter) fn make_closure(
    instruction: &IrInstruction,
    module_name: &str,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> Result<(NativeExpr, NativeType), String> {
    let (callee, captures) = instruction
        .operands
        .split_first()
        .ok_or_else(|| adapter_error("closure", "make-closure has no callable identity"))?;
    let candidates = functions
        .iter()
        .filter(|((module, name, _arity), target)| {
            module == module_name && name == callee && target.capture_count == captures.len()
        })
        .collect::<Vec<_>>();
    if candidates.len() != 1 {
        return Err(adapter_error(
            "closure_target",
            format!(
                "callable `{module_name}.{callee}` is absent or overloaded without an ABI signature"
            ),
        ));
    }
    let (identity, target) = candidates[0];
    let capture_values = captures
        .iter()
        .map(|capture| value_operand(capture, values))
        .collect::<Result<Vec<_>, _>>()?;
    if capture_values
        .iter()
        .map(|(_, capture_type)| *capture_type)
        .ne(target.parameters[..target.capture_count].iter().copied())
    {
        return Err(adapter_error(
            "closure_captures",
            "captured values disagree with the lifted callable prefix",
        ));
    }
    let result_type = closure_type(&target.parameters[target.capture_count..], target.result)?;
    let callable_id = stable_export_id(module_name, callee, identity.2);
    let encoded = encode_closure_allocation(callable_id)
        .map_err(|error| adapter_error("closure_allocation", error.to_string()))?;
    Ok((
        NativeExpr::MakeClosure {
            encoded: Arc::from(encoded),
            captures: capture_values
                .into_iter()
                .map(|(capture, _)| capture)
                .collect(),
        },
        result_type,
    ))
}

pub(in crate::compiler::native_ir::self_host_adapter) fn call_value(
    instruction: &IrInstruction,
    result_type: NativeType,
    values: &ValueCatalog,
) -> Result<NativeExpr, String> {
    let (callee_name, arguments) = instruction
        .operands
        .split_first()
        .ok_or_else(|| adapter_error("closure_call", "call-value has no callee"))?;
    let (callee, callee_type) = value_operand(callee_name, values)?;
    let typed_args = arguments
        .iter()
        .map(|argument| value_operand(argument, values))
        .collect::<Result<Vec<_>, _>>()?;
    let parameter_types = typed_args
        .iter()
        .map(|(_, argument_type)| *argument_type)
        .collect::<Vec<_>>();
    let expected_closure = closure_type(&parameter_types, result_type)?;
    if callee_type != expected_closure {
        return Err(adapter_error(
            "closure_call",
            "call-value callee signature disagrees with its typed arguments or result",
        ));
    }
    Ok(NativeExpr::InvokeClosure {
        callee: Box::new(callee),
        args: typed_args
            .into_iter()
            .map(|(argument, _)| argument)
            .collect(),
        parameter_types,
        result_type,
    })
}
