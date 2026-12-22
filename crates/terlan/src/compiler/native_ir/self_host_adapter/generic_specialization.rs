use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::self_host_ir::{
    BackendEnvelope, IrFunction, IrInstruction, IrRegion, IrStructField, IrTryRegion,
};

use super::{adapter_cause, adapter_error, NativeIrResult};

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

struct ProjectionRepairCatalogs<'a> {
    current_module: &'a str,
    layouts: &'a BTreeMap<String, ProjectionLayout>,
    signatures: &'a HashMap<FunctionIdentity, CallableSignature>,
    known_nominals: &'a BTreeSet<String>,
    variants: Option<&'a crate::self_host_variant_ir::VariantCatalog>,
}

fn substitute_type(
    type_name: &str,
    substitutions: &BTreeMap<String, String>,
) -> NativeIrResult<String> {
    super::super::self_host_managed_layouts::substitute_type(type_name, substitutions)
        .map_err(|error| adapter_cause("generic-specialization", error))
}

fn substitute_region(
    region: &mut IrRegion,
    substitutions: &BTreeMap<String, String>,
) -> NativeIrResult<()> {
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
) -> NativeIrResult<()> {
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
) -> NativeIrResult<()> {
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
) -> NativeIrResult<()> {
    *type_name =
        super::super::self_host_managed_layouts::qualify_known_nominals(type_name, canonical)
            .map_err(|error| adapter_cause("type-canonicalization", error))?;
    Ok(())
}

fn canonicalize_region(
    region: &mut IrRegion,
    canonical: &BTreeMap<String, String>,
) -> NativeIrResult<()> {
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
) -> NativeIrResult<()> {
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
) -> NativeIrResult<()> {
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
) -> NativeIrResult<IrFunction> {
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

fn call_argument_types(instruction: &IrInstruction, start: usize) -> NativeIrResult<Vec<String>> {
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
) -> NativeIrResult<Option<BTreeMap<String, String>>> {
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
            .map_err(|error| adapter_cause("generic-specialization", error))?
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
        .map_err(|error| adapter_cause("generic-specialization", error))?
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
        .map_err(|error| adapter_cause("generic-specialization", error))?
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
) -> NativeIrResult<()> {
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
        NativeIrResult<Option<(FunctionIdentity, BTreeMap<String, String>)>>;
    let resolve = |identity: &FunctionIdentity, template: &Template| -> ResolvedSpecialization {
        bindings(
            &template.function,
            &argument_types,
            &instruction.type_name,
            known_nominals,
        )
        .map_err(|error| {
            error.with_context(format!(
                "caller module `{current_module}`, result {:?}, operands {:?}",
                instruction.result, instruction.operands
            ))
        })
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
        let exact = templates
            .get(&identity)
            .map(|template| resolve(&identity, template))
            .transpose()?
            .flatten();
        if exact.is_some() {
            exact
        } else {
            let mut matches = templates
                .iter()
                .filter(|((owner, candidate, candidate_arity), _)| {
                    owner.rsplit('.').next() == Some(module.as_str())
                        && candidate == &name
                        && *candidate_arity == arity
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
                            "generic call `{module}.{name}/{arity}` in `{current_module}` has multiple signature-compatible owners: {owners}",
                        ),
                    ));
                }
            }
        }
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
    instruction.type_name = if matches!(
        instruction.opcode.as_str(),
        "call-local-mut-receiver" | "call-import-mut-receiver"
    ) {
        let receiver = template.function.parameters.first().ok_or_else(|| {
            adapter_error(
                "generic-specialization",
                format!(
                    "mutable callable `{}/{}` has no receiver parameter",
                    template.function.name, template.function.arity
                ),
            )
        })?;
        substitute_type(&receiver.type_name, &substitutions)?
    } else {
        substitute_type(&template.function.return_type, &substitutions)?
    };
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
) -> NativeIrResult<()> {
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
) -> NativeIrResult<()> {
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

#[path = "generic_specialization/call_types.rs"]
mod call_types;
#[path = "generic_specialization/projection_types.rs"]
mod projection_types;
use projection_types::*;
pub(super) fn specialize_application(
    envelopes: &[BackendEnvelope],
    variant_nominals: &BTreeMap<String, String>,
    variants: Option<&crate::self_host_variant_ir::VariantCatalog>,
) -> NativeIrResult<Vec<BackendEnvelope>> {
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
    canonical_nominals.retain(|name, _| crate::terlan_typeck::permits_implicit_nominal(name));
    for ambiguous in ambiguous_nominals {
        canonical_nominals.remove(&ambiguous);
    }
    for alias in ["std.collections.List", "std.collections.List.List"] {
        canonical_nominals.insert(alias.to_owned(), "List".to_owned());
        known_nominals.insert(alias.to_owned());
    }
    known_nominals.insert("List".to_owned());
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
                .map_err(|error| adapter_cause("generic-specialization", error))?;
            }
            super::super::self_host_managed_layouts::open_type_parameters_with_nominals(
                &function.return_type,
                &canonical_closed_nominals,
                &mut inferred,
            )
            .map_err(|error| adapter_cause("generic-specialization", error))?;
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
                    .map_err(|error| adapter_cause("generic-specialization", error))?;
                }
            }
            layout.type_parameters = inferred.into_iter().collect();
        }
    }
    repair_projection_types(&mut output, &known_nominals, variants)?;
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
    repair_projection_types(&mut output, &known_nominals, variants)?;
    Ok(output)
}
