//! Actor-owned entry and resume lifecycle inside a persistent handler shard.

use std::sync::Arc;
use std::time::Instant;

use crate::runtime::vm::process::VmProcessId;
use crate::runtime::vm::protocol_task_executor::{
    current_protocol_task_route, protocol_sleep_until, with_existing_current_protocol_resource,
    VmProtocolTaskRoute,
};
use crate::runtime::vm::pure_native::NativeCallTarget;
use crate::runtime::vm::pure_native::PureNativeIoWake;
use crate::runtime::vm::pure_native::{
    PureNativeCapabilityRequest, PureNativeCapabilityWait, PureNativeIoWait, PureNativeSuspension,
    PureNativeTimerWait,
};
use crate::runtime::vm::scheduler_topology::VmFixedActorRoute;
use crate::runtime::vm::ReplValue;
use crate::terlan_native_boundary::term::NativeBoundaryReplyTerm;

use super::immediate::{with_current_handler_resource, with_existing_handler_resource};
use super::protocol_capability::ProtocolCapabilityCompletion;
use super::shard_owner::OwnedInvocationStep;
use super::{AotHandlerGeneration, AotHandlerRuntime, LocalImmediateShard};
use crate::service_foundation::{RequestContextScope, RequestWorkScope};

/// Mutable execution authority retained by a parked actor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InvocationOwner {
    /// Actor state remains on the VM protocol loop that began the call.
    Protocol(VmProtocolTaskRoute),
    /// Non-protocol callers use the lazily started compatibility owner.
    Dedicated,
}

#[cfg(test)]
#[path = "invocation_transfer_test.rs"]
mod transfer_test;

#[cfg(test)]
#[path = "invocation_detached_generation_test.rs"]
mod detached_generation_test;

/// One observable step from a request-owned native handler invocation.
#[derive(Debug)]
pub(in crate::commands::serve) enum AotHandlerInvocationStep {
    /// Generated handler returned and released all request-owned VM state.
    Complete(ReplValue),
    /// Generated handler is parked until its exact typed VM I/O wake arrives.
    Waiting(AotHandlerInvocation),
    /// Generated handler is parked on one external capability operation.
    CapabilityWaiting(AotHandlerCapabilityInvocation),
    /// Generated handler is parked on a VM protocol-owner deadline.
    TimerWaiting(AotHandlerTimerInvocation),
    /// Generated handler returns control to its protocol scheduler for one turn.
    Yielding(AotHandlerYieldInvocation),
}

/// Owns runnable work while the protocol scheduler services its peers.
#[derive(Debug)]
pub(in crate::commands::serve) struct AotHandlerYieldInvocation {
    generation: Arc<AotHandlerGeneration>,
    work: Option<RequestWorkScope>,
    route: VmFixedActorRoute,
    owner: VmProcessId,
    suspension: Option<PureNativeSuspension>,
    execution_owner: InvocationOwner,
    active_route: bool,
}

impl AotHandlerYieldInvocation {
    pub(in crate::commands::serve) async fn resume_after_yield(
        self,
    ) -> Result<AotHandlerInvocationStep, String> {
        let mut yielded = false;
        std::future::poll_fn(|cx| {
            if yielded {
                std::task::Poll::Ready(())
            } else {
                yielded = true;
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            }
        })
        .await;
        self.resume_now()
    }

