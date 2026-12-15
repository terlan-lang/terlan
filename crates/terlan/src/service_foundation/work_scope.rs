//! Host-owned work identity, separate from copyable request metadata.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct RequestWorkScope {
    execution: Arc<AtomicBool>,
    lifecycle: Arc<AtomicBool>,
}

impl Default for RequestWorkScope {
    fn default() -> Self {
        let flag = Arc::new(AtomicBool::new(false));
        Self {
            execution: flag.clone(),
            lifecycle: flag,
        }
    }
}

impl PartialEq for RequestWorkScope {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.execution, &other.execution)
    }
}

impl RequestWorkScope {
    pub(crate) fn cancel(&self) {
        self.execution.store(true, Ordering::Release);
        self.lifecycle.store(true, Ordering::Release);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.execution.load(Ordering::Acquire)
    }

    pub(crate) fn lifecycle_cancelled(&self) -> bool {
        self.lifecycle.load(Ordering::Acquire)
    }

    /// Cleanup may execute after closure while observing the original lifetime.
    pub(crate) fn cleanup_scope(&self) -> Self {
        Self {
            execution: Arc::new(AtomicBool::new(false)),
            lifecycle: self.lifecycle.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_cleanup_shares_lifecycle_but_has_distinct_execution_ownership() {
        let work = RequestWorkScope::default();
        let cleanup = work.cleanup_scope();
        let next_cleanup = cleanup.cleanup_scope();
        let unrelated = RequestWorkScope::default();
        assert_eq!(work, work.clone());
        assert_ne!(work, cleanup);
        assert_ne!(cleanup, next_cleanup);
        assert!(!cleanup.lifecycle_cancelled());
        work.cancel();
        assert!(work.cancelled());
        assert!(cleanup.lifecycle_cancelled());
        assert!(next_cleanup.lifecycle_cancelled());
        assert!(!cleanup.cancelled());
        cleanup.cancel();
        assert!(cleanup.cancelled());
        assert!(!next_cleanup.cancelled());
        assert!(!unrelated.lifecycle_cancelled());
    }
}
