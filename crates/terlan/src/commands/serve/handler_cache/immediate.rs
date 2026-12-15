//! Owner-local immediate generated-call reuse.

use crate::runtime::native_image::control::TvmTransitionOperation;
use crate::runtime::vm::process::VmProcessId;
use crate::runtime::vm::pure_native::PureNativeIoWake;
use crate::runtime::vm::pure_native::{
    PureNativeCapabilityWait, PureNativeExecution, PureNativeExecutionShard, PureNativeSuspension,
    PureNativeTimerWait,
};
use crate::runtime::vm::scheduler_topology::{VmFixedActorRoute, VmSchedulerId};
use crate::runtime::vm::ReplValue;
use crate::terlan_native_boundary::term::NativeBoundaryReplyTerm;
use std::sync::Arc;
use std::time::{Duration, Instant};
use terlan_http_native::{RequestFieldProjection, RequestParts};

use super::invocation;
use super::shard_owner::OwnedInvocationStep;
use crate::commands::serve::handler::request_materialization::{
    replace_vm_request_descriptor, vm_request_descriptor_owned,
};

/// Prevents one generated callback from monopolizing its protocol owner with
/// an unbounded chain of synchronously serviceable transitions.
const MAX_LOCAL_TRANSITIONS_PER_STEP: usize = 1_024;

pub(super) struct LocalImmediateShard {
    shard: PureNativeExecutionShard,
    owner: VmProcessId,
    function: String,
    export: String,
    argument_scratch: Vec<ReplValue>,
    request_scratch: Option<ReplValue>,
    timer_origin: Instant,
}

pub(super) fn with_current_handler_resource<R>(
    generation: &Arc<super::AotHandlerGeneration>,
    initialize: impl FnOnce(VmSchedulerId) -> Result<LocalImmediateShard, String>,
    use_resource: impl FnOnce(&mut LocalImmediateShard) -> Result<R, String>,
) -> Result<Option<R>, String> {
    let mut entered = false;
    let result = crate::runtime::vm::protocol_task_executor::with_current_protocol_resource_cleanup(
        generation.identity,
        initialize,
        |shard| shard.shard.cleanup_cancelled_work(),
        |shard| {
            entered = true;
            use_resource(shard)
        },
    );
    if entered {
        invocation::schedule_spawned_work(generation);
    }
    result
}

/// Service independent children after every native resume, including failure.
/// Scheduling happens after the shard borrow ends, under the same protocol owner.
pub(super) fn with_existing_handler_resource<R>(
    generation: &Arc<super::AotHandlerGeneration>,
    use_resource: impl FnOnce(&mut LocalImmediateShard) -> Result<R, String>,
) -> Result<R, String> {
    let mut entered = false;
    let result =
        crate::runtime::vm::protocol_task_executor::with_existing_current_protocol_resource(
            generation.identity,
            |shard| {
                entered = true;
                use_resource(shard)
            },
        );
    if entered {
        invocation::schedule_spawned_work(generation);
    }
    result
}

impl LocalImmediateShard {
    /// Tries queued mail before parking, retaining the same host route and resources.
    pub(super) fn poll_mailbox(
        &mut self,
        route: VmFixedActorRoute,
        owner: VmProcessId,
        pending: &mut Option<PureNativeSuspension>,
        waker: &std::task::Waker,
    ) -> Result<std::task::Poll<OwnedInvocationStep>, String> {
        self.shard.register_mailbox_waker(owner, waker)?;
        let suspension = pending
            .take()
            .ok_or_else(|| "error[serve.aot.mailbox]: missing receive continuation".to_string())?;
        let identity = (suspension.request_id(), suspension.continuation_id());
        let result = self.shard.resume_call(owner, suspension);
        match result {
            Ok(PureNativeExecution::Suspended(suspension))
                if suspension.operation() == TvmTransitionOperation::Receive
                    && (suspension.request_id(), suspension.continuation_id()) == identity =>
            {
                *pending = Some(*suspension);
                Ok(std::task::Poll::Pending)
            }
            result => {
                self.shard.clear_mailbox_waker(owner);
                self.advance(route, owner, result?)
                    .map(std::task::Poll::Ready)
            }
        }
    }

    pub(super) fn take_spawned_host_wait(&mut self) -> Option<PureNativeSuspension> {
        self.shard.take_spawned_host_suspension()
    }

