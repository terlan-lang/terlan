//! Opt-in timing for typechecker development and build-cost attribution.

use std::time::Instant;

/// Local typecheck phase clock; disabled clocks only retain two instants.
pub(super) struct TypeCheckTimings {
    enabled: bool,
    started: Instant,
    last: Instant,
}

impl TypeCheckTimings {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        Self {
            enabled: crate::compiler_timings::frontend_enabled(),
            started: now,
            last: now,
        }
    }

    pub(super) fn mark(&mut self, phase: &str) {
        crate::compiler_timings::phase_completed(format!("typecheck.after.{phase}"));
        let now = Instant::now();
        if let Some(line) = crate::compiler_timings::timing_line(
            self.enabled,
            "terlc timing: typecheck",
            phase,
            now.duration_since(self.last).as_millis(),
            now.duration_since(self.started).as_millis(),
        ) {
            eprintln!("{line}");
        }
        self.last = now;
    }
}
