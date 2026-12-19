use super::*;

pub(super) fn map_type_arguments(type_name: &str) -> NativeIrResult<(&str, &str)> {
    let source = type_name.trim();
    let opening = source
        .find('[')
        .ok_or_else(|| adapter_error("map_construct", format!("`{source}` is not a Map type")))?;
    let constructor = source[..opening].trim();
    if !crate::compiler::native_ir::standard_abi::map(constructor) || !source.ends_with(']') {
        return Err(adapter_error(
            "map_construct",
            format!("`{source}` is not a Map type"),
        ));
    }
    let arguments = &source[opening + 1..source.len() - 1];
    let mut depth = 0_usize;
    for (index, byte) in arguments.bytes().enumerate() {
        match byte {
            b'[' | b'{' | b'(' => depth = depth.saturating_add(1),
            b']' | b'}' | b')' => {
                depth = depth.checked_sub(1).ok_or_else(|| {
                    adapter_error("map_construct", "Map type has unbalanced delimiters")
                })?;
            }
            b',' if depth == 0 => {
                let key = arguments[..index].trim();
                let value = arguments[index + 1..].trim();
                if key.is_empty() || value.is_empty() {
                    break;
                }
                return Ok((key, value));
            }
            _ => {}
        }
    }
    Err(adapter_error(
        "map_construct",
        format!("Map type `{source}` must have key and value arguments"),
    ))
}

pub(in crate::compiler::native_ir) fn decoded_string_literal(text: &str) -> NativeIrResult<String> {
    if !text.starts_with('"') {
        return Ok(text.to_owned());
    }
    let inner = text
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .ok_or_else(|| adapter_error("literal", "unterminated String literal"))?;
    let mut output = String::new();
    let mut chars = inner.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        let escaped = chars
            .next()
            .ok_or_else(|| adapter_error("literal", "unterminated String escape"))?;
        output.push(match escaped {
            '"' => '"',
            '\\' => '\\',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            other => other,
        });
    }
    Ok(output)
}

pub(super) fn map_construct_expr(
    instruction: &IrInstruction,
    values: &ValueCatalog,
) -> NativeIrResult<(NativeExpr, NativeType)> {
    if !instruction.operands.len().is_multiple_of(2) {
        return Err(adapter_error(
            "map_construct",
            "put-map requires alternating key/value operands",
        ));
    }
    if instruction.operand_types.len() != instruction.operands.len() {
        return Err(adapter_error(
            "map_construct",
            "put-map requires type evidence for every operand",
        ));
    }
    let result_type = native_type(&instruction.type_name)?;
    let NativeType::ManagedRef(semantic) = result_type else {
        return Err(adapter_error(
            "map_construct",
            "put-map result must have a managed Map type",
        ));
    };
    let (key_name, value_name) = map_type_arguments(&instruction.type_name)?;
    let key_type = native_type(key_name)?;
    let value_type = native_type(value_name)?;
    let mut args = Vec::with_capacity(instruction.operands.len());
    for (index, operand) in instruction.operands.iter().enumerate() {
        let (value, producer_type) = value_operand(operand, values)?;
        let declared_name = instruction.operand_types[index]
            .as_deref()
            .ok_or_else(|| adapter_error("map_construct", "map operand type is unresolved"))?;
        let declared_type = native_type(declared_name)?;
        let expected = if index.is_multiple_of(2) {
            key_type
        } else {
            value_type
        };
        if declared_type != expected || producer_type != expected {
            return Err(adapter_error(
                "map_construct",
                format!("map operand {index} disagrees with its declared Map type"),
            ));
        }
        args.push(value);
    }
    Ok((
        NativeExpr::ManagedOperation {
            encoded: Arc::from(
                crate::runtime::native_image::managed::encode_map_from_entries_operation(semantic),
            ),
            args,
        },
        result_type,
    ))
}