    pub(super) fn register_resident_waker(
        &mut self,
        owner: VmProcessId,
        waker: &std::task::Waker,
    ) -> Result<bool, String> {
        self.shard.register_resident_waker(owner, waker)
    }

    pub(super) fn park_resident(&mut self, suspension: PureNativeSuspension) -> Result<(), String> {
        let owner = VmProcessId::from_native_owner(suspension.owner_id())?;
        let result = self.shard.park_resident_call(suspension);
        if let Err(error) = &result {
            let _ = self.shard.cancel_host_call(owner, error.clone());
        }
        result
    }

    pub(super) fn adopt_resident(
        &mut self,
        route: VmFixedActorRoute,
        suspension: PureNativeSuspension,
    ) -> Result<OwnedInvocationStep, String> {
        let owner = VmProcessId::from_native_owner(suspension.owner_id())?;
        let result = self.advance(
            route,
            owner,
            PureNativeExecution::Suspended(Box::new(suspension)),
        );
        if let Err(error) = &result {
            let _ = self.shard.cancel_host_call(owner, error.clone());
        }
        result
    }

    #[cfg(test)]
    pub(super) fn process_snapshots(&self) -> Vec<crate::runtime::vm::process::VmProcessSnapshot> {
        self.shard.debugger_process_snapshots()
    }

    #[cfg(test)]
    pub(super) fn spawned_resume_count(&self) -> usize {
        self.shard
            .debugger_process_snapshots()
            .iter()
            .filter(|process| process.parent.is_some())
            .map(|process| self.shard.actor_resume_count(process.pid))
            .sum()
    }

    pub(super) fn new(
        mut shard: PureNativeExecutionShard,
        module: &str,
        function: &str,
        arity: usize,
    ) -> Result<Self, String> {
        if crate::runtime::vm::protocol_task_executor::protocol_owner_task_admission_active() {
            shard.enable_spawned_host_scheduling();
        }
        let export = format!("{module}.{function}");
        let owner = shard.spawn_fixed_owner_actor(&export, arity)?;
        Ok(Self {
            shard,
            owner,
            function: function.to_owned(),
            export,
            argument_scratch: Vec::with_capacity(4),
            request_scratch: None,
            timer_origin: Instant::now(),
        })
    }

    fn select_export(&mut self, module: &str, function: &str) {
        if self.function == function {
            return;
        }
        self.function.clear();
        self.function.push_str(function);
        self.export.clear();
        self.export.push_str(module);
        self.export.push('.');
        self.export.push_str(function);
    }

    pub(super) fn call(
        &mut self,
        module: &str,
        function: &str,
        args: &[ReplValue],
    ) -> Result<ReplValue, String> {
        self.select_export(module, function);
        self.call_selected(args)
    }

    pub(super) fn call_http_response(
        &mut self,
        module: &str,
        function: &str,
        args: &[ReplValue],
    ) -> Result<ReplValue, String> {
        self.select_export(module, function);
        let result = self
            .shard
            .call_on_admitted_fixed_owner(self.owner, &self.export, args);
        self.finish_http_call(result, args.len())
    }
    pub(super) fn call_one_http_response(
        &mut self,
        module: &str,
        function: &str,
        argument: ReplValue,
    ) -> Result<ReplValue, String> {
        self.select_export(module, function);
        self.argument_scratch.clear();
        self.argument_scratch.push(argument);
        let result = self.shard.call_on_admitted_fixed_owner(
            self.owner,
            &self.export,
            &self.argument_scratch,
        );
        self.argument_scratch.clear();
        self.finish_http_call(result, 1)
    }

    pub(super) fn call_projected_http_request_response(
        &mut self,
        module: &str,
        function: &str,
        request: RequestParts,
        projection: RequestFieldProjection,
    ) -> Result<ReplValue, String> {
        self.select_export(module, function);
        match self.request_scratch.as_mut() {
            Some(scratch) => replace_vm_request_descriptor(scratch, request, projection),
            None => {
                self.request_scratch = Some(vm_request_descriptor_owned(request, projection));
            }
        }
        let result = self.shard.call_on_admitted_fixed_owner(
            self.owner,
            &self.export,
            std::slice::from_ref(
                self.request_scratch
                    .as_ref()
                    .expect("projected request scratch is initialized"),
            ),
        );
        self.finish_http_call(result, 1)
    }

