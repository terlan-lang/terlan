//! Fail-closed ABI-1 to NativeIR adapter for the first self-hosted scalar slice.

#[path = "self_host_adapter/expressions.rs"]
mod expressions;
pub(super) use expressions::decoded_string_literal;
use expressions::*;
#[path = "self_host_adapter/regions.rs"]
mod regions;
use regions::*;
#[path = "self_host_adapter/instructions.rs"]
mod instructions;
use instructions::*;
#[path = "self_host_adapter/control_flow.rs"]
mod control_flow;
use control_flow::*;
#[path = "self_host_adapter/generic_specialization.rs"]
mod generic_specialization;

use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_binary_literal, encode_closure_allocation, encode_list_concat_operation,
    encode_list_empty_operation, encode_list_first_option_operation,
    encode_list_is_empty_operation, encode_list_length_operation,
    encode_list_rest_option_operation, encode_list_subtract_operation,
    encode_managed_value_equal_operation, managed_binary_semantic_id, managed_bytes_semantic_id,
    managed_string_semantic_id, ManagedClosureDescriptor,
};
use crate::self_host_ir::ABI_MINOR;
use crate::self_host_ir::{
    BackendEnvelope, IrBlock, IrFunction, IrInstruction, IrRegion, IrStructField, IrTryRegion,
};
#[cfg(test)]
use crate::self_host_ir::{IrParameter, IrTerminator};

use super::function_lowering::{NativeContinuation, NativeFunction, NativeModule};
use super::identity::stable_export_id;
use super::model::{NativeBinaryOperator, NativeExpr, NativeTransitionOperation, NativeType};

type ValueCatalog = HashMap<String, (usize, NativeType)>;

#[derive(Clone, Debug)]
struct LocalFunction {
    index: usize,
    capture_count: usize,
    parameters: Vec<NativeType>,
    result: NativeType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LocalStructField {
    pub(super) index: usize,
    pub(super) type_name: String,
}

struct FunctionCatalog {
    callables: HashMap<(String, String, usize), LocalFunction>,
    structs: HashMap<String, HashMap<String, LocalStructField>>,
    variants: Option<crate::self_host_variant_ir::VariantCatalog>,
}

impl FunctionCatalog {
    fn new() -> Self {
        Self {
            callables: HashMap::new(),
            structs: HashMap::new(),
            variants: None,
        }
    }
}

impl Deref for FunctionCatalog {
    type Target = HashMap<(String, String, usize), LocalFunction>;

    fn deref(&self) -> &Self::Target {
        &self.callables
    }
}

impl DerefMut for FunctionCatalog {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.callables
    }
}

const MAX_APPLICATION_MODULES: usize = 4_096;
const MAX_APPLICATION_FUNCTIONS: usize = 1_000_000;
const MAX_MODULE_FUNCTIONS: usize = 65_536;
const MAX_FUNCTION_BLOCKS: usize = 65_536;
const MAX_FUNCTION_INSTRUCTIONS: usize = 1_000_000;
const MAX_CFG_EXPANSIONS: usize = 4_000_000;
const MAX_INSTRUCTION_OPERANDS: usize = 65_536;
const MAX_IDENTITY_BYTES: usize = 4_096;

