use super::*;

fn pattern_binding_types_compatible(metadata: &AbiType, resolved: &AbiType) -> bool {
    if metadata == resolved {
        return true;
    }
    nominal_names_compatible(&metadata.constructor, &resolved.constructor)
        && metadata.arguments.len() == resolved.arguments.len()
        && metadata
            .arguments
            .iter()
            .zip(&resolved.arguments)
            .all(|(metadata, resolved)| pattern_binding_types_compatible(metadata, resolved))
}

fn nominal_names_compatible(left: &str, right: &str) -> bool {
    left == right
        || ((!left.contains('.') || !right.contains('.'))
            && left.rsplit('.').next() == right.rsplit('.').next())
}

fn pattern_type_candidates(
    ty: &AbiType,
    catalogs: PatternCatalogs<'_>,
) -> Result<Vec<AbiType>, NativeIrError> {
    let mut argument_sets = vec![Vec::<AbiType>::new()];
    for argument in &ty.arguments {
        let candidates = pattern_type_candidates(argument, catalogs)?;
        let mut expanded = Vec::new();
        for prefix in &argument_sets {
            for candidate in &candidates {
                if expanded.len() >= 256 {
                    return Err(
                        "error[self_host.native.pattern_binding]: type qualification exceeds the 256-candidate bound"
                            .into(),
                    );
                }
                let mut values = prefix.clone();
                values.push(candidate.clone());
                expanded.push(values);
            }
        }
        argument_sets = expanded;
    }
    let short = ty.constructor.rsplit('.').next().unwrap_or(&ty.constructor);
    let mut owners = catalogs
        .structs
        .into_iter()
        .flat_map(|structs| structs.keys())
        .filter(|identity| identity.rsplit('.').next() == Some(short))
        .cloned()
        .collect::<Vec<_>>();
    if let Some(variants) = catalogs.variants {
        if let Some(owner) = variants.canonical_owners().get(short) {
            owners.push(owner.clone());
        }
    }
    owners.sort();
    owners.dedup();
    let mut output = Vec::new();
    for arguments in argument_sets {
        let unresolved = AbiType {
            constructor: ty.constructor.clone(),
            arguments,
        };
        if unresolved.constructor.contains('.')
            || context_free_closed(&unresolved)
            || owners.is_empty()
        {
            output.push(unresolved);
            continue;
        }
        for owner in &owners {
            let candidate = AbiType {
                constructor: owner.clone(),
                arguments: unresolved.arguments.clone(),
            };
            if !output.contains(&candidate) {
                output.push(candidate);
            }
        }
    }
    Ok(output)
}

fn qualify_pattern_type(
    ty: &AbiType,
    catalogs: PatternCatalogs<'_>,
    expected: Option<&AbiType>,
) -> Result<AbiType, NativeIrError> {
    let mut candidates = pattern_type_candidates(ty, catalogs)?;
    if let Some(expected) = expected {
        candidates.retain(|candidate| pattern_binding_types_compatible(candidate, expected));
    }
    match candidates.as_slice() {
        [candidate] => Ok(candidate.clone()),
        [] => Err(format!(
            "error[self_host.native.pattern_binding]: nominal type `{}` has no canonical owner compatible with its resolved type",
            abi_type_source(ty)?
        )
        .into()),
        _ => Err(format!(
            "error[self_host.native.pattern_binding]: nominal type `{}` has ambiguous canonical owners: {}",
            abi_type_source(ty)?,
            candidates
                .iter()
                .map(abi_type_source)
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        )
        .into()),
    }
}