    fn call_selected(&mut self, args: &[ReplValue]) -> Result<ReplValue, String> {
        let result = self
            .shard
            .call_on_fixed_owner(self.owner, &self.export, args);
        self.finish_call(result.map_err(String::from), args.len())
    }

    fn finish_call(
        &mut self,
        result: Result<ReplValue, String>,
        arity: usize,
    ) -> Result<ReplValue, String> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                self.owner = self
                    .shard
                    .spawn_fixed_owner_actor(&self.export, arity)
                    .map_err(|restart| {
                        format!("{error}; error[serve.aot.fixed_owner_restart]: {restart}")
                    })?;
                Err(error)
            }
        }
    }

    fn finish_http_call(
        &mut self,
        result: Result<ReplValue, String>,
        arity: usize,
    ) -> Result<ReplValue, String> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                self.owner = self
                    .shard
                    .spawn_fixed_owner_actor(&self.export, arity)
                    .map_err(|restart| {
                        format!("{error}; error[serve.aot.fixed_owner_restart]: {restart}")
                    })?;
                Err(error)
            }
        }
    }

    /// Starts a suspendable actor directly on the protocol owner.
    pub(super) fn begin(
        &mut self,
        route: VmFixedActorRoute,
        target: crate::runtime::vm::pure_native::NativeCallTarget<'_>,
        args: Vec<ReplValue>,
    ) -> Result<OwnedInvocationStep, String> {
        let (owner, execution) = self.shard.begin_target_call(&target, &args)?;
        self.advance(route, owner, execution)
    }

    /// Resumes a runnable continuation after its protocol scheduler turn.
    pub(super) fn resume_yield(
        &mut self,
        route: VmFixedActorRoute,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
    ) -> Result<OwnedInvocationStep, String> {
        let execution = self.shard.resume_call(owner, suspension)?;
        self.advance(route, owner, execution)
    }

    /// Resumes one protocol-owned actor from its exact typed I/O wake.
    pub(super) fn resume(
        &mut self,
        route: VmFixedActorRoute,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wake: PureNativeIoWake,
    ) -> Result<OwnedInvocationStep, String> {
        let execution = self.shard.resume_io_call(owner, suspension, wake)?;
        self.advance(route, owner, execution)
    }

    /// Resumes one protocol-owned actor from an isolated capability result.
    pub(super) fn resume_capability(
        &mut self,
        route: VmFixedActorRoute,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
        outcome: NativeBoundaryReplyTerm,
    ) -> Result<OwnedInvocationStep, String> {
        let execution = self
            .shard
            .resume_capability_call(owner, suspension, wait, outcome)?;
        self.advance(route, owner, execution)
    }

    /// Resumes one protocol-owned actor at its generation-qualified deadline.
    pub(super) fn resume_timer(
        &mut self,
        route: VmFixedActorRoute,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeTimerWait,
    ) -> Result<OwnedInvocationStep, String> {
        let execution = self.shard.resume_timer_call(owner, suspension, wait)?;
        self.advance(route, owner, execution)
    }

    /// Releases a parked protocol-owned actor without crossing a thread.
    pub(super) fn cancel(&mut self, owner: VmProcessId, reason: String) -> Result<(), String> {
        self.shard.cancel_host_call(owner, reason)
    }

    fn advance(
        &mut self,
        route: VmFixedActorRoute,
        owner: VmProcessId,
        mut execution: PureNativeExecution,
    ) -> Result<OwnedInvocationStep, String> {
        let mut local_transitions = 0_usize;
        loop {
            match execution {
                PureNativeExecution::Complete(value) => {
                    self.shard.finish_completed_call(owner)?;
                    return Ok(OwnedInvocationStep::Complete { route, value });
                }
                PureNativeExecution::Suspended(suspension)
                    if suspension.operation() == TvmTransitionOperation::Yield =>
                {
                    return Ok(OwnedInvocationStep::Yielding {
                        route,
                        owner,
                        suspension: *suspension,
                    });
                }
                PureNativeExecution::Suspended(suspension)
                    if suspension.operation() == TvmTransitionOperation::Receive =>
                {
                    let wait = self.shard.io_wait(owner, &suspension)?;
                    return Ok(OwnedInvocationStep::Waiting {
                        route,
                        owner,
                        suspension: *suspension,
                        wait,
                    });
                }
                PureNativeExecution::Suspended(suspension)
                    if suspension.operation() == TvmTransitionOperation::Capability =>
                {
                    let wait = self.shard.begin_capability_call(owner, &suspension)?;
                    if self.shard.has_native_service(&wait) {
                        self.count_local_transition(&mut local_transitions, owner, &suspension)?;
                        execution =
                            self.shard
                                .resume_native_service_call(owner, *suspension, wait)?;
                        continue;
                    }
                    return Ok(OwnedInvocationStep::CapabilityWaiting {
                        route,
                        owner,
                        suspension: *suspension,
                        wait,
                    });
                }
                PureNativeExecution::Suspended(suspension)
                    if suspension.operation() == TvmTransitionOperation::Timer =>
                {
                    let observed_tick =
                        u64::try_from(self.timer_origin.elapsed().as_millis()).unwrap_or(u64::MAX);
                    let wait = self
                        .shard
                        .begin_timer_call(owner, &suspension, observed_tick)?;
                    let due = self
                        .timer_origin
                        .checked_add(Duration::from_millis(wait.deadline_tick()))
                        .ok_or_else(|| {
                            "error[serve.aot.protocol_timer]: host deadline overflow".to_string()
                        })?;
                    return Ok(OwnedInvocationStep::TimerWaiting {
                        route,
                        owner,
                        suspension: *suspension,
                        wait,
                        due,
                    });
                }
                PureNativeExecution::Suspended(suspension) => {
                    self.count_local_transition(&mut local_transitions, owner, &suspension)?;
                    execution = self.shard.resume_call(owner, *suspension)?;
                }
            }
        }
    }

    fn count_local_transition(
        &mut self,
        count: &mut usize,
        owner: VmProcessId,
        suspension: &PureNativeSuspension,
    ) -> Result<(), String> {
        *count += 1;
        if *count > MAX_LOCAL_TRANSITIONS_PER_STEP {
            let operation = suspension.operation();
            let reason = format!(
                "error[serve.aot.transition_budget]: generated callback exceeded {MAX_LOCAL_TRANSITIONS_PER_STEP} local transitions; last operation was {operation:?}"
            );
            self.shard.cancel_host_call(owner, reason.clone())?;
            return Err(reason);
        }
        Ok(())
    }
}

