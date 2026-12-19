//! Generation-fenced capability completion ingress for generated continuations.

use crate::runtime::native_image::TvmBoundaryType;
use crate::runtime::vm::capability_worker::{VmCapabilityId, VmCapabilityRequestContext};
use crate::runtime::vm::execution_shard_epoch::{
    VmShardEpochOperation, VmShardOperationKind, VmShardReplayPolicy,
};
use crate::runtime::vm::execution_shard_protocol::{VmExecutionShardId, VmShardEpoch};
use crate::runtime::vm::process::{VmExitReason, VmProcessId};
use crate::runtime::vm::pure_native::{
    PureNativeCapabilityRequest, PureNativeExecution, PureNativeExecutionContext,
    PureNativeSuspension,
};
use crate::runtime::vm::ReplValue;
use crate::terlan_native_boundary::term::{NativeBoundaryReplyTerm, NativeBoundaryTerm};

use super::PureNativeExecutionShard;
#[path = "sql_rows.rs"]
mod sql_rows;

/// One generated capability wait tied to an exact shard generation and continuation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PureNativeCapabilityWait {
    shard: VmExecutionShardId,
    epoch: VmShardEpoch,
    owner: VmProcessId,
    request_id: u64,
    continuation_id: u64,
    request: PureNativeCapabilityRequest,
    admitted_atoms: Vec<String>,
    pub(crate) resource_roots: Option<std::collections::BTreeSet<u64>>,
    completion: VmShardEpochOperation,
}

impl PureNativeCapabilityWait {
    /// Returns the compiler-declared atom vocabulary of this exact image generation.
    pub(crate) fn admitted_atoms(&self) -> &[String] {
        &self.admitted_atoms
    }

    /// Returns the decoded worker request without exposing the parked continuation.
    pub(crate) fn request(&self) -> &PureNativeCapabilityRequest {
        &self.request
    }

    /// Builds worker correlation authority from this exact epoch operation.
    pub(crate) fn worker_context(&self) -> Result<VmCapabilityRequestContext, String> {
        VmCapabilityRequestContext::new(
            VmCapabilityId::new(self.request.capability.clone())?,
            self.completion,
        )
    }

    /// Validates this wait against the current shard and supplied suspension.
    fn validate(
        &self,
        shard: &VmExecutionShardId,
        epoch: VmShardEpoch,
        owner: VmProcessId,
        suspension: &PureNativeSuspension,
    ) -> Result<(), String> {
        if &self.shard != shard || self.epoch != epoch {
            return Err(
                "error[execution_shard.capability_generation]: stale capability wait".to_string(),
            );
        }
        if self.owner != owner
            || suspension.owner_id() != owner.as_u64()
            || self.request_id != suspension.request_id()
            || self.continuation_id != suspension.continuation_id()
        {
            return Err("error[execution_shard.capability_continuation]: capability wait does not match the parked continuation".to_string());
        }
        Ok(())
    }
}

impl PureNativeExecutionShard {
    /// Cleanup wakes this task; an ended actor makes its pending host wait obsolete.
    pub(crate) fn register_resident_waker(
        &mut self,
        owner: VmProcessId,
        waker: &std::task::Waker,
    ) -> Result<bool, String> {
        self.require_active_epoch("register_resident_waker")?;
        if !self.actors.is_alive(owner)
            || self
                .actors
                .processes()
                .get(owner)
                .is_some_and(|process| process.is_cancellation_requested())
        {
            return Ok(false);
        }
        self.execution.register_mailbox_waker(owner.as_u64(), waker);
        Ok(true)
    }