pub(super) fn value_operand(
    name: &str,
    values: &ValueCatalog,
) -> NativeIrResult<(NativeExpr, NativeType)> {
    values
        .get(name)
        .map(|(index, value_type)| (NativeExpr::Param(*index), *value_type))
        .ok_or_else(|| adapter_error("operand", format!("value `{name}` has no producer")))
}

pub(super) fn one_operand(instruction: &IrInstruction) -> NativeIrResult<&str> {
    match instruction.operands.as_slice() {
        [operand] => Ok(operand),
        _ => Err(adapter_error(
            "instruction",
            format!(
                "opcode `{}` requires exactly one operand",
                instruction.opcode
            ),
        )),
    }
}

pub(super) fn two_operands(instruction: &IrInstruction) -> NativeIrResult<(&str, &str)> {
    match instruction.operands.as_slice() {
        [left, right] => Ok((left, right)),
        _ => Err(adapter_error(
            "instruction",
            format!(
                "opcode `{}` requires exactly two operands",
                instruction.opcode
            ),
        )),
    }
}

pub(super) fn literal(
    instruction: &IrInstruction,
    result_type: NativeType,
    atoms: &mut Vec<String>,
) -> NativeIrResult<NativeExpr> {
    let text = one_operand(instruction)?;
    match result_type {
        NativeType::Unit if text == "Unit" || text == "unit" || text == "()" => {
            Ok(NativeExpr::Unit)
        }
        NativeType::Int => text.parse::<i64>().map(NativeExpr::Int).map_err(|error| {
            adapter_context("literal", format!("invalid Int literal `{text}`"), error)
        }),
        NativeType::Float => text
            .parse::<f64>()
            .map(|value| NativeExpr::Float(value.to_bits()))
            .map_err(|error| {
                adapter_context("literal", format!("invalid Float literal `{text}`"), error)
            }),
        NativeType::Bool if text == "true" => Ok(NativeExpr::Bool(true)),
        NativeType::Bool if text == "false" => Ok(NativeExpr::Bool(false)),
        NativeType::Atom => {
            if !atoms.iter().any(|atom| atom == text) {
                atoms.push(text.to_owned());
            }
            Ok(NativeExpr::AtomLiteral(Arc::<str>::from(text)))
        }
        NativeType::StringRef => Ok(NativeExpr::ManagedLiteral {
            encoded: Arc::from(
                crate::runtime::native_image::managed::encode_string_literal(
                    &decoded_string_literal(text)?,
                )
                .map_err(|error| adapter_cause("literal", error))?,
            ),
        }),
        NativeType::BytesRef | NativeType::BinaryRef => Err(adapter_error(
            "literal",
            "managed scalar literals require canonical managed encoding",
        )),
        _ => Err(adapter_error(
            "literal",
            format!(
                "literal `{text}` does not match `{}`",
                instruction.type_name
            ),
        )),
    }
}

pub(super) fn binary_operator(opcode: &str) -> Option<NativeBinaryOperator> {
    match opcode {
        "add-small" | "binary-+" => Some(NativeBinaryOperator::Add),
        "subtract-small" | "sub-small" | "binary--" => Some(NativeBinaryOperator::Subtract),
        "multiply-small" | "mul-small" | "binary-*" => Some(NativeBinaryOperator::Multiply),
        "divide-small" | "div-small" | "binary-/" => Some(NativeBinaryOperator::Divide),
        "remainder-small" | "rem-small" | "binary-%" => Some(NativeBinaryOperator::Remainder),
        "binary-and" => Some(NativeBinaryOperator::BitAnd),
        "binary-or" => Some(NativeBinaryOperator::BitOr),
        "equal" | "equal-exact" | "binary-==" => Some(NativeBinaryOperator::Equal),
        "not-equal-exact" | "binary-!=" => Some(NativeBinaryOperator::NotEqual),
        "less-small" | "binary-<" => Some(NativeBinaryOperator::LessThan),
        "less-equal-small" | "binary-<=" => Some(NativeBinaryOperator::LessThanOrEqual),
        "greater-small" | "binary->" => Some(NativeBinaryOperator::GreaterThan),
        "greater-equal-small" | "binary->=" => Some(NativeBinaryOperator::GreaterThanOrEqual),
        _ => None,
    }
}

