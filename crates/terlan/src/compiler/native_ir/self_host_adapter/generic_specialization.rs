use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::self_host_ir::{
    BackendEnvelope, IrFunction, IrInstruction, IrRegion, IrStructField, IrTryRegion,
};

use super::adapter_error;

const MAX_SPECIALIZATIONS: usize = 4_096;

type FunctionIdentity = (String, String, usize);
type SpecializationIdentity = (FunctionIdentity, Vec<String>);

#[derive(Clone)]
struct Template {
    module_index: usize,
    function: IrFunction,
}

#[derive(Clone)]
struct ProjectionLayout {
    type_parameters: Vec<String>,
    field_order: Vec<String>,
    fields: BTreeMap<String, String>,
}

#[derive(Clone)]
struct CallableSignature {
    type_parameters: Vec<String>,
    parameters: Vec<String>,
    result: String,
}

fn substitute_type(
    type_name: &str,
    substitutions: &BTreeMap<String, String>,
) -> Result<String, String> {
    super::super::self_host_managed_layouts::substitute_type(type_name, substitutions)
        .map_err(|error| adapter_error("generic-specialization", error.to_string()))
}

fn substitute_region(
    region: &mut IrRegion,
    substitutions: &BTreeMap<String, String>,
) -> Result<(), String> {
    for parameter in &mut region.parameters {
        parameter.type_name = substitute_type(&parameter.type_name, substitutions)?;
    }
    region.type_name = substitute_type(&region.type_name, substitutions)?;
    for block in &mut region.blocks {
        for instruction in &mut block.instructions {
            substitute_instruction(instruction, substitutions)?;
        }
    }
    Ok(())
}

fn substitute_try_region(
    region: &mut IrTryRegion,
    substitutions: &BTreeMap<String, String>,
) -> Result<(), String> {
    substitute_region(&mut region.protected, substitutions)?;
    substitute_region(&mut region.success, substitutions)?;
    substitute_region(&mut region.failure, substitutions)?;
    for cleanup in &mut region.cleanup {
        substitute_region(cleanup, substitutions)?;
    }
    Ok(())
}

fn substitute_instruction(
    instruction: &mut IrInstruction,
    substitutions: &BTreeMap<String, String>,
) -> Result<(), String> {
    instruction.type_name = substitute_type(&instruction.type_name, substitutions)?;
    for type_name in instruction.operand_types.iter_mut().flatten() {
        *type_name = substitute_type(type_name, substitutions)?;
    }
    if instruction.opcode == "get-pattern-binding" && instruction.operands.len() > 2 {
        instruction.operands[2] = substitute_type(&instruction.operands[2], substitutions)?;
    }
    if let Some(region) = &mut instruction.try_region {
        substitute_try_region(region, substitutions)?;
    }
    Ok(())
}

fn canonicalize_type(
    type_name: &mut String,
    canonical: &BTreeMap<String, String>,
) -> Result<(), String> {
    *type_name =
        super::super::self_host_managed_layouts::qualify_known_nominals(type_name, canonical)
            .map_err(|error| adapter_error("type-canonicalization", error.to_string()))?;
    Ok(())
}

fn canonicalize_region(
    region: &mut IrRegion,
    canonical: &BTreeMap<String, String>,
) -> Result<(), String> {
    for parameter in &mut region.parameters {
        canonicalize_type(&mut parameter.type_name, canonical)?;
    }
    canonicalize_type(&mut region.type_name, canonical)?;
    for block in &mut region.blocks {
        for instruction in &mut block.instructions {
            canonicalize_instruction(instruction, canonical)?;
        }
    }
    Ok(())
}

fn canonicalize_instruction(
    instruction: &mut IrInstruction,
    canonical: &BTreeMap<String, String>,
) -> Result<(), String> {
    canonicalize_type(&mut instruction.type_name, canonical)?;
    for type_name in instruction.operand_types.iter_mut().flatten() {
        canonicalize_type(type_name, canonical)?;
    }
    if instruction.opcode == "get-pattern-binding" && instruction.operands.len() > 2 {
        canonicalize_type(&mut instruction.operands[2], canonical)?;
    }
    if let Some(region) = &mut instruction.try_region {
        canonicalize_region(&mut region.protected, canonical)?;
        canonicalize_region(&mut region.success, canonical)?;
        canonicalize_region(&mut region.failure, canonical)?;
        for cleanup in &mut region.cleanup {
            canonicalize_region(cleanup, canonical)?;
        }
    }
    Ok(())
}

