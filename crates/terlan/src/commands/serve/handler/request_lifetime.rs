//! Owns callback work until an HTTP response or channel admission ends.

use std::sync::Mutex;

use super::AotHandlerRuntime;
use crate::service_foundation::RequestWorkScope;

pub(super) struct RequestLifetime<'a> {
    vm: &'a AotHandlerRuntime,
    callbacks: Mutex<Vec<RequestWorkScope>>,
}

impl<'a> RequestLifetime<'a> {
    pub(super) fn new(vm: &'a AotHandlerRuntime) -> Self {
        Self {
            vm,
            callbacks: Mutex::new(Vec::new()),
        }
    }

    /// Keep completed callbacks' children owned while allowing error recovery
    /// to execute after a different callback's work has already been cancelled.
    pub(super) fn begin_callback(&self) -> RequestWorkScope {
        let work = RequestWorkScope::default();
        self.callbacks
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(work.clone());
        work
    }
}

impl Drop for RequestLifetime<'_> {
    fn drop(&mut self) {
        let callbacks = self
            .callbacks
            .get_mut()
            .unwrap_or_else(|error| error.into_inner());
        // Close all scopes before notifying owners so no callback's descendants
        // can continue while another scope's cleanup is being delivered.
        for work in callbacks.iter() {
            work.cancel();
        }
        for work in callbacks.iter() {
            self.vm.cancel_work_detached(work);
        }
    }
}