pub(super) fn select_expression(
    instruction: &IrInstruction,
    result_type: NativeType,
    values: &ValueCatalog,
) -> NativeIrResult<NativeExpr> {
    let [condition_name, selected_name, fallback_name] = instruction.operands.as_slice() else {
        return Err(adapter_error(
            "select",
            "select requires condition, selected, and fallback operands",
        ));
    };
    let (condition, condition_type) = value_operand(condition_name, values)?;
    let (selected, selected_type) = value_operand(selected_name, values)?;
    let (fallback, fallback_type) = value_operand(fallback_name, values)?;
    if condition_type != NativeType::Bool {
        return Err(adapter_error("select", "select condition must be Bool"));
    }
    if selected_type != result_type || fallback_type != result_type {
        return Err(adapter_error(
            "select",
            "select branches must match the declared result type",
        ));
    }
    Ok(NativeExpr::If {
        clauses: vec![(condition, selected), (NativeExpr::Bool(true), fallback)],
    })
}

pub(super) fn binary_expression(
    instruction: &IrInstruction,
    operator: NativeBinaryOperator,
    result_type: NativeType,
    values: &ValueCatalog,
) -> NativeIrResult<NativeExpr> {
    let (left_name, right_name) = two_operands(instruction)?;
    let (left, left_type) = value_operand(left_name, values)?;
    let (right, right_type) = value_operand(right_name, values)?;
    if left_type != right_type {
        return Err(adapter_error(
            "binary",
            format!(
                "operands of `{}` have different native types",
                instruction.opcode
            ),
        ));
    }
    let comparison = matches!(
        operator,
        NativeBinaryOperator::Equal
            | NativeBinaryOperator::NotEqual
            | NativeBinaryOperator::LessThan
            | NativeBinaryOperator::LessThanOrEqual
            | NativeBinaryOperator::GreaterThan
            | NativeBinaryOperator::GreaterThanOrEqual
    );
    if comparison && result_type != NativeType::Bool {
        return Err(adapter_error(
            "binary",
            format!("comparison `{}` must produce Bool", instruction.opcode),
        ));
    }
    let equality = matches!(
        operator,
        NativeBinaryOperator::Equal | NativeBinaryOperator::NotEqual
    );
    let managed_semantic = match left_type {
        NativeType::ManagedRef(semantic) => Some(semantic),
        NativeType::StringRef => Some(managed_string_semantic_id()),
        NativeType::BytesRef => Some(managed_bytes_semantic_id()),
        NativeType::BinaryRef => Some(managed_binary_semantic_id()),
        _ => None,
    };
    if equality {
        if let Some(semantic) = managed_semantic {
            let expression = NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_managed_value_equal_operation(semantic)),
                args: vec![left, right],
            };
            return Ok(if operator == NativeBinaryOperator::NotEqual {
                NativeExpr::Not(Box::new(expression))
            } else {
                expression
            });
        }
    }
    if !comparison && result_type != left_type {
        return Err(adapter_error(
            "binary",
            format!(
                "arithmetic `{}` changes its operand type",
                instruction.opcode
            ),
        ));
    }
    if operator == NativeBinaryOperator::Add && left_type == NativeType::StringRef {
        return Ok(NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_string_append_operation()),
            args: vec![left, right],
        });
    }
    let boolean_operator = left_type == NativeType::Bool
        && matches!(
            operator,
            NativeBinaryOperator::BitAnd | NativeBinaryOperator::BitOr
        );
    let scalar_equality = equality && matches!(left_type, NativeType::Bool | NativeType::Atom);
    if !matches!(left_type, NativeType::Int | NativeType::Float)
        && !boolean_operator
        && !scalar_equality
    {
        return Err(adapter_error(
            "binary",
            format!(
                "opcode `{}` has unsupported native operands",
                instruction.opcode
            ),
        ));
    }
    Ok(NativeExpr::Binary {
        operator,
        operand_type: left_type,
        left: Box::new(left),
        right: Box::new(right),
    })
}

