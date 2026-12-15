//! Admitted source callbacks at the serving boundary.

use crate::runtime::vm::native_callable::VmNativeCallableRef;
use crate::runtime::vm::{ReplValue, VmRuntimeResult};
use terlan_http_native::routing::Router;

use super::invocation::AotHandlerInvocationStep;
use super::{finish_immediate_step, AotHandlerRuntime};

impl AotHandlerRuntime {
    #[cfg(test)]
    pub(in crate::commands::serve) fn active_invocation_count(&self) -> usize {
        self.generation
            .active_actors
            .iter()
            .map(|count| count.load(std::sync::atomic::Ordering::Acquire))
            .sum()
    }

    pub(in crate::commands::serve) fn cancel_work_detached(
        &self,
        work: &crate::service_foundation::RequestWorkScope,
    ) {
        self.generation.cancel_work_detached(work);
    }

    #[cfg(test)]
    pub(in crate::commands::serve) fn request_process_count(&self, request_id: &str) -> usize {
        self.generation.request_process_count(request_id)
    }

    pub(in crate::commands::serve) fn cancel_work(
        &self,
        work: &crate::service_foundation::RequestWorkScope,
    ) -> Result<(), String> {
        self.generation.cancel_work(work)
    }
}

impl super::AotHandlerGeneration {
    pub(super) fn cancel_work_detached(&self, work: &crate::service_foundation::RequestWorkScope) {
        work.cancel();
        let _ = crate::runtime::vm::protocol_task_executor::request_protocol_resource_cleanup();
        for owner in self.shards.iter().filter_map(|shard| shard.initialized()) {
            owner.cancel_work_detached(work.clone());
        }
    }

    #[cfg(test)]
    pub(in crate::commands::serve) fn request_process_count(&self, request_id: &str) -> usize {
        let matches = |process: &crate::runtime::vm::process::VmProcessSnapshot| {
            process
                .request_context
                .as_ref()
                .is_some_and(|context| context.request_id == request_id)
        };
        let local =
            if crate::runtime::vm::protocol_task_executor::current_protocol_scheduler().is_some() {
                crate::runtime::vm::protocol_task_executor::with_existing_current_protocol_resource(
                    self.identity,
                    |shard: &mut super::LocalImmediateShard| {
                        Ok(shard
                            .process_snapshots()
                            .iter()
                            .filter(|process| matches(process))
                            .count())
                    },
                )
                .unwrap_or(0)
            } else {
                0
            };
        local
            + self
                .shards
                .iter()
                .filter_map(|shard| shard.initialized())
                .map(|shard| {
                    shard
                        .process_snapshots()
                        .unwrap()
                        .iter()
                        .filter(|process| matches(process))
                        .count()
                })
                .sum::<usize>()
    }

    pub(in crate::commands::serve) fn cancel_work(
        &self,
        work: &crate::service_foundation::RequestWorkScope,
    ) -> Result<(), String> {
        work.cancel();
        let mut result =
            crate::runtime::vm::protocol_task_executor::request_protocol_resource_cleanup();
        for owner in self.shards.iter().filter_map(|shard| shard.initialized()) {
            if let Err(error) = owner.cancel_work(work.clone()) {
                result = Err(error);
            }
        }
        result
    }
}

impl AotHandlerRuntime {
    pub(in crate::commands::serve) fn begin_callable_invocation(
        &self,
        module: &str,
        callable: &ReplValue,
        args: Vec<ReplValue>,
    ) -> VmRuntimeResult<AotHandlerInvocationStep> {
        match self.validate_callable(module, callable, args.len())? {
            Some(named) => self
                .begin_request_invocation(module, &named.function, args)
                .map_err(Into::into),
            None => self.begin_closure_invocation(callable.clone(), args),
        }
    }

    pub(in crate::commands::serve) fn execute_callable(
        &self,
        module: &str,
        callable: &ReplValue,
        args: Vec<ReplValue>,
        output: &mut dyn FnMut(&str),
    ) -> VmRuntimeResult<ReplValue> {
        let Some(callable) = self.validate_callable(module, callable, args.len())? else {
            return finish_immediate_step(self.begin_closure_invocation(callable.clone(), args)?)
                .map_err(Into::into);
        };
        self.execute_immediate_native(module, &callable.function, args, output)
            .map_err(|error| {
                format!(
                    "error[serve.aot.callable]: callback `{}.{}/{}` failed: {error}",
                    callable.module, callable.function, callable.arity
                )
                .into()
            })
    }

    pub(in crate::commands::serve) fn validate_callable(
        &self,
        module: &str,
        callable: &ReplValue,
        arity: usize,
    ) -> VmRuntimeResult<Option<VmNativeCallableRef>> {
        if module != self.module {
            return Err(
                "error[serve.aot.callable]: callback belongs to a different module image".into(),
            );
        }
        if let ReplValue::Closure(value) = callable {
            if value.descriptor.parameters().len() != arity {
                return Err("error[serve.aot.callable]: callback argument arity mismatch".into());
            }
            return Ok(None);
        }
        let named = VmNativeCallableRef::from_value(callable)
            .ok_or("error[serve.aot.callable]: router value is not an admitted native callback")?;
        if named.module != module || named.arity != arity {
            return Err(format!(
                "error[serve.aot.callable]: callback `{}.{}/{}` cannot be invoked as `{module}` with {arity} arguments",
                named.module, named.function, named.arity
            ).into());
        }
        Ok(Some(named))
    }

    pub(in crate::commands::serve) fn callable_arity(&self, callable: &ReplValue) -> Option<usize> {
        if let ReplValue::Closure(value) = callable {
            return Some(value.descriptor.parameters().len());
        }
        VmNativeCallableRef::from_value(callable).map(|callable| callable.arity)
    }

    pub(in crate::commands::serve) fn execute_http_router(
        &self,
        module: &str,
        function: &str,
        _output: &mut dyn FnMut(&str),
    ) -> VmRuntimeResult<Router<ReplValue>> {
        if module != self.module || function != "router" {
            return Err(format!(
                "error[serve.aot.router]: native router `{module}.{function}/0` is not loaded"
            )
            .into());
        }
        self.initialize_router()?.cloned().ok_or_else(|| {
            format!("error[serve.aot.router]: module `{module}` has no admitted source router")
                .into()
        })
    }
}
