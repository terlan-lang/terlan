//! Typed fixed-owner HTTP response calls with generic fallback.

use super::immediate::with_current_handler_resource;
use crate::runtime::vm::{ReplValue, VmRuntimeResult};
use terlan_http_native::{RequestFieldProjection, RequestParts};

use super::invocation::AotHandlerInvocationStep;
use super::{finish_immediate_step, AotHandlerRuntime, LocalImmediateShard};
use crate::commands::serve::handler::request_materialization::vm_request_descriptor_owned;

enum WaitPolicy {
    HttpMailbox,
    ChannelSetup,
}

impl AotHandlerRuntime {
    /// Executes a source HTTP export through protocol-owned suspend/resume.
    pub(in crate::commands::serve) async fn execute_suspendable_http_response(
        &self,
        module: &str,
        function: &str,
        args: Vec<ReplValue>,
    ) -> Result<ReplValue, String> {
        self.require_module(module)?;
        let step = self.begin_request_invocation(module, function, args)?;
        Self::finish_suspendable_step(step, WaitPolicy::HttpMailbox)
            .await
            .map_err(Into::into)
    }

    pub(in crate::commands::serve) async fn execute_suspendable_callable(
        &self,
        module: &str,
        callable: &ReplValue,
        args: Vec<ReplValue>,
    ) -> VmRuntimeResult<ReplValue> {
        let step = self.begin_callable_invocation(module, callable, args)?;
        Self::finish_suspendable_step(step, WaitPolicy::HttpMailbox).await
    }

    /// Setup must finish before the channel can deliver external events.
    pub(in crate::commands::serve) async fn execute_channel_setup(
        &self,
        module: &str,
        callable: &ReplValue,
        args: Vec<ReplValue>,
    ) -> VmRuntimeResult<ReplValue> {
        let step = self.begin_callable_invocation(module, callable, args)?;
        Self::finish_suspendable_step(step, WaitPolicy::ChannelSetup).await
    }

    async fn finish_suspendable_step(
        mut step: AotHandlerInvocationStep,
        policy: WaitPolicy,
    ) -> VmRuntimeResult<ReplValue> {
        loop {
            step = match Self::advance_suspendable_step(step).await? {
                AotHandlerInvocationStep::Complete(value) => return Ok(value),
                // Only ordinary HTTP receives can use the actor mailbox here.
                AotHandlerInvocationStep::Waiting(invocation)
                    if matches!(policy, WaitPolicy::HttpMailbox)
                        && invocation.has_protocol_owner() =>
                {
                    invocation.resume_from_mailbox().await?
                }
                AotHandlerInvocationStep::Waiting(invocation) => {
                    let boundary = invocation.wait()?.boundary_type().clone();
                    let reason = format!(
                        "error[serve.aot.http_io]: HTTP handler suspended on {boundary:?} without a protocol operation adapter"
                    );
                    invocation.cancel(reason.clone())?;
                    return Err(reason.into());
                }
                _ => unreachable!("host work is driven until completion or a protocol wait"),
            }
        }
    }

    /// Drives shared timers and native workers, retaining protocol waits for
    /// their owner to validate and wake with the next external event.
    pub(in crate::commands::serve) async fn advance_suspendable_step(
        mut step: AotHandlerInvocationStep,
    ) -> VmRuntimeResult<AotHandlerInvocationStep> {
        loop {
            step = match step {
                done @ (AotHandlerInvocationStep::Complete(_)
                | AotHandlerInvocationStep::Waiting(_)) => return Ok(done),
                AotHandlerInvocationStep::TimerWaiting(invocation) => {
                    invocation.resume_at_deadline().await?
                }
                AotHandlerInvocationStep::Yielding(invocation) => {
                    invocation.resume_after_yield().await?
                }
                AotHandlerInvocationStep::CapabilityWaiting(invocation) => {
                    invocation.resume_from_worker().await?
                }
            };
        }
    }

