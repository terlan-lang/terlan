//! Standalone VM command surface backed by the library-owned runtime.
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "main/execution_shard_process.rs"]
pub(crate) mod execution_shard_process;
#[path = "main/framing_benchmark.rs"]
mod framing_benchmark;
#[path = "main/inspection.rs"]
mod inspection;
#[cfg(test)]
mod instrumentation;
#[cfg(test)]
mod instrumentation_tui;
#[path = "main/native_image_runner.rs"]
mod native_image_runner;
use crate::runtime;

use runtime::native_image::package_validation::{
    describe_packaged_tvm_image, validate_and_execute_release_package,
};
use runtime::vm::package_native_helper::VmStorageBinding;
use runtime::vm::persistent_actor_restore::{
    build_cross_machine_actor_export, generate_minimal_actor_replay_fixture,
    plan_persistent_actor_restore, VmPersistentActorExport, VmPersistentActorRestoreCapabilities,
    VmPersistentActorRestoreTarget,
};
use runtime::vm::persistent_actor_store::{
    VmPersistentActorDurability, VmPersistentActorEvent, VmPersistentActorId,
    VmPersistentActorSchema, VmPersistentActorSnapshot,
};
use runtime::vm::{ReplValue, VmRuntimeError, VmRuntimeResult};

use framing_benchmark::{benchmark_in_memory_framing, BenchmarkFramingWorkload};
use inspection::inspect_local_vm;
use native_image_runner::{
    is_tvm_image_path, load_tvm_image_in_shard, render_tvm_support_bundle,
    render_tvm_support_bundle_in_shard, run_tvm_image, run_tvm_image_in_shard,
};

mod arguments;
mod cli;
mod embedded;
mod execution;

use arguments::*;
use cli::*;
use execution::*;

#[cfg(test)]
#[path = "main_test.rs"]
#[cfg(test)]
mod main_test;

/// Parseable command counts can still exceed the addressable size of a Vec.
fn command_buffer<T>(count: usize, operation: &'static str) -> VmRuntimeResult<Vec<T>> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(count)
        .map_err(|error| VmRuntimeError::sourced("vm.command_capacity", operation, error))?;
    Ok(buffer)
}

/// Preserve the failing exit status even if the diagnostic pipe itself
/// is closed. Reporting an error must never cause a second failure.
fn report_failure(message: impl std::fmt::Display) -> ExitCode {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{message}");
    ExitCode::FAILURE
}

fn write_stdout(text: std::fmt::Arguments<'_>) -> VmRuntimeResult<()> {
    runtime::console::stdout(text)
        .map_err(|error| VmRuntimeError::sourced("vm.stdout", "write stdout", error))
}

fn print_report(text: std::fmt::Arguments<'_>) -> ExitCode {
    write_stdout(text).map_or_else(report_failure, |()| ExitCode::SUCCESS)
}

/// Runs the standalone VM command using process arguments.
pub fn run_from_env() -> ExitCode {
    if execution_shard_process::is_child_invocation() {
        return execution_shard_process::serve_child();
    }
    if execution_shard_process::is_crash_probe_invocation() {
        return match execution_shard_process::run_crash_probe() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_failure(error),
        };
    }
    if execution_shard_process::is_memory_fault_probe_invocation() {
        return match execution_shard_process::run_memory_fault_probe() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_failure(error),
        };
    }
    if execution_shard_process::is_restart_probe_invocation() {
        return match execution_shard_process::run_restart_probe() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_failure(error),
        };
    }
    if embedded::worker_role() {
        return crate::native_worker::run_from_env();
    }
    let application = crate::runtime::executable::EmbeddedApplication::open_current();
    match application {
        Ok(Some(mut application)) => {
            return embedded::run(&mut application).unwrap_or_else(report_failure)
        }
        Err(message) => return report_failure(message),
        Ok(None) => {}
    }
    if std::env::args_os()
        .skip(1)
        .eq(["--executable-format-version"])
    {
        return print_report(format_args!(
            "{}\n",
            crate::runtime::executable::FORMAT_VERSION
        ));
    }
    cli::run()
}
