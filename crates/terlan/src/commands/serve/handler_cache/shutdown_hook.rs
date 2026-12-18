//! Bounded source lifecycle callbacks, including end-of-generation cleanup.
use super::{AotHandlerGeneration, AotHandlerRuntime};
use crate::runtime::native_image::control::TvmTransitionOperation;
use crate::runtime::vm::package_native_helper::dispatch_vm_capability_with_program_arguments;
use crate::runtime::vm::pure_native::{NativeCallTarget, PureNativeExecution};
use crate::runtime::vm::ReplValue;
use terlan_http_native::ServiceError;

impl AotHandlerRuntime {
    pub(super) fn hook_target(
        &self,
        callback: &ReplValue,
        arity: usize,
    ) -> Result<NativeCallTarget<'static>, ServiceError> {
        Ok(
            match self
                .validate_callable(&self.module, callback, arity)
                .map_err(String::from)?
            {
                Some(named) => {
                    NativeCallTarget::Export(format!("{}.{}", named.module, named.function).into())
                }
                None => NativeCallTarget::Closure(std::borrow::Cow::Owned(callback.clone())),
            },
        )
    }

    /// Retain the configured capture, without a strong reference back to its owner.
    pub(super) fn arm_shutdown(&self, callback: &ReplValue) -> Result<(), ServiceError> {
        if self.generation.shutdown_hook.get().is_none() {
            let target = self.hook_target(callback, 0)?;
            let _ = self.generation.shutdown_hook.set(target);
        }
        Ok(())
    }
}

impl AotHandlerGeneration {
    /// The last lease may be released on a protocol thread. Run with a fresh
    /// owner and no request context, while the retiring image is still mapped.
    pub(super) fn finish_router(
        &self,
        target: NativeCallTarget<'static>,
    ) -> Result<(), ServiceError> {
        match self.run_router_hook(target, &[])? {
            ReplValue::Unit => Ok(()),
            _ => Err("expected a Unit result from router cleanup".into()),
        }
    }

    /// Lifecycle transitions also run on cancellation and signal handling
    /// paths. Never inherit an in-flight request or wait on its scheduler.
    pub(super) fn run_router_hook(
        &self,
        target: NativeCallTarget<'static>,
        args: &[ReplValue],
    ) -> Result<ReplValue, ServiceError> {
        let _scope = crate::service_foundation::RequestContextScope::enter_with_work(None, None);
        let mut shard = self.image.spawn_shard()?;
        let (owner, mut state) = shard.begin_target_call(&target, args)?;
        for _ in 0..1024 {
            let suspension = match state {
                PureNativeExecution::Complete(value) => {
                    shard.finish_completed_call(owner)?;
                    return Ok(value);
                }
                PureNativeExecution::Suspended(wait) => *wait,
            };
            state = match suspension.operation() {
                TvmTransitionOperation::Capability => {
                    let wait = shard.begin_capability_call(owner, &suspension)?;
                    if !super::protocol_capability::trusted_host_capability(&wait)
                        || !matches!(
                            wait.request().capability.as_str(),
                            "filesystem" | "system.environment"
                        )
                    {
                        let reason = "router hook requires a trusted synchronous host capability";
                        shard.cancel_call(owner, reason)?;
                        return Err(reason.into());
                    }
                    let reply = dispatch_vm_capability_with_program_arguments(wait.request(), &[])
                        .map_err(String::from)?;
                    shard.resume_capability_call(owner, suspension, wait, reply)?
                }
                TvmTransitionOperation::Timer | TvmTransitionOperation::Receive => {
                    let reason = "router hook cannot wait for timers or messages";
                    shard.cancel_call(owner, reason)?;
                    return Err(reason.into());
                }
                _ => shard.resume_call(owner, suspension)?,
            };
        }
        shard.cancel_call(owner, "router hook exceeded its execution budget")?;
        Err("router hook exceeded its execution budget".into())
    }
}