fn canonicalize_application_types(
    envelopes: &mut [BackendEnvelope],
    canonical: &BTreeMap<String, String>,
) -> Result<(), String> {
    for envelope in envelopes {
        for layout in &mut envelope.module.structs {
            for field in &mut layout.fields {
                if let IrStructField::Typed { type_name, .. } = field {
                    canonicalize_type(type_name, canonical)?;
                }
            }
        }
        for function in &mut envelope.module.functions {
            for parameter in &mut function.parameters {
                canonicalize_type(&mut parameter.type_name, canonical)?;
            }
            canonicalize_type(&mut function.return_type, canonical)?;
            for block in &mut function.blocks {
                for instruction in &mut block.instructions {
                    canonicalize_instruction(instruction, canonical)?;
                }
            }
        }
    }
    Ok(())
}

fn specialized_function(
    template: &IrFunction,
    name: String,
    substitutions: &BTreeMap<String, String>,
) -> Result<IrFunction, String> {
    let mut function = template.clone();
    function.name = name;
    function.type_parameters.clear();
    for parameter in &mut function.parameters {
        parameter.type_name = substitute_type(&parameter.type_name, substitutions)?;
    }
    function.return_type = substitute_type(&function.return_type, substitutions)?;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            substitute_instruction(instruction, substitutions)?;
        }
    }
    Ok(function)
}

fn call_parts(
    instruction: &IrInstruction,
    current_module: &str,
) -> Option<(String, String, usize)> {
    match instruction.opcode.as_str() {
        "call-local" => instruction
            .operands
            .first()
            .map(|name| (current_module.to_owned(), name.clone(), 1)),
        "call-import" => match instruction.operands.as_slice() {
            [module, name, ..] => Some((module.clone(), name.clone(), 2)),
            _ => None,
        },
        "call-local-mut-receiver" => instruction
            .operands
            .first()
            .map(|name| (current_module.to_owned(), name.clone(), 2)),
        "call-import-mut-receiver" => match instruction.operands.as_slice() {
            [module, name, ..] => Some((module.clone(), name.clone(), 3)),
            _ => None,
        },
        _ => None,
    }
}

fn call_argument_types(instruction: &IrInstruction, start: usize) -> Result<Vec<String>, String> {
    if instruction.operands.len() < start || instruction.operand_types.len() < start {
        return Err(adapter_error(
            "generic-specialization",
            format!(
                "call `{}` has incomplete typed operands",
                instruction.opcode
            ),
        ));
    }
    instruction.operand_types[start..]
        .iter()
        .map(|value| {
            value.clone().ok_or_else(|| {
                adapter_error(
                    "generic-specialization",
                    format!("call `{}` has an untyped argument", instruction.opcode),
                )
            })
        })
        .collect()
}

fn bindings(
    template: &IrFunction,
    argument_types: &[String],
    result_type: &str,
    known_nominals: &BTreeSet<String>,
) -> Result<Option<BTreeMap<String, String>>, String> {
    if argument_types.len() != template.parameters.len() {
        return Err(adapter_error(
            "generic-specialization",
            format!(
                "generic call `{}.{}/{}` has {} arguments but the template declares {}",
                template.module_name,
                template.name,
                template.arity,
                argument_types.len(),
                template.parameters.len()
            ),
        ));
    }
    let mut output = BTreeMap::new();
    let evidence = template
        .parameters
        .iter()
        .zip(argument_types)
        .map(|(parameter, actual)| (parameter.type_name.as_str(), actual.as_str()))
        .collect::<Vec<_>>();
    for _ in 0..2 {
        for (expected, actual) in &evidence {
            let actual = substitute_type(actual, &output)?;
            if !super::super::self_host_managed_layouts::closed_type_with_nominals(
                &actual,
                known_nominals,
            )
            .map_err(|error| adapter_error("generic-specialization", error.to_string()))?
            {
                continue;
            }
            if super::super::self_host_managed_layouts::unify_type(
                expected,
                &actual,
                &template.type_parameters,
                &mut output,
            )
            .is_err()
            {
                return Ok(None);
            }
        }
    }
    if template
        .type_parameters
        .iter()
        .any(|parameter| !output.contains_key(parameter))
    {
        let actual = substitute_type(result_type, &output)?;
        if super::super::self_host_managed_layouts::closed_type_with_nominals(
            &actual,
            known_nominals,
        )
        .map_err(|error| adapter_error("generic-specialization", error.to_string()))?
            && super::super::self_host_managed_layouts::unify_type(
                &template.return_type,
                &actual,
                &template.type_parameters,
                &mut output,
            )
            .is_err()
        {
            return Ok(None);
        }
    }
    for parameter in &template.type_parameters {
        let value = output.get(parameter).ok_or_else(|| {
            adapter_error(
                "generic-specialization",
                format!(
                    "generic call `{}.{}/{}` does not resolve `{parameter}` from arguments {:?} and result `{result_type}`",
                    template.module_name, template.name, template.arity, argument_types
                ),
            )
        })?;
        if !super::super::self_host_managed_layouts::closed_type_with_nominals(
            value,
            known_nominals,
        )
        .map_err(|error| adapter_error("generic-specialization", error.to_string()))?
        {
            return Err(adapter_error(
                "generic-specialization",
                format!("generic parameter `{parameter}` remains open as `{value}`"),
            ));
        }
    }
    Ok(Some(output))
}

