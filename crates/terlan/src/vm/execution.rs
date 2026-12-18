use super::*;

/// Rejects source execution until the standalone frontend owns an AOT compile
/// path. Runtime CoreIR interpretation is intentionally unavailable.
pub(super) fn run_source_file(
    source: &Path,
    entry: &str,
    result_mode: RunResultMode,
    output: &mut dyn FnMut(&str),
) -> VmRuntimeResult<()> {
    let _ = (source, entry, result_mode, output);
    Err(aot_cutover_error("source execution").into())
}

/// Selects how the standalone VM exposes the value returned by an entrypoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RunResultMode {
    /// Execute an application entrypoint without exposing its return value.
    Discard,
    /// Preserve ordinary main results and honor explicit {exit_status, code} returns.
    Application,
    /// Require the entrypoint to return `true`, as used by compiled tests.
    Test,
    /// Propagate a script's final non-`Unit` value to the process caller.
    Script,
}

pub(super) fn aot_cutover_error(surface: &str) -> String {
    format!(
        "error[vm.aot_required]: {surface} has no managed AOT implementation; runtime CoreIR interpretation has been removed"
    )
}

pub(super) fn unix_timestamp_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub(super) fn evaluate_test_result(value: ReplValue) -> VmRuntimeResult<()> {
    match value {
        ReplValue::Bool(true) => Ok(()),
        ReplValue::Bool(false) => Err("terlan-vm test-eval failed: returned false".into()),
        other => Err(format!(
            "terlan-vm test-eval expects Bool return, found {}",
            other.render()
        )
        .into()),
    }
}

#[cfg(test)]
#[path = "execution_test.rs"]
mod tests;

/// Converts a compiled script result into the caller-visible text contract.
pub(super) fn evaluate_script_result(value: ReplValue) -> Option<String> {
    match value {
        ReplValue::Unit => None,
        other => Some(other.render()),
    }
}

pub(super) fn print_usage() {
    println!("terlan-vm run <file.tvm> [--entry <function>] [--test|--test-eval|--script-eval]");
    println!(
        "              [--storage NAME[@IDENTITY]=/absolute/private/durable-directory] [-- script-arguments]"
    );
    println!("terlan-vm load <file.tvm>");
    println!("terlan-vm package-image-metadata <file.tvm> --entry <function> [--package-path <relative.tvm>]");
    println!("terlan-vm validate-package <archive-or-install-root>");
    println!("terlan-vm support-bundle <file.tvm>");
    println!("terlan-vm inspect processes|supervisors|resources|process <pid>");
    println!(
        "terlan-vm benchmark-in-memory-framing [--iterations <count>] [--payload-bytes <count>] [--workload roundtrip|truncated|malformed-length|invalid-utf8]"
    );
    println!("terlan-vm version");
}
