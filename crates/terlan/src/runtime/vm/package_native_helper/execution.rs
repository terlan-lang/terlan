//! Drives root and resident AOT calls through VM-owned capability services.

use super::*;
use crate::runtime::vm::capability_worker::VmCapabilityId;
use crate::runtime::vm::process::VmProcessId;
use crate::runtime::vm::pure_native::{
    NativeCallTarget, PureNativeCapabilityWait, PureNativeSuspension,
};
use std::sync::Arc;
use std::task::{Wake, Waker};

mod actor_io;
pub(super) use actor_io::PendingIo;

/// A worker can wake the owner both before and after the first I/O wait.
struct OwnerWake {
    thread: std::thread::Thread,
    notify: std::sync::OnceLock<mio::Waker>,
}
impl Wake for OwnerWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if let Some(notify) = self.notify.get() {
            let _ = notify.wake();
        } else {
            self.thread.unpark();
        }
    }
}

/// Releases actor-owned helper resources on success, error, or unwinding.
struct OwnerResources<'a> {
    helpers: &'a mut VmPackageNativeHelpers,
    owner: VmProcessId,
}

impl Drop for OwnerResources<'_> {
    fn drop(&mut self) {
        self.helpers.close_owner(self.owner.as_u64());
    }
}

/// Executes one shard call while servicing package-native capabilities through
/// one lazily started helper process.
pub(crate) fn execute_call(
    shard: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    function: &str,
    arguments: &[ReplValue],
) -> VmRuntimeResult<ReplValue> {
    execute_target_call(
        shard,
        helpers,
        &NativeCallTarget::Export(function.into()),
        arguments,
    )
}

/// Drives a retained managed callback through the same owner lifecycle and
/// capability services as an exported script entry. Captures remain VM values;
/// they never enter the native worker wire format.
pub(super) fn execute_target_call(
    shard: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    target: &NativeCallTarget<'_>,
    arguments: &[ReplValue],
) -> VmRuntimeResult<ReplValue> {
    let (owner, execution) = shard.begin_target_call(target, arguments)?;
    let resources = OwnerResources { helpers, owner };
    execute_root(shard, &mut *resources.helpers, owner, execution)
}

fn dispatch_owned(
    helpers: &mut VmPackageNativeHelpers,
    owner: VmProcessId,
    request: &crate::runtime::vm::pure_native::PureNativeCapabilityRequest,
) -> VmRuntimeResult<crate::terlan_native_boundary::term::NativeBoundaryReplyTerm> {
    let reply = dispatch_vm_capability_with_program_arguments(request, &helpers.program_arguments)?;
    if request.operation == "std.db.sql.query" {
        return postgres::hydrate(owner.as_u64(), &mut helpers.direct_std_resources, reply);
    }
    Ok(reply)
}

