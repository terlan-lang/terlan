//! Actor-scoped resource workers retain continuations outside generated code.
use super::VmRuntimeResult;
use crate::runtime::vm::{capability_worker::*, process::VmProcessId};
use crate::terlan_native_boundary::{
    metadata::NativeBoundaryExecutionProfile,
    term::{NativeBoundaryReplyTerm, NativeBoundaryTerm},
};
use std::{
    collections::BTreeMap,
    task::Waker,
    time::{Duration, Instant},
};

use std::path::{Path, PathBuf};

/// Selects only the installed sibling worker; PATH and application input grant no authority.
pub(super) fn installed_worker_path(executable: &Path) -> VmRuntimeResult<PathBuf> {
    if !executable.is_absolute() || executable.file_name().is_none() {
        return Err(
            "error[vm.distributed_storage.executable]: expected an absolute executable path".into(),
        );
    }
    if let Some(pinned) = crate::runtime::executable::pinned_worker_path()? {
        return Ok(pinned);
    }
    if executable.is_file() && crate::runtime::executable::is_application(executable)? {
        return Ok(executable.to_path_buf());
    }
    let directory = executable
        .parent()
        .ok_or("error[vm.distributed_storage.executable]: missing executable directory")?;
    Ok(directory.join(if cfg!(windows) {
        "terlan-native-worker.exe"
    } else {
        "terlan-native-worker"
    }))
}

pub(super) struct Pending<T, P> {
    pub(super) owner: VmProcessId,
    pub(super) payload: T,
    pub(super) projection: P,
    pub(super) context: VmCapabilityRequestContext,
}
pub(super) struct Completion<T, P> {
    pub(super) pending: Pending<T, P>,
    pub(super) reply: NativeBoundaryReplyTerm,
}
struct Worker<T, P> {
    pump: VmCapabilityWorkerEventPump<Pending<T, P>>,
    budget: RequestBudget,
    state: State<T, P>,
}

enum State<T, P> {
    Idle,
    Submitted {
        deadline: Instant,
        usage: RequestUse,
    },
    Rejected(Box<Pending<T, P>>),
}

/// A successful open must leave one request for its matching terminal call.
/// The actor owns its worker exclusively and can park only one call at a time.
#[derive(Clone, Copy)]
pub(super) enum RequestUse {
    Ordinary,
    Open,
    Finish,
}

struct RequestBudget {
    remaining: u64,
    reserved: u64,
}

impl RequestBudget {
    fn new(limit: u64) -> Self {
        Self {
            remaining: limit,
            reserved: 0,
        }
    }

    fn admits(&self, usage: RequestUse) -> bool {
        match usage {
            RequestUse::Ordinary => self.remaining > self.reserved,
            RequestUse::Open => self.remaining - self.reserved >= 2,
            RequestUse::Finish => self.reserved > 0,
        }
    }

    // Both successful and failed operations consume a worker request. A
    // failed open creates no resource, and a terminal attempt consumes its
    // handle even if the worker reports an error.
    fn completed(&mut self, usage: RequestUse, successful: bool) {
        self.remaining -= 1;
        match usage {
            RequestUse::Open if successful => self.reserved += 1,
            RequestUse::Finish => self.reserved -= 1,
            _ => {}
        }
    }
}

impl<T, P> Worker<T, P> {
    fn register_waker(&self, waker: &Waker) {
        match self.state {
            State::Rejected(_) => waker.wake_by_ref(),
            _ => self.pump.register_event_waker(waker),
        }
    }
}
impl<T, P> Drop for Worker<T, P> {
    fn drop(&mut self) {
        let _ = self.pump.shutdown();
    }
}
/// A worker never changes owners or restarts with live source handles.
pub(super) struct Workers<T, P> {
    owners: BTreeMap<u64, Option<Worker<T, P>>>,
    executable: Option<std::path::PathBuf>,
    policy: Policy,
}
impl<T, P> Workers<T, P> {
    pub(super) fn new(policy: Policy) -> Self {
        Self {
            owners: BTreeMap::new(),
            executable: None,
            policy,
        }
    }
}
impl<T, P> Workers<T, P> {
    pub(super) fn select_worker(&mut self, executable: std::path::PathBuf) {
        self.executable.get_or_insert(executable);
    }