    /// Synchronous callers retain their existing run-to-completion contract.
    pub(in crate::commands::serve) fn resume_now(
        mut self,
    ) -> Result<AotHandlerInvocationStep, String> {
        let InvocationOwner::Protocol(expected) = self.execution_owner else {
            return Err("error[serve.aot.yield]: missing protocol owner".into());
        };
        expected.validate_completion_origin()?;
        if current_protocol_task_route() != Some(expected) {
            return Err(
                "error[vm.protocol_completion_owner]: yield resumed on a foreign task".into(),
            );
        }
        let generation = Arc::clone(&self.generation);
        let suspension = self
            .suspension
            .take()
            .ok_or_else(|| "error[serve.aot.yield]: invocation is no longer active".to_string())?;
        self.active_route = false;
        let result = with_existing_handler_resource(&generation, |shard| {
            shard.resume_yield(self.route, self.owner, suspension)
        });
        match result {
            Ok(step) => materialize_step(generation, step, self.execution_owner, self.work.clone()),
            Err(error) => {
                let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                    generation.identity,
                    |shard| shard.cancel(self.owner, error.clone()),
                );
                release_invocation_route(&generation, self.route, self.execution_owner);
                if let Some(work) = &self.work {
                    generation.cancel_work_detached(work);
                }
                Err(error)
            }
        }
    }

    pub(in crate::commands::serve) fn cancel(mut self, reason: String) -> Result<(), String> {
        self.suspension.take();
        self.active_route = false;
        let result = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
            self.generation.identity,
            |shard| shard.cancel(self.owner, reason),
        );
        release_invocation_route(&self.generation, self.route, self.execution_owner);
        cancel_invocation_work(&self.generation, self.work.as_ref(), result)
    }
}

impl Drop for AotHandlerYieldInvocation {
    fn drop(&mut self) {
        if self.suspension.take().is_some() {
            let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                self.generation.identity,
                |shard| shard.cancel(self.owner, "yielded invocation dropped".into()),
            );
            if let Some(work) = &self.work {
                self.generation.cancel_work_detached(work);
            }
        }
        if self.active_route {
            release_invocation_route(&self.generation, self.route, self.execution_owner);
        }
    }
}

/// Linear ownership of one generated handler parked on its protocol deadline.
#[derive(Debug)]
pub(in crate::commands::serve) struct AotHandlerTimerInvocation {
    generation: Arc<AotHandlerGeneration>,
    work: Option<RequestWorkScope>,
    route: VmFixedActorRoute,
    owner: VmProcessId,
    suspension: Option<PureNativeSuspension>,
    wait: Option<PureNativeTimerWait>,
    due: Instant,
    execution_owner: InvocationOwner,
    active_route: bool,
}

impl AotHandlerTimerInvocation {
    /// Waits without blocking the owner loop, then resumes on the same task.
    pub(in crate::commands::serve) async fn resume_at_deadline(
        mut self,
    ) -> Result<AotHandlerInvocationStep, String> {
        let InvocationOwner::Protocol(expected) = self.execution_owner else {
            return Err(
                "error[serve.aot.protocol_timer]: timer invocation has no protocol owner"
                    .to_string(),
            );
        };
        protocol_sleep_until(self.due).await;
        expected.validate_completion_origin()?;
        if current_protocol_task_route() != Some(expected) {
            return Err(
                "error[vm.protocol_completion_owner]: timer completion came from a foreign protocol task"
                    .to_string(),
            );
        }
        let generation = Arc::clone(&self.generation);
        let suspension = self.suspension.take().ok_or_else(|| {
            "error[serve.aot.protocol_timer]: timer invocation is no longer active".to_string()
        })?;
        let wait = self.wait.take().ok_or_else(|| {
            "error[serve.aot.protocol_timer]: timer wait is no longer active".to_string()
        })?;
        self.active_route = false;
        let result = with_existing_handler_resource(&generation, |shard| {
            shard.resume_timer(self.route, self.owner, suspension, wait)
        });
        let step = match result {
            Ok(step) => step,
            Err(error) => {
                release_invocation_route(&generation, self.route, self.execution_owner);
                if let Some(work) = &self.work {
                    generation.cancel_work_detached(work);
                }
                return Err(error);
            }
        };
        materialize_step(generation, step, self.execution_owner, self.work.clone())
    }

    /// Cancels the deadline and notifies owners of its nested host work.
    pub(in crate::commands::serve) fn cancel(mut self, reason: String) -> Result<(), String> {
        self.suspension.take();
        self.wait.take();
        self.active_route = false;
        let result = match self.execution_owner {
            InvocationOwner::Protocol(_) => {
                with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                    self.generation.identity,
                    |shard| shard.cancel(self.owner, reason),
                )
            }
            InvocationOwner::Dedicated => self
                .generation
                .shard(self.route.scheduler().index())
                .and_then(|shard| shard.cancel(self.route, self.owner, reason)),
        };
        release_invocation_route(&self.generation, self.route, self.execution_owner);
        cancel_invocation_work(&self.generation, self.work.as_ref(), result)
    }
}

