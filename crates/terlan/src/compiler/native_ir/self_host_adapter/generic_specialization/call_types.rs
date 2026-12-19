use super::*;

pub(super) fn projection_layouts(
    envelopes: &[BackendEnvelope],
) -> BTreeMap<String, ProjectionLayout> {
    envelopes
        .iter()
        .flat_map(|envelope| envelope.module.structs.iter())
        .map(|layout| {
            let field_order = layout
                .fields
                .iter()
                .map(|field| field.name().to_owned())
                .collect();
            let fields = layout
                .fields
                .iter()
                .filter_map(|field| match field {
                    IrStructField::Typed { name, type_name } => {
                        Some((name.clone(), type_name.clone()))
                    }
                    IrStructField::Legacy(_) => None,
                })
                .collect();
            (
                layout.name.clone(),
                ProjectionLayout {
                    type_parameters: layout.type_parameters.clone(),
                    field_order,
                    fields,
                },
            )
        })
        .collect()
}

pub(super) fn callable_signatures(
    envelopes: &[BackendEnvelope],
) -> HashMap<FunctionIdentity, CallableSignature> {
    envelopes
        .iter()
        .flat_map(|envelope| {
            envelope.module.functions.iter().map(|function| {
                (
                    (
                        envelope.module.name.clone(),
                        function.name.clone(),
                        function.arity,
                    ),
                    CallableSignature {
                        type_parameters: function.type_parameters.clone(),
                        parameters: function
                            .parameters
                            .iter()
                            .map(|parameter| parameter.type_name.clone())
                            .collect(),
                        result: function.return_type.clone(),
                    },
                )
            })
        })
        .collect()
}

pub(super) fn call_identity<'a>(
    instruction: &'a IrInstruction,
    current_module: &str,
) -> Option<(FunctionIdentity, usize, &'a [String])> {
    match instruction.opcode.as_str() {
        "call-local" => {
            let (callee, arguments) = instruction.operands.split_first()?;
            Some((
                (current_module.to_owned(), callee.clone(), arguments.len()),
                1,
                arguments,
            ))
        }
        "call-import" => {
            let [module, callee, arguments @ ..] = instruction.operands.as_slice() else {
                return None;
            };
            Some((
                (module.clone(), callee.clone(), arguments.len()),
                2,
                arguments,
            ))
        }
        "call-local-mut-receiver" => {
            let [callee, _place, arguments @ ..] = instruction.operands.as_slice() else {
                return None;
            };
            Some((
                (current_module.to_owned(), callee.clone(), arguments.len()),
                2,
                arguments,
            ))
        }
        "call-import-mut-receiver" => {
            let [module, callee, _place, arguments @ ..] = instruction.operands.as_slice() else {
                return None;
            };
            Some((
                (module.clone(), callee.clone(), arguments.len()),
                3,
                arguments,
            ))
        }
        _ => None,
    }
}

pub(super) fn repair_declared_call_type(
    instruction: &mut IrInstruction,
    current_module: &str,
    signatures: &HashMap<FunctionIdentity, CallableSignature>,
    known_nominals: &BTreeSet<String>,
    corrected: &mut HashMap<String, String>,
) -> NativeIrResult<bool> {
    let Some((identity, argument_offset, _arguments)) = call_identity(instruction, current_module)
    else {
        return Ok(false);
    };
    if crate::compiler::native_ir::standard_abi::bytes(&identity.0) && identity.1 == "from_list" {
        return Ok(false);
    }
    let identity = if identity.0.is_empty() {
        let local = (current_module.to_owned(), identity.1.clone(), identity.2);
        if signatures.contains_key(&local) {
            local
        } else {
            identity
        }
    } else {
        identity
    };
    let Some(signature) = signatures.get(&identity) else {
        return Ok(false);
    };
    let substitutions = if signature.type_parameters.is_empty() {
        BTreeMap::new()
    } else {
        let mut substitutions = BTreeMap::new();
        let expected_result = instruction
            .result
            .as_ref()
            .and_then(|result| corrected.get(result))
            .unwrap_or(&instruction.type_name);
        if crate::compiler::native_ir::self_host_managed_layouts::closed_type_with_nominals(
            expected_result,
            known_nominals,
        )
        .map_err(|error| adapter_cause("projection-repair", error))?
            && crate::compiler::native_ir::self_host_managed_layouts::unify_type(
                &signature.result,
                expected_result,
                &signature.type_parameters,
                &mut substitutions,
            )
            .is_err()
        {
            substitutions.clear();
        }
        for (index, parameter_type) in signature.parameters.iter().enumerate() {
            let Some(actual) = instruction
                .operand_types
                .get(argument_offset + index)
                .and_then(Option::as_ref)
            else {
                continue;
            };
            let _ = crate::compiler::native_ir::self_host_managed_layouts::unify_type(
                parameter_type,
                actual,
                &signature.type_parameters,
                &mut substitutions,
            );
        }
        if signature
            .type_parameters
            .iter()
            .any(|parameter| !substitutions.contains_key(parameter))
        {
            return Ok(false);
        }
        substitutions
    };
    let result_template = if matches!(
        instruction.opcode.as_str(),
        "call-local-mut-receiver" | "call-import-mut-receiver"
    ) {
        signature.parameters.first().ok_or_else(|| {
            adapter_error(
                "projection-repair",
                format!(
                    "mutable callable `{}/{}` has no receiver parameter",
                    identity.1, identity.2
                ),
            )
        })?
    } else {
        &signature.result
    };
    let result_type = substitute_type(result_template, &substitutions)?;
    let parameter_types = signature
        .parameters
        .iter()
        .map(|parameter| substitute_type(parameter, &substitutions))
        .collect::<Result<Vec<_>, _>>()?;
    let mut changed = false;
    if instruction.type_name != result_type {
        instruction.type_name = result_type;
        changed = true;
    }
    for (index, parameter_type) in parameter_types.iter().enumerate() {
        if let Some(slot) = instruction.operand_types.get_mut(argument_offset + index) {
            if slot.as_ref() != Some(parameter_type) {
                *slot = Some(parameter_type.clone());
                changed = true;
            }
        }
        if let Some(operand) = instruction.operands.get(argument_offset + index) {
            if corrected.get(operand) != Some(parameter_type) {
                corrected.insert(operand.clone(), parameter_type.clone());
                changed = true;
            }
        }
    }
    Ok(changed)
}