fn adapter_error(context: &str, message: impl AsRef<str>) -> String {
    format!(
        "error[self-host.native-adapter.{context}]: {}",
        message.as_ref()
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FunctionParameterError {
    message: &'static str,
}

fn split_function_parameters(source: &str) -> Result<Vec<&str>, FunctionParameterError> {
    if source.trim().is_empty() {
        return Ok(Vec::new());
    }
    let bytes = source.as_bytes();
    let (mut round, mut square, mut brace) = (0usize, 0usize, 0usize);
    let mut start = 0usize;
    let mut values = Vec::new();
    for (index, byte) in bytes.iter().copied().enumerate() {
        match byte {
            b'(' => round += 1,
            b')' => round = round.saturating_sub(1),
            b'[' => square += 1,
            b']' => square = square.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b',' if round == 0 && square == 0 && brace == 0 => {
                let value = source[start..index].trim();
                if value.is_empty() {
                    return Err(FunctionParameterError {
                        message: "function parameter type is empty",
                    });
                }
                values.push(value);
                start = index + 1;
            }
            _ => {}
        }
    }
    let value = source[start..].trim();
    if value.is_empty() {
        return Err(FunctionParameterError {
            message: "function parameter type is empty",
        });
    }
    values.push(value);
    Ok(values)
}

fn native_function_type(type_name: &str) -> Result<Option<NativeType>, String> {
    let source = type_name.trim();
    let Some(arrow) = super::top_level_arrow(source) else {
        return Ok(None);
    };
    let parameters = source[..arrow].trim();
    let result = source[arrow + 2..].trim();
    if parameters.len() < 2 || !parameters.starts_with('(') || !parameters.ends_with(')') {
        return Err(adapter_error(
            "function_type",
            "function parameter types must be enclosed in parentheses",
        ));
    }
    if result.is_empty() {
        return Err(adapter_error(
            "function_type",
            "function result type is empty",
        ));
    }
    let parameters = split_function_parameters(&parameters[1..parameters.len() - 1])
        .map_err(|error| adapter_error("function_type", error.message))?
        .into_iter()
        .map(native_type)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(closure_type(&parameters, native_type(result)?)?))
}

fn native_type(type_name: &str) -> Result<NativeType, String> {
    if let Some(native) = native_function_type(type_name)? {
        return Ok(native);
    }
    if let Some(native) = super::self_host_managed_layouts::native_type(type_name)? {
        return Ok(native);
    }
    match type_name {
        "Unit" => Ok(NativeType::Unit),
        "Int" => Ok(NativeType::Int),
        "Float" => Ok(NativeType::Float),
        "Bool" => Ok(NativeType::Bool),
        "Atom" => Ok(NativeType::Atom),
        "String" => Ok(NativeType::StringRef),
        "Bytes" => Ok(NativeType::BytesRef),
        "Binary" => Ok(NativeType::BinaryRef),
        "" | "Dynamic" => Err(adapter_error(
            "type",
            format!("unresolved or dynamic type `{type_name}` cannot enter direct native lowering"),
        )),
        other => Err(adapter_error(
            "type",
            format!("managed type `{other}` does not yet have an ABI-1 layout adapter"),
        )),
    }
}

#[cfg(test)]
#[path = "self_host_adapter_map_construct_test.rs"]
mod map_construct_tests;

#[cfg(test)]
#[path = "self_host_adapter_try_region_test.rs"]
mod try_region_tests;

fn call_instruction(opcode: &str) -> bool {
    matches!(
        opcode,
        "call-local"
            | "call-import"
            | "call-local-mut-receiver"
            | "call-import-mut-receiver"
            | "call-value"
    )
}

fn validate_actor_sites(
    function: &IrFunction,
    actor_sites: &[super::self_host_actor_adapter::NativeActorSuspensionSite],
) -> Result<(), String> {
    let calls = function
        .blocks
        .iter()
        .flat_map(|block| {
            block
                .instructions
                .iter()
                .filter(|instruction| call_instruction(&instruction.opcode))
                .map(move |instruction| (block.label.as_str(), instruction))
        })
        .collect::<Vec<_>>();
    let mut anchors = HashSet::new();
    let mut indexes = HashSet::new();
    for site in actor_sites {
        if site.source_function != function.name || site.source_arity != function.arity {
            return Err(adapter_error(
                "actor-site-owner",
                format!(
                    "site `{}:{}` does not belong to `{} {}/{}`",
                    site.block_label,
                    site.result_name,
                    function.name,
                    function.name,
                    function.arity
                ),
            ));
        }
        if !anchors.insert((site.block_label.clone(), site.result_name.clone())) {
            return Err(adapter_error(
                "actor-site",
                format!(
                    "function `{}/{}` repeats suspension anchor `{}:{}`",
                    function.name, function.arity, site.block_label, site.result_name
                ),
            ));
        }
        if !indexes.insert(site.native_call_index) {
            return Err(adapter_error(
                "actor-call-index",
                format!(
                    "function `{}/{}` repeats native call index {}",
                    function.name, function.arity, site.native_call_index
                ),
            ));
        }
        let Some((block, instruction)) = calls.get(site.native_call_index) else {
            return Err(adapter_error(
                "actor-call-index",
                format!(
                    "function `{}/{}` has no native call at index {}",
                    function.name, function.arity, site.native_call_index
                ),
            ));
        };
        if *block != site.block_label
            || instruction.result.as_deref() != Some(site.result_name.as_str())
        {
            return Err(adapter_error(
                "actor-call-anchor",
                format!(
                    "native call index {} resolves to `{}:{}` instead of `{}:{}`",
                    site.native_call_index,
                    block,
                    instruction.result.as_deref().unwrap_or("<missing>"),
                    site.block_label,
                    site.result_name
                ),
            ));
        }
        let owner_block = function
            .blocks
            .iter()
            .find(|block| block.label == site.block_label)
            .ok_or_else(|| {
                adapter_error(
                    "actor-call-anchor",
                    format!("suspension block `{}` does not exist", site.block_label),
                )
            })?;
        let is_last = owner_block
            .instructions
            .last()
            .and_then(|instruction| instruction.result.as_deref())
            == Some(site.result_name.as_str());
        if !is_last || owner_block.terminator.opcode != "unreachable" {
            return Err(adapter_error(
                "actor-continuation-split",
                format!(
                    "suspending call `{}:{}` must end an unreachable split block",
                    site.block_label, site.result_name
                ),
            ));
        }
    }
    Ok(())
}

fn lower_function(
    module_name: &str,
    function: &IrFunction,
    functions: &FunctionCatalog,
    atoms: &mut Vec<String>,
) -> Result<NativeFunction, String> {
    lower_function_with_actor_sites(module_name, function, functions, &[], atoms)
}

/// Converts one admitted ABI-1 module into the existing Cranelift-facing NativeIR.
///
/// Every unsupported representation or control-flow feature is rejected rather
/// than reconstructed through the Rust source frontend.
fn validate_envelope(envelope: &BackendEnvelope) -> Result<(), String> {
    if envelope.abi_major != 1 || envelope.abi_minor > ABI_MINOR {
        return Err(adapter_error(
            "abi",
            format!(
                "expected ABI 1.0 through 1.{ABI_MINOR}, found {}.{}",
                envelope.abi_major, envelope.abi_minor
            ),
        ));
    }
    if envelope.abi_minor < 2 && !envelope.module.structs.is_empty() {
        return Err(adapter_error(
            "layout",
            "struct layouts require managed descriptor adaptation",
        ));
    }
    if envelope.module.name.is_empty() || envelope.module.name.len() > MAX_IDENTITY_BYTES {
        return Err(adapter_error(
            "resource",
            "module identity exceeds its admission bound",
        ));
    }
    if envelope.module.functions.len() > MAX_MODULE_FUNCTIONS {
        return Err(adapter_error(
            "resource",
            format!(
                "module `{}` exceeds the {} function bound",
                envelope.module.name, MAX_MODULE_FUNCTIONS
            ),
        ));
    }
    for function in &envelope.module.functions {
        if function.capture_count > function.parameters.len() {
            return Err(adapter_error(
                "closure_captures",
                format!(
                    "function `{}` capture count exceeds its parameter count",
                    function.name
                ),
            ));
        }
        if envelope.abi_minor < 4 && function.capture_count != 0 {
            return Err(adapter_error(
                "closure_captures",
                "capture metadata requires ABI 1.4",
            ));
        }
        if function.name.is_empty() || function.name.len() > MAX_IDENTITY_BYTES {
            return Err(adapter_error(
                "resource",
                format!(
                    "module `{}` contains an invalid function identity",
                    envelope.module.name
                ),
            ));
        }
        if function.blocks.len() > MAX_FUNCTION_BLOCKS {
            return Err(adapter_error(
                "resource",
                format!("function `{}` exceeds the block bound", function.name),
            ));
        }
        let instruction_count = function
            .blocks
            .iter()
            .map(|block| block.instructions.len())
            .try_fold(0usize, usize::checked_add)
            .ok_or_else(|| adapter_error("resource", "instruction count overflow"))?;
        if instruction_count > MAX_FUNCTION_INSTRUCTIONS {
            return Err(adapter_error(
                "resource",
                format!("function `{}` exceeds the instruction bound", function.name),
            ));
        }
        if function.blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| instruction.operands.len() > MAX_INSTRUCTION_OPERANDS)
                || block.terminator.operands.len() > MAX_INSTRUCTION_OPERANDS
                || block.terminator.targets.len() > MAX_INSTRUCTION_OPERANDS
        }) {
            return Err(adapter_error(
                "resource",
                format!("function `{}` exceeds the operand bound", function.name),
            ));
        }
    }
    Ok(())
}

