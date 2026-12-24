use std::collections::{BTreeSet, HashSet};

use super::*;
use crate::compiler::native_ir::standard_abi;

pub(super) fn inventory_tuple_layouts(
    ty: &AbiType,
    module_name: &str,
    layouts: &mut BTreeMap<String, Arc<[u8]>>,
) -> Result<(), NativeIrError> {
    for argument in standard_abi::stored_arguments(&ty.constructor, &ty.arguments) {
        inventory_tuple_layouts(argument, module_name, layouts)?;
    }
    if ty.constructor != "$Tuple" {
        return Ok(());
    }
    let canonical = type_contract(ty, module_name)?;
    let descriptor = ManagedAggregateDescriptor::tuple(
        &canonical,
        ty.arguments
            .iter()
            .map(|field| managed_field_type_of(field, module_name))
            .collect::<Result<Vec<_>, _>>()?,
    )
    .map_err(|error| format!("error[self_host.native.tuple_layout]: {error}"))?;
    let encoded = Arc::<[u8]>::from(
        encode_aggregate_layout(&descriptor)
            .map_err(|error| format!("error[self_host.native.tuple_layout_abi]: {error}"))?,
    );
    if let Some(previous) = layouts.insert(canonical.clone(), encoded.clone()) {
        if previous.as_ref() != encoded.as_ref() {
            return Err((format!(
                "error[self_host.native.conflicting_tuple_layout]: semantic type {canonical:?} has multiple physical layouts"
            )).into());
        }
    }
    Ok(())
}

/// Inventories every concrete collection schema reachable from ABI type positions.
pub(in crate::compiler::native_ir) fn encoded_collection_layouts(
    envelopes: &[BackendEnvelope],
) -> Result<Vec<Arc<[u8]>>, NativeIrError> {
    let mut layouts = BTreeMap::<String, Arc<[u8]>>::new();
    for envelope in envelopes {
        let module_name = envelope.module.name.as_str();
        for layout in &envelope.module.structs {
            if !layout.type_parameters.is_empty() {
                continue;
            }
            for field in &layout.fields {
                if let Some(type_name) = field.type_name() {
                    inventory_collections(&parse_type(type_name)?, module_name, &mut layouts)?;
                }
            }
        }
        for function in &envelope.module.functions {
            for parameter in &function.parameters {
                inventory_collections(
                    &parse_type(&parameter.type_name)?,
                    module_name,
                    &mut layouts,
                )?;
            }
            inventory_collections(
                &parse_type(&function.return_type)?,
                module_name,
                &mut layouts,
            )?;
            for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
                inventory_collections(
                    &parse_type(&instruction.type_name)?,
                    module_name,
                    &mut layouts,
                )?;
                for operand_type in instruction.operand_types.iter().flatten() {
                    inventory_collections(&parse_type(operand_type)?, module_name, &mut layouts)?;
                }
            }
        }
    }
    let mut layouts = layouts.into_values().collect::<Vec<_>>();
    layouts.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
    Ok(layouts)
}

/// Resolves one closed ABI type into its direct NativeIR value kind.
///
/// Bare non-primitive names deliberately return `None`: their defining module
/// must be supplied by authoritative type resolution before a semantic ID can
/// be assigned safely.
pub(in crate::compiler::native_ir) fn native_type(
    type_name: &str,
) -> Result<Option<NativeType>, NativeIrError> {
    let ty = parse_type(type_name)?;
    native_type_of(&ty)
}

