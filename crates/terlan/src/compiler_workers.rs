//! Shared resource bounds for compiler-owned worker threads.

/// Stack reserved for recursive compiler visitors.
///
/// The command dispatcher uses the same bound. Every nested compiler worker
/// must declare it because Rust's default worker stack is substantially lower.
pub(crate) const STACK_BYTES: usize = 32 * 1024 * 1024;

/// Returns the deterministic worker count for one bounded compiler phase.
pub(crate) fn limit(task_count: usize, maximum: usize) -> usize {
    let available = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);
    std::env::var("TERLAN_BUILD_JOBS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(available)
        .min(maximum.max(1))
        .min(task_count.max(1))
}

/// Starts one named compiler worker with the shared stack contract.
pub(crate) fn spawn_scoped<'scope, 'env, F, T>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    name: impl Into<String>,
    operation: F,
) -> Result<std::thread::ScopedJoinHandle<'scope, T>, String>
where
    F: FnOnce() -> T + Send + 'scope,
    T: Send + 'scope,
{
    std::thread::Builder::new()
        .name(name.into())
        .stack_size(STACK_BYTES)
        .spawn_scoped(scope, operation)
        .map_err(|error| format!("cannot start compiler worker: {error}"))
}

/// Applies one independent mutable operation with bounded compiler workers.
///
/// The input order determines error precedence even when workers finish out of
/// order. A single worker retains the ordinary serial path without allocating
/// thread stacks.
pub(crate) fn for_each_mut<T, F>(
    label: &str,
    values: &mut [T],
    maximum: usize,
    operation: F,
) -> Result<(), String>
where
    T: Send,
    F: Fn(&mut T) -> Result<(), String> + Sync,
{
    if values.is_empty() {
        return Ok(());
    }
    let workers = limit(values.len(), maximum);
    if workers == 1 {
        for value in values {
            operation(value)?;
        }
        return Ok(());
    }
    for_each_scoped_mut(label, values, workers, operation)
}

/// Start a compiler entry point on a compiler stack even when only one
/// worker is available. Pass the count computed by `limit` for the batch.
/// Internal phases already on that stack can use
/// `for_each_mut` to avoid a thread switch for serial work.
pub(crate) fn for_each_scoped_mut<T, F>(
    label: &str,
    values: &mut [T],
    worker_count: usize,
    operation: F,
) -> Result<(), String>
where
    T: Send,
    F: Fn(&mut T) -> Result<(), String> + Sync,
{
    if values.is_empty() {
        return Ok(());
    }
    let workers = worker_count.clamp(1, values.len());
    let chunk_size = values.len().div_ceil(workers);
    std::thread::scope(|scope| -> Result<(), String> {
        let mut outcomes = Vec::with_capacity(workers);
        for (worker_index, chunk) in values.chunks_mut(chunk_size).enumerate() {
            let operation = &operation;
            outcomes.push(spawn_scoped(
                scope,
                format!("terlc-{label}-{worker_index}"),
                move || {
                    for value in chunk {
                        operation(value)?;
                    }
                    Ok::<(), String>(())
                },
            )?);
        }
        for outcome in outcomes {
            match outcome.join() {
                Ok(result) => result?,
                Err(_) => {
                    return Err(format!(
                        "error[{label}.worker_panic]: compiler worker panicked"
                    ))
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::{for_each_mut, limit, spawn_scoped, STACK_BYTES};

    #[test]
    fn compiler_worker_uses_named_command_stack() {
        assert_eq!(STACK_BYTES, 32 * 1024 * 1024);
        let name = std::thread::scope(|scope| {
            spawn_scoped(scope, "terlc-compiler-worker-test", || {
                std::thread::current().name().map(str::to_string)
            })
            .expect("compiler worker should start")
            .join()
            .expect("compiler worker should finish")
        });
        assert_eq!(name.as_deref(), Some("terlc-compiler-worker-test"));
    }

    #[test]
    fn worker_limit_honors_task_and_phase_bounds() {
        assert_eq!(limit(0, 0), 1);
        assert!(limit(2, 8) <= 2);
        assert!(limit(8, 2) <= 2);
    }

    #[test]
    fn bounded_mutation_preserves_input_order_and_values() {
        let mut values = (0..32).collect::<Vec<_>>();
        for_each_mut("test", &mut values, 4, |value| {
            *value += 1;
            Ok(())
        })
        .expect("bounded mutation");
        assert_eq!(values, (1..=32).collect::<Vec<_>>());
    }

    #[test]
    fn bounded_mutation_handles_empty_and_serial_inputs() {
        let mut empty = Vec::<usize>::new();
        for_each_mut("empty", &mut empty, 4, |_| unreachable!()).expect("empty mutation");

        let mut values = vec![1, 2, 3];
        for_each_mut("serial", &mut values, 1, |value| {
            *value *= 2;
            Ok(())
        })
        .expect("serial mutation");
        assert_eq!(values, vec![2, 4, 6]);
    }

    #[test]
    fn serial_compiler_entry_runs_off_the_callers_stack() {
        let caller = std::thread::current().id();
        let mut threads = [caller; 2];
        super::for_each_scoped_mut("entry", &mut threads, 1, |id| {
            *id = std::thread::current().id();
            Ok(())
        })
        .expect("one compiler worker");
        assert_ne!(threads[0], caller);
        assert_eq!(threads[0], threads[1]);
    }

    #[test]
    fn bounded_mutation_reports_the_first_input_error() {
        let mut values = (0..32).collect::<Vec<_>>();
        let error = for_each_mut("ordered", &mut values, 4, |value| match *value {
            3 => Err("first".to_string()),
            20 => Err("second".to_string()),
            _ => Ok(()),
        })
        .expect_err("mutation should fail");
        assert_eq!(error, "first");
    }
}