/// Drives the root while its helper-resource lifetime is guarded by the caller.
fn execute_root(
    shard: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    owner: VmProcessId,
    execution: PureNativeExecution,
) -> VmRuntimeResult<ReplValue> {
    let mut execution = Some(execution);
    let wake = Arc::new(OwnerWake {
        thread: std::thread::current(),
        notify: Default::default(),
    });
    let waker = Waker::from(wake.clone());
    let mut reactor = None;
    let mut mailbox = None;
    loop {
        helpers.storage_workers.register_waker(&waker);
        helpers.postgres_workers.register_waker(&waker);
        let completion = match helpers.postgres_workers.poll() {
            Ok(completion) => completion,
            Err(error) => return cancel_with_error(shard, owner, error),
        };
        let postgres_progress = completion.is_some();
        if let Some(completion) = completion {
            let pending = completion.pending;
            if matches!(pending.projection, postgres::Projection::Typed) {
                let reply = match postgres::typed_reply(
                    pending.owner.as_u64(),
                    &mut helpers.direct_std_resources,
                    completion.reply,
                ) {
                    Ok(reply) => reply,
                    Err(error) => return cancel_with_error(shard, owner, error),
                };
                let payload = pending.payload;
                if pending.owner == owner {
                    execution = Some(shard.resume_capability_call(
                        owner,
                        payload.suspension,
                        payload.wait,
                        reply,
                    )?);
                } else if shard
                    .resume_resident_capability_call(
                        pending.owner,
                        payload.suspension,
                        payload.wait,
                        reply,
                    )
                    .map_err(|error| {
                        fail_resident_capability(shard, helpers, pending.owner, error)
                    })?
                {
                    helpers.close_owner(pending.owner.as_u64());
                }
                continue;
            }
            let value = helpers.postgres.complete(
                pending.owner.as_u64(),
                pending.projection,
                completion.reply,
                &mut helpers.direct_std_resources,
            );
            if pending.owner == owner {
                let value = match value {
                    Ok(value) => value,
                    Err(error) => return cancel_with_error(shard, owner, error),
                };
                execution = Some(shard.resume_capability_value_call(
                    owner,
                    pending.payload.suspension,
                    pending.payload.wait,
                    value,
                )?);
            } else {
                let value = value.map_err(|error| {
                    fail_resident_capability(shard, helpers, pending.owner, error)
                })?;
                if shard
                    .resume_resident_capability_value_call(
                        pending.owner,
                        pending.payload.suspension,
                        pending.payload.wait,
                        value,
                    )
                    .map_err(|error| {
                        fail_resident_capability(shard, helpers, pending.owner, error)
                    })?
                {
                    helpers.close_owner(pending.owner.as_u64());
                }
            }
        }
        let completion = match helpers.storage_workers.poll() {
            Ok(completion) => completion,
            Err(error) => return cancel_with_error(shard, owner, error),
        };
        let storage_progress = completion.is_some();
        if let Some(completion) = completion {
            let mut pending = completion.pending;
            let value = completion.reply.and_then(|reply| {
                helpers.distributed_storage.complete_step(
                    pending.owner.as_u64(),
                    pending.projection,
                    reply,
                )
            });
            let value = match value {
                Ok(distributed_storage::Step::Complete(value)) => Ok(value),
                Ok(distributed_storage::Step::Continue(request)) => {
                    let pending_owner = pending.owner;
                    pending.projection = request.pending;
                    if let Err(error) = helpers.storage_workers.submit(
                        &request.backend,
                        request.operation,
                        request.arguments,
                        pending,
                    ) {
                        if pending_owner == owner {
                            return cancel_with_error(shard, owner, error);
                        }
                        return Err(
                            fail_resident_capability(shard, helpers, pending_owner, error).into(),
                        );
                    }
                    continue;
                }
                Err(error) => Err(error),
            };
            if pending.owner == owner {
                let value = match value {
                    Ok(value) => value,
                    Err(error) => return cancel_with_error(shard, owner, error),
                };
                execution = Some(shard.resume_capability_value_call(
                    owner,
                    pending.suspension,
                    pending.wait,
                    value,
                )?);
            } else {
                let value = value.map_err(|error| {
                    fail_resident_capability(shard, helpers, pending.owner, error)
                })?;
                if shard
                    .resume_resident_capability_value_call(
                        pending.owner,
                        pending.suspension,
                        pending.wait,
                        value,
                    )
                    .map_err(|error| {
                        fail_resident_capability(shard, helpers, pending.owner, error)
                    })?
                {
                    helpers.close_owner(pending.owner.as_u64());
                }
            }
        }
        let io_progress = match PendingIo::advance(shard, helpers, owner, &mut execution, &waker) {
            Ok(progress) => progress,
            Err(error) => return cancel_with_error(shard, owner, error),
        };
        let resident_progress = match service_resident_capability(shard, helpers) {
            Ok(progress) => progress,
            Err(error) => return cancel_with_error(shard, owner, error),
        };
        if mailbox.is_some() {
            if let std::task::Poll::Ready(next) =
                shard.poll_mailbox_call(owner, &mut mailbox, &waker)?
            {
                execution = Some(next);
            }
        }
        let Some(current) = execution.take() else {
            if !resident_progress && !storage_progress && !postgres_progress && !io_progress {
                let limit = helpers
                    .storage_workers
                    .idle_duration()
                    .min(helpers.postgres_workers.idle_duration());
                if let Err(error) = helpers.pending_io.park(
                    &helpers.direct_std_resources,
                    limit,
                    &mut reactor,
                    &wake,
                ) {
                    return cancel_with_error(shard, owner, error);
                }
            }
            continue;
        };
        execution = Some(match current {
            PureNativeExecution::Complete(value) => {
                shard.finish_completed_call(owner)?;
                return Ok(value);
            }
            PureNativeExecution::Suspended(suspension)
                if suspension.operation() == TvmTransitionOperation::Capability =>
            {
                let wait = match shard.begin_capability_call(owner, &suspension) {
                    Ok(wait) => wait,
                    Err(error) => return cancel_with_error(shard, owner, error),
                };
                if let Some(operation) = actor_io::operation(&suspension) {
                    if let Err(error) =
                        helpers
                            .pending_io
                            .submit(operation, owner, *suspension, wait)
                    {
                        return cancel_with_error(shard, owner, error);
                    }
                    continue;
                }
                if shard.has_native_service(&wait) {
                    execution = Some(shard.resume_native_service_call(owner, *suspension, wait)?);
                    continue;
                }
                if wait.request().operation == super::http_testing::OPERATION {
                    let result = super::http_testing::dispatch(
                        shard,
                        helpers,
                        wait.request()
                            .package_arguments
                            .as_deref()
                            .ok_or("error[http.testing.arguments]: missing managed arguments")?,
                    );
                    let value = match result {
                        Ok(value) => value,
                        Err(error) => return cancel_with_error(shard, owner, error),
                    };
                    execution = Some(shard.resume_capability_value_call(
                        owner,
                        *suspension,
                        wait,
                        value,
                    )?);
                    continue;
                }
                let postgres_request = match helpers.postgres.prepare(
                    owner.as_u64(),
                    wait.request(),
                    &helpers.direct_std_resources,
                ) {
                    Ok(request) => request,
                    Err(error) => return cancel_with_error(shard, owner, error),
                };
                if let Some(request) = postgres_request {
                    if let Err(error) = submit_postgres(helpers, owner, *suspension, wait, request)
                    {
                        return cancel_with_error(shard, owner, error);
                    }
                    continue;
                }
                let storage_request = match helpers
                    .distributed_storage
                    .prepare(owner.as_u64(), wait.request())
                {
                    Ok(request) => request,
                    Err(error) => return cancel_with_error(shard, owner, error),
                };
                if let Some(request) = storage_request {
                    if let Err(error) = submit_storage(helpers, owner, *suspension, wait, request) {
                        return cancel_with_error(shard, owner, error);
                    }
                    continue;
                }
                if wait.request().package_arguments.is_none() {
                    let reply = match dispatch_owned(helpers, owner, wait.request()) {
                        Ok(reply) => reply,
                        Err(error) => return cancel_with_error(shard, owner, error),
                    };
                    shard.resume_capability_call(owner, *suspension, wait, reply)?
                } else {
                    let value =
                        match helpers.call(owner.as_u64(), wait.request(), wait.admitted_atoms()) {
                            Ok(value) => value,
                            Err(error) => return cancel_with_error(shard, owner, error),
                        };
                    let handles = match accelerator_resource_handles(&value) {
                        Ok(handles) => handles,
                        Err(error) => return cancel_with_error(shard, owner, error),
                    };
                    if let Err(error) = shard.register_accelerator_resources(owner, handles) {
                        return cancel_with_error(shard, owner, error);
                    }
                    // Resumption runs arbitrary application code after the
                    // reply has been encoded. Keep that code's own diagnostic.
                    shard.resume_capability_value_call(owner, *suspension, wait, value)?
                }
            }
            PureNativeExecution::Suspended(suspension)
                if suspension.operation() == TvmTransitionOperation::Receive
                    && helpers.pending_io.has_pending() =>
            {
                mailbox = Some(*suspension);
                continue;
            }
            PureNativeExecution::Suspended(suspension) => shard.resume_call(owner, *suspension)?,
        });
    }
}