pub(super) fn repair_operator_type(instruction: &mut IrInstruction) -> bool {
    if matches!(instruction.opcode.as_str(), "neg-small" | "unary--") {
        let Some(operand_type) = instruction
            .operand_types
            .first()
            .and_then(Option::as_ref)
            .filter(|type_name| matches!(type_name.as_str(), "Int" | "Float"))
            .cloned()
        else {
            return false;
        };
        if instruction.type_name != operand_type {
            instruction.type_name = operand_type;
            return true;
        }
        return false;
    }
    if matches!(instruction.opcode.as_str(), "unary-not" | "unary-!") {
        let mut changed = false;
        if instruction.type_name != "Bool" {
            instruction.type_name = "Bool".to_owned();
            changed = true;
        }
        if let Some(operand_type) = instruction.operand_types.first_mut() {
            if operand_type.as_deref() != Some("Bool") {
                *operand_type = Some("Bool".to_owned());
                changed = true;
            }
        }
        return changed;
    }
    if matches!(instruction.opcode.as_str(), "binary-and" | "binary-or") {
        let mut changed = false;
        if instruction.type_name != "Bool" {
            instruction.type_name = "Bool".to_owned();
            changed = true;
        }
        for operand_type in instruction.operand_types.iter_mut().take(2) {
            if operand_type.as_deref() != Some("Bool") {
                *operand_type = Some("Bool".to_owned());
                changed = true;
            }
        }
        return changed;
    }
    let comparison = matches!(
        instruction.opcode.as_str(),
        "equal"
            | "equal-exact"
            | "binary-=="
            | "not-equal-exact"
            | "binary-!="
            | "less-small"
            | "binary-<"
            | "less-equal-small"
            | "binary-<="
            | "greater-small"
            | "binary->"
            | "greater-equal-small"
            | "binary->="
    );
    if comparison {
        if matches!(
            instruction.opcode.as_str(),
            "equal" | "equal-exact" | "binary-==" | "not-equal-exact" | "binary-!="
        ) {
            let left = instruction
                .operand_types
                .first()
                .and_then(Option::as_ref)
                .cloned();
            let right = instruction
                .operand_types
                .get(1)
                .and_then(Option::as_ref)
                .cloned();
            match (left, right) {
                (Some(left), Some(right)) if left == "List" && right.starts_with("List[") => {
                    instruction.operand_types[0] = Some(right);
                }
                (Some(left), Some(right)) if right == "List" && left.starts_with("List[") => {
                    instruction.operand_types[1] = Some(left);
                }
                _ => {}
            }
        }
        if instruction.type_name != "Bool" {
            instruction.type_name = "Bool".to_owned();
            return true;
        }
        return false;
    }
    let arithmetic = matches!(
        instruction.opcode.as_str(),
        "add-small"
            | "binary-+"
            | "subtract-small"
            | "sub-small"
            | "binary--"
            | "multiply-small"
            | "mul-small"
            | "binary-*"
            | "divide-small"
            | "div-small"
            | "binary-/"
            | "remainder-small"
            | "rem-small"
            | "binary-%"
    );
    if arithmetic {
        if let (Some(Some(left)), Some(Some(right))) = (
            instruction.operand_types.first(),
            instruction.operand_types.get(1),
        ) {
            if left == right && &instruction.type_name != left {
                instruction.type_name.clone_from(left);
                return true;
            }
        }
    }
    false
}

