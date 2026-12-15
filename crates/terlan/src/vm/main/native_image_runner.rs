use std::path::Path;

use crate::runtime::vm::execution_shard_protocol::VmSealedShardImage;
use crate::runtime::vm::package_native_helper::{
    execute_call, VmPackageNativeHelpers, VmStorageBinding,
};
use crate::runtime::vm::pure_native::PureNativeExecutionShard;
use crate::runtime::vm::ReplValue;

use super::{evaluate_script_result, evaluate_test_result, RunResultMode};

/// Returns whether a path names a target-native TVM executable image.
pub(super) fn is_tvm_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension == "tvm")
}

/// Statically admits and executes one zero-arity export from a native image.
pub(super) fn run_tvm_image(
    path: &Path,
    entry: &str,
    result_mode: RunResultMode,
    program_arguments: &[String],
    storage_bindings: &[VmStorageBinding],
    output: &mut dyn FnMut(&str),
) -> Result<(), String> {
    super::execution_shard_process::run_image(
        path,
        entry,
        result_mode,
        program_arguments,
        storage_bindings,
        output,
    )
}

/// Executes one native image after the caller has established OS-process isolation.
pub(super) fn run_tvm_image_in_shard(
    path: &Path,
    entry: &str,
    result_mode: RunResultMode,
    program_arguments: &[String],
    storage_bindings: &[VmStorageBinding],
    output: &mut dyn FnMut(&str),
) -> Result<VmSealedShardImage, String> {
    let mut shard = PureNativeExecutionShard::load_image(path)?;
    let admission = shard.sealed_image_evidence()?;
    let mut helpers = VmPackageNativeHelpers::with_program_arguments(program_arguments.to_vec());
    helpers
        .configure_storage(storage_bindings)
        .map_err(String::from)?;
    let result: Result<ReplValue, String> =
        execute_call(&mut shard, &mut helpers, entry, &[]).map_err(String::from);
    let shutdown = shard.shutdown();
    let value = result?;
    shutdown?;
    match result_mode {
        RunResultMode::Discard => {}
        RunResultMode::Application => {
            let code = match &value {
                ReplValue::Tuple(fields) => match fields.as_slice() {
                    [ReplValue::Atom(tag), ReplValue::Int(code)] if tag == "exit_status" => {
                        u8::try_from(*code).map_err(|_| "application exit status outside 0..255")?
                    }
                    _ => 0,
                },
                _ => 0,
            };
            output(&code.to_string());
        }
        RunResultMode::Test => evaluate_test_result(value)?,
        RunResultMode::Script => {
            if let Some(rendered) = evaluate_script_result(value) {
                output(&rendered);
            }
        }
    }
    Ok(admission)
}

/// Admits and unloads one image inside the execution-shard process.
pub(super) fn load_tvm_image_in_shard(path: &Path) -> Result<VmSealedShardImage, String> {
    let mut shard = PureNativeExecutionShard::load_image(path)?;
    let admission = shard.sealed_image_evidence()?;
    shard.shutdown()?;
    Ok(admission)
}

/// Captures deterministic structural support metadata for one admitted image.
pub(super) fn render_tvm_support_bundle(path: &Path) -> Result<String, String> {
    super::execution_shard_process::support_bundle(path)
}

/// Captures support metadata after the caller has established process isolation.
pub(super) fn render_tvm_support_bundle_in_shard(
    path: &Path,
) -> Result<(VmSealedShardImage, String), String> {
    let mut shard = PureNativeExecutionShard::load_image(path)?;
    let admission = shard.sealed_image_evidence()?;
    let bundle = shard.native_support_bundle()?;
    let bytes = bundle.serialized_bytes()?;
    shard.shutdown()?;
    let bundle = String::from_utf8(bytes)
        .map_err(|error| format!("error[tvm.support_bundle.utf8]: {error}"))?;
    Ok((admission, bundle))
}