fn rewrite_call(
    instruction: &mut IrInstruction,
    current_module: &str,
    callables: &BTreeSet<FunctionIdentity>,
    templates: &HashMap<FunctionIdentity, Template>,
    known_nominals: &BTreeSet<String>,
    specializations: &mut HashMap<SpecializationIdentity, String>,
    generated: &mut Vec<(usize, IrFunction)>,
) -> Result<(), String> {
    let Some((module, name, argument_start)) = call_parts(instruction, current_module) else {
        return Ok(());
    };
    let arity = instruction.operands.len().saturating_sub(argument_start);
    let argument_types = call_argument_types(instruction, argument_start)?;
    let local_identity = (current_module.to_owned(), name.clone(), arity);
    let unresolved_local = matches!(
        instruction.opcode.as_str(),
        "call-local" | "call-local-mut-receiver"
    ) && !callables.contains(&local_identity);
    type ResolvedSpecialization =
        Result<Option<(FunctionIdentity, BTreeMap<String, String>)>, String>;
    let resolve = |identity: &FunctionIdentity, template: &Template| -> ResolvedSpecialization {
        bindings(
            &template.function,
            &argument_types,
            &instruction.type_name,
            known_nominals,
        )
        .map(|values| values.map(|values| (identity.clone(), values)))
    };
    let resolved = if module.is_empty() || unresolved_local {
        let local = local_identity;
        if callables.contains(&local) && !templates.contains_key(&local) {
            instruction.opcode = match instruction.opcode.as_str() {
                "call-import" => "call-local".into(),
                "call-import-mut-receiver" => "call-local-mut-receiver".into(),
                _ => instruction.opcode.clone(),
            };
            instruction.operands.remove(0);
            if !instruction.operand_types.is_empty() {
                instruction.operand_types.remove(0);
            }
            return Ok(());
        }
        let local_match = templates
            .get(&local)
            .map(|template| resolve(&local, template))
            .transpose()?
            .flatten();
        if local_match.is_some() {
            local_match
        } else {
            let mut matches = templates
                .iter()
                .filter(|((owner, candidate, candidate_arity), _)| {
                    owner != current_module && candidate == &name && *candidate_arity == arity
                })
                .filter_map(|(identity, template)| resolve(identity, template).transpose())
                .collect::<Result<Vec<_>, _>>()?;
            match matches.len() {
                0 => None,
                1 => matches.pop(),
                _ => {
                    let owners = matches
                        .iter()
                        .map(|((owner, _, _), _)| owner.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(adapter_error(
                        "generic-specialization",
                        format!(
                            "ownerless generic call `{name}/{arity}` in `{current_module}` has multiple signature-compatible owners: {owners}"
                        ),
                    ));
                }
            }
        }
    } else {
        let identity = (module.clone(), name.clone(), arity);
        templates
            .get(&identity)
            .map(|template| resolve(&identity, template))
            .transpose()?
            .flatten()
    };
    let Some((identity, substitutions)) = resolved else {
        if module == current_module && instruction.opcode == "call-import" {
            instruction.opcode = "call-local".into();
            instruction.operands.remove(0);
            if !instruction.operand_types.is_empty() {
                instruction.operand_types.remove(0);
            }
        }
        return Ok(());
    };
    let template = &templates[&identity];
    let resolved_module = identity.0.clone();
    let concrete = template
        .function
        .type_parameters
        .iter()
        .map(|parameter| substitutions[parameter].clone())
        .collect::<Vec<_>>();
    let key = (identity, concrete);
    let specialized_name = if let Some(name) = specializations.get(&key) {
        name.clone()
    } else {
        if specializations.len() >= MAX_SPECIALIZATIONS {
            return Err(adapter_error(
                "generic-specialization-budget",
                format!("application exceeds {MAX_SPECIALIZATIONS} generic expansions"),
            ));
        }
        let name = format!(
            "$aot_generic_{}_{}",
            template.function.name,
            specializations.len()
        );
        let function = specialized_function(&template.function, name.clone(), &substitutions)?;
        specializations.insert(key, name.clone());
        generated.push((template.module_index, function));
        name
    };
    for (index, parameter) in template.function.parameters.iter().enumerate() {
        instruction.operand_types[argument_start + index] =
            Some(substitute_type(&parameter.type_name, &substitutions)?);
    }
    instruction.type_name = substitute_type(&template.function.return_type, &substitutions)?;
    match instruction.opcode.as_str() {
        "call-local" if resolved_module != current_module => {
            instruction.opcode = "call-import".into();
            instruction.operands.insert(0, resolved_module);
            instruction.operands[1] = specialized_name;
            instruction.operand_types.insert(0, None);
        }
        "call-local-mut-receiver" if resolved_module != current_module => {
            instruction.opcode = "call-import-mut-receiver".into();
            instruction.operands.insert(0, resolved_module);
            instruction.operands[1] = specialized_name;
            instruction.operand_types.insert(0, None);
        }
        "call-local" | "call-local-mut-receiver" => instruction.operands[0] = specialized_name,
        "call-import" | "call-import-mut-receiver" if resolved_module == current_module => {
            instruction.opcode = if instruction.opcode == "call-import" {
                "call-local".into()
            } else {
                "call-local-mut-receiver".into()
            };
            instruction.operands.remove(0);
            instruction.operands[0] = specialized_name;
            if !instruction.operand_types.is_empty() {
                instruction.operand_types.remove(0);
            }
        }
        "call-import" | "call-import-mut-receiver" => {
            instruction.operands[0] = resolved_module;
            instruction.operands[1] = specialized_name;
        }
        _ => unreachable!("call opcode was classified above"),
    }
    Ok(())
}

fn rewrite_region_calls(
    region: &mut IrRegion,
    current_module: &str,
    callables: &BTreeSet<FunctionIdentity>,
    templates: &HashMap<FunctionIdentity, Template>,
    known_nominals: &BTreeSet<String>,
    specializations: &mut HashMap<SpecializationIdentity, String>,
    generated: &mut Vec<(usize, IrFunction)>,
) -> Result<(), String> {
    for block in &mut region.blocks {
        for instruction in &mut block.instructions {
            rewrite_instruction_calls(
                instruction,
                current_module,
                callables,
                templates,
                known_nominals,
                specializations,
                generated,
            )?;
        }
    }
    Ok(())
}

fn rewrite_instruction_calls(
    instruction: &mut IrInstruction,
    current_module: &str,
    callables: &BTreeSet<FunctionIdentity>,
    templates: &HashMap<FunctionIdentity, Template>,
    known_nominals: &BTreeSet<String>,
    specializations: &mut HashMap<SpecializationIdentity, String>,
    generated: &mut Vec<(usize, IrFunction)>,
) -> Result<(), String> {
    rewrite_call(
        instruction,
        current_module,
        callables,
        templates,
        known_nominals,
        specializations,
        generated,
    )?;
    if let Some(region) = &mut instruction.try_region {
        rewrite_region_calls(
            &mut region.protected,
            current_module,
            callables,
            templates,
            known_nominals,
            specializations,
            generated,
        )?;
        rewrite_region_calls(
            &mut region.success,
            current_module,
            callables,
            templates,
            known_nominals,
            specializations,
            generated,
        )?;
        rewrite_region_calls(
            &mut region.failure,
            current_module,
            callables,
            templates,
            known_nominals,
            specializations,
            generated,
        )?;
        for cleanup in &mut region.cleanup {
            rewrite_region_calls(
                cleanup,
                current_module,
                callables,
                templates,
                known_nominals,
                specializations,
                generated,
            )?;
        }
    }
    Ok(())
}

fn projection_layouts(envelopes: &[BackendEnvelope]) -> BTreeMap<String, ProjectionLayout> {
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

fn callable_signatures(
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

fn call_identity<'a>(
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

fn repair_declared_call_type(
    instruction: &mut IrInstruction,
    current_module: &str,
    signatures: &HashMap<FunctionIdentity, CallableSignature>,
) -> bool {
    let Some((identity, argument_offset, _arguments)) = call_identity(instruction, current_module)
    else {
        return false;
    };
    let Some(signature) = signatures.get(&identity) else {
        return false;
    };
    if !signature.type_parameters.is_empty() {
        return false;
    }
    let mut changed = false;
    if instruction.type_name != signature.result {
        instruction.type_name.clone_from(&signature.result);
        changed = true;
    }
    for (index, parameter_type) in signature.parameters.iter().enumerate() {
        if let Some(slot) = instruction.operand_types.get_mut(argument_offset + index) {
            if slot.as_ref() != Some(parameter_type) {
                *slot = Some(parameter_type.clone());
                changed = true;
            }
        }
    }
    changed
}

fn repair_operator_type(instruction: &mut IrInstruction) -> bool {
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

fn repair_record_constructor(
    instruction: &mut IrInstruction,
    layouts: &BTreeMap<String, ProjectionLayout>,
) -> bool {
    if instruction.opcode != "put-variant" {
        return false;
    }
    let constructor = instruction
        .type_name
        .split_once('[')
        .map_or(instruction.type_name.as_str(), |(name, _)| name)
        .trim();
    let Some(layout) = layouts.get(constructor) else {
        return false;
    };
    let payloads = instruction
        .operands
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>();
    let payload_types = instruction
        .operand_types
        .iter()
        .skip(1)
        .cloned()
        .collect::<Vec<_>>();
    if payloads.len() != layout.field_order.len() || payload_types.len() != payloads.len() {
        return false;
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
    true
}

fn repair_list_constructor(
    instruction: &mut IrInstruction,
    corrected: &HashMap<String, String>,
) -> bool {
    let concrete = if instruction.opcode == "put-list-cons" {
        instruction
            .operand_types
            .get(1)
            .and_then(Option::as_ref)
            .filter(|type_name| type_name.starts_with("List["))
            .cloned()
    } else if instruction.opcode == "put-list" {
        if instruction.operands.is_empty() {
            instruction
                .result
                .as_ref()
                .and_then(|result| corrected.get(result))
                .filter(|type_name| type_name.starts_with("List["))
                .cloned()
        } else {
            let mut elements = instruction.operand_types.iter().filter_map(Option::as_ref);
            elements.next().and_then(|first| {
                elements
                    .all(|candidate| candidate == first)
                    .then(|| format!("List[{first}]"))
            })
        }
    } else {
        None
    };
    if let Some(concrete) = concrete {
        if instruction.type_name != concrete {
            instruction.type_name = concrete;
            return true;
        }
    }
    false
}

fn is_value_operand(opcode: &str, index: usize) -> bool {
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

fn refines_bare_type(bare: &str, concrete: &str) -> bool {
    !bare.contains('[') && concrete.starts_with(&format!("{bare}["))
}

fn repair_expected_result_type(
    instruction: &mut IrInstruction,
    corrected: &HashMap<String, String>,
) -> bool {
    let expected = instruction
        .result
        .as_ref()
        .and_then(|result| corrected.get(result))
        .cloned()
        .unwrap_or_else(|| instruction.type_name.clone());
    let mut changed = false;
    if refines_bare_type(&instruction.type_name, &expected) {
        instruction.type_name = expected.clone();
        changed = true;
    }
    if instruction.opcode == "phi" {
        for (index, type_name) in instruction.operand_types.iter_mut().enumerate() {
            if index % 2 == 1
                && type_name.as_ref().is_some_and(|actual| {
                    actual == &expected || refines_bare_type(actual, &expected)
                })
            {
                *type_name = Some(expected.clone());
                changed = true;
            }
        }
    }
    changed
}

fn projected_field_type(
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
    if super::super::self_host_managed_layouts::unify_type(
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

fn repair_projection_instruction(
    instruction: &mut IrInstruction,
    current_module: &str,
    layouts: &BTreeMap<String, ProjectionLayout>,
    signatures: &HashMap<FunctionIdentity, CallableSignature>,
    corrected: &mut HashMap<String, String>,
    pattern_sources: &mut HashMap<String, String>,
) -> Result<bool, String> {
    let mut changed = false;
    let opcode = instruction.opcode.clone();
    for (index, (operand, type_name)) in instruction
        .operands
        .iter()
        .zip(&mut instruction.operand_types)
        .enumerate()
    {
        if !is_value_operand(&opcode, index) {
            continue;
        }
        if let Some(expected) = corrected.get(operand) {
            if type_name.as_ref() != Some(expected) {
                *type_name = Some(expected.clone());
                changed = true;
            }
        }
    }
    changed |= repair_declared_call_type(instruction, current_module, signatures);
    changed |= repair_operator_type(instruction);
    changed |= repair_list_constructor(instruction, corrected);
    changed |= repair_record_constructor(instruction, layouts);
    changed |= repair_expected_result_type(instruction, corrected);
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
            if corrected
                .get(operand)
                .is_some_and(|actual| refines_bare_type(actual, expected))
            {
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
            if let Some(field_type) = projected_field_type(layouts, source_type, field_name)? {
                if instruction.type_name != field_type {
                    instruction.type_name = field_type;
                    changed = true;
                }
            }
        }
    } else if instruction.opcode == "move" {
        if let Some(source_type) = instruction.operand_types.first().and_then(Option::as_ref) {
            if &instruction.type_name != source_type {
                instruction.type_name.clone_from(source_type);
                changed = true;
            }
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
            current_module,
            layouts,
            signatures,
            corrected,
            pattern_sources,
        )?;
        changed |= repair_projection_region(
            &mut region.success,
            current_module,
            layouts,
            signatures,
            corrected,
            pattern_sources,
        )?;
        changed |= repair_projection_region(
            &mut region.failure,
            current_module,
            layouts,
            signatures,
            corrected,
            pattern_sources,
        )?;
        for cleanup in &mut region.cleanup {
            changed |= repair_projection_region(
                cleanup,
                current_module,
                layouts,
                signatures,
                corrected,
                pattern_sources,
            )?;
        }
    }
    Ok(changed)
}

fn repair_projection_region(
    region: &mut IrRegion,
    current_module: &str,
    layouts: &BTreeMap<String, ProjectionLayout>,
    signatures: &HashMap<FunctionIdentity, CallableSignature>,
    corrected: &mut HashMap<String, String>,
    pattern_sources: &mut HashMap<String, String>,
) -> Result<bool, String> {
    let mut changed = false;
    for block in &mut region.blocks {
        for instruction in &mut block.instructions {
            changed |= repair_projection_instruction(
                instruction,
                current_module,
                layouts,
                signatures,
                corrected,
                pattern_sources,
            )?;
        }
    }
    Ok(changed)
}

fn repair_projection_types(envelopes: &mut [BackendEnvelope]) -> Result<(), String> {
    let layouts = projection_layouts(envelopes);
    let signatures = callable_signatures(envelopes);
    for envelope in envelopes {
        let current_module = envelope.module.name.clone();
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
            for _ in 0..64 {
                let mut changed = false;
                for block in &mut function.blocks {
                    for instruction in &mut block.instructions {
                        changed |= repair_projection_instruction(
                            instruction,
                            &current_module,
                            &layouts,
                            &signatures,
                            &mut corrected,
                            &mut pattern_sources,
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

pub(super) fn specialize_application(
    envelopes: &[BackendEnvelope],
    variant_nominals: &BTreeMap<String, String>,
) -> Result<Vec<BackendEnvelope>, String> {
    let mut known_nominals = BTreeSet::new();
    let mut canonical_nominals = variant_nominals.clone();
    let mut ambiguous_nominals = BTreeSet::new();
    for (short, qualified) in variant_nominals {
        known_nominals.insert(short.clone());
        known_nominals.insert(qualified.clone());
    }
    for envelope in envelopes {
        for layout in &envelope.module.structs {
            known_nominals.insert(layout.name.clone());
            if let Some(short) = layout.name.rsplit('.').next() {
                known_nominals.insert(short.to_owned());
                if envelope.module.name.rsplit('.').next() == Some(short) {
                    known_nominals.insert(envelope.module.name.clone());
                    canonical_nominals.insert(envelope.module.name.clone(), layout.name.clone());
                }
                match canonical_nominals.get(short) {
                    Some(existing) if existing != &layout.name => {
                        ambiguous_nominals.insert(short.to_owned());
                    }
                    None => {
                        canonical_nominals.insert(short.to_owned(), layout.name.clone());
                    }
                    Some(_) => {}
                }
            }
        }
    }
    for ambiguous in ambiguous_nominals {
        canonical_nominals.remove(&ambiguous);
    }
    let canonical_closed_nominals = canonical_nominals
        .iter()
        .flat_map(|(short, qualified)| [short.clone(), qualified.clone()])
        .collect::<BTreeSet<_>>();
    let mut output = envelopes.to_vec();
    canonicalize_application_types(&mut output, &canonical_nominals)?;
    for envelope in &mut output {
        for function in &mut envelope.module.functions {
            let authoritative_native = function
                .native_symbol
                .as_deref()
                .is_some_and(|symbol| !symbol.starts_with("terlan_native_"));
            if authoritative_native || !function.type_parameters.is_empty() {
                continue;
            }
            let mut inferred = BTreeSet::new();
            for parameter in &function.parameters {
                super::super::self_host_managed_layouts::open_type_parameters_with_nominals(
                    &parameter.type_name,
                    &canonical_closed_nominals,
                    &mut inferred,
                )
                .map_err(|error| adapter_error("generic-specialization", error.to_string()))?;
            }
            super::super::self_host_managed_layouts::open_type_parameters_with_nominals(
                &function.return_type,
                &canonical_closed_nominals,
                &mut inferred,
            )
            .map_err(|error| adapter_error("generic-specialization", error.to_string()))?;
            function.type_parameters = inferred.into_iter().collect();
        }
        for layout in &mut envelope.module.structs {
            if !layout.type_parameters.is_empty() {
                continue;
            }
            let mut inferred = BTreeSet::new();
            for field in &layout.fields {
                if let Some(type_name) = field.type_name() {
                    super::super::self_host_managed_layouts::open_type_parameters_with_nominals(
                        type_name,
                        &canonical_closed_nominals,
                        &mut inferred,
                    )
                    .map_err(|error| adapter_error("generic-specialization", error.to_string()))?;
                }
            }
            layout.type_parameters = inferred.into_iter().collect();
        }
    }
    repair_projection_types(&mut output)?;
    let callables = output
        .iter()
        .flat_map(|envelope| {
            envelope.module.functions.iter().map(|function| {
                (
                    envelope.module.name.clone(),
                    function.name.clone(),
                    function.arity,
                )
            })
        })
        .collect::<BTreeSet<_>>();
    let mut templates = HashMap::new();
    for (module_index, envelope) in output.iter().enumerate() {
        for function in &envelope.module.functions {
            if function.type_parameters.is_empty() {
                continue;
            }
            let identity = (
                envelope.module.name.clone(),
                function.name.clone(),
                function.arity,
            );
            if templates
                .insert(
                    identity.clone(),
                    Template {
                        module_index,
                        function: function.clone(),
                    },
                )
                .is_some()
            {
                return Err(adapter_error(
                    "generic-specialization",
                    format!(
                        "application repeats generic template `{}.{}/{}`",
                        identity.0, identity.1, identity.2
                    ),
                ));
            }
        }
    }
    for envelope in &mut output {
        envelope
            .module
            .functions
            .retain(|function| function.type_parameters.is_empty());
    }

    let mut queue = output
        .iter()
        .enumerate()
        .flat_map(|(module_index, envelope)| {
            (0..envelope.module.functions.len())
                .map(move |function_index| (module_index, function_index))
        })
        .collect::<Vec<_>>();
    let mut cursor = 0;
    let mut specializations = HashMap::new();
    while cursor < queue.len() {
        let (module_index, function_index) = queue[cursor];
        cursor += 1;
        let current_module = output[module_index].module.name.clone();
        let mut function = output[module_index].module.functions[function_index].clone();
        let mut generated = Vec::new();
        for block in &mut function.blocks {
            for instruction in &mut block.instructions {
                rewrite_instruction_calls(
                    instruction,
                    &current_module,
                    &callables,
                    &templates,
                    &known_nominals,
                    &mut specializations,
                    &mut generated,
                )?;
            }
        }
        output[module_index].module.functions[function_index] = function;
        for (target_module, function) in generated {
            let function_index = output[target_module].module.functions.len();
            output[target_module].module.functions.push(function);
            queue.push((target_module, function_index));
        }
    }
    repair_projection_types(&mut output)?;
    Ok(output)
}
