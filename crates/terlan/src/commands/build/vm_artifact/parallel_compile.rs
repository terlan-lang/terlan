//! Bounded deterministic frontend compilation for native applications.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use crate::CliState;

use super::super::BuildOneError;
use super::compile::{compile_vm_module, CompiledVmModule};

/// Maximum number of frontend workers admitted by one application build.
const MAX_FRONTEND_WORKERS: usize = 8;

/// Stack reserved for recursive syntax and native-lowering visitors.
const FRONTEND_WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Failure produced by one bounded indexed task set.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ParallelTaskError<E> {
    /// One indexed task returned its typed failure.
    Task(E),
    /// One worker panicked before returning its indexed outcomes.
    WorkerPanicked,
}

/// Compiles an application source closure with bounded frontend parallelism.
///
/// Inputs:
/// - `paths`: deterministically ordered implementation source paths.
/// - `state`: immutable compiler configuration shared by every worker.
///
/// Output:
/// - Checked modules in the exact input order.
/// - The lowest-indexed compile failure when any module fails.
///
/// Transformation:
/// - Bounds workers by host parallelism and a compiler-owned ceiling, compiles
///   independent modules against the prepared interface-summary cache, and
///   restores source order before the single application-link stage.
pub(super) fn compile_vm_modules(
    paths: &[PathBuf],
    state: &CliState,
) -> Result<Vec<CompiledVmModule>, BuildOneError> {
    let worker_limit = bounded_worker_limit();
    match run_indexed_bounded(paths, worker_limit, |path| {
        let started = Instant::now();
        if state.timings {
            eprintln!(
                "terlc timing: vm.frontend.start: {} {}",
                path.display(),
                crate::compiler_timings::memory_fields()
            );
        }
        let result = compile_vm_module(&path.to_string_lossy(), state);
        if state.timings {
            eprintln!(
                "terlc timing: vm.frontend.finish: {}: {}ms {}",
                path.display(),
                started.elapsed().as_millis(),
                crate::compiler_timings::memory_fields()
            );
        }
        result
    }) {
        Ok(modules) => Ok(modules),
        Err(ParallelTaskError::Task(error)) => Err(error),
        Err(ParallelTaskError::WorkerPanicked) => Err(BuildOneError::Message(
            "error[build.parallel_frontend_panic]: native application frontend worker panicked"
                .to_string(),
        )),
    }
}

/// Returns the shared host-bound worker ceiling for compiler-owned build work.
pub(crate) fn bounded_worker_limit() -> usize {
    let available = thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);
    std::env::var("TERLAN_BUILD_JOBS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(available)
        .min(MAX_FRONTEND_WORKERS)
}

/// Executes indexed work concurrently while preserving deterministic outcomes.
///
/// Inputs:
/// - `inputs`: immutable tasks whose slice position defines result order.
/// - `worker_limit`: positive preferred concurrency bound; zero is normalized
///   to one worker.
/// - `operation`: thread-safe task transformation.
///
/// Output:
/// - Successful values in input order.
/// - The lowest-indexed task failure, independent of worker completion order.
/// - `WorkerPanicked` when a worker exits without returning outcomes.
///
/// Transformation:
/// - Distributes indexes round-robin across scoped workers, stops admitting
///   higher-indexed work after the first observed failure, joins every active
///   worker, and restores deterministic input or failure order.
pub(crate) fn run_indexed_bounded<I, O, E, F>(
    inputs: &[I],
    worker_limit: usize,
    operation: F,
) -> Result<Vec<O>, ParallelTaskError<E>>
where
    I: Sync,
    O: Send,
    E: Send,
    F: Fn(&I) -> Result<O, E> + Sync,
{
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let worker_count = worker_limit.max(1).min(inputs.len());
    let first_failure = AtomicUsize::new(usize::MAX);
    thread::scope(|scope| {
        let mut workers = Vec::with_capacity(worker_count);
        let mut worker_panicked = false;
        for worker_index in 0..worker_count {
            let operation = &operation;
            let first_failure = &first_failure;
            let worker = thread::Builder::new()
                .name(format!("terlan-frontend-{worker_index}"))
                .stack_size(FRONTEND_WORKER_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    let mut outcomes = Vec::new();
                    for index in (worker_index..inputs.len()).step_by(worker_count) {
                        if index > first_failure.load(Ordering::Acquire) {
                            break;
                        }
                        let outcome = operation(&inputs[index]);
                        let failed = outcome.is_err();
                        outcomes.push((index, outcome));
                        if failed {
                            first_failure.fetch_min(index, Ordering::AcqRel);
                            break;
                        }
                    }
                    outcomes
                });
            match worker {
                Ok(worker) => workers.push(worker),
                Err(_) => {
                    worker_panicked = true;
                    break;
                }
            }
        }

        let mut indexed = std::iter::repeat_with(|| None)
            .take(inputs.len())
            .collect::<Vec<_>>();
        for worker in workers {
            match worker.join() {
                Ok(outcomes) => {
                    for (index, outcome) in outcomes {
                        indexed[index] = Some(outcome);
                    }
                }
                Err(_) => worker_panicked = true,
            }
        }
        if worker_panicked {
            return Err(ParallelTaskError::WorkerPanicked);
        }

        let mut outputs = Vec::with_capacity(inputs.len());
        for outcome in indexed {
            match outcome {
                Some(Ok(output)) => outputs.push(output),
                Some(Err(error)) => return Err(ParallelTaskError::Task(error)),
                None => {
                    debug_assert_ne!(first_failure.load(Ordering::Acquire), usize::MAX);
                }
            }
        }
        Ok(outputs)
    })
}
