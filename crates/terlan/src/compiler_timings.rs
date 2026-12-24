//! Process-local timing, progress, and resource-budget enforcement.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) mod test;

const FRONTEND_TIMINGS_ENVIRONMENT: &str = "TERLAN_COMPILER_PHASE_TIMINGS";
const NATIVE_TIMINGS_ENVIRONMENT: &str = "TERLAN_NATIVE_AOT_TIMINGS";
const HARD_TIMEOUT_ENVIRONMENT: &str = "TERLAN_COMPILER_HARD_TIMEOUT_SECONDS";
const MAX_RSS_ENVIRONMENT: &str = "TERLAN_COMPILER_MAX_RSS_MIB";
const PROGRESS_INTERVAL_ENVIRONMENT: &str = "TERLAN_COMPILER_PROGRESS_INTERVAL_SECONDS";
const DEFAULT_PROGRESS_INTERVAL_SECONDS: u64 = 10;
const RESOURCE_SAMPLE_INTERVAL_MILLISECONDS: u64 = 250;

static ACTIVE_SCOPES: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_MONITORS: AtomicUsize = AtomicUsize::new(0);
static CURRENT_PHASE: OnceLock<Mutex<String>> = OnceLock::new();

/// A malformed limit must never disable enforcement for a compiler invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BudgetError {
    NotPositive(&'static str),
    OutOfRange(&'static str),
}

impl std::fmt::Display for BudgetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, reason) = match self {
            Self::NotPositive(name) => (name, "must be a positive integer"),
            Self::OutOfRange(name) => (name, "exceeds the supported range"),
        };
        write!(
            formatter,
            "error[compiler.resource_budget]: {name} {reason}"
        )
    }
}

impl std::error::Error for BudgetError {}

fn setting(name: &'static str) -> Result<Option<String>, BudgetError> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(BudgetError::NotPositive(name)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResourceBudget {
    hard_timeout_seconds: Option<u64>,
    max_rss_mib: Option<u64>,
    progress_interval_seconds: u64,
}

impl ResourceBudget {
    fn parse(
        hard_timeout: Option<&str>,
        max_rss: Option<&str>,
        progress_interval: Option<&str>,
    ) -> Result<Option<Self>, BudgetError> {
        let hard_timeout_seconds = parse_positive(HARD_TIMEOUT_ENVIRONMENT, hard_timeout)?;
        let max_rss_mib = parse_positive(MAX_RSS_ENVIRONMENT, max_rss)?;
        if max_rss_mib.is_some_and(|mib| mib > u64::MAX / 1_048_576) {
            return Err(BudgetError::OutOfRange(MAX_RSS_ENVIRONMENT));
        }
        let explicit_progress = parse_positive(PROGRESS_INTERVAL_ENVIRONMENT, progress_interval)?;
        if hard_timeout_seconds.is_none() && max_rss_mib.is_none() && explicit_progress.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            hard_timeout_seconds,
            max_rss_mib,
            progress_interval_seconds: explicit_progress
                .unwrap_or(DEFAULT_PROGRESS_INTERVAL_SECONDS),
        }))
    }

    fn environment() -> Result<Option<Self>, BudgetError> {
        Self::parse(
            setting(HARD_TIMEOUT_ENVIRONMENT)?.as_deref(),
            setting(MAX_RSS_ENVIRONMENT)?.as_deref(),
            setting(PROGRESS_INTERVAL_ENVIRONMENT)?.as_deref(),
        )
    }
}

fn parse_positive(name: &'static str, value: Option<&str>) -> Result<Option<u64>, BudgetError> {
    let Some(value) = value else {
        return Ok(None);
    };
    value
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0)
        .map(Some)
        .ok_or(BudgetError::NotPositive(name))
}

/// Keeps command-line timing enabled for one dispatcher invocation.
pub(crate) struct TimingScope {
    active: bool,
    monitor: Option<terlan_native_planning::ProgressWatch>,
}

