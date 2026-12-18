//! Bounded deterministic frontend compilation for native applications.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use crate::CliState;

use super::super::BuildOneError;
use super::compile::{compile_vm_module_with_interfaces, CompiledVmModule};

/// Maximum number of frontend workers admitted by one application build.
const MAX_FRONTEND_WORKERS: usize = 8;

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
    // Every worker sees the same prepared interface generation. Checked
    // publications during this pass are inputs to subsequent builds only.
    let mut snapshot = crate::formal_pipeline::FrontierInputs::default();
    let started = Instant::now();
    snapshot.set_provider_cache(super::super::source_roots::incremental_source_cache(state));
    if let Some(dir) = state.cache_dir.as_deref() {
        snapshot.load_bundle(dir);
    }
    for path in paths {
        // Leave read diagnostics to the indexed workers in source order.
        if let Ok(source) = std::fs::read_to_string(path) {
            snapshot.capture(path, source);
        }
    }
    if state.timings {
        eprintln!(
            "terlc timing: vm.frontend-snapshot: modules={} elapsed={}ms",
            paths.len(),
            started.elapsed().as_millis()
        );
    }
    let snapshot = std::sync::Arc::new(snapshot);
    let modules = compile_frontier(paths, state, &snapshot, &mut Vec::new())?;
    snapshot
        .validate()
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    if state.timings {
        snapshot.report();
    }
    Ok(modules)
}

/// A dependency walk may discover several batches. Keep one immutable
/// interface generation and bounded worker-local state for the whole walk.
pub(super) fn compile_frontier(
    paths: &[PathBuf],
    state: &CliState,
    snapshot: &std::sync::Arc<crate::formal_pipeline::FrontierInputs>,
    workers: &mut Vec<crate::formal_pipeline::LinkInterfaces>,
) -> Result<Vec<CompiledVmModule>, BuildOneError> {
    match run_indexed_with_worker_states(
        paths,
        bounded_worker_limit(),
        workers,
        |path, summaries: &mut crate::formal_pipeline::LinkInterfaces| {
            let started = Instant::now();
            if state.timings {
                eprintln!("terlc timing: vm.frontend.start: {}", path.display());
            }
            let result = summaries.with_frontier(snapshot, |worker| {
                compile_vm_module_with_interfaces(&path.to_string_lossy(), state, worker)
            });
            if state.timings {
                eprintln!(
                    "terlc timing: vm.frontend.finish: {}: {}ms",
                    path.display(),
                    started.elapsed().as_millis()
                );
            }
            result
        },
    ) {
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
    crate::compiler_workers::limit(usize::MAX, MAX_FRONTEND_WORKERS)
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
    run_indexed_bounded_with_state(inputs, worker_limit, |input, _: &mut ()| operation(input))
}

/// One private state per scoped worker. No state survives the input batch.
pub(crate) fn run_indexed_bounded_with_state<I, O, E, F, S>(
    inputs: &[I],
    worker_limit: usize,
    operation: F,
) -> Result<Vec<O>, ParallelTaskError<E>>
where
    I: Sync,
    O: Send,
    E: Send,
    S: Default + Send,
    F: Fn(&I, &mut S) -> Result<O, E> + Sync,
{
    run_indexed_with_worker_states(inputs, worker_limit, &mut Vec::new(), operation)
}

/// Retain private state across the successive frontiers of a single traversal.
/// Each scoped thread has exclusive access to its own slot until all join.
/// Keep idle slots when the frontier shrinks, bounded by the peak worker count.
pub(crate) fn run_indexed_with_worker_states<I, O, E, F, S>(
    inputs: &[I],
    worker_limit: usize,
    states: &mut Vec<S>,
    operation: F,
) -> Result<Vec<O>, ParallelTaskError<E>>
where
    I: Sync,
    O: Send,
    E: Send,
    S: Default + Send,
    F: Fn(&I, &mut S) -> Result<O, E> + Sync,
{
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let worker_count = worker_limit.max(1).min(inputs.len());
    if states.len() < worker_count {
        states.resize_with(worker_count, S::default);
    }
    let first_failure = AtomicUsize::new(usize::MAX);
    std::thread::scope(|scope| {
        let mut workers = Vec::with_capacity(worker_count);
        for (worker_index, state) in states[..worker_count].iter_mut().enumerate() {
            let operation = &operation;
            let first_failure = &first_failure;
            let worker = crate::compiler_workers::spawn_scoped(
                scope,
                format!("terlan-frontend-{worker_index}"),
                move || {
                    let mut outcomes = Vec::new();
                    for index in (worker_index..inputs.len()).step_by(worker_count) {
                        if index > first_failure.load(Ordering::Acquire) {
                            break;
                        }
                        let outcome = operation(&inputs[index], state);
                        let failed = outcome.is_err();
                        outcomes.push((index, outcome));
                        if failed {
                            first_failure.fetch_min(index, Ordering::AcqRel);
                            break;
                        }
                    }
                    outcomes
                },
            );
            match worker {
                Ok(worker) => workers.push(worker),
                Err(_) => return Err(ParallelTaskError::WorkerPanicked),
            }
        }

        let mut indexed = std::iter::repeat_with(|| None)
            .take(inputs.len())
            .collect::<Vec<_>>();
        let mut worker_panicked = false;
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