pub(super) fn local_call(
    instruction: &IrInstruction,
    module_name: &str,
    result_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    let (callee, arguments) = instruction
        .operands
        .split_first()
        .ok_or_else(|| adapter_error("call", "local call has no callable identity"))?;
    if callee == "[" && arguments.is_empty() {
        let (expression, constructor_type) = empty_collection_call(instruction, values)?;
        if constructor_type != result_type {
            return Err(adapter_error(
                "collection_construct",
                "empty collection constructor disagrees with its declared result type",
            ));
        }
        return Ok(expression);
    }
    invoke_call(
        module_name,
        callee,
        arguments,
        result_type,
        values,
        functions,
    )
}

pub(super) fn empty_collection_call(
    instruction: &IrInstruction,
    values: &ValueCatalog,
) -> NativeIrResult<(NativeExpr, NativeType)> {
    let constructor = instruction
        .type_name
        .split_once('[')
        .map_or(instruction.type_name.as_str(), |(name, _)| name)
        .trim()
        .rsplit('.')
        .next()
        .unwrap_or_default();
    match constructor {
        "List" => {
            let result_type = native_type(&instruction.type_name)?;
            let expression = super::super::self_host_managed_layouts::collection_expr(
                "put-list",
                &instruction.type_name,
                Vec::new(),
            )?
            .ok_or_else(|| {
                adapter_error(
                    "collection_construct",
                    "empty List constructor has no managed lowering",
                )
            })?;
            Ok((expression, result_type))
        }
        "Map" => {
            let mut empty = instruction.clone();
            empty.opcode = "put-map".to_owned();
            empty.operands.clear();
            empty.operand_types.clear();
            map_construct_expr(&empty, values)
        }
        _ => Err(adapter_error(
            "collection_construct",
            format!(
                "zero-argument `[` constructor requires List or Map result type, found `{}`",
                instruction.type_name
            ),
        )),
    }
}

pub(super) fn invoke_call(
    module_name: &str,
    callee: &str,
    arguments: &[String],
    result_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    let target = functions
        .get(&(module_name.to_owned(), callee.to_owned(), arguments.len()))
        .ok_or_else(|| {
            adapter_error(
                "call",
                format!(
                    "local callable `{callee}/{}` is not in this ABI module",
                    arguments.len()
                ),
            )
        })?;
    if target.result != result_type {
        return Err(adapter_error(
            "call",
            format!(
                "local call `{callee}/{}` has the wrong result type",
                arguments.len()
            ),
        ));
    }
    let typed_args = arguments
        .iter()
        .map(|argument| value_operand(argument, values))
        .collect::<Result<Vec<_>, _>>()?;
    let actual_parameters = typed_args
        .iter()
        .map(|(_, value_type)| *value_type)
        .collect::<Vec<_>>();
    if actual_parameters != target.parameters {
        return Err(adapter_error(
            "call",
            format!(
                "local call `{callee}/{}` has incompatible arguments: expected {:?}, found {:?}",
                arguments.len(),
                target.parameters,
                actual_parameters,
            ),
        ));
    }
    Ok(NativeExpr::Call {
        function: target.index,
        args: typed_args
            .into_iter()
            .map(|(expression, _)| expression)
            .collect(),
    })
}