impl Drop for TimingScope {
    fn drop(&mut self) {
        if self.monitor.take().is_some() {
            ACTIVE_MONITORS.fetch_sub(1, Ordering::Relaxed);
        }
        if self.active {
            ACTIVE_SCOPES.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Activates timing and optional hard resource budgets for one CLI command.
pub(crate) fn scope(active: bool) -> Result<TimingScope, BudgetError> {
    let budget = ResourceBudget::environment()?.or_else(|| {
        active.then_some(ResourceBudget {
            hard_timeout_seconds: None,
            max_rss_mib: None,
            progress_interval_seconds: DEFAULT_PROGRESS_INTERVAL_SECONDS,
        })
    });
    if active {
        ACTIVE_SCOPES.fetch_add(1, Ordering::Relaxed);
    }
    let monitor = budget.map(start_monitor);
    Ok(TimingScope { active, monitor })
}

/// Returns whether frontend and typecheck timing is enabled.
pub(crate) fn frontend_enabled() -> bool {
    ACTIVE_SCOPES.load(Ordering::Relaxed) > 0
        || std::env::var_os(FRONTEND_TIMINGS_ENVIRONMENT).as_deref()
            == Some(std::ffi::OsStr::new("1"))
}

/// Returns whether native lowering and AOT timing is enabled.
pub(crate) fn native_enabled() -> bool {
    frontend_enabled() || std::env::var_os(NATIVE_TIMINGS_ENVIRONMENT).is_some()
}

/// Records the most recently completed compiler phase for progress and limits.
pub(crate) fn phase_completed(phase: impl Into<String>) {
    if ACTIVE_MONITORS.load(Ordering::Relaxed) == 0 {
        return;
    }
    *CURRENT_PHASE
        .get_or_init(|| Mutex::new(String::from("cli.dispatch")))
        .lock()
        .expect("compiler phase lock") = phase.into();
}

fn current_phase() -> String {
    CURRENT_PHASE
        .get_or_init(|| Mutex::new(String::from("cli.dispatch")))
        .lock()
        .expect("compiler phase lock")
        .clone()
}

fn start_monitor(budget: ResourceBudget) -> terlan_native_planning::ProgressWatch {
    ACTIVE_MONITORS.fetch_add(1, Ordering::Relaxed);
    phase_completed("cli.dispatch");
    let mut next_progress = budget.progress_interval_seconds.saturating_mul(1000) as u128;
    terlan_native_planning::ProgressWatch::spawn(
        "compiler",
        "cli.dispatch",
        Duration::from_millis(RESOURCE_SAMPLE_INTERVAL_MILLISECONDS),
        move |event| {
            let phase = current_phase();
            let memory = terlan_native_planning::ProcessMemory {
                resident_bytes: event.resident_bytes,
                peak_resident_bytes: event.peak_resident_bytes,
            };
            if let Some((code, diagnostic)) =
                budget_violation(budget, event.elapsed_ms, memory, &phase)
            {
                eprintln!("{diagnostic}");
                std::process::exit(code);
            }
            if event.elapsed_ms >= next_progress {
                eprintln!(
                    "terlc progress: phase={phase} elapsed={}ms {}",
                    event.elapsed_ms,
                    memory_fields_for(memory)
                );
                next_progress = next_progress
                    .saturating_add(budget.progress_interval_seconds.saturating_mul(1000) as u128);
            }
        },
    )
}

fn budget_violation(
    budget: ResourceBudget,
    elapsed_ms: u128,
    memory: terlan_native_planning::ProcessMemory,
    phase: &str,
) -> Option<(i32, String)> {
    if budget
        .hard_timeout_seconds
        .is_some_and(|seconds| elapsed_ms >= seconds as u128 * 1000)
    {
        return Some((
            124,
            format!(
                "error[compiler.resource_budget]: phase={phase} elapsed={elapsed_ms}ms {} hard-timeout={}s",
                memory_fields_for(memory),
                budget.hard_timeout_seconds.expect("checked timeout")
            ),
        ));
    }
    let limit_bytes = budget.max_rss_mib.map(|mib| {
        mib.checked_mul(1_048_576)
            .expect("validated compiler RSS limit")
    });
    if memory
        .resident_bytes
        .zip(limit_bytes)
        .is_some_and(|(resident, limit)| resident > limit)
    {
        return Some((
            137,
            format!(
                "error[compiler.resource_budget]: phase={phase} elapsed={elapsed_ms}ms {} max-rss={}MiB",
                memory_fields_for(memory),
                budget.max_rss_mib.expect("checked RSS limit")
            ),
        ));
    }
    None
}

/// Renders current and process-peak resident memory for phase diagnostics.
pub(crate) fn memory_fields() -> String {
    memory_fields_for(terlan_native_planning::process_memory())
}

/// Formats one optional compiler phase boundary with stable resource fields.
pub(crate) fn timing_line(
    enabled: bool,
    prefix: &str,
    phase: &str,
    elapsed_ms: u128,
    total_ms: u128,
) -> Option<String> {
    enabled.then(|| {
        format!(
            "{prefix}.{phase}: +{elapsed_ms}ms total={total_ms}ms {}",
            memory_fields()
        )
    })
}

fn memory_fields_for(memory: terlan_native_planning::ProcessMemory) -> String {
    let mib = |bytes: Option<u64>| {
        bytes.map_or_else(
            || "unknown".to_string(),
            |value| (value / 1_048_576).to_string(),
        )
    };
    format!(
        "rss={}MiB peak-rss={}MiB",
        mib(memory.resident_bytes),
        mib(memory.peak_resident_bytes)
    )
}

#[cfg(test)]
#[path = "compiler_timings_test.rs"]
mod compiler_timings_test;