pub(super) fn native_type_of(ty: &AbiType) -> Result<Option<NativeType>, NativeIrError> {
    if ty.constructor == "$Function" {
        let (parameters, result) = function_signature(ty)?;
        let parameters = parameters
            .iter()
            .map(native_type_of)
            .map(|value| {
                value.and_then(|value| {
                    value.ok_or_else(|| "function parameter type is not closed".into())
                })
            })
            .collect::<Result<Vec<_>, NativeIrError>>()?;
        let result = native_type_of(result)?
            .ok_or_else(|| NativeIrError::from("function result type is not closed"))?;
        let parameter_boundaries = parameters
            .iter()
            .copied()
            .map(NativeType::boundary_type)
            .collect::<Vec<_>>();
        return Ok(Some(NativeType::ManagedRef(
            ManagedClosureDescriptor::semantic_id_for_signature(
                &parameter_boundaries,
                &[result.boundary_type()],
            )
            .map_err(|error| error.to_string())?,
        )));
    }
    if ty.constructor == "$Tuple" {
        return Ok(Some(NativeType::ManagedRef(
            SemanticTypeId::from_canonical(&type_contract(ty, "")?)
                .map_err(|error| error.to_string())?,
        )));
    }
    let short = standard_abi::primitive_name(&ty.constructor);
    if ty.arguments.is_empty() {
        return Ok(match short {
            "Unit" => Some(NativeType::Unit),
            "Bool" => Some(NativeType::Bool),
            "Int" => Some(NativeType::Int),
            "Float" => Some(NativeType::Float),
            "Atom" => Some(NativeType::Atom),
            "String" => Some(NativeType::StringRef),
            "Bytes" => Some(NativeType::BytesRef),
            "Binary" | "BitString" => Some(NativeType::BinaryRef),
            "Never" => Some(NativeType::ManagedRef(
                SemanticTypeId::from_canonical("Never").map_err(|error| error.to_string())?,
            )),
            "Dynamic" | "Term" => None,
            _ if ty.constructor.contains('.') => Some(NativeType::ManagedRef(
                SemanticTypeId::from_canonical(&nominal_contract(&ty.constructor, "")?)
                    .map_err(|error| error.to_string())?,
            )),
            _ => None,
        });
    }
    match ty.arguments.as_slice() {
        [_] if standard_abi::process_handle(&ty.constructor) => Ok(Some(NativeType::Int)),
        [payload] if standard_abi::message(&ty.constructor) => native_type_of(payload),
        _ if !context_free_closed(ty) => Ok(None),
        _ => Ok(Some(NativeType::ManagedRef(
            SemanticTypeId::from_canonical(&type_contract(ty, "")?)
                .map_err(|error| error.to_string())?,
        ))),
    }
}

pub(super) fn context_free_closed(ty: &AbiType) -> bool {
    let short = ty.constructor.rsplit('.').next().unwrap_or(&ty.constructor);
    if ty.constructor == "Array" {
        let [length, element] = ty.arguments.as_slice() else {
            return false;
        };
        return length.arguments.is_empty()
            && !length.constructor.is_empty()
            && length.constructor.bytes().all(|byte| byte.is_ascii_digit())
            && context_free_closed(element);
    }
    let constructor_is_closed = ty.constructor == "$Tuple"
        || ty.constructor == "$Function"
        || ty.constructor.contains('.')
        || matches!(
            short,
            "Unit"
                | "Bool"
                | "Int"
                | "Float"
                | "Atom"
                | "String"
                | "Bytes"
                | "Binary"
                | "BitString"
                | "Never"
                | "List"
                | "Map"
                | "Set"
                | "Option"
                | "Result"
                | "Iterator"
                | "Process"
                | "Message"
                | "Entry"
                | "Monitor"
                | "ResourceKind"
                | "Resource"
        );
    constructor_is_closed && ty.arguments.iter().all(context_free_closed)
}

fn closed_with_nominals(ty: &AbiType, known_nominals: &BTreeSet<String>) -> bool {
    let short = ty.constructor.rsplit('.').next().unwrap_or(&ty.constructor);
    if ty.constructor == "Array" {
        let [length, element] = ty.arguments.as_slice() else {
            return false;
        };
        return length.arguments.is_empty()
            && !length.constructor.is_empty()
            && length.constructor.bytes().all(|byte| byte.is_ascii_digit())
            && closed_with_nominals(element, known_nominals);
    }
    let constructor_is_closed = ty.constructor == "$Tuple"
        || ty.constructor == "$Function"
        || ty.constructor.contains('.')
        || known_nominals.contains(&ty.constructor)
        || known_nominals.contains(short)
        || matches!(
            short,
            "Unit"
                | "Bool"
                | "Int"
                | "Float"
                | "Atom"
                | "String"
                | "Bytes"
                | "Binary"
                | "BitString"
                | "Never"
                | "List"
                | "Map"
                | "Set"
                | "Option"
                | "Result"
                | "Iterator"
                | "Process"
                | "Message"
                | "Entry"
                | "Monitor"
                | "ResourceKind"
                | "Resource"
        );
    constructor_is_closed
        && ty
            .arguments
            .iter()
            .all(|argument| closed_with_nominals(argument, known_nominals))
}

pub(in crate::compiler::native_ir) fn closed_type_with_nominals(
    type_name: &str,
    known_nominals: &BTreeSet<String>,
) -> Result<bool, NativeIrError> {
    Ok(closed_with_nominals(
        &parse_type(type_name)?,
        known_nominals,
    ))
}

