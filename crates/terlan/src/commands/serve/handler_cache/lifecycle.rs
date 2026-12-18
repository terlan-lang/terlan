//! Bridge between protocol task ownership and the source router policy.
use super::{AotHandlerRuntime, CACHE_ERROR, HANDLER_CACHE};
use crate::runtime::vm::native_value::from_native;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use terlan_http_native::lifecycle::source::{self, Channel, Decision, Observer};
use terlan_http_native::ServiceError;
use terlan_runtime_abi::NativeValue;

impl Observer for AotHandlerRuntime {
    fn invoke(&self, event: NativeValue) -> Result<Decision, ServiceError> {
        let callback = self
            .active_router()
            .and_then(|router| router.lifecycle_callback())
            .ok_or("error[serve.lifecycle]: router has no active policy")?;
        let target = self.hook_target(callback, 1)?;
        let result = self
            .generation
            .run_router_hook(target, &[from_native(event)])?;
        source::decision(&result)
    }
}

/// Snapshot the generations before entering user code. The cache lock
/// must never span a callback or generation cleanup.
fn observers(root: &Path) -> Result<Vec<Arc<AotHandlerRuntime>>, ServiceError> {
    let Some(cache) = HANDLER_CACHE.get() else {
        return Ok(Vec::new());
    };
    let mut runtimes: Vec<_> = cache
        .read()
        .map_err(|_| CACHE_ERROR)?
        .values()
        .filter(|entry| entry.web_root == root)
        .filter(|entry| {
            entry
                .runtime
                .active_router()
                .is_some_and(|r| r.lifecycle_callback().is_some())
        })
        .map(|entry| Arc::clone(&entry.runtime))
        .collect();
    runtimes.sort_by(|a, b| {
        a.module
            .cmp(&b.module)
            .then(a.generation.identity.cmp(&b.generation.identity))
    });
    runtimes.dedup_by(|a, b| Arc::ptr_eq(a, b));
    Ok(runtimes)
}

#[cfg(unix)]
pub(in crate::commands::serve) fn handoff(
    root: &Path,
    mode: terlan_http_native::lifecycle::ShutdownMode,
    active: usize,
) {
    match observers(root) {
        Ok(runtimes) => {
            for runtime in runtimes {
                source::handoff(&*runtime, mode, active);
            }
        }
        Err(error) => eprintln!("error[serve.lifecycle.handoff]: {error}"),
    }
}

pub(in crate::commands::serve) type Request = source::Request<AotHandlerRuntime>;

/// A protocol process owns exactly one transport, so its unique ID is also
/// the opaque stream identity. Never expose a reused poll slot or OS handle.
pub(in crate::commands::serve) struct Connection {
    process: i64,
    channels: RefCell<Vec<Rc<Channel<AotHandlerRuntime>>>>,
}

impl Connection {
    pub(in crate::commands::serve) fn open(root: &Path, id: u64) -> Result<Rc<Self>, ServiceError> {
        let process =
            i64::try_from(id).map_err(|_| "error[serve.lifecycle]: process ID overflow")?;
        let channels = observers(root)?
            .into_iter()
            .map(|runtime| Channel::bind(runtime, process, process))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Rc::new(Self {
            process,
            channels: RefCell::new(channels),
        }))
    }

    pub(in crate::commands::serve) fn start(
        &self,
        runtime: Arc<AotHandlerRuntime>,
        method: &str,
        path: &str,
    ) -> Result<Request, ServiceError> {
        let current = self
            .channels
            .borrow()
            .iter()
            .find(|c| Arc::ptr_eq(&c.owner, &runtime))
            .cloned();
        if let Some(channel) = current {
            return channel.start(method, path);
        }
        // Lazy admission or a reload on a keep-alive connection. The old
        // binding outlives its last in-flight request, never the next reload.
        let channel = Channel::bind(runtime, self.process, self.process)?;
        let mut channels = self.channels.borrow_mut();
        if let Some(slot) = channels
            .iter_mut()
            .find(|c| c.owner.module == channel.owner.module)
        {
            let previous = std::mem::replace(slot, Rc::clone(&channel));
            drop(channels);
            previous.finish(&Ok(()));
        } else {
            channels.push(Rc::clone(&channel));
            drop(channels);
        }
        channel.start(method, path)
    }

    pub(in crate::commands::serve) fn finish(&self, result: &Result<(), String>) {
        for channel in self.channels.borrow().iter() {
            channel.finish(result);
        }
    }
}

#[cfg(test)]
#[path = "lifecycle_test.rs"]
mod tests;
