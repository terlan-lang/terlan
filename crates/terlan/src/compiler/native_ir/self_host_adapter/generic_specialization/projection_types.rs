use super::call_types::*;
use super::*;

pub(super) fn repair_record_constructor(
    instruction: &mut IrInstruction,
    layouts: &BTreeMap<String, ProjectionLayout>,
    corrected: &mut HashMap<String, String>,
) -> Result<bool, String> {
    if instruction.opcode != "put-variant" {
        return Ok(false);
    }
    let constructor = instruction
        .type_name
        .split_once('[')
        .map_or(instruction.type_name.as_str(), |(name, _)| name)
        .trim();
    let Some(layout) = layouts.get(constructor) else {
        return Ok(false);
    };
    let payloads = instruction
        .operands
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>();
    let mut payload_types = instruction
        .operand_types
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>();
    if payloads.len() != layout.field_order.len() || payload_types.len() != payloads.len() {
        return Ok(false);
    }
    for (index, field) in layout.field_order.iter().enumerate() {
        let Some(field_type) = projected_field_type(layouts, &instruction.type_name, field)? else {
            continue;
        };
        payload_types[index] = Some(field_type.clone());
        corrected.insert(payloads[index].clone(), field_type);
    }
    instruction.opcode = "put-struct".to_owned();
    instruction.operands = layout
        .field_order
        .iter()
        .cloned()
        .zip(payloads)
        .flat_map(|(field, value)| [field, value])
        .collect();
    instruction.operand_types = payload_types
        .into_iter()
        .flat_map(|value_type| [Some("String".to_owned()), value_type])
        .collect();
    Ok(true)
}

pub(super) fn repair_struct_constructor_fields(
    instruction: &mut IrInstruction,
    layouts: &BTreeMap<String, ProjectionLayout>,
    corrected: &mut HashMap<String, String>,
) -> Result<bool, String> {
    if instruction.opcode != "put-struct"
        || !instruction.operands.len().is_multiple_of(2)
        || instruction.operand_types.len() != instruction.operands.len()
    {
        return Ok(false);
    }
    let constructor = instruction
        .type_name
        .split_once('[')
        .map_or(instruction.type_name.as_str(), |(name, _)| name)
        .trim();
    if !layouts.contains_key(constructor) {
        return Ok(false);
    }
    let mut changed = false;
    for index in (0..instruction.operands.len()).step_by(2) {
        let field = &instruction.operands[index];
        let Some(field_type) = projected_field_type(layouts, &instruction.type_name, field)? else {
            continue;
        };
        if instruction.operand_types[index].as_deref() != Some("String") {
            instruction.operand_types[index] = Some("String".to_owned());
            changed = true;
        }
        let value_index = index + 1;
        if instruction.operand_types[value_index].as_ref() != Some(&field_type) {
            instruction.operand_types[value_index] = Some(field_type.clone());
            changed = true;
        }
        let value = &instruction.operands[value_index];
        if corrected.get(value) != Some(&field_type) {
            corrected.insert(value.clone(), field_type);
            changed = true;
        }
    }
    Ok(changed)
}

pub(super) fn repair_variant_constructor(
    instruction: &mut IrInstruction,
    variants: Option<&crate::self_host_variant_ir::VariantCatalog>,
    corrected: &mut HashMap<String, String>,
) -> bool {
    let Some(catalog) = variants else {
        return false;
    };
    if instruction.opcode != "put-variant" {
        return false;
    }
    let Some(constructor) = instruction.operands.first() else {
        return false;
    };
    let result_type = instruction
        .result
        .as_ref()
        .and_then(|result| corrected.get(result))
        .unwrap_or(&instruction.type_name)
        .clone();
    let Ok(descriptor) =
        crate::self_host_variant_adapter::resolve_construction(catalog, constructor, &result_type)
    else {
        return false;
    };
    if descriptor.payload_types.len() + 1 != instruction.operands.len()
        || instruction.operand_types.len() != instruction.operands.len()
    {
        return false;
    }
    let mut changed = false;
    for (index, payload_type) in descriptor.payload_types.iter().enumerate() {
        let Some(payload_type) = payload_type else {
            continue;
        };
        let operand_index = index + 1;
        if instruction.operand_types[operand_index].as_ref() != Some(payload_type) {
            instruction.operand_types[operand_index] = Some(payload_type.clone());
            changed = true;
        }
        let operand = &instruction.operands[operand_index];
        if corrected.get(operand) != Some(payload_type) {
            corrected.insert(operand.clone(), payload_type.clone());
            changed = true;
        }
    }
    if instruction.type_name != result_type {
        instruction.type_name = result_type.clone();
        changed = true;
    }
    if let Some(result) = &instruction.result {
        if corrected.get(result) != Some(&result_type) {
            corrected.insert(result.clone(), result_type);
            changed = true;
        }
    }
    changed
}