#[cfg(test)]
#[path = "execution_test.rs"]
mod tests;

/// Services one runnable capability wait owned by a spawned actor.
fn service_resident_capability(
    shard: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
) -> VmRuntimeResult<bool> {
    let Some((owner, suspension, wait)) =
        shard.take_resident_capability_call(|actor| helpers.close_owner(actor.as_u64()))?
    else {
        return Ok(false);
    };
    if wait.request().operation == super::http_testing::OPERATION {
        let result = super::http_testing::dispatch(
            shard,
            helpers,
            wait.request()
                .package_arguments
                .as_deref()
                .ok_or("error[http.testing.arguments]: missing managed arguments")?,
        );
        let value =
            result.map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        if shard.resume_resident_capability_value_call(owner, suspension, wait, value)? {
            helpers.close_owner(owner.as_u64());
        }
        return Ok(true);
    }
    if let Some(operation) = actor_io::operation(&suspension) {
        helpers
            .pending_io
            .submit(operation, owner, suspension, wait)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        return Ok(true);
    }
    if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some() {
        eprintln!(
            "native-actor: capability process {} operation {}",
            owner.as_u64(),
            wait.request().operation
        );
    }
    if shard.has_native_service(&wait) {
        if shard
            .resume_resident_native_service_call(owner, suspension, wait)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?
        {
            helpers.close_owner(owner.as_u64());
        }
        return Ok(true);
    }
    if let Some(request) = helpers
        .postgres
        .prepare(
            owner.as_u64(),
            wait.request(),
            &helpers.direct_std_resources,
        )
        .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?
    {
        submit_postgres(helpers, owner, suspension, wait, request)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        return Ok(true);
    }
    if let Some(request) = helpers
        .distributed_storage
        .prepare(owner.as_u64(), wait.request())
        .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?
    {
        submit_storage(helpers, owner, suspension, wait, request)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        return Ok(true);
    }
    let completed = if wait.request().package_arguments.is_none() {
        let reply = dispatch_owned(helpers, owner, wait.request())
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        shard
            .resume_resident_capability_call(owner, suspension, wait, reply)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?
    } else {
        let value = helpers
            .call(owner.as_u64(), wait.request(), wait.admitted_atoms())
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        let handles = accelerator_resource_handles(&value)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        shard
            .register_accelerator_resources(owner, handles)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?;
        shard
            .resume_resident_capability_value_call(owner, suspension, wait, value)
            .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?
    };
    if completed {
        helpers.close_owner(owner.as_u64());
    }
    Ok(true)
}

