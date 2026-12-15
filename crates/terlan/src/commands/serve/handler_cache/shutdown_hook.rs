//! End-of-generation cleanup for ordinary source routers.
use super::{AotHandlerGeneration, AotHandlerRuntime};
use crate::runtime::native_image::control::TvmTransitionOperation;
use crate::runtime::vm::package_native_helper::dispatch_vm_capability_with_program_arguments;
use crate::runtime::vm::pure_native::{NativeCallTarget, PureNativeExecution};
use crate::runtime::vm::ReplValue;

impl AotHandlerRuntime {
    /// Retain the configured capture, without a strong reference back to its owner.
    pub(super) fn arm_shutdown(&self, callback: &ReplValue) -> Result<(), String> {
        if self.generation.shutdown_hook.get().is_none() {
            let target = match self
                .validate_callable(&self.module, callback, 0)
                .map_err(String::from)?
            {
                Some(named) => {
                    NativeCallTarget::Export(format!("{}.{}", named.module, named.function).into())
                }
                None => NativeCallTarget::Closure(std::borrow::Cow::Owned(callback.clone())),
            };
            let _ = self.generation.shutdown_hook.set(target);
        }
        Ok(())
    }
}

impl AotHandlerGeneration {
    /// The last lease may be released on a protocol thread. Run with a fresh
    /// owner and no request context, while the retiring image is still mapped.
    pub(super) fn finish_router(&self, target: NativeCallTarget<'static>) -> Result<(), String> {
        let _scope = crate::service_foundation::RequestContextScope::enter_with_work(None, None);
        let mut shard = self.image.spawn_shard()?;
        let (owner, mut state) = shard.begin_target_call(&target, &[])?;
        for _ in 0..1024 {
            let suspension = match state {
                PureNativeExecution::Complete(value) => {
                    shard.finish_completed_call(owner)?;
                    return match value {
                        ReplValue::Unit => Ok(()),
                        _ => Err("expected a Unit result from router cleanup".into()),
                    };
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
                        let reason = "cleanup requires a trusted synchronous host capability";
                        shard.cancel_call(owner, reason)?;
                        return Err(reason.into());
                    }
                    let reply = dispatch_vm_capability_with_program_arguments(wait.request(), &[])
                        .map_err(String::from)?;
                    shard.resume_capability_call(owner, suspension, wait, reply)?
                }
                TvmTransitionOperation::Timer | TvmTransitionOperation::Receive => {
                    let reason = "cleanup cannot wait for timers or messages";
                    shard.cancel_call(owner, reason)?;
                    return Err(reason.into());
                }
                _ => shard.resume_call(owner, suspension)?,
            };
        }
        shard.cancel_call(owner, "router cleanup exceeded its execution budget")?;
        Err("router cleanup exceeded its execution budget".into())
    }
}