impl Drop for AotHandlerTimerInvocation {
    fn drop(&mut self) {
        if self.suspension.take().is_some() {
            self.wait.take();
            let reason = "native HTTP timer invocation dropped before completion".to_string();
            match self.execution_owner {
                InvocationOwner::Protocol(_) => {
                    let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                        self.generation.identity,
                        |shard| shard.cancel(self.owner, reason),
                    );
                }
                InvocationOwner::Dedicated => {
                    if let Ok(shard) = self.generation.shard(self.route.scheduler().index()) {
                        shard.cancel_detached(self.route, self.owner, reason);
                    }
                }
            }
            if let Some(work) = &self.work {
                self.generation.cancel_work_detached(work);
            }
        }
        if self.active_route {
            release_invocation_route(&self.generation, self.route, self.execution_owner);
            self.active_route = false;
        }
    }
}

/// Linear ownership of one generated handler parked on a capability worker call.
#[derive(Debug)]
pub(in crate::commands::serve) struct AotHandlerCapabilityInvocation {
    generation: Arc<AotHandlerGeneration>,
    work: Option<RequestWorkScope>,
    route: VmFixedActorRoute,
    owner: VmProcessId,
    suspension: Option<PureNativeSuspension>,
    wait: Option<PureNativeCapabilityWait>,
    execution_owner: InvocationOwner,
    active_route: bool,
}

impl AotHandlerCapabilityInvocation {
    /// Returns the decoded capability operation prepared by generated code.
    pub(in crate::commands::serve) fn request(
        &self,
    ) -> Result<&PureNativeCapabilityRequest, String> {
        self.wait
            .as_ref()
            .map(PureNativeCapabilityWait::request)
            .ok_or_else(|| {
                "error[serve.aot.capability]: capability invocation is no longer active".to_string()
            })
    }

    /// Dispatches the external call without blocking its VM protocol owner.
    pub(in crate::commands::serve) async fn resume_from_worker(
        self,
    ) -> Result<AotHandlerInvocationStep, String> {
        let InvocationOwner::Protocol(expected) = self.execution_owner else {
            return Err(
                "error[serve.aot.capability_owner]: automatic worker dispatch requires a protocol owner"
                    .to_string(),
            );
        };
        expected.validate_completion_origin()?;
        let wait = self.wait.as_ref().ok_or_else(|| {
            "error[serve.aot.capability]: capability wait is no longer active".to_string()
        })?;
        let completion = ProtocolCapabilityCompletion::submit(
            self.generation.identity,
            self.route,
            self.owner,
            wait,
        )?;
        let outcome = completion.await?;
        self.resume(outcome)
    }

    /// Resolves a direct-safe trusted adapter without entering the worker pump.
    pub(in crate::commands::serve) fn resume_from_trusted_host(
        self,
    ) -> Result<AotHandlerInvocationStep, String> {
        let wait = self.wait.as_ref().ok_or_else(|| {
            "error[serve.aot.capability]: capability wait is no longer active".to_string()
        })?;
        let request = wait.request();
        let capability = request.capability.clone();
        let operation = request.operation.clone();
        let outcome = super::protocol_capability::dispatch_trusted_capability(
            self.generation.identity,
            self.owner,
            wait,
        )?
        .ok_or_else(|| {
            format!(
                "error[serve.aot.capability_orchestration]: capability `{capability}` operation `{operation}` requires the capability worker event pump"
            )
        })?;
        self.resume(outcome)
    }