    /// Validate authority before accessing a parked actor's resources. Cancellation
    /// settles the exact pending operation without executing its continuation.
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(crate) fn register_capability_waker(
        &mut self,
        owner: VmProcessId,
        suspension: &PureNativeSuspension,
        wait: &PureNativeCapabilityWait,
        waker: &std::task::Waker,
    ) -> Result<bool, String> {
        let epoch = self.require_active_epoch("register_capability_waker")?;
        wait.validate(self.supervisor.shard_id(), epoch, owner, suspension)?;
        if self.register_resident_waker(owner, waker)? {
            return Ok(true);
        }
        if self.actors.processes().get(owner).is_some() {
            self.finish_owner(owner, VmExitReason::Killed)?;
        }
        self.commit_epoch_operation(wait.completion)?;
        Ok(false)
    }

    /// Subscribe before checking mail so a send cannot race the decision to park.
    /// Only the exact same receive continuation remains pending.
    pub(crate) fn poll_mailbox_call(
        &mut self,
        owner: VmProcessId,
        pending: &mut Option<PureNativeSuspension>,
        waker: &std::task::Waker,
    ) -> Result<std::task::Poll<PureNativeExecution>, String> {
        use crate::runtime::native_image::control::TvmTransitionOperation;
        use std::task::Poll;
        let suspension = pending
            .take()
            .ok_or("error[execution_shard.mailbox]: missing receive continuation")?;
        self.register_mailbox_waker(owner, waker)?;
        let identity = (suspension.request_id(), suspension.continuation_id());
        match self.resume_call(owner, suspension) {
            Ok(PureNativeExecution::Suspended(next))
                if next.operation() == TvmTransitionOperation::Receive
                    && (next.request_id(), next.continuation_id()) == identity =>
            {
                *pending = Some(*next);
                Ok(Poll::Pending)
            }
            result => {
                self.clear_mailbox_waker(owner);
                result.map(Poll::Ready)
            }
        }
    }

    pub(crate) fn register_mailbox_waker(
        &mut self,
        owner: VmProcessId,
        waker: &std::task::Waker,
    ) -> Result<(), String> {
        self.require_active_epoch("register_mailbox_waker")?;
        if !self.actors.is_alive(owner) {
            return Err("error[execution_shard.host_wait]: actor has already exited".into());
        }
        self.ensure_owner_not_cancelled(owner)?;
        self.execution.register_mailbox_waker(owner.as_u64(), waker);
        Ok(())
    }

    pub(crate) fn clear_mailbox_waker(&mut self, owner: VmProcessId) {
        self.execution.clear_mailbox_waker(owner.as_u64());
    }

    pub(crate) fn enable_spawned_host_scheduling(&mut self) {
        self.execution.host_schedules_spawned_work = true;
    }

    /// Transfers a spawned actor wait without changing its request ownership.
    pub(crate) fn take_spawned_host_suspension(&mut self) -> Option<PureNativeSuspension> {
        let actors = &self.actors;
        self.execution
            .take_resident_suspension_matching(|owner, operation| {
                if !matches!(
                    operation,
                    crate::runtime::native_image::control::TvmTransitionOperation::Capability
                        | crate::runtime::native_image::control::TvmTransitionOperation::Timer
                        | crate::runtime::native_image::control::TvmTransitionOperation::Receive
                        | crate::runtime::native_image::control::TvmTransitionOperation::Yield
                ) {
                    return false;
                }
                VmProcessId::from_native_owner(owner)
                    .ok()
                    .and_then(|owner| actors.processes().get(owner))
                    .is_some_and(|process| !process.is_cancellation_requested())
            })
    }