fn collect_open_parameters_with_nominals(
    ty: &AbiType,
    known_nominals: &BTreeSet<String>,
    output: &mut BTreeSet<String>,
) {
    let short = ty.constructor.rsplit('.').next().unwrap_or(&ty.constructor);
    if ty.arguments.is_empty()
        && matches!(
            short,
            "Process" | "Entry" | "Monitor" | "ResourceKind" | "Resource"
        )
        && !known_nominals.contains(&ty.constructor)
        && !known_nominals.contains(short)
    {
        output.insert(ty.constructor.clone());
        return;
    }
    if ty.arguments.is_empty() && !closed_with_nominals(ty, known_nominals) {
        if !matches!(ty.constructor.as_str(), "Dynamic" | "Term" | "") {
            output.insert(ty.constructor.clone());
        }
        return;
    }
    for argument in &ty.arguments {
        collect_open_parameters_with_nominals(argument, known_nominals, output);
    }
}

pub(in crate::compiler::native_ir) fn open_type_parameters_with_nominals(
    type_name: &str,
    known_nominals: &BTreeSet<String>,
    output: &mut BTreeSet<String>,
) -> Result<(), NativeIrError> {
    collect_open_parameters_with_nominals(&parse_type(type_name)?, known_nominals, output);
    Ok(())
}

fn qualify_known_nominals_at(ty: &mut AbiType, canonical: &BTreeMap<String, String>) {
    if let Some(qualified) = canonical.get(&ty.constructor) {
        ty.constructor.clone_from(qualified);
    }
    for argument in &mut ty.arguments {
        qualify_known_nominals_at(argument, canonical);
    }
}

pub(in crate::compiler::native_ir) fn qualify_known_nominals(
    type_name: &str,
    canonical: &BTreeMap<String, String>,
) -> Result<String, NativeIrError> {
    let mut ty = parse_type(type_name)?;
    qualify_known_nominals_at(&mut ty, canonical);
    abi_type_source(&ty)
}

fn substitute_abi_type(
    ty: &AbiType,
    substitutions: &BTreeMap<String, String>,
) -> Result<AbiType, NativeIrError> {
    if ty.arguments.is_empty() {
        if let Some(replacement) = substitutions.get(&ty.constructor) {
            return parse_type(replacement);
        }
    }
    Ok(AbiType {
        constructor: ty.constructor.clone(),
        arguments: ty
            .arguments
            .iter()
            .map(|argument| substitute_abi_type(argument, substitutions))
            .collect::<Result<Vec<_>, _>>()?,
    })
}

pub(in crate::compiler::native_ir) fn substitute_type(
    type_name: &str,
    substitutions: &BTreeMap<String, String>,
) -> Result<String, NativeIrError> {
    abi_type_source(&substitute_abi_type(
        &parse_type(type_name)?,
        substitutions,
    )?)
}

fn unify_abi_type(
    template: &AbiType,
    actual: &AbiType,
    parameters: &HashSet<String>,
    substitutions: &mut BTreeMap<String, String>,
) -> Result<(), NativeIrError> {
    if template.arguments.is_empty() && parameters.contains(&template.constructor) {
        let actual = abi_type_source(actual)?;
        if let Some(previous) = substitutions.insert(template.constructor.clone(), actual.clone()) {
            if previous != actual {
                return Err(format!(
                    "generic parameter `{}` resolves to both `{previous}` and `{actual}`",
                    template.constructor
                )
                .into());
            }
        }
        return Ok(());
    }
    if template.constructor != actual.constructor
        || template.arguments.len() != actual.arguments.len()
    {
        return Err(format!(
            "generic template `{}` does not unify with `{}`",
            abi_type_source(template)?,
            abi_type_source(actual)?
        )
        .into());
    }
    for (template, actual) in template.arguments.iter().zip(&actual.arguments) {
        unify_abi_type(template, actual, parameters, substitutions)?;
    }
    Ok(())
}

pub(in crate::compiler::native_ir) fn unify_type(
    template: &str,
    actual: &str,
    parameters: &[String],
    substitutions: &mut BTreeMap<String, String>,
) -> Result<(), NativeIrError> {
    let parameters = parameters.iter().cloned().collect::<HashSet<_>>();
    unify_abi_type(
        &parse_type(template)?,
        &parse_type(actual)?,
        &parameters,
        substitutions,
    )
}