pub(super) fn repair_list_constructor(
    instruction: &mut IrInstruction,
    corrected: &mut HashMap<String, String>,
) -> bool {
    let expected_result = instruction
        .result
        .as_ref()
        .and_then(|result| corrected.get(result))
        .filter(|type_name| type_name.starts_with("List["))
        .cloned();
    let concrete = if instruction.opcode == "put-list-cons" {
        instruction
            .operand_types
            .get(1)
            .and_then(Option::as_ref)
            .filter(|type_name| type_name.starts_with("List["))
            .cloned()
    } else if instruction.opcode == "put-list"
        || (instruction.opcode == "call-local"
            && instruction.operands.len() == 1
            && instruction.operands[0] == "[")
    {
        if instruction.operands.is_empty()
            || (instruction.opcode == "call-local" && instruction.operands[0] == "[")
        {
            expected_result.clone()
        } else {
            expected_result.clone().or_else(|| {
                let mut elements = instruction.operand_types.iter().filter_map(Option::as_ref);
                elements.next().and_then(|first| {
                    elements
                        .all(|candidate| candidate == first)
                        .then(|| format!("List[{first}]"))
                })
            })
        }
    } else {
        None
    };
    if let Some(concrete) = concrete {
        let mut changed = false;
        if instruction.type_name != concrete {
            instruction.type_name.clone_from(&concrete);
            changed = true;
        }
        if instruction.opcode == "put-list" {
            let element_type = concrete
                .strip_prefix("List[")
                .and_then(|value| value.strip_suffix(']'));
            if let Some(element_type) = element_type {
                for (operand, operand_type) in instruction
                    .operands
                    .iter()
                    .zip(&mut instruction.operand_types)
                {
                    let refinable = match operand_type.as_deref() {
                        None => true,
                        Some(actual) => {
                            actual == element_type || refines_bare_type(actual, element_type)
                        }
                    };
                    if !refinable {
                        continue;
                    }
                    if operand_type.as_deref() != Some(element_type) {
                        *operand_type = Some(element_type.to_owned());
                        changed = true;
                    }
                    if corrected.get(operand).map(String::as_str) != Some(element_type) {
                        corrected.insert(operand.clone(), element_type.to_owned());
                        changed = true;
                    }
                }
            }
        }
        if let Some(result) = &instruction.result {
            if corrected.get(result) != Some(&concrete) {
                corrected.insert(result.clone(), concrete);
                changed = true;
            }
        }
        return changed;
    }
    false
}