pub(super) fn finish_immediate_step(
    mut step: invocation::AotHandlerInvocationStep,
) -> Result<ReplValue, String> {
    let mut yields = 0;
    while let invocation::AotHandlerInvocationStep::Yielding(invocation) = step {
        yields += 1;
        if yields > MAX_LOCAL_TRANSITIONS_PER_STEP {
            let reason = format!("error[serve.aot.transition_budget]: synchronous callback exceeded {MAX_LOCAL_TRANSITIONS_PER_STEP} yields");
            invocation.cancel(reason.clone())?;
            return Err(reason);
        }
        step = invocation.resume_now()?;
    }
    match step {
        invocation::AotHandlerInvocationStep::Complete(value) => Ok(value),
        invocation::AotHandlerInvocationStep::Waiting(invocation) => {
            let boundary = invocation.wait()?.boundary_type().clone();
            let reason = format!(
                "error[serve.aot.async_io_unavailable]: immediate native callback suspended on {boundary:?}; use VM-owned asynchronous request orchestration"
            );
            match invocation.cancel(reason.clone()) {
                Ok(()) => Err(reason),
                Err(cleanup) => Err(format!(
                    "{reason}; error[serve.aot.invocation_shutdown]: {cleanup}"
                )),
            }
        }
        invocation::AotHandlerInvocationStep::CapabilityWaiting(invocation) => {
            let request = invocation.request()?;
            Err(format!(
                "error[serve.aot.capability_unavailable]: immediate native callback suspended on capability `{}` operation `{}`; use VM-owned asynchronous capability orchestration",
                request.capability, request.operation
            ))
        }
        invocation::AotHandlerInvocationStep::TimerWaiting(invocation) => {
            let reason =
                "error[serve.aot.timer_unavailable]: immediate native callback suspended on a timer; use VM-owned asynchronous request orchestration"
                    .to_string();
            match invocation.cancel(reason.clone()) {
                Ok(()) => Err(reason),
                Err(cleanup) => Err(format!(
                    "{reason}; error[serve.aot.invocation_shutdown]: {cleanup}"
                )),
            }
        }
        invocation::AotHandlerInvocationStep::Yielding(_) => {
            unreachable!("synchronous yields settled above")
        }
    }
}