pub(super) fn lower_field(
    field: &IrStructField,
    module_name: &str,
    layout_name: &str,
) -> Result<(String, ManagedFieldType), NativeIrError> {
    let IrStructField::Typed { name, type_name } = field else {
        return Err((format!(
            "error[self_host.native.legacy_struct_layout]: layout {layout_name:?} field {:?} has no ABI-1.2 type",
            field.name()
        )).into());
    };
    Ok((
        name.clone(),
        managed_field_type(type_name, module_name).map_err(|error| {
            format!(
                "error[self_host.native.struct_field_type]: layout {layout_name:?} field {name:?}: {error}"
            )
        })?,
    ))
}

pub(super) fn managed_field_type(
    type_name: &str,
    module_name: &str,
) -> Result<ManagedFieldType, NativeIrError> {
    managed_field_type_of(&parse_type(type_name)?, module_name)
}

pub(super) fn parse_type(source: &str) -> Result<AbiType, NativeIrError> {
    if source.len() > 4_096 {
        return Err("type contract exceeds the 4096-byte ABI bound".into());
    }
    parse_type_at(source.trim(), 0)
}

/// The final child is the result even for a nullary function. Neither the
/// native descriptor nor a reconstructed annotation can invent a result.
fn function_signature(ty: &AbiType) -> Result<(&[AbiType], &AbiType), NativeIrError> {
    let (result, parameters) = ty
        .arguments
        .split_last()
        .ok_or_else(|| NativeIrError::from("function type has no result contract"))?;
    Ok((parameters, result))
}

pub(super) fn abi_type_source(value: &AbiType) -> Result<String, NativeIrError> {
    fn arguments(values: &[AbiType]) -> Result<String, NativeIrError> {
        Ok(values
            .iter()
            .map(abi_type_source)
            .collect::<Result<Vec<_>, _>>()?
            .join(", "))
    }
    match value.constructor.as_str() {
        "$Function" => {
            let (parameters, result) = function_signature(value)?;
            Ok(format!(
                "({}) -> {}",
                arguments(parameters)?,
                abi_type_source(result)?
            ))
        }
        "$Tuple" => Ok(format!("({})", arguments(&value.arguments)?)),
        _ if value.arguments.is_empty() => Ok(value.constructor.clone()),
        name => Ok(format!("{name}[{}]", arguments(&value.arguments)?)),
    }
}