    pub(crate) fn park_resident_call(
        &mut self,
        suspension: PureNativeSuspension,
    ) -> Result<(), String> {
        self.execution.park_resident_suspension(suspension)
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    /// Claims one spawned actor capability suspension for helper dispatch.
    pub(crate) fn take_resident_capability_call(
        &mut self,
        mut on_cancel: impl FnMut(VmProcessId),
    ) -> Result<Option<(VmProcessId, PureNativeSuspension, PureNativeCapabilityWait)>, String> {
        // A sibling can cancel a parked child between helper turns. Retire
        // the child before dispatch without failing the unrelated root call.
        let (owner, suspension) = loop {
            let processes = self.actors.processes();
            let Some(suspension) = self.execution.take_resident_capability_suspension(|id| {
                VmProcessId::from_native_owner(id)
                    .ok()
                    .and_then(|owner| processes.get(owner))
                    .is_some_and(|process| process.is_cancellation_requested())
            }) else {
                return Ok(None);
            };
            let owner = VmProcessId::from_native_owner(suspension.owner_id())?;
            if self.ensure_owner_not_cancelled(owner).is_ok() {
                break (owner, suspension);
            }
            self.finish_owner(owner, VmExitReason::Killed)?;
            on_cancel(owner);
        };
        let wait = match self.begin_capability_call(owner, &suspension) {
            Ok(wait) => wait,
            Err(error) => {
                let cleanup = self.finish_owner(owner, VmExitReason::Error(error.clone()));
                return match cleanup {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(format!(
                        "{error}; error[execution_shard.cleanup]: {cleanup_error}"
                    )),
                };
            }
        };
        Ok(Some((owner, suspension, wait)))
    }

    /// Decodes and admits one generated capability suspension under the active epoch.
    pub(crate) fn begin_capability_call(
        &mut self,
        owner: VmProcessId,
        suspension: &PureNativeSuspension,
    ) -> Result<PureNativeCapabilityWait, String> {
        let epoch = self.require_active_epoch("begin_capability_call")?;
        self.ensure_owner_not_cancelled(owner)?;
        let mut request = {
            let context = PureNativeExecutionContext::new(owner, &mut self.execution);
            self.boundary
                .capability_request_for_actor(&context, suspension)?
        };
        let resource_roots = if matches!(
            request.operation.as_str(),
            "std.db.postgres.connect" | "std.db.postgres.query" | "std.db.postgres.query_one"
        ) {
            Some(self.execution.parked_resource_roots(owner.as_u64())?)
        } else {
            self.execution
                .collect_parked_owner_at_safepoint(owner.as_u64())?;
            None
        };
        // A bounded read must fail through FileError while the worker still
        // owns the open file. Preserve invalid caller limits for validation.
        if matches!(
            request.operation.as_str(),
            "std.io.file.read_text_bounded" | "std.io.file.read_bytes_bounded"
        ) {
            if let [_, NativeBoundaryTerm::Int(limit)] = request.arguments.as_mut_slice() {
                let maximum = crate::terlan_native_boundary::dispatch::MAXIMUM_BOUNDED_READ_BYTES;
                if (0..=maximum as i64).contains(limit) {
                    let available = self
                        .execution
                        .managed_ref()
                        .sequence_result_budget(owner.as_u64(), &request.result_type);
                    *limit = (*limit).min(available as i64);
                }
            }
        }
        let admitted_atoms = if matches!(
            request.operation.as_str(),
            "std.vm.cluster.send"
                | "std.vm.cluster.send_with"
                | "std.vm.cluster.accept"
                | "std.vm.distributed_storage.checkpoint"
                | "std.vm.distributed_storage.checkpoint_with_schema"
                | "std.vm.distributed_storage.restore"
        ) {
            self.execution
                .managed_ref()
                .layout_registry()
                .atom_identities()
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        };
        let completion = self.begin_epoch_operation(
            "capability completion",
            VmShardOperationKind::CapabilityCompletion,
            VmShardReplayPolicy::AtMostOnce,
        )?;
        Ok(PureNativeCapabilityWait {
            shard: self.supervisor.shard_id().clone(),
            epoch,
            owner,
            request_id: suspension.request_id(),
            continuation_id: suspension.continuation_id(),
            request,
            resource_roots,
            admitted_atoms,
            completion,
        })
    }

    /// Applies one worker reply and resumes generated code only on this shard owner.
    pub(crate) fn resume_capability_call(
        &mut self,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
        reply: NativeBoundaryReplyTerm,
    ) -> Result<PureNativeExecution, String> {
        let epoch = self.require_active_epoch("resume_capability_call")?;
        wait.validate(self.supervisor.shard_id(), epoch, owner, &suspension)?;
        let mut reply = reply;
        if matches!(
            wait.request.operation.as_str(),
            "std.db.sql.query" | "std.db.postgres.typed_query"
        ) {
            sql_rows::restore_options(
                self.execution.managed_ref().layout_registry(),
                &wait.request.result_type,
                &mut reply,
            );
        }
        let value = match capability_reply_value(&wait.request.result_type, reply) {
            Ok(value) => value,
            Err(error) => {
                let cleanup = self.finish_owner(owner, VmExitReason::Error(error.clone()));
                return match cleanup {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(format!(
                        "{error}; error[execution_shard.cleanup]: {cleanup_error}"
                    )),
                };
            }
        };
        self.resume_capability_value_call(owner, suspension, wait, value)
    }

    /// Applies one package-helper value without routing it through the closed
    /// built-in capability term codec.
    pub(crate) fn resume_capability_value_call(
        &mut self,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
        value: ReplValue,
    ) -> Result<PureNativeExecution, String> {
        let epoch = self.require_active_epoch("resume_capability_value_call")?;
        wait.validate(self.supervisor.shard_id(), epoch, owner, &suspension)?;
        let result_type = wait.request.result_type.clone();
        let execution = self.complete_capability_value(owner, suspension, &result_type, &value)?;
        self.commit_epoch_operation(wait.completion)?;
        Ok(execution)
    }

    fn complete_capability_value(
        &mut self,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        result_type: &TvmBoundaryType,
        value: &ReplValue,
    ) -> Result<PureNativeExecution, String> {
        let execution = {
            let mut context = PureNativeExecutionContext::new(owner, &mut self.execution);
            self.boundary.resume_capability_value_for_actor(
                &mut self.actors,
                &mut context,
                suspension,
                result_type,
                value,
            )
        };
        let execution = match execution {
            Ok(execution) => execution,
            Err(error) => {
                let cleanup = self.finish_owner(owner, VmExitReason::Error(error.clone()));
                return match cleanup {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(format!(
                        "{error}; error[execution_shard.cleanup]: {cleanup_error}"
                    )),
                };
            }
        };
        self.record_completion(owner, &execution);
        Ok(execution)
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    /// Resumes a spawned actor capability and drives it until it parks or exits.
    pub(crate) fn resume_resident_capability_value_call(
        &mut self,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
        value: ReplValue,
    ) -> Result<bool, String> {
        let execution = self.resume_capability_value_call(owner, suspension, wait, value)?;
        self.drive_resident_capability_execution(owner, execution)
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    /// Resumes a spawned built-in capability and drives it until it parks or exits.
    pub(crate) fn resume_resident_capability_call(
        &mut self,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
        reply: NativeBoundaryReplyTerm,
    ) -> Result<bool, String> {
        let execution = self.resume_capability_call(owner, suspension, wait, reply)?;
        self.drive_resident_capability_execution(owner, execution)
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    /// Settles one capability completion inside its spawned actor lifecycle.
    fn drive_resident_capability_execution(
        &mut self,
        owner: VmProcessId,
        execution: PureNativeExecution,
    ) -> Result<bool, String> {
        let mut context = PureNativeExecutionContext::new(owner, &mut self.execution);
        self.boundary
            .drive_resident_execution(&mut self.actors, &mut context, owner, execution)
    }
}

#[path = "native_service_ingress.rs"]
mod native_service_ingress;

/// Converts the closed worker term set into the generated boundary value requested by code.
fn capability_reply_value(
    expected: &TvmBoundaryType,
    reply: NativeBoundaryReplyTerm,
) -> Result<ReplValue, String> {
    let term = match reply {
        NativeBoundaryReplyTerm::Ok(term) => term,
        NativeBoundaryReplyTerm::Error {
            code,
            message,
            offset,
        } => {
            return Err(format!(
                "error[capability.{code}]: {message} at byte {offset}"
            ))
        }
    };
    let value = match (expected, term) {
        (TvmBoundaryType::Unit, NativeBoundaryTerm::Unit) => ReplValue::Unit,
        (TvmBoundaryType::Bool, NativeBoundaryTerm::Bool(value)) => ReplValue::Bool(value),
        (TvmBoundaryType::Int, NativeBoundaryTerm::Int(value)) => ReplValue::Int(value),
        (TvmBoundaryType::Float, NativeBoundaryTerm::Float(value)) => {
            ReplValue::Float(value.to_string())
        }
        (TvmBoundaryType::String | TvmBoundaryType::Json, NativeBoundaryTerm::Text(value)) => {
            ReplValue::String(value)
        }
        (TvmBoundaryType::Binary | TvmBoundaryType::Bytes, NativeBoundaryTerm::Bytes(value)) => {
            ReplValue::Bytes(value.into())
        }
        (TvmBoundaryType::Managed(_), term @ NativeBoundaryTerm::OptionalText(_))
        | (TvmBoundaryType::Managed(_), term @ NativeBoundaryTerm::Record { .. })
        | (TvmBoundaryType::Managed(_), term @ NativeBoundaryTerm::Map(_))
        | (TvmBoundaryType::Managed(_), term @ NativeBoundaryTerm::Tuple(_))
        | (TvmBoundaryType::Managed(_), term @ NativeBoundaryTerm::List(_)) => {
            managed_capability_term(term)?
        }
        (expected, actual) => {
            return Err(format!(
                "error[execution_shard.capability_type]: expected {expected:?}, received {actual:?}"
            ))
        }
    };
    Ok(value)
}

pub(crate) fn managed_capability_term(term: NativeBoundaryTerm) -> Result<ReplValue, String> {
    match term {
        NativeBoundaryTerm::Tuple(values) => values
            .into_iter()
            .map(managed_capability_term)
            .collect::<Result<_, _>>()
            .map(ReplValue::Tuple),
        NativeBoundaryTerm::Map(entries) => entries.into_iter().map(|(key, value)| Ok((managed_capability_term(key)?, managed_capability_term(value)?))).collect::<Result<_, String>>().map(ReplValue::Map),
        NativeBoundaryTerm::Unit => Ok(ReplValue::Unit),
        NativeBoundaryTerm::Text(value) => Ok(ReplValue::String(value)),
        NativeBoundaryTerm::Bytes(value) => Ok(ReplValue::Bytes(value.into())),
        NativeBoundaryTerm::Int(value) => Ok(ReplValue::Int(value)),
        NativeBoundaryTerm::Float(value) => Ok(ReplValue::Float(value.to_string())),
        NativeBoundaryTerm::Bool(value) => Ok(ReplValue::Bool(value)),
        NativeBoundaryTerm::Atom(value) => Ok(ReplValue::Atom(value)),
        NativeBoundaryTerm::OptionalText(value) => Ok(match value {
            Some(value) => ReplValue::Record {
                name: "Some".to_string(),
                fields: vec![("value".to_string(), ReplValue::String(value))],
            },
            None => ReplValue::Record {
                name: "None".to_string(),
                fields: Vec::new(),
            },
        }),
        NativeBoundaryTerm::Record { name, fields } => Ok(ReplValue::Record {
            name,
            fields: fields
                .into_iter()
                .map(|(name, value)| managed_capability_term(value).map(|value| (name, value)))
                .collect::<Result<Vec<_>, _>>()?,
        }),
        NativeBoundaryTerm::List(values) => Ok(ReplValue::List(
            values
                .into_iter()
                .map(managed_capability_term)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        unsupported => Err(format!(
            "error[execution_shard.capability_type]: managed result cannot contain `{unsupported:?}`"
        )),
    }
}

#[cfg(test)]
#[path = "capability_ingress_value_test.rs"]
mod value_test;