fn qualify_pattern_source(
    ty: &AbiType,
    catalogs: PatternCatalogs<'_>,
    instruction: &IrInstruction,
    environment_semantic: SemanticTypeId,
) -> Result<AbiType, NativeIrError> {
    let mut compatible = Vec::new();
    for candidate in pattern_type_candidates(ty, catalogs)? {
        let source_name = abi_type_source(&candidate)?;
        let mut prepare = instruction.clone();
        prepare.opcode = "prepare-pattern".into();
        prepare.result = None;
        prepare.operands = vec!["$subject".into()];
        if instruction.operands.get(3).map(String::as_str) != Some("pattern-v2") {
            prepare.operands.push("pattern-v2".into());
        }
        prepare
            .operands
            .extend(instruction.operands.iter().skip(3).cloned());
        prepare.operand_types = vec![Some(source_name)];
        prepare.operand_types.resize(prepare.operands.len(), None);
        prepare.type_name = "PatternMatch".into();
        prepare.continuation_ordinal = None;
        prepare.try_region = None;
        let Ok((descriptor, _encoded)) = pattern_layout(&prepare) else {
            continue;
        };
        if descriptor.managed().semantic_id() == environment_semantic {
            compatible.push(candidate);
        }
    }
    match compatible.as_slice() {
        [candidate] => Ok(candidate.clone()),
        [] => Err(
            "error[self_host.native.pattern_binding]: no canonical source type matches the pattern environment"
                .into(),
        ),
        _ => Err(
            "error[self_host.native.pattern_binding]: multiple canonical source types match the pattern environment"
                .into(),
        ),
    }
}

/// Lowers one recursively validated pattern into a managed match environment.
#[cfg(test)]
pub(in crate::compiler::native_ir) fn prepare_pattern_expr(
    instruction: &IrInstruction,
    subject: NativeExpr,
    subject_type: NativeType,
) -> Result<(NativeExpr, NativeType), NativeIrError> {
    prepare_pattern_expr_with_catalogs(instruction, subject, subject_type, None, None)
}

pub(in crate::compiler::native_ir) fn prepare_pattern_expr_with_catalogs(
    instruction: &IrInstruction,
    subject: NativeExpr,
    subject_type: NativeType,
    variants: Option<&crate::self_host_variant_ir::VariantCatalog>,
    structs: Option<&StructPatternCatalog>,
) -> Result<(NativeExpr, NativeType), NativeIrError> {
    let catalogs = PatternCatalogs { variants, structs };
    let (_subject_name, pattern) =
        super::super::self_host_pattern_ir::decode_prepare_pattern(instruction)?;
    let declared_source = instruction
        .operand_types
        .first()
        .and_then(Option::as_deref)
        .ok_or_else(|| {
            "error[self_host.native.pattern_source_type]: prepare-pattern subject has no type"
                .to_string()
        })?;
    let source = parse_type(declared_source)?;
    validate_pattern_shape_with_catalogs(&pattern, &source, declared_source, catalogs)?;
    if native_type(declared_source)? != Some(subject_type) {
        return Err("error[self_host.native.pattern_source_type]: pattern type evidence disagrees with its SSA producer"
                .into());
    }
    let matched = pattern_predicate_with_catalogs(
        &pattern,
        subject.clone(),
        &source,
        declared_source,
        catalogs,
    )?;
    let (descriptor, encoded_layout) = pattern_layout(instruction)?;
    let semantic = descriptor.managed().semantic_id();
    let fields = if super::super::self_host_pattern_ir::prepare_pattern_deferred(instruction) {
        vec![matched, subject]
    } else {
        let binding_guard = matched.clone();
        let mut fields = vec![matched];
        for binding in pattern.bindings() {
            let binding_type = binding_type_at_pattern_with_catalogs(
                &pattern,
                &source,
                declared_source,
                &binding.path,
                catalogs,
            )?;
            let native_binding_type = native_type_of(&binding_type)?.ok_or_else(|| {
                "error[self_host.native.pattern_binding_shape]: binding type is not native"
                    .to_string()
            })?;
            let projected = project_pattern_binding_path_with_catalogs(
                &pattern,
                &source,
                declared_source,
                subject.clone(),
                &binding.path,
                catalogs,
            )?;
            fields.push(if binding_path_crosses_list(&pattern, &binding.path) {
                guarded_binding(
                    binding_guard.clone(),
                    projected,
                    native_binding_type,
                    &binding_type,
                )?
            } else {
                projected
            });
        }
        fields
    };
    Ok((
        NativeExpr::Construct {
            descriptor,
            encoded_layout,
            fields,
        },
        NativeType::ManagedRef(semantic),
    ))
}

/// Projects match status or the root binding from a managed pattern environment.
#[cfg(test)]
pub(in crate::compiler::native_ir) fn pattern_environment_expr(
    instruction: &IrInstruction,
    environment: NativeExpr,
    environment_type: NativeType,
) -> Result<Option<(NativeExpr, NativeType)>, NativeIrError> {
    pattern_environment_expr_with_catalogs(instruction, environment, environment_type, None, None)
}