pub(super) fn parse_type_at(source: &str, depth: usize) -> Result<AbiType, NativeIrError> {
    if depth >= 64 {
        return Err("type contract exceeds the 64-level nesting bound".into());
    }
    if source.is_empty() {
        return Err("empty type contract".into());
    }
    if let Some(arrow) = super::super::top_level_arrow(source) {
        let parameters = source[..arrow].trim();
        let result = source[arrow + 2..].trim();
        if parameters.len() < 2 || !parameters.starts_with('(') || !parameters.ends_with(')') {
            return Err("function parameter types must be enclosed in parentheses".into());
        }
        if result.is_empty() {
            return Err("function result type is empty".into());
        }
        let inner = parameters[1..parameters.len() - 1].trim();
        let mut arguments = if inner.is_empty() {
            Vec::new()
        } else {
            split_type_arguments(inner)?
                .into_iter()
                .map(|argument| parse_type_at(argument, depth + 1))
                .collect::<Result<Vec<_>, _>>()?
        };
        arguments.push(parse_type_at(result, depth + 1)?);
        return Ok(AbiType {
            constructor: "$Function".into(),
            arguments,
        });
    }
    if (source.starts_with('(') && source.ends_with(')'))
        || (source.starts_with('{') && source.ends_with('}'))
    {
        let inner = source[1..source.len() - 1].trim();
        let arguments = if inner.is_empty() {
            Vec::new()
        } else {
            split_type_arguments(inner)?
                .into_iter()
                .map(|argument| parse_type_at(argument, depth + 1))
                .collect::<Result<Vec<_>, _>>()?
        };
        return Ok(AbiType {
            constructor: "$Tuple".into(),
            arguments,
        });
    }
    let Some(open) = source.find('[') else {
        if is_nominal_identity(source) {
            return Ok(AbiType {
                constructor: source.into(),
                arguments: Vec::new(),
            });
        }
        return Err((format!("unsupported type contract {source:?}")).into());
    };
    if !source.ends_with(']') || !is_nominal_identity(source[..open].trim()) {
        return Err((format!("malformed type application {source:?}")).into());
    }
    let constructor = source[..open].trim();
    let arguments = split_type_arguments(&source[open + 1..source.len() - 1])?
        .into_iter()
        .enumerate()
        .map(|(index, argument)| {
            if constructor == "Array"
                && index == 0
                && !argument.is_empty()
                && argument.bytes().all(|byte| byte.is_ascii_digit())
            {
                Ok(AbiType {
                    constructor: argument.into(),
                    arguments: Vec::new(),
                })
            } else {
                parse_type_at(argument, depth + 1)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if arguments.is_empty() || arguments.len() > 256 {
        return Err((format!("invalid type application arity in {source:?}")).into());
    }
    Ok(AbiType {
        constructor: constructor.into(),
        arguments,
    })
}

pub(super) fn split_type_arguments(source: &str) -> Result<Vec<&str>, NativeIrError> {
    let mut brackets = 0_usize;
    let mut parentheses = 0_usize;
    let mut braces = 0_usize;
    let mut start = 0_usize;
    let mut arguments = Vec::new();
    for (index, character) in source.char_indices() {
        match character {
            '[' => brackets = brackets.saturating_add(1),
            ']' => {
                brackets = brackets
                    .checked_sub(1)
                    .ok_or_else(|| "unbalanced type application".to_string())?;
            }
            '(' => parentheses = parentheses.saturating_add(1),
            ')' => {
                parentheses = parentheses
                    .checked_sub(1)
                    .ok_or_else(|| "unbalanced tuple type".to_string())?;
            }
            '{' => braces = braces.saturating_add(1),
            '}' => {
                braces = braces
                    .checked_sub(1)
                    .ok_or_else(|| "unbalanced record type".to_string())?;
            }
            ',' if brackets == 0 && parentheses == 0 && braces == 0 => {
                arguments.push(source[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    if brackets != 0 || parentheses != 0 || braces != 0 {
        return Err("unbalanced type application".into());
    }
    arguments.push(source[start..].trim());
    if arguments.iter().any(|argument| argument.is_empty()) {
        return Err("empty type application argument".into());
    }
    Ok(arguments)
}

pub(super) fn managed_field_type_of(
    ty: &AbiType,
    module_name: &str,
) -> Result<ManagedFieldType, NativeIrError> {
    let short = standard_abi::primitive_name(&ty.constructor);
    if ty.arguments.is_empty() {
        return Ok(match short {
            "Unit" => ManagedFieldType::Unit,
            "Bool" => ManagedFieldType::Bool,
            "Int" => ManagedFieldType::Int,
            "Float" => ManagedFieldType::Float,
            "Atom" => ManagedFieldType::Atom,
            "String" => reference("std.core.String")?,
            "Bytes" => reference("std.binary.Bytes")?,
            "Binary" | "BitString" => reference("std.binary.Binary")?,
            "Dynamic" | "Term" => {
                return Err((format!(
                    "open type {:?} has no closed managed layout",
                    ty.constructor
                ))
                .into());
            }
            _ => reference(&type_contract(ty, module_name)?)?,
        });
    }
    match ty.arguments.as_slice() {
        [_] if standard_abi::process_handle(&ty.constructor) => Ok(ManagedFieldType::Int),
        [payload] if standard_abi::message(&ty.constructor) => {
            managed_field_type_of(payload, module_name)
        }
        _ => reference(&type_contract(ty, module_name)?),
    }
}

pub(super) fn type_contract(ty: &AbiType, module_name: &str) -> Result<String, NativeIrError> {
    if ty.constructor == "$Tuple" {
        return Ok(format!(
            "Tuple({})",
            ty.arguments
                .iter()
                .map(|argument| type_contract(argument, module_name))
                .collect::<Result<Vec<_>, _>>()?
                .join(",")
        ));
    }
    if ty.arguments.is_empty() {
        return match standard_abi::primitive_name(&ty.constructor) {
            primitive @ ("Unit" | "Bool" | "Int" | "Float" | "Atom" | "String" | "Binary"
            | "BitString" | "Bytes" | "Never") => Ok(primitive.into()),
            _ => nominal_contract(&ty.constructor, module_name),
        };
    }
    if ty.constructor == "Array" {
        let [length, element] = ty.arguments.as_slice() else {
            return Err("Array requires a size and element type".into());
        };
        length
            .constructor
            .parse::<usize>()
            .map_err(|_| "Array size must be a concrete non-negative integer".to_string())?;
        if !length.arguments.is_empty() {
            return Err("Array size must not have type arguments".into());
        }
        return Ok(format!(
            "Apply({};{},{})",
            ty.constructor,
            length.constructor,
            type_contract(element, module_name)?
        ));
    }
    let arguments = ty
        .arguments
        .iter()
        .map(|argument| type_contract(argument, module_name))
        .collect::<Result<Vec<_>, _>>()?
        .join(",");
    Ok(format!("Apply({};{arguments})", ty.constructor))
}

pub(super) fn inventory_collections(
    ty: &AbiType,
    module_name: &str,
    layouts: &mut BTreeMap<String, Arc<[u8]>>,
) -> Result<(), NativeIrError> {
    for argument in standard_abi::stored_arguments(&ty.constructor, &ty.arguments) {
        inventory_collections(argument, module_name, layouts)?;
    }
    let name = &ty.constructor;
    let descriptor = match ty.arguments.as_slice() {
        [element] if standard_abi::list(name) => Some(ManagedCollectionDescriptor::list(
            &type_contract(ty, module_name)?,
            managed_field_type_of(element, module_name)?,
        )),
        [key, value] if standard_abi::map(name) => Some(ManagedCollectionDescriptor::map(
            &type_contract(ty, module_name)?,
            managed_field_type_of(key, module_name)?,
            managed_field_type_of(value, module_name)?,
        )),
        [element] if standard_abi::set(name) => Some(ManagedCollectionDescriptor::set(
            &type_contract(ty, module_name)?,
            managed_field_type_of(element, module_name)?,
        )),
        _ if standard_abi::list(name) || standard_abi::map(name) || standard_abi::set(name) => {
            return Err((format!(
                "error[self_host.native.collection_arity]: invalid collection type {:?}",
                ty.constructor
            ))
            .into());
        }
        _ => None,
    };
    let Some(descriptor) = descriptor else {
        return Ok(());
    };
    let descriptor = descriptor
        .map_err(|error| format!("error[self_host.native.collection_layout]: {error}"))?;
    let canonical = descriptor.canonical_type().to_owned();
    let encoded = Arc::<[u8]>::from(
        encode_collection_layout(&descriptor)
            .map_err(|error| format!("error[self_host.native.collection_layout]: {error}"))?,
    );
    if let Some(previous) = layouts.insert(canonical.clone(), encoded.clone()) {
        if previous.as_ref() != encoded.as_ref() {
            return Err((format!(
                "error[self_host.native.conflicting_collection_layout]: semantic type {canonical:?} has multiple physical layouts"
            )).into());
        }
    }
    Ok(())
}

pub(super) fn reference(canonical: &str) -> Result<ManagedFieldType, NativeIrError> {
    SemanticTypeId::from_canonical(canonical)
        .map(ManagedFieldType::Reference)
        .map_err(|error| NativeIrError::from(error.to_string()))
}

pub(super) fn nominal_contract(identity: &str, module_name: &str) -> Result<String, NativeIrError> {
    let identity = identity.trim();
    if !is_nominal_identity(identity) {
        return Err((format!("invalid nominal type identity {identity:?}")).into());
    }
    let qualified = if identity.contains('.') || module_name.is_empty() {
        identity.to_owned()
    } else {
        format!("{module_name}.{identity}")
    };
    Ok(format!("Named({qualified})"))
}

pub(super) fn is_nominal_identity(identity: &str) -> bool {
    !identity.is_empty()
        && identity.split('.').all(|part| {
            let mut characters = part.chars();
            characters
                .next()
                .is_some_and(|character| character == '_' || character.is_ascii_alphabetic())
                && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
        })
}

#[cfg(test)]
#[test]
fn qualified_user_handles_keep_their_reference_in_values_and_fields() {
    for name in [
        "Process",
        "Entry",
        "ResourceKind",
        "Resource",
        "Monitor",
        "Message",
    ] {
        let ty = parse_type(&format!("user.{name}[Int]")).unwrap();
        let expected = SemanticTypeId::from_canonical(&format!("Apply(user.{name};Int)")).unwrap();
        assert_eq!(
            native_type_of(&ty).unwrap(),
            Some(NativeType::ManagedRef(expected))
        );
        assert_eq!(
            managed_field_type_of(&ty, "user").unwrap(),
            ManagedFieldType::Reference(expected)
        );
        let module = if name == "Message" {
            "std.vm.Message"
        } else {
            "std.vm.Process"
        };
        let standard = parse_type(&format!("{module}.{name}[Int]")).unwrap();
        assert_eq!(native_type_of(&standard).unwrap(), Some(NativeType::Int));
        assert_eq!(
            managed_field_type_of(&standard, "user").unwrap(),
            ManagedFieldType::Int
        );
    }
}