    pub(super) fn submit(
        &mut self,
        operation: &str,
        arguments: Vec<NativeBoundaryTerm>,
        pending: Pending<T, P>,
    ) -> VmRuntimeResult<()> {
        let owner = pending.owner.as_u64();
        if !self.owners.contains_key(&owner) {
            if self.owners.len() >= 16 {
                return Err(format!(
                    "error[{}]: at most 16 resource worker owners are admitted",
                    self.policy.capacity_error_code
                )
                .into());
            }
            let path = match &self.executable {
                Some(path) => path.clone(),
                None => {
                    let executable = std::env::current_exe().map_err(|_| {
                        "error[resource_worker.path]: cannot locate installed worker"
                    })?;
                    installed_worker_path(&executable)?
                }
            };
            let policy =
                VmCapabilityWorkerPolicy::new(path, NativeBoundaryExecutionProfile::CrashIsolated)?
                    .allow(self.policy.capability)
                    .admit_worker_class(self.policy.worker_class)
                    .with_credit_limit(1)?;
            let policy = match self.policy.request_limit {
                Some(limit) => policy.with_max_requests(limit)?,
                None => policy,
            };
            let identity = VmCapabilityWorkerIdentity::new(
                VmCapabilityWorkerId::new(format!("{}-{owner}", self.policy.identity))?,
                VmCapabilityWorkerGeneration::new(1)?,
            );
            let budget = RequestBudget::new(policy.request_limit());
            let client = VmCapabilityWorkerClient::spawn(identity, policy)?;
            let pool =
                VmCapabilityWorkerPool::new(vec![VmCapabilityWorkerPoolSlot::new(client, 1)?])?;
            self.owners.insert(
                owner,
                Some(Worker {
                    pump: VmCapabilityWorkerEventPump::new(pool),
                    budget,
                    state: State::Idle,
                }),
            );
        }
        let worker = self
            .owners
            .get_mut(&owner)
            .and_then(Option::as_mut)
            .ok_or_else(|| {
                format!(
                    "error[{}]: worker was lost; actor resources are revoked",
                    self.policy.error_code
                )
            })?;
        if !matches!(worker.state, State::Idle) {
            return Err(
                "error[resource_worker.pending]: owner already has a pending resource request"
                    .into(),
            );
        }
        let usage = (self.policy.request_use)(operation);
        if !worker.budget.admits(usage) {
            // Return an ordinary typed failure to the parked continuation.
            // In particular, transaction callbacks can still roll back.
            worker.state = State::Rejected(Box::new(pending));
            return Ok(());
        }
        worker
            .pump
            .submit(
                pending.owner,
                pending.context.clone(),
                operation,
                arguments,
                pending,
            )
            .map_err(|(error, _)| error)?;
        worker.state = State::Submitted {
            deadline: Instant::now() + Duration::from_secs(30),
            usage,
        };
        Ok(())
    }
    pub(super) fn register_owner_waker(&self, owner: VmProcessId, waker: &Waker) {
        if let Some(Some(worker)) = self.owners.get(&owner.as_u64()) {
            worker.register_waker(waker);
        }
    }
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(super) fn register_waker(&self, waker: &Waker) {
        for worker in self
            .owners
            .values()
            .filter_map(Option::as_ref)
            .filter(|worker| !matches!(worker.state, State::Idle))
        {
            worker.register_waker(waker);
        }
    }
    pub(super) fn poll(&mut self) -> VmRuntimeResult<Option<Completion<T, P>>> {
        'owners: for slot in self.owners.values_mut() {
            let Some(worker) = slot.as_mut() else {
                continue;
            };
            match std::mem::replace(&mut worker.state, State::Idle) {
                State::Rejected(pending) => {
                    return Ok(Some(Completion {
                        pending: *pending,
                        reply: NativeBoundaryReplyTerm::Error {
                            code: self.policy.capacity_error_code.into(),
                            message: "worker request budget exhausted before dispatch".into(),
                            offset: 0,
                        },
                    }));
                }
                state => worker.state = state,
            }
            if matches!(worker.state, State::Submitted { deadline, .. } if deadline <= Instant::now())
            {
                let (pending, _) = worker.pump.shutdown();
                // Dropping the transport kills and reaps the child, revoking every handle.
                *slot = None;
                if let Some((_, pending)) = pending.into_iter().next() {
                    return Ok(Some(Completion {
                        pending,
                        reply: self.policy.lost("resource deadline expired"),
                    }));
                }
                continue;
            }
            while let Some(event) = worker.pump.poll()? {
                match event {
                    VmCapabilityWorkerEventPumpEvent::Completed {
                        assignment,
                        context,
                        reply,
                        payload,
                        ..
                    } => {
                        let State::Submitted { usage, .. } =
                            std::mem::replace(&mut worker.state, State::Idle)
                        else {
                            return Err("error[resource_worker.pending]: completion without a submitted request".into());
                        };
                        let mismatch =
                            context != payload.context || assignment.owner != payload.owner;
                        if mismatch {
                            *slot = None;
                        } else {
                            worker
                                .budget
                                .completed(usage, matches!(reply, NativeBoundaryReplyTerm::Ok(_)));
                        }
                        return Ok(Some(Completion {
                            reply: if mismatch {
                                self.policy.lost("resource completion authority mismatch")
                            } else {
                                reply
                            },
                            pending: payload,
                        }));
                    }
                    VmCapabilityWorkerEventPumpEvent::WorkerLost { pending, .. } => {
                        *slot = None;
                        if let Some((_, pending)) = pending.into_iter().next() {
                            return Ok(Some(Completion {
                                pending,
                                reply: self.policy.lost("resource worker lost"),
                            }));
                        }
                        // An idle worker's loss must not hide another owner's ready reply.
                        continue 'owners;
                    }
                    VmCapabilityWorkerEventPumpEvent::Ignored { .. } => {}
                }
            }
        }
        Ok(None)
    }
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(super) fn idle_duration(&self) -> Duration {
        self.owners
            .values()
            .filter_map(Option::as_ref)
            .filter_map(|worker| match worker.state {
                State::Idle => None,
                State::Submitted { deadline, .. } => Some(deadline),
                State::Rejected(_) => Some(Instant::now()),
            })
            .min()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(30))
    }
    pub(super) fn close_owner(&mut self, owner: u64) {
        self.owners.remove(&owner);
    }

    pub(super) fn revoke_owner(&mut self, owner: u64) {
        if let Some(slot) = self.owners.get_mut(&owner) {
            *slot = None;
        }
    }
}
/// Closed worker policy selected by the host, not by source call arguments.
pub(super) struct Policy {
    /// Host-selected lifetime bound shared by admission and the child process.
    pub(super) request_limit: Option<u64>,
    pub(super) request_use: fn(&str) -> RequestUse,
    pub(super) capability: &'static str,
    pub(super) worker_class: &'static str,
    pub(super) identity: &'static str,
    pub(super) error_code: &'static str,
    pub(super) capacity_error_code: &'static str,
    pub(super) loss_context: &'static str,
}
impl Policy {
    fn lost(&self, reason: &str) -> NativeBoundaryReplyTerm {
        NativeBoundaryReplyTerm::Error {
            code: self.error_code.into(),
            message: format!("{reason}; {}", self.loss_context),
            offset: 0,
        }
    }
}

#[cfg(test)]
#[path = "resource_transport_test.rs"]
mod tests;