    /// Publishes one worker reply through the fixed actor owner.
    pub(in crate::commands::serve) fn resume(
        mut self,
        outcome: NativeBoundaryReplyTerm,
    ) -> Result<AotHandlerInvocationStep, String> {
        if let InvocationOwner::Protocol(expected) = self.execution_owner {
            expected.validate_completion_origin()?;
            if current_protocol_task_route() != Some(expected) {
                return Err(
                    "error[vm.protocol_completion_owner]: capability completion came from a foreign protocol task"
                        .to_string(),
                );
            }
        }
        let generation = Arc::clone(&self.generation);
        let suspension = self.suspension.take().ok_or_else(|| {
            "error[serve.aot.capability]: capability invocation is no longer active".to_string()
        })?;
        let wait = self.wait.take().ok_or_else(|| {
            "error[serve.aot.capability]: capability wait is no longer active".to_string()
        })?;
        self.active_route = false;
        let result = match self.execution_owner {
            InvocationOwner::Protocol(_) => with_existing_handler_resource(&generation, |shard| {
                shard.resume_capability(self.route, self.owner, suspension, wait, outcome)
            }),
            InvocationOwner::Dedicated => generation
                .shard(self.route.scheduler().index())
                .and_then(|shard| {
                    shard.resume_capability(self.route, self.owner, suspension, wait, outcome)
                }),
        };
        let step = match result {
            Ok(step) => step,
            Err(error) => {
                release_invocation_route(&generation, self.route, self.execution_owner);
                if let Some(work) = &self.work {
                    generation.cancel_work_detached(work);
                }
                return Err(error);
            }
        };
        materialize_step(generation, step, self.execution_owner, self.work.clone())
    }
}

impl Drop for AotHandlerCapabilityInvocation {
    fn drop(&mut self) {
        if self.suspension.take().is_some() {
            self.wait.take();
            let reason = "native HTTP capability invocation dropped before completion".to_string();
            match self.execution_owner {
                InvocationOwner::Protocol(_) => {
                    let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                        self.generation.identity,
                        |shard| shard.cancel(self.owner, reason),
                    );
                }
                InvocationOwner::Dedicated => {
                    if let Ok(shard) = self.generation.shard(self.route.scheduler().index()) {
                        shard.cancel_detached(self.route, self.owner, reason);
                    }
                }
            }
            if let Some(work) = &self.work {
                self.generation.cancel_work_detached(work);
            }
        }
        if self.active_route {
            release_invocation_route(&self.generation, self.route, self.execution_owner);
            self.active_route = false;
        }
    }
}

/// Linear ownership of one generated HTTP handler while it is parked.
#[derive(Debug)]
pub(in crate::commands::serve) struct AotHandlerInvocation {
    /// Exact admitted generation and persistent shard executing this actor.
    generation: Arc<AotHandlerGeneration>,
    work: Option<RequestWorkScope>,
    /// Stable shard routing identity; live actors never migrate.
    route: VmFixedActorRoute,
    /// Exact VM actor executing the generated handler.
    owner: VmProcessId,
    /// Owned generated continuation retained outside native stack memory.
    suspension: Option<PureNativeSuspension>,
    /// Typed external wait captured before the owner returns to its event loop.
    wait: PureNativeIoWait,
    /// Exact protocol connection allowed to publish this request's completion.
    protocol_origin: Option<VmProtocolTaskRoute>,
    execution_owner: InvocationOwner,
    /// Reservation in the generation's fixed scheduler routing table.
    active_route: bool,
}

impl AotHandlerRuntime {
    /// Enters one generated handler as a new actor in the persistent shard.
    pub(in crate::commands::serve) fn begin_request_invocation(
        &self,
        module: &str,
        function: &str,
        args: Vec<ReplValue>,
    ) -> Result<AotHandlerInvocationStep, String> {
        let export = format!("{module}.{function}");
        let arity = args.len();
        if !self.generation.has_export(&export, arity) {
            return Err(format!(
                "error[serve.aot.callable_missing]: native handler image `{}` does not export `{export}/{arity}`",
                self.module,
            ));
        }
        self.begin_target_invocation(
            module,
            function,
            NativeCallTarget::Export(export.into()),
            args,
        )
        .map_err(Into::into)
    }