pub(super) fn imported_call(
    instruction: &IrInstruction,
    current_module: &str,
    result_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    match instruction.operands.as_slice() {
        [module_name, callee, arguments @ ..] => {
            if crate::compiler::native_ir::standard_abi::bytes(module_name) && callee == "from_list"
            {
                return bytes_from_list_call(instruction, arguments, result_type, values);
            }
            if crate::compiler::native_ir::standard_abi::map(module_name) && callee == "to_map" {
                return map_from_entry_list_call(instruction, arguments, result_type, values);
            }
            if callee == "new"
                && arguments.is_empty()
                && (crate::compiler::native_ir::standard_abi::list(module_name)
                    || crate::compiler::native_ir::standard_abi::map(module_name))
            {
                let (expression, constructor_type) = empty_collection_call(instruction, values)?;
                if constructor_type != result_type {
                    return Err(adapter_error(
                        "collection_construct",
                        "empty imported collection constructor disagrees with its declared result type",
                    ));
                }
                return Ok(expression);
            }
            let module_name = resolve_import_module(
                module_name,
                current_module,
                callee,
                arguments,
                result_type,
                values,
                functions,
            )?;
            invoke_call(
                &module_name,
                callee,
                arguments,
                result_type,
                values,
                functions,
            )
        }
        _ => Err(adapter_error(
            "call",
            "imported call has no module or callable identity",
        )),
    }
}

pub(super) fn bytes_from_list_call(
    instruction: &IrInstruction,
    arguments: &[String],
    result_type: NativeType,
    values: &ValueCatalog,
) -> NativeIrResult<NativeExpr> {
    let [values_name] = arguments else {
        return Err(adapter_error(
            "bytes_from_list",
            format!(
                "Bytes.from_list requires one list argument, found {}",
                arguments.len()
            ),
        ));
    };
    if result_type != NativeType::BytesRef {
        return Err(adapter_error(
            "bytes_from_list",
            "Bytes.from_list result is not Bytes",
        ));
    }
    let declared_type = instruction
        .operand_types
        .get(instruction.operands.len() - arguments.len())
        .and_then(Option::as_deref)
        .ok_or_else(|| {
            adapter_error(
                "bytes_from_list",
                "Bytes.from_list argument has no declared type",
            )
        })
        .and_then(native_type)?;
    let NativeType::ManagedRef(list_semantic) = declared_type else {
        return Err(adapter_error(
            "bytes_from_list",
            "Bytes.from_list declared argument is not a managed List",
        ));
    };
    let (values, values_type) = value_operand(values_name, values)?;
    let values = if values_type == declared_type {
        values
    } else if values_type == native_type("List[Never]")? {
        NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_list_from_elements_operation(list_semantic)),
            args: Vec::new(),
        }
    } else {
        return Err(adapter_error(
            "bytes_from_list",
            "Bytes.from_list argument disagrees with its declared List type",
        ));
    };
    Ok(NativeExpr::ManagedOperation {
        encoded: Arc::from(encode_bytes_from_list_operation(list_semantic)),
        args: vec![values],
    })
}

fn map_from_entry_list_call(
    instruction: &IrInstruction,
    arguments: &[String],
    result_type: NativeType,
    values: &ValueCatalog,
) -> NativeIrResult<NativeExpr> {
    let [entries_name] = arguments else {
        return Err(adapter_error(
            "map_from_entries",
            format!(
                "Map.to_map requires one entry-list argument, found {}",
                arguments.len()
            ),
        ));
    };
    map_type_arguments(&instruction.type_name)?;
    let NativeType::ManagedRef(map_semantic) = result_type else {
        return Err(adapter_error(
            "map_from_entries",
            "Map.to_map result is not a managed Map",
        ));
    };
    let (entries, entries_type) = value_operand(entries_name, values)?;
    let declared_entries = instruction
        .operand_types
        .last()
        .and_then(Option::as_deref)
        .ok_or_else(|| {
            adapter_error(
                "map_from_entries",
                "Map.to_map entry list has no declared type",
            )
        })?;
    if native_type(declared_entries)? != entries_type {
        return Err(adapter_error(
            "map_from_entries",
            "Map.to_map entry-list type disagrees with its SSA producer",
        ));
    }
    let source = declared_entries.trim();
    let opening = source.find('[').ok_or_else(|| {
        adapter_error(
            "map_from_entries",
            format!("Map.to_map argument `{source}` is not a List type"),
        )
    })?;
    if !crate::compiler::native_ir::standard_abi::list(source[..opening].trim())
        || !source.ends_with(']')
    {
        return Err(adapter_error(
            "map_from_entries",
            format!("Map.to_map argument `{source}` is not a List type"),
        ));
    }
    let pair_name = source[opening + 1..source.len() - 1].trim();
    let NativeType::ManagedRef(list_semantic) = entries_type else {
        return Err(adapter_error(
            "map_from_entries",
            "Map.to_map entry list is not a managed List",
        ));
    };
    let NativeType::ManagedRef(pair_semantic) = native_type(pair_name)? else {
        return Err(adapter_error(
            "map_from_entries",
            format!("Map.to_map element `{pair_name}` is not a managed key/value pair"),
        ));
    };
    Ok(NativeExpr::ManagedOperation {
        encoded: Arc::from(encode_map_from_entry_list_operation(
            map_semantic,
            list_semantic,
            pair_semantic,
        )),
        args: vec![entries],
    })
}