fn application_catalog(envelopes: &[BackendEnvelope]) -> Result<FunctionCatalog, String> {
    if envelopes.len() > MAX_APPLICATION_MODULES {
        return Err(adapter_error(
            "resource",
            format!("application exceeds the {MAX_APPLICATION_MODULES} module bound"),
        ));
    }
    let function_count = envelopes
        .iter()
        .map(|envelope| envelope.module.functions.len())
        .try_fold(0usize, usize::checked_add)
        .ok_or_else(|| adapter_error("resource", "application function count overflow"))?;
    if function_count > MAX_APPLICATION_FUNCTIONS {
        return Err(adapter_error(
            "resource",
            format!("application exceeds the {MAX_APPLICATION_FUNCTIONS} function bound"),
        ));
    }
    let mut catalog = FunctionCatalog::new();
    let mut modules = HashSet::new();
    let mut index = 0;
    for envelope in envelopes {
        validate_envelope(envelope)?;
        if !modules.insert(envelope.module.name.clone()) {
            return Err(adapter_error(
                "module",
                format!("application repeats module `{}`", envelope.module.name),
            ));
        }
        for layout in &envelope.module.structs {
            let identity = if layout.name.contains('.') {
                layout.name.clone()
            } else {
                format!("{}.{}", envelope.module.name, layout.name)
            };
            let mut fields = HashMap::new();
            for (index, field) in layout.fields.iter().enumerate() {
                let IrStructField::Typed { name, type_name } = field else {
                    return Err(adapter_error(
                        "struct_layout",
                        format!("struct `{identity}` contains an untyped legacy field"),
                    ));
                };
                if fields
                    .insert(
                        name.clone(),
                        LocalStructField {
                            index,
                            type_name: type_name.clone(),
                        },
                    )
                    .is_some()
                {
                    return Err(adapter_error(
                        "struct_layout",
                        format!("struct `{identity}` repeats field `{name}`"),
                    ));
                }
            }
            if let Some(previous) = catalog.structs.insert(identity.clone(), fields.clone()) {
                if previous != fields {
                    return Err(adapter_error(
                        "struct_layout",
                        format!("application contains conflicting layout `{identity}`"),
                    ));
                }
            }
        }
        for function in &envelope.module.functions {
            let parameters = function
                .parameters
                .iter()
                .map(|parameter| {
                    native_type(&parameter.type_name).map_err(|error| {
                        adapter_error(
                            "function-signature",
                            format!(
                                "{}.{}/{} parameter `{}`: {error}",
                                envelope.module.name, function.name, function.arity, parameter.name
                            ),
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let result = native_type(&function.return_type).map_err(|error| {
                adapter_error(
                    "function-signature",
                    format!(
                        "{}.{}/{} result: {error}",
                        envelope.module.name, function.name, function.arity
                    ),
                )
            })?;
            let key = (
                envelope.module.name.clone(),
                function.name.clone(),
                function.arity,
            );
            if catalog
                .insert(
                    key,
                    LocalFunction {
                        index,
                        capture_count: function.capture_count,
                        parameters,
                        result,
                    },
                )
                .is_some()
            {
                return Err(adapter_error(
                    "function",
                    format!(
                        "module `{}` repeats function `{}/{}`",
                        envelope.module.name, function.name, function.arity
                    ),
                ));
            }
            index += 1;
        }
    }
    Ok(catalog)
}

fn lower_native_capability(
    module_name: &str,
    function: &IrFunction,
) -> Result<(NativeFunction, NativeContinuation), String> {
    let operation = function.native_symbol.as_deref().ok_or_else(|| {
        adapter_error(
            "native-operation",
            "native declaration has no operation identity",
        )
    })?;
    if !operation.contains('.') || operation.starts_with("terlan_native_") {
        return Err(adapter_error(
            "native-operation",
            format!(
                "`{module_name}.{}` has unsupported native symbol `{operation}`",
                function.name
            ),
        ));
    }
    let params = function
        .parameters
        .iter()
        .map(|parameter| native_type(&parameter.type_name))
        .collect::<Result<Vec<_>, _>>()?;
    if params.len() != function.arity {
        return Err(adapter_error(
            "native-operation",
            format!(
                "`{module_name}.{}` parameter count does not match arity",
                function.name
            ),
        ));
    }
    let return_type = native_type(&function.return_type)?;
    let continuation_id = stable_export_id(
        module_name,
        &format!("$native_resume${}", function.name),
        function.arity,
    );
    let mut arguments = vec![NativeExpr::Int(7)];
    arguments.extend(
        return_type
            .boundary_type()
            .transition_words()
            .into_iter()
            .map(NativeExpr::Int),
    );
    arguments.push(NativeExpr::ManagedLiteral {
        encoded: Arc::from(
            encode_binary_literal(operation.as_bytes())
                .map_err(|error| adapter_error("native-operation", error.to_string()))?,
        ),
    });
    arguments.push(NativeExpr::Int(function.arity as i64));
    for (index, parameter_type) in params.iter().copied().enumerate() {
        arguments.extend(
            parameter_type
                .boundary_type()
                .transition_words()
                .into_iter()
                .map(NativeExpr::Int),
        );
        arguments.push(NativeExpr::Param(index));
    }
    let operation_kind = if operation.starts_with("std.vm.supervisor.") {
        NativeTransitionOperation::Supervision
    } else {
        NativeTransitionOperation::Capability
    };
    let body = NativeExpr::Suspend {
        operation: operation_kind,
        arguments,
        continuation_id,
        values: Vec::new(),
    };
    let native = native_function(module_name, function, params, return_type, body);
    let continuation = NativeContinuation {
        id: continuation_id,
        source_module: module_name.to_owned(),
        source_function: function.name.clone(),
        source_arity: function.arity,
        source_span: None,
        capture_names: Vec::new(),
        params: vec![return_type],
        return_type,
        body: NativeExpr::Param(0),
    };
    Ok((native, continuation))
}

fn lower_legacy_intrinsic(
    module_name: &str,
    function: &IrFunction,
) -> Result<NativeFunction, String> {
    let symbol = function
        .native_symbol
        .as_deref()
        .ok_or_else(|| adapter_error("intrinsic", "legacy intrinsic declaration has no symbol"))?;
    let params = function
        .parameters
        .iter()
        .map(|parameter| native_type(&parameter.type_name))
        .collect::<Result<Vec<_>, _>>()?;
    let return_type = native_type(&function.return_type)?;
    let managed = |value: NativeType, role: &str| match value {
        NativeType::ManagedRef(semantic) => Ok(semantic),
        _ => Err(adapter_error(
            "intrinsic",
            format!("legacy List intrinsic {role} is not managed"),
        )),
    };
    let list_semantic = || {
        params
            .first()
            .copied()
            .map(|value| managed(value, "receiver"))
            .transpose()?
            .or(match return_type {
                NativeType::ManagedRef(semantic) => Some(semantic),
                _ => None,
            })
            .ok_or_else(|| adapter_error("intrinsic", "legacy List intrinsic has no List layout"))
    };
    let operation = |encoded: Vec<u8>, arity: usize| -> Result<NativeExpr, String> {
        if params.len() != arity {
            return Err(adapter_error(
                "intrinsic",
                format!("legacy List intrinsic expected {arity} parameters"),
            ));
        }
        Ok(NativeExpr::ManagedOperation {
            encoded: Arc::from(encoded),
            args: (0..arity).map(NativeExpr::Param).collect(),
        })
    };
    let body = match symbol {
        "terlan_native_std_2ecollections_2eList_2enew_2f0" => {
            operation(encode_list_empty_operation(list_semantic()?), 0)?
        }
        "terlan_native_std_2ecollections_2eList_2eis_empty_2f1" => {
            if return_type != NativeType::Bool {
                return Err(adapter_error("intrinsic", "List.is_empty must return Bool"));
            }
            operation(encode_list_is_empty_operation(list_semantic()?), 1)?
        }
        "terlan_native_std_2ecollections_2eList_2elength_2f1" => {
            if return_type != NativeType::Int {
                return Err(adapter_error("intrinsic", "List.length must return Int"));
            }
            operation(encode_list_length_operation(list_semantic()?), 1)?
        }
        "terlan_native_std_2ecollections_2eList_2efirst_2f1" => operation(
            encode_list_first_option_operation(
                list_semantic()?,
                managed(return_type, "first result")?,
            ),
            1,
        )?,
        "terlan_native_std_2ecollections_2eList_2erest_2f1" => operation(
            encode_list_rest_option_operation(
                list_semantic()?,
                managed(return_type, "rest result")?,
            ),
            1,
        )?,
        "terlan_native_std_2ecollections_2eList_2econcat_2f2" => {
            let semantic = list_semantic()?;
            if params.get(1).copied() != Some(NativeType::ManagedRef(semantic))
                || return_type != NativeType::ManagedRef(semantic)
            {
                return Err(adapter_error("intrinsic", "List.concat layout mismatch"));
            }
            operation(encode_list_concat_operation(semantic), 2)?
        }
        "terlan_native_std_2ecollections_2eList_2esubtract_2f2" => {
            let semantic = list_semantic()?;
            if params.get(1).copied() != Some(NativeType::ManagedRef(semantic))
                || return_type != NativeType::ManagedRef(semantic)
            {
                return Err(adapter_error("intrinsic", "List.subtract layout mismatch"));
            }
            operation(encode_list_subtract_operation(semantic), 2)?
        }
        _ => {
            return Err(adapter_error(
                "intrinsic",
                format!("unsupported legacy intrinsic `{symbol}`"),
            ));
        }
    };
    Ok(native_function(
        module_name,
        function,
        params,
        return_type,
        body,
    ))
}

fn lower_module(
    envelope: &BackendEnvelope,
    identities: &FunctionCatalog,
) -> Result<NativeModule, String> {
    let mut atoms = Vec::new();
    let mut functions = Vec::with_capacity(envelope.module.functions.len());
    let mut continuations = Vec::new();
    for function in &envelope.module.functions {
        let lowered = if function
            .native_symbol
            .as_deref()
            .is_some_and(|symbol| symbol.starts_with("terlan_native_"))
        {
            lower_legacy_intrinsic(&envelope.module.name, function).map_err(|error| {
                adapter_error(
                    "function-lowering",
                    format!(
                        "{}.{}/{}: {error}",
                        envelope.module.name, function.name, function.arity
                    ),
                )
            })?
        } else if function.native_symbol.is_some() {
            let (native, continuation) = lower_native_capability(&envelope.module.name, function)
                .map_err(|error| {
                adapter_error(
                    "function-lowering",
                    format!(
                        "{}.{}/{}: {error}",
                        envelope.module.name, function.name, function.arity
                    ),
                )
            })?;
            continuations.push(continuation);
            native
        } else {
            lower_function(&envelope.module.name, function, identities, &mut atoms).map_err(
                |error| {
                    adapter_error(
                        "function-lowering",
                        format!(
                            "{}.{}/{}: {error}",
                            envelope.module.name, function.name, function.arity
                        ),
                    )
                },
            )?
        };
        functions.push(lowered);
    }
    Ok(NativeModule {
        name: envelope.module.name.clone(),
        functions,
        continuations,
        managed_layouts: super::self_host_managed_layouts::encoded_struct_layouts(
            std::slice::from_ref(envelope),
        )?,
        managed_collections: super::self_host_managed_layouts::encoded_collection_layouts(
            std::slice::from_ref(envelope),
        )?,
        atoms,
    })
}

fn lower_actor_continuation_body(
    envelope: &BackendEnvelope,
    identities: &FunctionCatalog,
    continuation: &crate::self_host_actor_ir::RuntimeActorContinuation,
    actor_sites: &[super::self_host_actor_adapter::NativeActorSuspensionSite],
    atoms: &mut Vec<String>,
) -> Result<NativeExpr, String> {
    let function = envelope
        .module
        .functions
        .iter()
        .find(|function| {
            function.name == continuation.source_function
                && function.arity == continuation.source_arity
        })
        .ok_or_else(|| {
            adapter_error(
                "actor-continuation-owner",
                format!(
                    "continuation {} references absent function `{}.{}/{}`",
                    continuation.id,
                    envelope.module.name,
                    continuation.source_function,
                    continuation.source_arity
                ),
            )
        })?;
    let sites = actor_sites
        .iter()
        .filter(|site| {
            site.source_function == continuation.source_function
                && site.source_arity == continuation.source_arity
        })
        .cloned()
        .collect::<Vec<_>>();
    validate_actor_sites(function, &sites)?;
    let parameter_types = continuation
        .parameter_types
        .iter()
        .map(|type_name| native_type(type_name))
        .collect::<Result<Vec<_>, _>>()?;
    let values = continuation
        .parameter_names
        .iter()
        .zip(parameter_types.iter().copied())
        .enumerate()
        .map(|(index, (name, value_type))| (name.clone(), (index, value_type)))
        .collect::<ValueCatalog>();
    let return_type = native_type(&continuation.return_type)?;
    let mut expansions = 0;
    lower_block_path(
        &continuation.entry_block,
        None,
        values,
        &BlockLoweringContext {
            blocks: &function.blocks,
            module_name: &envelope.module.name,
            functions: identities,
            actor_sites: &sites,
            return_type,
        },
        atoms,
        &HashSet::new(),
        &mut expansions,
    )?
    .ok_or_else(|| {
        adapter_error(
            "actor-continuation-body",
            format!(
                "continuation {} entry block `{}` has no returning path",
                continuation.id, continuation.entry_block
            ),
        )
    })
}

fn lower_self_hosted_actor_envelope_with_catalog(
    envelope: &BackendEnvelope,
    plan: crate::self_host_actor_ir::RuntimeActorPlan,
    identities: &FunctionCatalog,
) -> Result<NativeModule, String> {
    let mut module = lower_module(envelope, identities)?;
    let actor = super::self_host_actor_adapter::materialize_actor_plan(
        plan,
        native_type,
        |continuation, sites| {
            lower_actor_continuation_body(
                envelope,
                identities,
                continuation,
                sites,
                &mut module.atoms,
            )
        },
    )?;
    module.functions = envelope
        .module
        .functions
        .iter()
        .map(|function| {
            let sites = actor
                .suspension_sites
                .iter()
                .filter(|site| {
                    site.source_function == function.name && site.source_arity == function.arity
                })
                .cloned()
                .collect::<Vec<_>>();
            lower_function_with_actor_sites(
                &envelope.module.name,
                function,
                identities,
                &sites,
                &mut module.atoms,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    module.continuations = actor.continuations;
    Ok(module)
}

fn lower_self_hosted_actor_envelope_with_variants(
    envelope: &BackendEnvelope,
    plan: crate::self_host_actor_ir::RuntimeActorPlan,
    variants: Option<crate::self_host_variant_ir::VariantCatalog>,
) -> Result<NativeModule, String> {
    let mut identities = application_catalog(std::slice::from_ref(envelope))?;
    identities.variants = variants;
    lower_self_hosted_actor_envelope_with_catalog(envelope, plan, &identities)
}

pub(crate) fn lower_self_hosted_actor_envelope(
    envelope: &BackendEnvelope,
    plan: crate::self_host_actor_ir::RuntimeActorPlan,
) -> Result<NativeModule, String> {
    lower_self_hosted_actor_envelope_with_variants(envelope, plan, None)
}

pub(crate) fn lower_self_hosted_typed_actor_envelope(
    envelope: &BackendEnvelope,
    plan: crate::self_host_actor_ir::RuntimeActorPlan,
    variants: crate::self_host_variant_ir::VariantCatalog,
) -> Result<NativeModule, String> {
    lower_self_hosted_actor_envelope_with_variants(envelope, plan, Some(variants))
}

/// Converts an ordered ABI-1 module closure into one globally indexed NativeIR application.
pub(crate) fn lower_self_hosted_application(
    envelopes: &[BackendEnvelope],
) -> Result<Vec<NativeModule>, String> {
    lower_self_hosted_application_with_variants(envelopes, None)
}

fn lower_self_hosted_application_with_variants(
    envelopes: &[BackendEnvelope],
    variants: Option<crate::self_host_variant_ir::VariantCatalog>,
) -> Result<Vec<NativeModule>, String> {
    if envelopes.is_empty() {
        return Err(adapter_error(
            "application",
            "application has no ABI modules",
        ));
    }
    let variant_nominals = variants
        .as_ref()
        .map(crate::self_host_variant_ir::VariantCatalog::canonical_owners)
        .unwrap_or_default();
    let envelopes = generic_specialization::specialize_application(envelopes, &variant_nominals)?;
    let mut identities = application_catalog(&envelopes)?;
    identities.variants = variants;
    envelopes
        .iter()
        .map(|envelope| lower_module(envelope, &identities))
        .collect()
}

pub(crate) fn lower_self_hosted_typed_application(
    envelopes: &[BackendEnvelope],
    variants: crate::self_host_variant_ir::VariantCatalog,
) -> Result<Vec<NativeModule>, String> {
    lower_self_hosted_application_with_variants(envelopes, Some(variants))
}

/// Converts a typed actor-aware module closure using one shared variant and call catalog.
pub(crate) fn lower_self_hosted_typed_actor_application(
    envelopes: &[BackendEnvelope],
    plans: Vec<crate::self_host_actor_ir::RuntimeActorPlan>,
    variants: crate::self_host_variant_ir::VariantCatalog,
) -> Result<Vec<NativeModule>, String> {
    if envelopes.is_empty() {
        return Err(adapter_error(
            "typed-actor-application",
            "application has no ABI modules",
        ));
    }
    if envelopes.len() != plans.len() {
        return Err(adapter_error(
            "typed-actor-application",
            format!(
                "application has {} ABI modules but {} actor plans",
                envelopes.len(),
                plans.len()
            ),
        ));
    }
    let mut identities = application_catalog(envelopes)?;
    identities.variants = Some(variants);
    envelopes
        .iter()
        .zip(plans)
        .map(|(envelope, plan)| {
            lower_self_hosted_actor_envelope_with_catalog(envelope, plan, &identities)
        })
        .collect()
}

/// Converts one admitted ABI-1 module into the existing Cranelift-facing NativeIR.
pub(crate) fn lower_self_hosted_envelope(
    envelope: &BackendEnvelope,
) -> Result<NativeModule, String> {
    lower_self_hosted_application(std::slice::from_ref(envelope))
        .map(|mut modules| modules.remove(0))
}

#[cfg(test)]
#[path = "self_host_adapter_inline_test.rs"]
mod tests;