pub(super) fn repair_tuple_constructor(
    instruction: &mut IrInstruction,
    corrected: &mut HashMap<String, String>,
) -> bool {
    if instruction.opcode != "put-tuple"
        || instruction.operand_types.len() != instruction.operands.len()
        || instruction.operand_types.iter().any(Option::is_none)
    {
        return false;
    }
    let concrete = format!(
        "{{{}}}",
        instruction
            .operand_types
            .iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut changed = false;
    if instruction.type_name != concrete {
        instruction.type_name.clone_from(&concrete);
        changed = true;
    }
    if let Some(result) = &instruction.result {
        if corrected.get(result) != Some(&concrete) {
            corrected.insert(result.clone(), concrete);
            changed = true;
        }
    }
    changed
}

pub(super) fn is_value_operand(opcode: &str, index: usize) -> bool {
    match opcode {
        "load-literal" | "load-atom" => false,
        "call-local" => index > 0,
        "call-import" => index > 1,
        "call-local-mut-receiver" => index > 1,
        "call-import-mut-receiver" => index > 2,
        "make-closure" => index > 0,
        "get-map-elements" => index == 1,
        "update-struct-field" => matches!(index, 0 | 2),
        "put-struct" => index % 2 == 1,
        "put-variant" => index > 0,
        "get-tuple-element" => index == 0,
        "prepare-pattern" | "get-pattern-binding" | "pattern-matched" => index == 0,
        "phi" => index % 2 == 1,
        _ => true,
    }
}

pub(super) fn refines_bare_type(bare: &str, concrete: &str) -> bool {
    !bare.contains('[') && concrete.starts_with(&format!("{bare}["))
}

pub(super) fn projected_type_refines_to(
    projected: &str,
    concrete: &str,
    known_nominals: &BTreeSet<String>,
) -> Result<bool, String> {
    if projected == concrete {
        return Ok(false);
    }
    if refines_bare_type(projected, concrete) {
        return Ok(true);
    }
    if !crate::compiler::native_ir::self_host_managed_layouts::closed_type_with_nominals(
        concrete,
        known_nominals,
    )
    .map_err(|error| adapter_error("projection-repair", error.to_string()))?
    {
        return Ok(false);
    }
    let mut parameters = BTreeSet::new();
    crate::compiler::native_ir::self_host_managed_layouts::open_type_parameters_with_nominals(
        projected,
        known_nominals,
        &mut parameters,
    )
    .map_err(|error| adapter_error("projection-repair", error.to_string()))?;
    if parameters.is_empty() {
        return Ok(false);
    }
    let parameters = parameters.into_iter().collect::<Vec<_>>();
    let mut substitutions = BTreeMap::new();
    Ok(
        crate::compiler::native_ir::self_host_managed_layouts::unify_type(
            projected,
            concrete,
            &parameters,
            &mut substitutions,
        )
        .is_ok(),
    )
}

pub(super) fn repair_expected_result_type(
    instruction: &mut IrInstruction,
    corrected: &HashMap<String, String>,
    known_nominals: &BTreeSet<String>,
) -> Result<bool, String> {
    let expected = instruction
        .result
        .as_ref()
        .and_then(|result| corrected.get(result))
        .cloned()
        .unwrap_or_else(|| instruction.type_name.clone());
    let mut changed = false;
    let symbolic_literal = instruction.opcode == "load-literal"
        && instruction.operands.len() == 1
        && primitive_literal_type(&instruction.operands[0]).is_none();
    if instruction.type_name != expected
        && (symbolic_literal
            || projected_type_refines_to(&instruction.type_name, &expected, known_nominals)?)
    {
        instruction.type_name = expected.clone();
        changed = true;
    }
    if instruction.opcode == "phi" {
        for (index, type_name) in instruction.operand_types.iter_mut().enumerate() {
            if index % 2 != 1 {
                continue;
            }
            let Some(actual) = type_name.as_ref().cloned() else {
                continue;
            };
            if projected_type_refines_to(&actual, &expected, known_nominals)? {
                *type_name = Some(expected.clone());
                changed = true;
            }
        }
    }
    Ok(changed)
}

pub(super) fn projected_field_type(
    layouts: &BTreeMap<String, ProjectionLayout>,
    source_type: &str,
    field_name: &str,
) -> Result<Option<String>, String> {
    let constructor = source_type
        .split_once('[')
        .map_or(source_type, |(name, _)| name)
        .trim();
    let Some(layout) = layouts.get(constructor) else {
        return Ok(None);
    };
    let Some(field_type) = layout.fields.get(field_name) else {
        return Ok(None);
    };
    if layout.type_parameters.is_empty() {
        return Ok(Some(field_type.clone()));
    }
    let template = format!("{}[{}]", constructor, layout.type_parameters.join(", "));
    let mut substitutions = BTreeMap::new();
    if crate::compiler::native_ir::self_host_managed_layouts::unify_type(
        &template,
        source_type,
        &layout.type_parameters,
        &mut substitutions,
    )
    .is_err()
    {
        return Ok(None);
    }
    substitute_type(field_type, &substitutions).map(Some)
}

pub(super) fn repair_projection_instruction(
    instruction: &mut IrInstruction,
    catalogs: &ProjectionRepairCatalogs<'_>,
    corrected: &mut HashMap<String, String>,
    pattern_sources: &mut HashMap<String, String>,
    symbolic_literals: &mut HashSet<String>,
) -> Result<bool, String> {
    let mut changed = false;
    changed |= repair_record_access_order(instruction);
    let opcode = instruction.opcode.clone();
    if opcode == "load-literal"
        && instruction.operands.len() == 1
        && primitive_literal_type(&instruction.operands[0]).is_none()
    {
        if let Some(result) = &instruction.result {
            symbolic_literals.insert(result.clone());
        }
    }
    if (opcode == "put-list" && instruction.operands.is_empty())
        || (opcode == "call-local"
            && instruction.operands.len() == 1
            && instruction.operands[0] == "[")
    {
        if let Some(result) = &instruction.result {
            symbolic_literals.insert(result.clone());
        }
    }
    if opcode == "phi" {
        if let Some(expected) = instruction
            .result
            .as_ref()
            .and_then(|result| corrected.get(result))
            .cloned()
        {
            for index in (1..instruction.operands.len()).step_by(2) {
                let operand = &instruction.operands[index];
                if corrected.get(operand) != Some(&expected) {
                    corrected.insert(operand.clone(), expected.clone());
                    changed = true;
                }
            }
        }
    }
    for index in 0..instruction
        .operands
        .len()
        .min(instruction.operand_types.len())
    {
        if !is_value_operand(&opcode, index) {
            continue;
        }
        let operand = &instruction.operands[index];
        let Some(value_type) = corrected.get(operand).cloned() else {
            continue;
        };
        match instruction.operand_types[index].clone() {
            None => {
                instruction.operand_types[index] = Some(value_type);
                changed = true;
            }
            Some(operand_type) if operand_type != value_type => {
                let value_closed =
                    crate::compiler::native_ir::self_host_managed_layouts::closed_type_with_nominals(
                        &value_type,
                        catalogs.known_nominals,
                    )
                    .map_err(|error| adapter_error("projection-repair", error.to_string()))?;
                let operand_closed =
                    crate::compiler::native_ir::self_host_managed_layouts::closed_type_with_nominals(
                        &operand_type,
                        catalogs.known_nominals,
                    )
                    .map_err(|error| adapter_error("projection-repair", error.to_string()))?;
                if value_closed {
                    instruction.operand_types[index] = Some(value_type);
                    changed = true;
                } else if operand_closed
                    || projected_type_refines_to(
                        &value_type,
                        &operand_type,
                        catalogs.known_nominals,
                    )?
                {
                    corrected.insert(operand.clone(), operand_type);
                    changed = true;
                } else if projected_type_refines_to(
                    &operand_type,
                    &value_type,
                    catalogs.known_nominals,
                )? {
                    instruction.operand_types[index] = Some(value_type);
                    changed = true;
                }
            }
            Some(_) => {}
        }
    }
    changed |= repair_literal_type(instruction);
    changed |= repair_declared_call_type(
        instruction,
        catalogs.current_module,
        catalogs.signatures,
        catalogs.known_nominals,
        corrected,
    )?;
    changed |= repair_symbolic_equality_type(instruction, corrected, symbolic_literals);
    changed |= repair_equality_projection_type(instruction, corrected, catalogs.known_nominals)?;
    changed |= repair_select_type(instruction, corrected);
    changed |= repair_operator_type(instruction);
    changed |= repair_list_constructor(instruction, corrected);
    changed |= repair_tuple_constructor(instruction, corrected);
    changed |= repair_variant_constructor(instruction, catalogs.variants, corrected);
    changed |= repair_record_constructor(instruction, catalogs.layouts, corrected)?;
    changed |= repair_struct_constructor_fields(instruction, catalogs.layouts, corrected)?;
    changed |= repair_expected_result_type(instruction, corrected, catalogs.known_nominals)?;
    for (index, (operand, type_name)) in instruction
        .operands
        .iter()
        .zip(&instruction.operand_types)
        .enumerate()
    {
        if !is_value_operand(&instruction.opcode, index) {
            continue;
        }
        if let Some(expected) = type_name.as_ref() {
            let refine = corrected
                .get(operand)
                .map(|actual| projected_type_refines_to(actual, expected, catalogs.known_nominals))
                .transpose()?
                .unwrap_or(false);
            if refine {
                corrected.insert(operand.clone(), expected.clone());
                changed = true;
            }
        }
    }
    if instruction.opcode == "get-map-elements" {
        if let (Some(field_name), Some(source_type)) = (
            instruction.operands.first(),
            instruction.operand_types.get(1).and_then(Option::as_deref),
        ) {
            if let Some(field_type) =
                projected_field_type(catalogs.layouts, source_type, field_name)?
            {
                if instruction.type_name != field_type {
                    instruction.type_name = field_type;
                    changed = true;
                }
            }
        }
    } else if instruction.opcode == "move" {
        let source_type = instruction
            .operand_types
            .first()
            .and_then(Option::as_ref)
            .cloned();
        let expected = instruction
            .result
            .as_ref()
            .and_then(|result| corrected.get(result))
            .cloned();
        match (source_type, expected) {
            (Some(source_type), Some(expected)) => {
                if projected_type_refines_to(&source_type, &expected, catalogs.known_nominals)? {
                    if let Some(slot) = instruction.operand_types.first_mut() {
                        *slot = Some(expected.clone());
                    }
                    if let Some(source) = instruction.operands.first() {
                        corrected.insert(source.clone(), expected.clone());
                    }
                    if instruction.type_name != expected {
                        instruction.type_name = expected;
                    }
                    changed = true;
                } else if instruction.type_name != source_type {
                    instruction.type_name = source_type;
                    changed = true;
                }
            }
            (Some(source_type), None) if instruction.type_name != source_type => {
                instruction.type_name = source_type;
                changed = true;
            }
            _ => {}
        }
    } else if instruction.opcode == "phi" {
        let mut value_types = instruction
            .operand_types
            .iter()
            .enumerate()
            .filter_map(|(index, type_name)| (index % 2 == 1).then_some(type_name.as_ref()))
            .collect::<Option<Vec<_>>>();
        if let Some(types) = value_types.as_mut() {
            if let Some(first) = types.first() {
                if types.iter().all(|value| *value == *first) && instruction.type_name != **first {
                    instruction.type_name.clone_from(first);
                    changed = true;
                }
            }
        }
    }
    if instruction.opcode == "prepare-pattern" {
        if let (Some(result), Some(source_type)) = (
            instruction.result.as_ref(),
            instruction.operand_types.first().and_then(Option::as_ref),
        ) {
            if pattern_sources.get(result) != Some(source_type) {
                pattern_sources.insert(result.clone(), source_type.clone());
                changed = true;
            }
        }
    } else if instruction.opcode == "get-pattern-binding" {
        if let Some(source_type) = instruction
            .operands
            .first()
            .and_then(|environment| pattern_sources.get(environment))
        {
            if instruction.operands.get(2) != Some(source_type) {
                if let Some(binding_source) = instruction.operands.get_mut(2) {
                    binding_source.clone_from(source_type);
                    changed = true;
                }
            }
        }
    }
    if let Some(result) = &instruction.result {
        if corrected.get(result) != Some(&instruction.type_name) {
            corrected.insert(result.clone(), instruction.type_name.clone());
            changed = true;
        }
    }
    if let Some(region) = &mut instruction.try_region {
        changed |= repair_projection_region(
            &mut region.protected,
            catalogs,
            corrected,
            pattern_sources,
            symbolic_literals,
        )?;
        changed |= repair_projection_region(
            &mut region.success,
            catalogs,
            corrected,
            pattern_sources,
            symbolic_literals,
        )?;
        changed |= repair_projection_region(
            &mut region.failure,
            catalogs,
            corrected,
            pattern_sources,
            symbolic_literals,
        )?;
        for cleanup in &mut region.cleanup {
            changed |= repair_projection_region(
                cleanup,
                catalogs,
                corrected,
                pattern_sources,
                symbolic_literals,
            )?;
        }
    }
    Ok(changed)
}

pub(super) fn repair_projection_region(
    region: &mut IrRegion,
    catalogs: &ProjectionRepairCatalogs<'_>,
    corrected: &mut HashMap<String, String>,
    pattern_sources: &mut HashMap<String, String>,
    symbolic_literals: &mut HashSet<String>,
) -> Result<bool, String> {
    let mut changed = false;
    for block in &mut region.blocks {
        for instruction in &mut block.instructions {
            changed |= repair_projection_instruction(
                instruction,
                catalogs,
                corrected,
                pattern_sources,
                symbolic_literals,
            )?;
        }
    }
    Ok(changed)
}

pub(super) fn repair_projection_types(
    envelopes: &mut [BackendEnvelope],
    known_nominals: &BTreeSet<String>,
    variants: Option<&crate::self_host_variant_ir::VariantCatalog>,
) -> Result<(), String> {
    let layouts = projection_layouts(envelopes);
    let signatures = callable_signatures(envelopes);
    for envelope in envelopes {
        let current_module = envelope.module.name.clone();
        let catalogs = ProjectionRepairCatalogs {
            current_module: &current_module,
            layouts: &layouts,
            signatures: &signatures,
            known_nominals,
            variants,
        };
        for function in &mut envelope.module.functions {
            let mut corrected = function
                .parameters
                .iter()
                .map(|parameter| (parameter.name.clone(), parameter.type_name.clone()))
                .collect::<HashMap<_, _>>();
            for block in &function.blocks {
                if block.terminator.opcode == "return" {
                    if let Some(value) = block.terminator.operands.first() {
                        corrected.insert(value.clone(), function.return_type.clone());
                    }
                }
            }
            let mut pattern_sources = HashMap::new();
            let mut symbolic_literals = HashSet::new();
            for _ in 0..64 {
                let mut changed = false;
                for block in &mut function.blocks {
                    for instruction in &mut block.instructions {
                        changed |= repair_projection_instruction(
                            instruction,
                            &catalogs,
                            &mut corrected,
                            &mut pattern_sources,
                            &mut symbolic_literals,
                        )?;
                    }
                }
                if !changed {
                    break;
                }
            }
        }
    }
    Ok(())
}