    /// Uses the same owner, cancellation, and wake machinery for captured callbacks.
    pub(in crate::commands::serve) fn begin_closure_invocation(
        &self,
        closure: ReplValue,
        args: Vec<ReplValue>,
    ) -> crate::runtime::vm::VmRuntimeResult<AotHandlerInvocationStep> {
        self.begin_target_invocation(
            &self.module,
            "closure",
            NativeCallTarget::Closure(std::borrow::Cow::Owned(closure)),
            args,
        )
    }

    fn begin_target_invocation(
        &self,
        module: &str,
        function: &str,
        target: NativeCallTarget<'static>,
        args: Vec<ReplValue>,
    ) -> crate::runtime::vm::VmRuntimeResult<AotHandlerInvocationStep> {
        let arity = args.len();
        let generation = Arc::clone(&self.generation);
        let protocol_origin = current_protocol_task_route();
        let route = protocol_origin.map_or_else(
            || generation.route_new_actor(),
            |origin| generation.route_new_actor_on(origin.scheduler()),
        )?;
        let shard_index = route.scheduler().index();
        let execution_owner = protocol_origin
            .map(InvocationOwner::Protocol)
            .unwrap_or(InvocationOwner::Dedicated);
        let context = crate::service_foundation::current_request_context();
        let work = crate::service_foundation::current_request_work()
            .or_else(|| context.as_ref().map(|_| RequestWorkScope::default()));
        let _scope = RequestContextScope::enter_with_work(context, work.clone());
        let result = match execution_owner {
            InvocationOwner::Protocol(_) => with_current_handler_resource(
                &generation,
                |scheduler| {
                    LocalImmediateShard::new(
                        generation.image.spawn_shard_on_scheduler(scheduler)?,
                        module,
                        function,
                        arity,
                    )
                },
                |shard: &mut LocalImmediateShard| shard.begin(route, target, args),
            )
            .and_then(|step| {
                step.ok_or_else(|| {
                    "error[serve.aot.protocol_owner]: protocol task lost its owner".to_string()
                })
            }),
            InvocationOwner::Dedicated => generation.shard(shard_index).and_then(|shard| {
                shard.begin(route, target, args, || {
                    generation.rebalance_generated_queues();
                })
            }),
        };
        let step = match result {
            Ok(step) => step,
            Err(error) => {
                generation.release_actor_route(shard_index);
                if let Some(work) = &work {
                    generation.cancel_work_detached(work);
                }
                return Err(error.into());
            }
        };
        materialize_step(generation, step, execution_owner, work).map_err(Into::into)
    }
}

impl AotHandlerInvocation {
    pub(super) fn has_protocol_owner(&self) -> bool {
        matches!(self.execution_owner, InvocationOwner::Protocol(_))
    }