pub(super) fn local_mutable_call(
    instruction: &IrInstruction,
    module_name: &str,
    result_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    match instruction.operands.as_slice() {
        [callee, _place, arguments @ ..] => invoke_mutable_call(
            module_name,
            callee,
            arguments,
            result_type,
            values,
            functions,
        ),
        _ => Err(adapter_error(
            "call",
            "mutable receiver call has no callable, place, or receiver operand",
        )),
    }
}

pub(super) fn imported_mutable_call(
    instruction: &IrInstruction,
    current_module: &str,
    result_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    match instruction.operands.as_slice() {
        [module_name, callee, _place, arguments @ ..] => {
            let module_name = resolve_import_mutable_module(
                module_name,
                current_module,
                callee,
                arguments,
                result_type,
                values,
                functions,
            )?;
            invoke_mutable_call(
                &module_name,
                callee,
                arguments,
                result_type,
                values,
                functions,
            )
        }
        _ => Err(adapter_error(
            "call",
            "imported mutable call has no module, callable, place, or receiver operand",
        )),
    }
}

fn invoke_mutable_call(
    module_name: &str,
    callee: &str,
    arguments: &[String],
    receiver_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<NativeExpr> {
    let target = functions
        .get(&(module_name.to_owned(), callee.to_owned(), arguments.len()))
        .ok_or_else(|| {
            adapter_error(
                "call",
                format!(
                    "local callable `{callee}/{}` is not in this ABI module",
                    arguments.len()
                ),
            )
        })?;
    if target.result == receiver_type {
        return invoke_call(
            module_name,
            callee,
            arguments,
            receiver_type,
            values,
            functions,
        );
    }
    if target.result != NativeType::Unit {
        return Err(adapter_error(
            "call",
            format!(
                "mutable call `{callee}/{}` returns neither its receiver nor Unit",
                arguments.len()
            ),
        ));
    }
    let receiver_name = arguments.first().ok_or_else(|| {
        adapter_error(
            "call",
            format!("mutable call `{callee}/0` has no receiver argument"),
        )
    })?;
    let (receiver, actual_receiver_type) = value_operand(receiver_name, values)?;
    if actual_receiver_type != receiver_type {
        return Err(adapter_error(
            "call",
            format!(
                "mutable call `{callee}/{}` continuation does not preserve its receiver type",
                arguments.len()
            ),
        ));
    }
    let command = invoke_call(
        module_name,
        callee,
        arguments,
        NativeType::Unit,
        values,
        functions,
    )?;
    Ok(NativeExpr::Let {
        bindings: vec![command],
        body: Box::new(receiver),
    })
}

fn resolve_import_mutable_module(
    requested_module: &str,
    current_module: &str,
    callee: &str,
    arguments: &[String],
    receiver_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<String> {
    let argument_types = arguments
        .iter()
        .map(|argument| value_operand(argument, values).map(|(_, value_type)| value_type))
        .collect::<Result<Vec<_>, _>>()?;
    let matches_signature = |target: &LocalFunction| {
        (target.result == receiver_type || target.result == NativeType::Unit)
            && target.parameters == argument_types
    };
    if !requested_module.is_empty()
        && functions
            .get(&(
                requested_module.to_owned(),
                callee.to_owned(),
                arguments.len(),
            ))
            .is_some_and(matches_signature)
    {
        return Ok(requested_module.to_owned());
    }
    if requested_module.is_empty()
        && functions
            .get(&(
                current_module.to_owned(),
                callee.to_owned(),
                arguments.len(),
            ))
            .is_some_and(matches_signature)
    {
        return Ok(current_module.to_owned());
    }
    let mut candidates = functions
        .iter()
        .filter(|((module, name, arity), target)| {
            import_module_matches(module, requested_module)
                && name == callee
                && *arity == arguments.len()
                && matches_signature(target)
        })
        .map(|((module, _, _), _)| module)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates = functions
            .iter()
            .filter(|((_module, name, arity), target)| {
                name == callee && *arity == arguments.len() && matches_signature(target)
            })
            .map(|((module, _, _), _)| module)
            .collect();
    }
    match candidates.as_slice() {
        [module] => Ok((*module).clone()),
        [] => Err(adapter_error(
            "call",
            format!(
                "mutable callable `{callee}/{}` has no signature-compatible owner",
                arguments.len()
            ),
        )),
        _ => Err(adapter_error(
            "call",
            format!(
                "mutable callable `{callee}/{}` has ambiguous signature-compatible owners: {}",
                arguments.len(),
                candidates
                    .into_iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

fn resolve_import_module(
    requested_module: &str,
    current_module: &str,
    callee: &str,
    arguments: &[String],
    result_type: NativeType,
    values: &ValueCatalog,
    functions: &FunctionCatalog,
) -> NativeIrResult<String> {
    let argument_types = arguments
        .iter()
        .map(|argument| value_operand(argument, values).map(|(_, value_type)| value_type))
        .collect::<Result<Vec<_>, _>>()?;
    let matches_signature = |target: &LocalFunction| {
        target.result == result_type && target.parameters == argument_types
    };
    if !requested_module.is_empty()
        && functions
            .get(&(
                requested_module.to_owned(),
                callee.to_owned(),
                arguments.len(),
            ))
            .is_some_and(matches_signature)
    {
        return Ok(requested_module.to_owned());
    }
    if requested_module.is_empty()
        && functions
            .get(&(
                current_module.to_owned(),
                callee.to_owned(),
                arguments.len(),
            ))
            .is_some_and(matches_signature)
    {
        return Ok(current_module.to_owned());
    }
    let mut candidates = functions
        .iter()
        .filter(|((module, name, arity), target)| {
            import_module_matches(module, requested_module)
                && name == callee
                && *arity == arguments.len()
                && matches_signature(target)
        })
        .map(|((module, _, _), _)| module)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates = functions
            .iter()
            .filter(|((_module, name, arity), target)| {
                name == callee && *arity == arguments.len() && matches_signature(target)
            })
            .map(|((module, _, _), _)| module)
            .collect::<Vec<_>>();
    }
    match candidates.as_slice() {
        [module] => Ok((*module).clone()),
        [] => {
            let available = functions
                .iter()
                .filter(|((_module, name, arity), _target)| {
                    name == callee && *arity == arguments.len()
                })
                .map(|((module, _, _), target)| {
                    format!("{module}({:?}) -> {:?}", target.parameters, target.result)
                })
                .collect::<Vec<_>>()
                .join(", ");
            Err(adapter_error(
                "call",
                format!(
                    "callable `{callee}/{}` has no signature-compatible owner for ({argument_types:?}) -> {result_type:?}; available: {available}",
                    arguments.len()
                ),
            ))
        }
        _ => Err(adapter_error(
            "call",
            format!(
                "callable `{callee}/{}` has ambiguous signature-compatible owners: {}",
                arguments.len(),
                candidates
                    .into_iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

fn import_module_matches(module: &str, requested_module: &str) -> bool {
    requested_module.is_empty()
        || module == requested_module
        || module.rsplit('.').next() == Some(requested_module)
}

#[path = "expressions/call_values.rs"]
mod call_values;
pub(super) use call_values::*;
