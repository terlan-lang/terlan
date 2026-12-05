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

#[cfg(test)]
mod tests {
    use super::{limit, spawn_scoped, STACK_BYTES};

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
}