    /// Keeps independent actor ownership while awaiting native mailbox delivery.
    pub(super) async fn resume_from_mailbox(mut self) -> Result<AotHandlerInvocationStep, String> {
        self.validate_protocol_origin()?;
        let generation = Arc::clone(&self.generation);
        let result = std::future::poll_fn(|context| {
            if let Err(error) = self.validate_protocol_origin() {
                return std::task::Poll::Ready(Err(error));
            }
            match with_existing_handler_resource(&generation, |shard| {
                shard.poll_mailbox(
                    self.route,
                    self.owner,
                    &mut self.suspension,
                    context.waker(),
                )
            }) {
                Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
                Ok(std::task::Poll::Ready(step)) => std::task::Poll::Ready(Ok(step)),
                Err(error) => std::task::Poll::Ready(Err(error)),
            }
        })
        .await;
        self.active_route = false;
        match result {
            Ok(step) => materialize_step(generation, step, self.execution_owner, self.work.clone()),
            Err(error) => {
                self.suspension.take();
                let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                    generation.identity,
                    |shard| shard.cancel(self.owner, error.clone()),
                );
                release_invocation_route(&generation, self.route, self.execution_owner);
                Err(error)
            }
        }
    }

    /// Returns the exact typed VM I/O wait currently owned by this request.
    pub(in crate::commands::serve) fn wait(&self) -> Result<PureNativeIoWait, String> {
        self.suspension.as_ref().ok_or_else(|| {
            "error[serve.aot.invocation]: native handler invocation is no longer active".to_string()
        })?;
        self.wait.require_external_receive()?;
        Ok(self.wait.clone())
    }

    /// Moves this parked invocation to one explicitly selected scheduler.
    #[cfg(test)]
    pub(in crate::commands::serve) fn migrate_to_scheduler(
        mut self,
        destination_index: usize,
    ) -> Result<Self, String> {
        self.suspension.as_ref().ok_or_else(|| {
            "error[serve.aot.invocation]: completed invocation cannot migrate".to_string()
        })?;
        if matches!(self.execution_owner, InvocationOwner::Protocol(_)) {
            return Err(
                "error[serve.aot.protocol_migration]: protocol-owned actors cannot migrate"
                    .to_string(),
            );
        }
        let destination =
            self.generation
                .migrate_actor(self.route, self.owner, destination_index)?;
        let destination_owner = self.generation.shard(destination.scheduler().index())?;
        self.wait = self.wait.migrated_to(
            destination_owner.shard_identity().clone(),
            destination_owner.shard_epoch(),
        );
        self.route = destination;
        Ok(self)
    }

    /// Resumes generated code through execution-shard authority after one wake.
    pub(in crate::commands::serve) fn resume(
        mut self,
        wake: PureNativeIoWake,
    ) -> Result<AotHandlerInvocationStep, String> {
        self.validate_protocol_origin()?;
        let generation = Arc::clone(&self.generation);
        let suspension = self.suspension.take().ok_or_else(|| {
            "error[serve.aot.invocation]: native handler invocation is no longer active".to_string()
        })?;
        self.active_route = false;
        let result = match self.execution_owner {
            InvocationOwner::Protocol(_) => with_existing_handler_resource(&generation, |shard| {
                shard.resume(self.route, self.owner, suspension, wake)
            }),
            InvocationOwner::Dedicated => {
                #[cfg(test)]
                {
                    generation
                        .shard(self.route.scheduler().index())
                        .and_then(|shard| shard.resume(self.route, self.owner, suspension, wake))
                }
                #[cfg(not(test))]
                {
                    Err(
                        "error[serve.aot.callback_owner]: channel continuation is outside its protocol owner"
                            .to_string(),
                    )
                }
            }
        };
        let step = match result {
            Ok(step) => step,
            Err(error) => {
                release_invocation_route(&generation, self.route, self.execution_owner);
                if let Some(work) = &self.work {
                    generation.cancel_work_detached(work);
                }
                return Err(error);
            }
        };
        materialize_step(generation, step, self.execution_owner, self.work.clone())
    }

    /// Rejects completion publication outside the connection that parked it.
    fn validate_protocol_origin(&self) -> Result<(), String> {
        let Some(expected) = self.protocol_origin else {
            return Ok(());
        };
        expected.validate_completion_origin()?;
        let actual = current_protocol_task_route().ok_or_else(|| {
            "error[vm.protocol_completion_owner]: protocol task origin is missing".to_string()
        })?;
        if actual != expected {
            return Err(format!(
                "error[vm.protocol_completion_owner]: process {} cannot complete process {} request",
                actual.process().as_u64(),
                expected.process().as_u64()
            ));
        }
        Ok(())
    }

    /// Cancels a parked request and notifies owners of its nested host work.
    pub(in crate::commands::serve) fn cancel(mut self, reason: String) -> Result<(), String> {
        self.suspension.take();
        self.active_route = false;
        let result = match self.execution_owner {
            InvocationOwner::Protocol(_) => {
                with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                    self.generation.identity,
                    |shard| shard.cancel(self.owner, reason),
                )
            }
            InvocationOwner::Dedicated => self
                .generation
                .shard(self.route.scheduler().index())
                .and_then(|shard| shard.cancel(self.route, self.owner, reason)),
        };
        release_invocation_route(&self.generation, self.route, self.execution_owner);
        cancel_invocation_work(&self.generation, self.work.as_ref(), result)
    }
}