pub(in crate::compiler::native_ir) fn pattern_environment_expr_with_catalogs(
    instruction: &IrInstruction,
    environment: NativeExpr,
    environment_type: NativeType,
    variants: Option<&crate::self_host_variant_ir::VariantCatalog>,
    structs: Option<&StructPatternCatalog>,
) -> Result<Option<(NativeExpr, NativeType)>, NativeIrError> {
    let catalogs = PatternCatalogs { variants, structs };
    if !matches!(
        instruction.opcode.as_str(),
        "pattern-matched" | "get-pattern-binding"
    ) {
        return Ok(None);
    }
    let NativeType::ManagedRef(semantic) = environment_type else {
        return Err(
            "error[self_host.native.pattern_environment]: pattern environment is not managed"
                .into(),
        );
    };
    if instruction.opcode == "get-pattern-binding" && instruction.operands.len() > 2 {
        let (selector, source_name, pattern) =
            super::super::self_host_pattern_ir::decode_binding_pattern(instruction)?;
        let source =
            qualify_pattern_source(&parse_type(source_name)?, catalogs, instruction, semantic)?;
        let resolved_source_name = abi_type_source(&source)?;
        let source_type = native_type_of(&source)?.ok_or_else(|| {
            "error[self_host.native.pattern_binding]: binding source type is unsupported"
                .to_string()
        })?;
        let binding = pattern.bindings().into_iter().nth(selector).ok_or_else(|| {
            format!(
                "error[self_host.native.pattern_binding]: binding selector {selector} is out of range"
            )
        })?;
        let binding_type = binding_type_at_pattern_with_catalogs(
            &pattern,
            &source,
            &resolved_source_name,
            &binding.path,
            catalogs,
        )?;
        let declared_binding_type = qualify_pattern_type(
            &parse_type(&instruction.type_name)?,
            catalogs,
            Some(&binding_type),
        )?;
        if !pattern_binding_types_compatible(&binding_type, &declared_binding_type) {
            return Err(("error[self_host.native.pattern_binding]: binding result type disagrees with pattern metadata"
                    .to_string()).into());
        }
        let result_type = native_type_of(&declared_binding_type)?.ok_or_else(|| {
            "error[self_host.native.pattern_binding]: binding result type is unsupported"
                .to_string()
        })?;
        let encoded = if source_type.is_managed_reference() {
            encode_aggregate_field_operation(semantic, 1)
        } else {
            encode_aggregate_scalar_field_operation(semantic, 1)
        }
        .map_err(|error| format!("error[self_host.native.pattern_projection_abi]: {error}"))?;
        let subject = NativeExpr::ManagedOperation {
            encoded: Arc::from(encoded),
            args: vec![environment],
        };
        return Ok(Some((
            project_pattern_binding_path_with_catalogs(
                &pattern,
                &source,
                &resolved_source_name,
                subject,
                &binding.path,
                catalogs,
            )?,
            result_type,
        )));
    }
    let (field, result_type) = if instruction.opcode == "pattern-matched" {
        (0_usize, NativeType::Bool)
    } else {
        let selector = instruction.operands.get(1).ok_or_else(|| {
            "error[self_host.native.pattern_binding]: missing binding selector".to_string()
        })?;
        let selector = selector.parse::<usize>().map_err(|_| {
            format!(
                "error[self_host.native.pattern_binding]: binding selector {selector:?} is not an index"
            )
        })?;
        let result_type = native_type(&instruction.type_name)?.ok_or_else(|| {
            "error[self_host.native.pattern_binding]: binding result type is unsupported"
                .to_string()
        })?;
        (
            selector.checked_add(1).ok_or_else(|| {
                "error[self_host.native.pattern_binding]: binding selector overflows".to_string()
            })?,
            result_type,
        )
    };
    let encoded = if result_type.is_managed_reference() {
        encode_aggregate_field_operation(semantic, field)
    } else {
        encode_aggregate_scalar_field_operation(semantic, field)
    }
    .map_err(|error| format!("error[self_host.native.pattern_projection_abi]: {error}"))?;
    Ok(Some((
        NativeExpr::ManagedOperation {
            encoded: Arc::from(encoded),
            args: vec![environment],
        },
        result_type,
    )))
}