    /// Uses the same compiler-proven scalar ingress for suspendable handlers.
    pub(in crate::commands::serve) async fn execute_suspendable_projected_http_request(
        &self,
        module: &str,
        function: &str,
        request: RequestParts,
        projection: RequestFieldProjection,
    ) -> Result<ReplValue, String> {
        if let Some((entry, field)) = self.scalar_request_ingress(module, function, 1) {
            let entry = entry.to_string();
            let argument = scalar_request_argument(request, field)?;
            return self
                .execute_suspendable_http_response(module, &entry, vec![argument])
                .await;
        }
        let request = vm_request_descriptor_owned(request, projection);
        self.execute_suspendable_http_response(module, function, vec![request])
            .await
    }

    pub(in crate::commands::serve) fn execute_immediate_http_response(
        &self,
        module: &str,
        function: &str,
        args: Vec<ReplValue>,
        _output: &mut dyn FnMut(&str),
    ) -> Result<ReplValue, String> {
        self.require_module(module)?;
        if let Some(value) = with_current_handler_resource(
            &self.generation,
            |scheduler| {
                LocalImmediateShard::new(
                    self.generation.image.spawn_shard_on_scheduler(scheduler)?,
                    module,
                    function,
                    args.len(),
                )
            },
            |local: &mut LocalImmediateShard| local.call_http_response(module, function, &args),
        )? {
            return Ok(value);
        }
        finish_immediate_step(self.begin_request_invocation(module, function, args)?)
    }

    pub(in crate::commands::serve) fn execute_projected_http_request(
        &self,
        module: &str,
        function: &str,
        request: RequestParts,
        projection: RequestFieldProjection,
        _output: &mut dyn FnMut(&str),
    ) -> Result<ReplValue, String> {
        self.require_module(module)?;
        if let Some((entry, field)) = self.scalar_request_ingress(module, function, 1) {
            let entry = entry.to_string();
            let argument = scalar_request_argument(request, field)?;
            let mut argument = Some(argument);
            if let Some(value) = with_current_handler_resource(
                &self.generation,
                |scheduler| {
                    LocalImmediateShard::new(
                        self.generation.image.spawn_shard_on_scheduler(scheduler)?,
                        module,
                        &entry,
                        1,
                    )
                },
                |local: &mut LocalImmediateShard| {
                    local.call_one_http_response(
                        module,
                        &entry,
                        argument
                            .take()
                            .expect("scalar HTTP ingress consumes its argument once"),
                    )
                },
            )? {
                return Ok(value);
            }
            return finish_immediate_step(self.begin_request_invocation(
                module,
                &entry,
                vec![argument.expect("ambient scalar ingress retains its argument")],
            )?);
        }
        let mut request = Some(request);
        if let Some(value) = with_current_handler_resource(
            &self.generation,
            |scheduler| {
                LocalImmediateShard::new(
                    self.generation.image.spawn_shard_on_scheduler(scheduler)?,
                    module,
                    function,
                    1,
                )
            },
            |local: &mut LocalImmediateShard| {
                local.call_projected_http_request_response(
                    module,
                    function,
                    request
                        .take()
                        .expect("projected HTTP request is consumed exactly once"),
                    projection,
                )
            },
        )? {
            return Ok(value);
        }
        let request = vm_request_descriptor_owned(
            request.expect("ambient fallback retains its projected HTTP request"),
            projection,
        );
        finish_immediate_step(self.begin_request_invocation(module, function, vec![request])?)
    }

    fn require_module(&self, module: &str) -> Result<(), String> {
        if module == self.module {
            Ok(())
        } else {
            Err(format!(
                "error[serve.aot.module_missing]: native handler image `{}` does not own module `{module}`",
                self.module
            ))
        }
    }
}

fn scalar_request_argument(request: RequestParts, field: usize) -> Result<ReplValue, String> {
    let value = match field {
        RequestFieldProjection::METHOD => request.method,
        RequestFieldProjection::PATH => request.path,
        RequestFieldProjection::BODY => request.body,
        RequestFieldProjection::QUERY_STRING => request.query_string,
        RequestFieldProjection::BODY_FILE_PATH => request.body_file_path,
        _ => {
            return Err(format!(
                "error[serve.aot.scalar_request_ingress]: field {field} is not a scalar string"
            ))
        }
    };
    if field == RequestFieldProjection::BODY && value.len() >= 1024 {
        Ok(ReplValue::StringBytes(bytes::Bytes::from(value)))
    } else {
        Ok(ReplValue::String(value))
    }
}