impl Drop for AotHandlerInvocation {
    fn drop(&mut self) {
        if self.suspension.take().is_some() {
            let reason = "native HTTP invocation dropped before completion".to_string();
            match self.execution_owner {
                InvocationOwner::Protocol(_) => {
                    let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                        self.generation.identity,
                        |shard| shard.cancel(self.owner, reason),
                    );
                }
                InvocationOwner::Dedicated => {
                    if let Ok(shard) = self.generation.shard(self.route.scheduler().index()) {
                        shard.cancel_detached(self.route, self.owner, reason);
                    }
                }
            }
            if let Some(work) = &self.work {
                self.generation.cancel_work_detached(work);
            }
        }
        if self.active_route {
            release_invocation_route(&self.generation, self.route, self.execution_owner);
            self.active_route = false;
        }
    }
}

fn cancel_invocation_work(
    generation: &AotHandlerGeneration,
    work: Option<&RequestWorkScope>,
    result: Result<(), String>,
) -> Result<(), String> {
    let remote = work.map_or(Ok(()), |work| generation.cancel_work(work));
    match (result, remote) {
        (Ok(()), result) | (result, Ok(())) => result,
        (Err(error), Err(cleanup)) => Err(format!("{error}; work cleanup failed: {cleanup}")),
    }
}

/// Converts a shard execution result into the request-owned invocation state.
fn materialize_step(
    generation: Arc<AotHandlerGeneration>,
    step: OwnedInvocationStep,
    execution_owner: InvocationOwner,
    work: Option<RequestWorkScope>,
) -> Result<AotHandlerInvocationStep, String> {
    match step {
        OwnedInvocationStep::Yielding {
            route,
            owner,
            suspension,
        } => Ok(AotHandlerInvocationStep::Yielding(
            AotHandlerYieldInvocation {
                generation,
                work,
                route,
                owner,
                suspension: Some(suspension),
                execution_owner,
                active_route: true,
            },
        )),
        OwnedInvocationStep::Cancelled { route, reason } => {
            release_invocation_route(&generation, route, execution_owner);
            if let Some(work) = &work {
                generation.cancel_work_detached(work);
            }
            Err(reason)
        }
        OwnedInvocationStep::Complete { route, value } => {
            release_invocation_route(&generation, route, execution_owner);
            Ok(AotHandlerInvocationStep::Complete(value))
        }
        OwnedInvocationStep::Waiting {
            route,
            owner,
            suspension,
            wait,
        } => Ok(AotHandlerInvocationStep::Waiting(AotHandlerInvocation {
            generation,
            work,
            route,
            owner,
            suspension: Some(suspension),
            wait,
            protocol_origin: current_protocol_task_route(),
            execution_owner,
            active_route: true,
        })),
        OwnedInvocationStep::CapabilityWaiting {
            route,
            owner,
            suspension,
            wait,
        } => Ok(AotHandlerInvocationStep::CapabilityWaiting(
            AotHandlerCapabilityInvocation {
                generation,
                work,
                route,
                owner,
                suspension: Some(suspension),
                wait: Some(wait),
                execution_owner,
                active_route: true,
            },
        )),
        OwnedInvocationStep::TimerWaiting {
            route,
            owner,
            suspension,
            wait,
            due,
        } => Ok(AotHandlerInvocationStep::TimerWaiting(
            AotHandlerTimerInvocation {
                generation,
                work,
                route,
                owner,
                suspension: Some(suspension),
                wait: Some(wait),
                due,
                execution_owner,
                active_route: true,
            },
        )),
    }
}