/// Retains the exact shard epoch while replacing package authority with a checked storage grant.
fn submit_storage(
    helpers: &mut VmPackageNativeHelpers,
    owner: VmProcessId,
    suspension: PureNativeSuspension,
    wait: PureNativeCapabilityWait,
    request: distributed_storage::Request,
) -> VmRuntimeResult<()> {
    let mut context = wait.worker_context()?;
    context.capability = VmCapabilityId::new("storage")?;
    helpers.storage_workers.submit(
        &request.backend,
        request.operation,
        request.arguments,
        storage_transport::StorageWait {
            owner,
            suspension,
            wait,
            projection: request.pending,
            context,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
        },
    )
}

/// Closes helper state and commits a resident capability failure to actor exit.
fn fail_resident_capability(
    shard: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    owner: crate::runtime::vm::process::VmProcessId,
    error: impl Into<String>,
) -> String {
    let error = error.into();
    helpers.close_owner(owner.as_u64());
    match shard.cancel_call(owner, error.clone()) {
        Ok(()) => error,
        Err(cleanup) => format!("{error}; error[execution_shard.cleanup]: {cleanup}"),
    }
}

/// Parks the exact source continuation with database-only worker authority.
fn submit_postgres(
    helpers: &mut VmPackageNativeHelpers,
    owner: VmProcessId,
    suspension: PureNativeSuspension,
    wait: PureNativeCapabilityWait,
    mut request: postgres::Request,
) -> VmRuntimeResult<()> {
    if let Some(live) = &wait.resource_roots {
        helpers.postgres.reclaim(
            owner.as_u64(),
            live,
            &mut helpers.direct_std_resources,
            &mut request,
        );
    }
    let mut context = wait.worker_context()?;
    context.capability = VmCapabilityId::new("postgres")?;
    helpers.postgres_workers.submit(
        &request.operation,
        request.arguments,
        postgres_transport::Pending {
            owner,
            payload: postgres_transport::Continuation { suspension, wait },
            projection: request.projection,
            context,
        },
    )
}
