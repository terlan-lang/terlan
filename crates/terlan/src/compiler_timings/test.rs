//! One clock per test command, including all project groups and image batches.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TestTiming(Option<(Instant, SystemTime)>);

impl TestTiming {
    pub(crate) fn start(enabled: bool) -> Self {
        Self(enabled.then(|| (Instant::now(), SystemTime::now())))
    }

    /// The child cannot inherit a Rust Instant. Only the cross-process
    /// start offset uses wall time. Phase durations remain monotonic.
    pub(crate) fn origin_ms(self) -> Option<u64> {
        let (_, wall) = self.0?;
        wall.duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis()
            .try_into()
            .ok()
    }

    pub(crate) fn measure<T>(self, phase: &str, run: impl FnOnce() -> T) -> T {
        super::phase_completed(format!("test.{phase}"));
        let started = self.0.map(|_| Instant::now());
        let result = run();
        super::phase_completed(format!("test.after.{phase}"));
        if let (Some((origin, _)), Some(started)) = (self.0, started) {
            let end = Instant::now();
            let elapsed = end.duration_since(started).as_millis();
            let total = end.duration_since(origin).as_millis();
            if let Some(line) =
                super::timing_line(true, "terlc timing: test", phase, elapsed, total)
            {
                eprintln!("{line}");
            }
        }
        result
    }
}