pub(super) fn primitive_literal_type(literal: &str) -> Option<&'static str> {
    if literal.starts_with('"') && literal.ends_with('"') {
        Some("String")
    } else if matches!(literal, "true" | "false") {
        Some("Bool")
    } else if literal == "Unit" {
        Some("Unit")
    } else if literal.parse::<i64>().is_ok() {
        Some("Int")
    } else if (literal.contains('.') || literal.contains('e') || literal.contains('E'))
        && literal.parse::<f64>().is_ok()
    {
        Some("Float")
    } else {
        None
    }
}

pub(super) fn repair_literal_type(instruction: &mut IrInstruction) -> bool {
    if instruction.opcode != "load-literal" || instruction.operands.len() != 1 {
        return false;
    }
    let primitive = primitive_literal_type(&instruction.operands[0]);
    let Some(primitive) = primitive else {
        return false;
    };
    let mut changed = false;
    if instruction.type_name != primitive {
        instruction.type_name = primitive.to_owned();
        changed = true;
    }
    if let Some(operand_type) = instruction.operand_types.first_mut() {
        if operand_type.as_deref() != Some(primitive) {
            *operand_type = Some(primitive.to_owned());
            changed = true;
        }
    }
    changed
}

pub(super) fn repair_symbolic_equality_type(
    instruction: &mut IrInstruction,
    corrected: &mut HashMap<String, String>,
    symbolic_literals: &HashSet<String>,
) -> bool {
    if !matches!(
        instruction.opcode.as_str(),
        "equal" | "equal-exact" | "binary-==" | "not-equal-exact" | "binary-!="
    ) || instruction.operands.len() < 2
        || instruction.operand_types.len() < 2
    {
        return false;
    }
    let left = instruction.operand_types[0].clone();
    let right = instruction.operand_types[1].clone();
    let replacement = match (left.as_deref(), right.as_deref()) {
        (Some(left), Some(right))
            if left != right && symbolic_literals.contains(&instruction.operands[0]) =>
        {
            Some((0, right.to_owned()))
        }
        (Some(left), Some(right))
            if left != right && symbolic_literals.contains(&instruction.operands[1]) =>
        {
            Some((1, left.to_owned()))
        }
        _ => None,
    };
    let Some((index, type_name)) = replacement else {
        return false;
    };
    instruction.operand_types[index] = Some(type_name.clone());
    corrected.insert(instruction.operands[index].clone(), type_name);
    true
}

pub(super) fn repair_equality_projection_type(
    instruction: &mut IrInstruction,
    corrected: &mut HashMap<String, String>,
    known_nominals: &BTreeSet<String>,
) -> NativeIrResult<bool> {
    if !matches!(
        instruction.opcode.as_str(),
        "equal" | "equal-exact" | "binary-==" | "not-equal-exact" | "binary-!="
    ) || instruction.operands.len() < 2
        || instruction.operand_types.len() < 2
    {
        return Ok(false);
    }
    let Some(left) = instruction.operand_types[0].clone() else {
        return Ok(false);
    };
    let Some(right) = instruction.operand_types[1].clone() else {
        return Ok(false);
    };
    let replacement = if projected_type_refines_to(&left, &right, known_nominals)? {
        Some((0, right))
    } else if projected_type_refines_to(&right, &left, known_nominals)? {
        Some((1, left))
    } else {
        None
    };
    let Some((index, concrete)) = replacement else {
        return Ok(false);
    };
    instruction.operand_types[index] = Some(concrete.clone());
    corrected.insert(instruction.operands[index].clone(), concrete);
    Ok(true)
}

pub(super) fn repair_select_type(
    instruction: &mut IrInstruction,
    corrected: &mut HashMap<String, String>,
) -> bool {
    if instruction.opcode != "select"
        || instruction.operands.len() != 3
        || instruction.operand_types.len() != 3
    {
        return false;
    }
    let mut changed = false;
    if instruction.operand_types[0].as_deref() != Some("Bool") {
        instruction.operand_types[0] = Some("Bool".to_owned());
        changed = true;
    }
    if corrected.get(&instruction.operands[0]).map(String::as_str) != Some("Bool") {
        corrected.insert(instruction.operands[0].clone(), "Bool".to_owned());
        changed = true;
    }
    let selected = instruction.operand_types[1].clone();
    let fallback = instruction.operand_types[2].clone();
    if let (Some(selected), Some(fallback)) = (selected, fallback) {
        if selected == fallback && instruction.type_name != selected {
            instruction.type_name = selected;
            changed = true;
        }
    }
    changed
}

pub(super) fn repair_record_access_order(instruction: &mut IrInstruction) -> bool {
    if instruction.opcode != "get-map-elements"
        || instruction.operands.len() != 2
        || instruction.operand_types.len() != 2
        || instruction.operand_types[0].is_none()
        || instruction.operand_types[1].is_some()
    {
        return false;
    }
    instruction.operands.swap(0, 1);
    instruction.operand_types.swap(0, 1);
    true
}