/// Gives spawned actors bounded protocol tasks while retaining VM request ownership.
pub(super) fn schedule_spawned_work(generation: &Arc<AotHandlerGeneration>) {
    if !crate::runtime::vm::protocol_task_executor::protocol_owner_task_admission_active() {
        return;
    }
    let Some(origin) = current_protocol_task_route() else {
        return;
    };
    loop {
        let suspension = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
            generation.identity,
            |shard| Ok(shard.take_spawned_host_wait()),
        );
        let mut suspension = match suspension {
            Ok(Some(suspension)) => Some(suspension),
            Ok(None) => return,
            Err(error) => {
                eprintln!("{error}");
                return;
            }
        };
        let route = match generation.route_new_actor_on(origin.scheduler()) {
            Ok(route) => route,
            Err(error) => {
                let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                    generation.identity,
                    |shard| shard.park_resident(suspension.take().unwrap()),
                );
                eprintln!("{error}");
                return;
            }
        };
        let result =
            crate::runtime::vm::protocol_task_executor::spawn_protocol_owner_task(|task| {
                let generation = Arc::clone(generation);
                let task_generation = Arc::clone(&generation);
                let owner = VmProcessId::from_native_owner(suspension.as_ref().unwrap().owner_id());
                let step = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                    generation.identity,
                    |shard| shard.adopt_resident(route, suspension.take().unwrap()),
                );
                // Materialize now so dropping an unpolled task still cancels its actor.
                let invocation = match step {
                    Ok(step) => {
                        materialize_step(generation, step, InvocationOwner::Protocol(task), None)
                    }
                    Err(error) => {
                        release_invocation_route(
                            &generation,
                            route,
                            InvocationOwner::Protocol(task),
                        );
                        Err(error)
                    }
                };
                Box::pin(async move {
                    let owner = owner?;
                    let initial_step = invocation?;
                    let mut drive = Box::pin(async move {
                        let mut step = initial_step;
                        loop {
                            step = match AotHandlerRuntime::advance_suspendable_step(step)
                                .await
                                .map_err(String::from)?
                            {
                                AotHandlerInvocationStep::Complete(_) => return Ok(()),
                                AotHandlerInvocationStep::Waiting(invocation) => {
                                    invocation.resume_from_mailbox().await?
                                }
                                _ => unreachable!(
                                    "host driver settles timers, yields and capabilities"
                                ),
                            };
                        }
                    });
                    let result = std::future::poll_fn(|cx| {
                        let waker = cx.waker().clone();
                        let register = || {
                            with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                                task_generation.identity,
                                |shard| shard.register_resident_waker(owner, &waker),
                            )
                        };
                        match register() {
                            Ok(true) => {}
                            Ok(false) => return std::task::Poll::Ready(Ok(())),
                            Err(error) => return std::task::Poll::Ready(Err(error)),
                        }
                        let result = std::future::Future::poll(drive.as_mut(), cx);
                        // Mailbox completion can clear its waiter before entering
                        // a timer/capability wait in this same poll. Re-arm cleanup
                        // notification so request cancellation releases that task.
                        if result.is_pending() {
                            match register() {
                                Ok(true) => {}
                                Ok(false) => return std::task::Poll::Ready(Ok(())),
                                Err(error) => return std::task::Poll::Ready(Err(error)),
                            }
                        }
                        result
                    })
                    .await;
                    drop(drive);
                    if let Err(error) = &result {
                        let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                            task_generation.identity,
                            |shard| shard.cancel(owner, error.clone()),
                        );
                    }
                    result
                })
            });
        if let Err(error) = result {
            generation.release_actor_route(route.scheduler().index());
            if let Some(suspension) = suspension {
                let owner = VmProcessId::from_native_owner(suspension.owner_id());
                if let Ok(owner) = owner {
                    let _ = with_existing_current_protocol_resource::<LocalImmediateShard, _>(
                        generation.identity,
                        |shard| shard.cancel(owner, error.clone()),
                    );
                }
            }
            eprintln!("{error}");
            return;
        }
    }
}

#[cfg(test)]
#[path = "invocation_test.rs"]
#[cfg(test)]
mod invocation_test;

#[cfg(test)]
#[path = "invocation_protocol_test.rs"]
#[cfg(test)]
mod invocation_protocol_test;

#[cfg(test)]
#[path = "invocation_cancellation_test.rs"]
mod invocation_cancellation_test;

/// Releases helper resources together with the terminal invocation's route.
fn release_invocation_route(
    generation: &AotHandlerGeneration,
    route: VmFixedActorRoute,
    owner: InvocationOwner,
) {
    if matches!(owner, InvocationOwner::Protocol(_)) {
        super::protocol_capability::close_route(generation.identity, route);
    }
    generation.release_actor_route(route.scheduler().index());
}
