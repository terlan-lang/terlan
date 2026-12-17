//! Scheduler-visible execution state for direct native image calls.

use super::{
    native_status_error, validate_owner_id, validate_request_id, PreparedNativeCall,
    PureNativeBoundary, PureNativeExecutionContext, PureNativeExportSpec, PureNativeIoWake,
    PureNativeSuspension,
};
use crate::runtime::native_image::control::{
    TvmControlFrame, TvmTransitionOperation, TVM_SQL_CAPABILITY_PREFIX_WORDS,
    TVM_SQL_CAPABILITY_TAG,
};
use crate::runtime::native_image::TvmBoundaryType;
use crate::runtime::vm::actor::{VmActorRuntime, VmNativeTraceCall};
use crate::runtime::vm::process::receive::{ReceiveAction, TypedReceive};
use crate::runtime::vm::process::{VmExitReason, VmProcessId, VmProcessSource, VmProcessState};
use crate::runtime::vm::scheduler::VmSchedulerClass;
use crate::runtime::vm::ReplValue;
use crate::terlan_native_boundary::term::NativeBoundaryTerm;

#[path = "execution/debugger.rs"]
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod debugger;
mod dispatch;
mod effect_failure;
#[path = "execution/entry.rs"]
mod entry;
mod supervision;
pub(crate) use dispatch::dispatch_transition_operation;
#[path = "execution/reply.rs"]
mod reply;
#[path = "execution/support.rs"]
mod support;
#[path = "execution/transition_validation.rs"]
mod transition_validation;
#[cfg(test)]
#[path = "execution/transition_validation_test.rs"]
mod transition_validation_test;

use reply::handle_reply;
pub(crate) use support::repl_value_to_boundary_term;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use support::transition_capture_types;
use support::{
    capability_identity, native_actor_exit_error, validate_capability_arguments,
    validate_transition_continuation,
};
pub(crate) use transition_validation::validate_transition_arguments;

const DEFAULT_MAX_NATIVE_RESUME_COUNT: usize = 1_048_576;
const HARD_MAX_NATIVE_RESUME_COUNT: usize = 16_777_216;
static MAX_NATIVE_RESUME_COUNT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Reports whether retrying a resident transition requires an external event.
pub(super) fn waits_for_external_wake(operation: &TvmTransitionOperation) -> bool {
    matches!(
        operation,
        TvmTransitionOperation::Receive
            | TvmTransitionOperation::Timer
            | TvmTransitionOperation::Capability
    )
}

fn max_native_resume_count() -> usize {
    *MAX_NATIVE_RESUME_COUNT.get_or_init(|| {
        std::env::var("TERLAN_VM_MAX_NATIVE_RESUMES")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| (1..=HARD_MAX_NATIVE_RESUME_COUNT).contains(value))
            .unwrap_or(DEFAULT_MAX_NATIVE_RESUME_COUNT)
    })
}

/// Owned capability RPC prepared from one generated suspension.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PureNativeCapabilityRequest {
    pub(crate) capability: String,
    pub(crate) operation: String,
    /// Built-in wire arguments; package calls retain only their typed VM values.
    pub(crate) arguments: Vec<NativeBoundaryTerm>,
    /// Typed package arguments decoded directly from the actor-owned heap.
    pub(crate) package_arguments: Option<Vec<ReplValue>>,
    pub(crate) result_type: TvmBoundaryType,
}

impl PureNativeCapabilityRequest {
    /// Converts package values only when a caller actually enters the wire boundary.
    /// Direct VM services must use `package_arguments`, without transport erasure.
    pub(crate) fn boundary_arguments(
        &self,
    ) -> crate::runtime::vm::VmRuntimeResult<std::borrow::Cow<'_, [NativeBoundaryTerm]>> {
        match &self.package_arguments {
            Some(arguments) => arguments
                .iter()
                .cloned()
                .map(repl_value_to_boundary_term)
                .collect::<crate::runtime::vm::VmRuntimeResult<Vec<_>>>()
                .map(std::borrow::Cow::Owned),
            None => Ok(std::borrow::Cow::Borrowed(&self.arguments)),
        }
    }
}

#[cfg(test)]
#[path = "execution/capability_arguments_test.rs"]
mod capability_arguments_test;

/// One scheduler-visible result from starting or resuming native execution.
#[derive(Debug)]
pub(crate) enum PureNativeExecution {
    Complete(ReplValue),
    Suspended(Box<PureNativeSuspension>),
}

impl PureNativeBoundary {
    /// Decodes one generated capability suspension without exposing heap words
    /// or worker transport identity outside the owning execution shard.
    pub(crate) fn capability_request_for_actor(
        &self,
        context: &PureNativeExecutionContext<'_>,
        suspension: &PureNativeSuspension,
    ) -> Result<PureNativeCapabilityRequest, String> {
        if suspension.owner_id() != context.owner_id() {
            return Err("error[pure_native_capability_owner]: foreign suspension owner".into());
        }
        if !matches!(
            suspension.operation(),
            TvmTransitionOperation::Capability | TvmTransitionOperation::Supervision
        ) {
            return Err(format!(
                "error[pure_native_capability_operation]: expected Capability, found {:?}",
                suspension.operation()
            ));
        }
        validate_capability_arguments(suspension.arguments())?;
        let arguments = suspension.arguments();
        let result_type = TvmBoundaryType::from_transition_words(&arguments[1..4])?;
        let backend = self.backend.as_deref().ok_or_else(|| {
            "error[pure_native_backend_missing]: no active native execution backend".to_string()
        })?;
        if arguments[0] == crate::runtime::native_image::control::package_union::TAG {
            let operation = match backend.decode_transition_value(
                context,
                &TvmBoundaryType::String,
                arguments[4],
            )? {
                ReplValue::String(operation) => operation,
                _ => {
                    return Err(
                        "error[pure_native_capability_argument]: expected operation String".into(),
                    )
                }
            };
            let mut package_arguments = Vec::new();
            for argument in
                crate::runtime::native_image::control::package_union::arguments(arguments)
                    .map_err(String::from)?
            {
                let mut decoded = None;
                for metadata in argument.types.chunks_exact(3) {
                    let ty = TvmBoundaryType::from_transition_words(metadata)?;
                    if let Ok(value) = backend.decode_transition_value(context, &ty, argument.word)
                    {
                        decoded = Some(value);
                        break;
                    }
                }
                package_arguments.push(decoded.ok_or_else(|| format!("error[pure_native_capability_argument]: operation `{operation}` value is not an owner-local member of its declared boundary types"))?);
            }
            return Ok(PureNativeCapabilityRequest {
                capability: "package-native".into(),
                operation,
                arguments: vec![],
                package_arguments: Some(package_arguments),
                result_type,
            });
        }
        if arguments[0] == 7 {
            let operation = backend
                .decode_transition_value(context, &TvmBoundaryType::String, arguments[4])
                .and_then(|value| match value {
                    ReplValue::String(value) => Ok(value),
                    _ => Err(
                        "error[pure_native_capability_argument]: expected package operation String"
                            .to_string(),
                    ),
                })?;
            let argument_count = usize::try_from(arguments[5]).map_err(|_| {
                "error[pure_native_capability_arguments]: package argument count must be nonnegative"
                    .to_string()
            })?;
            let package_arguments = (0..argument_count)
                .map(|index| {
                    let offset = 6 + index * 4;
                    let boundary_type =
                        TvmBoundaryType::from_transition_words(&arguments[offset..offset + 3])?;
                    backend
                        .decode_transition_value(context, &boundary_type, arguments[offset + 3])
                        .map_err(|error| {
                            format!(
                                "error[pure_native_capability_argument]: operation `{operation}` argument {index} ({boundary_type:?}): {error}"
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(PureNativeCapabilityRequest {
                capability: "package-native".to_string(),
                operation,
                arguments: Vec::new(),
                package_arguments: Some(package_arguments),
                result_type,
            });
        }
        if arguments[0] == TVM_SQL_CAPABILITY_TAG {
            let decode_string = |index: usize, label: &str| {
                backend
                    .decode_transition_value(context, &TvmBoundaryType::String, arguments[index])
                    .and_then(|value| match value {
                        ReplValue::String(value) => Ok(NativeBoundaryTerm::Text(value)),
                        _ => Err(format!(
                            "error[pure_native_capability_argument]: expected SQL {label} String"
                        )),
                    })
            };
            let mut sql_arguments = (4..=8)
                .zip([
                    "row type",
                    "statement",
                    "query kind",
                    "transaction requirement",
                    "cardinality",
                ])
                .map(|(index, label)| decode_string(index, label))
                .collect::<Result<Vec<_>, _>>()?;
            let projection_type = TvmBoundaryType::Managed(
                crate::runtime::native_image::managed::SemanticTypeId::from_canonical(
                    "List(String)",
                )
                .map_err(|error| format!("error[pure_native_capability_argument]: {error}"))?
                .bytes(),
            );
            sql_arguments.push(
                backend
                    .decode_transition_value(context, &projection_type, arguments[9])
                    .and_then(|value| repl_value_to_boundary_term(value).map_err(String::from))?,
            );
            let parameter_count = usize::try_from(arguments[10]).map_err(|_| {
                "error[pure_native_capability_arguments]: SQL parameter count must be nonnegative"
                    .to_string()
            })?;
            for index in 0..parameter_count {
                let offset = TVM_SQL_CAPABILITY_PREFIX_WORDS + index * 4;
                let boundary_type =
                    TvmBoundaryType::from_transition_words(&arguments[offset..offset + 3])?;
                sql_arguments.push(
                    backend
                        .decode_transition_value(
                            context,
                            &boundary_type,
                            arguments[offset + 3],
                        )
                        .and_then(|value| repl_value_to_boundary_term(value).map_err(String::from))
                        .map_err(|error| {
                            format!(
                                "error[pure_native_capability_argument]: SQL parameter {} ({boundary_type:?}): {error}",
                                index + 1
                            )
                        })?,
                );
            }
            return Ok(PureNativeCapabilityRequest {
                capability: "postgres".to_string(),
                operation: "std.db.sql.query".to_string(),
                arguments: sql_arguments,
                package_arguments: None,
                result_type,
            });
        }
        let (capability, operation) = capability_identity(arguments[0])?;
        // Streaming calls share the actor's resource registry across suspensions.
        // Retain the typed request for direct_std instead of using stateless dispatch.
        if matches!(arguments[0], 67..=70) {
            let ty = fixed_capability_argument_type(arguments[0], 0)?;
            let value = backend.decode_transition_value(context, &ty, arguments[4])?;
            return Ok(PureNativeCapabilityRequest {
                capability,
                operation,
                arguments: Vec::new(),
                package_arguments: Some(vec![value]),
                result_type,
            });
        }
        let boundary_arguments = arguments[4..]
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let boundary_type = fixed_capability_argument_type(arguments[0], index)?;
                backend
                    .decode_transition_value(context, &boundary_type, *value)
                    .and_then(|value| repl_value_to_boundary_term(value).map_err(String::from))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PureNativeCapabilityRequest {
            capability,
            operation,
            arguments: boundary_arguments,
            package_arguments: None,
            result_type,
        })
    }

    /// Resumes a decoded capability without rereading relocated request arguments.
    pub(crate) fn resume_capability_value_for_actor(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        suspension: PureNativeSuspension,
        result_type: &TvmBoundaryType,
        result: &ReplValue,
    ) -> Result<PureNativeExecution, String> {
        let backend = self.backend.as_deref_mut().ok_or_else(|| {
            "error[pure_native_backend_missing]: no active native execution backend".to_string()
        })?;
        let encoded = backend.encode_transition_value(context, result_type, result)?;
        actors.resume_native_continuation(
            suspension.owner_id(),
            suspension.request_id(),
            suspension.continuation_id(),
        )?;
        self.finish_transition_resume(actors, context, suspension, vec![encoded], None, None)
    }

    /// Services one VM-owned transition and advances its exact native continuation.
    pub(crate) fn resume_transition_for_actor(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        suspension: PureNativeSuspension,
    ) -> Result<PureNativeExecution, String> {
        let owner = context.actor();
        let request_id = suspension.request_id();
        let owner_id = suspension.owner_id();
        let continuation_id = suspension.continuation_id();
        let operation = suspension.operation();
        let arguments = suspension.arguments();
        let resume_count = suspension.resume_count();
        if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some()
            && (resume_count < 64 || resume_count.is_multiple_of(10_000))
        {
            eprintln!(
                "native-actor: resuming process {owner_id} count={resume_count} operation={operation:?} continuation={continuation_id} arguments={} transported={}",
                arguments.len(),
                suspension.transported_value_count()
            );
        }
        if owner_id != owner.as_u64() {
            return Err(format!(
                "error[pure_native_owner]: actor {} cannot resume owner {}",
                owner.as_u64(),
                owner_id
            ));
        }
        if operation == TvmTransitionOperation::Supervision {
            return self.resume_supervision(actors, context, suspension);
        }
        let spawn_export = if matches!(
            operation,
            TvmTransitionOperation::Spawn | TvmTransitionOperation::SpawnDetached
        ) {
            Some(self.resolve_spawn_export(arguments[0])?)
        } else {
            None
        };
        let typed_transition = matches!(
            (&operation, arguments.len()),
            (TvmTransitionOperation::Send, 5) | (TvmTransitionOperation::Receive, 3 | 6)
        );
        let resident_recipient = matches!(
            operation,
            TvmTransitionOperation::Send | TvmTransitionOperation::Cancellation
        )
        .then(|| arguments.first().copied())
        .flatten()
        .and_then(|value| u64::try_from(value).ok());
        let mut consumed_mailbox_fragment = None;
        let transition_result = if operation == TvmTransitionOperation::FailureTyped {
            let backend = self.backend.as_deref().ok_or_else(|| {
                "error[pure_native_backend_missing]: no active native execution backend".to_string()
            })?;
            effect_failure::service(backend, actors, context, &suspension)?;
            Some(Vec::new())
        } else if typed_transition {
            match operation {
                TvmTransitionOperation::Send => {
                    let boundary_type = TvmBoundaryType::from_transition_words(&arguments[1..4])?;
                    let recipient = u64::try_from(arguments[0]).map_err(|_| {
                        "error[pure_native_transition_arguments]: Send recipient must be a positive process identity".to_string()
                    })?;
                    let backend = self.backend.as_deref_mut().ok_or_else(|| {
                        "error[pure_native_backend_missing]: no active native execution backend"
                            .to_string()
                    })?;
                    if let Some(fragment) = backend.copy_transition_value(
                        context,
                        recipient,
                        &boundary_type,
                        arguments[4],
                    )? {
                        let rollback = fragment;
                        if let Err(error) = actors.service_native_send_managed(
                            owner_id,
                            request_id,
                            continuation_id,
                            recipient,
                            fragment,
                            boundary_type,
                        ) {
                            backend.rollback_transition_value(context, rollback)?;
                            return Err(error);
                        }
                    } else {
                        let payload = backend.decode_transition_value(
                            context,
                            &boundary_type,
                            arguments[4],
                        )?;
                        actors.service_native_send_typed(
                            owner_id,
                            request_id,
                            continuation_id,
                            recipient,
                            payload,
                            boundary_type,
                        )?;
                    }
                    Some(Vec::new())
                }
                TvmTransitionOperation::Receive => {
                    let backend = self.backend.as_deref_mut().ok_or_else(|| {
                        "error[pure_native_backend_missing]: no active native execution backend"
                            .to_string()
                    })?;
                    let receive = TypedReceive::decode(arguments)?;
                    receive.check_owner(owner_id)?;
                    let boundary_type = receive.payload;
                    let mut received_fragment = None;
                    let received = actors.service_native_receive_typed_message(
                        owner_id,
                        request_id,
                        continuation_id,
                        &boundary_type,
                        receive.action,
                        |message| {
                            if !matches!(receive.action, ReceiveAction::Inspect(_)) {
                                received_fragment = message.managed_fragment;
                            }
                            backend.encode_transition_message(context, &boundary_type, message)
                        },
                    )?;
                    if received.is_some() {
                        consumed_mailbox_fragment = received_fragment;
                    }
                    received.map(|value| vec![value])
                }
                _ => unreachable!("typed transition shape was checked"),
            }
        } else {
            dispatch_transition_operation(
                actors,
                owner_id,
                request_id,
                continuation_id,
                &operation,
                arguments,
            )?
        };
        let Some(resume_values) = transition_result else {
            return Ok(PureNativeExecution::Suspended(Box::new(suspension)));
        };
        let execution = self.finish_transition_resume(
            actors,
            context,
            suspension,
            resume_values,
            consumed_mailbox_fragment,
            spawn_export,
        )?;
        if let Some(recipient) = resident_recipient {
            self.drive_resident_actor(actors, context, recipient)?;
        }
        self.drive_supervised_children(actors, context)?;
        Ok(execution)
    }

    /// Injects one typed VM I/O wake and advances its exact native continuation.
    pub(crate) fn resume_io_for_actor(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        suspension: PureNativeSuspension,
        wake: PureNativeIoWake,
    ) -> Result<PureNativeExecution, String> {
        let request_id = suspension.request_id();
        let owner_id = suspension.owner_id();
        let continuation_id = suspension.continuation_id();
        let boundary_type = wake.wait().boundary_type().clone();
        let backend = self.backend.as_deref_mut().ok_or_else(|| {
            "error[pure_native_backend_missing]: no active native execution backend".to_string()
        })?;
        let encoded = backend.encode_transition_value(context, &boundary_type, wake.value())?;
        actors.resume_native_continuation(owner_id, request_id, continuation_id)?;
        self.finish_transition_resume(actors, context, suspension, vec![encoded], None, None)
    }

    /// Advances a generated timer continuation after scheduler-owned delivery.
    pub(crate) fn resume_timer_for_actor(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        suspension: PureNativeSuspension,
    ) -> Result<PureNativeExecution, String> {
        if suspension.owner_id() != context.owner_id() {
            return Err("error[pure_native_timer_owner]: foreign suspension owner".to_string());
        }
        if suspension.operation() != TvmTransitionOperation::Timer {
            return Err(format!(
                "error[pure_native_timer_operation]: expected Timer, found {:?}",
                suspension.operation()
            ));
        }
        self.drive_supervised_children(actors, context)?;
        self.finish_transition_resume(actors, context, suspension, Vec::new(), None, None)
    }

    /// Restores generated continuation state after one VM transition completes.
    pub(super) fn finish_transition_resume(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        suspension: PureNativeSuspension,
        mut resume_values: Vec<i64>,
        consumed_mailbox_fragment: Option<crate::runtime::vm::process::VmManagedMailboxToken>,
        spawn_export: Option<PureNativeExportSpec>,
    ) -> Result<PureNativeExecution, String> {
        let request_id = suspension.request_id();
        let owner_id = suspension.owner_id();
        let continuation_id = suspension.continuation_id();
        let resume_state = suspension.into_resume_state();
        if let Some(export) = spawn_export {
            let child_id = *resume_values.first().ok_or_else(|| {
                "error[pure_native_spawn_result]: Spawn did not return a child identity".to_string()
            })?;
            let child_id = u64::try_from(child_id).map_err(|_| {
                "error[pure_native_spawn_result]: Spawn returned an invalid child identity"
                    .to_string()
            })?;
            actors.attach_native_spawn_entry(
                child_id,
                VmProcessSource::new(&export.module, &export.function, export.arity),
            )?;
            self.execute_spawned_child(
                actors,
                context,
                VmProcessId::from_native_owner(child_id)?,
                &export,
            )?;
        }
        if actors.enforce_native_cancellation_boundary(owner_id)? {
            if let Some(fragment) = consumed_mailbox_fragment {
                self.backend
                    .as_deref_mut()
                    .expect("suspended execution retains its backend")
                    .consume_transition_value(context, fragment)?;
            }
            return Err(format!(
                "error[pure_native_cancelled]: native actor {} was cancelled before resume",
                owner_id
            ));
        }
        let owner = VmProcessId::from_native_owner(owner_id)?;
        if let Some(VmProcessState::Exited(reason)) =
            actors.processes().get(owner).map(|process| &process.state)
        {
            if let Some(fragment) = consumed_mailbox_fragment {
                self.backend
                    .as_deref_mut()
                    .expect("suspended execution retains its backend")
                    .consume_transition_value(context, fragment)?;
            }
            return Err(native_actor_exit_error(owner_id, reason));
        }
        resume_values.extend(resume_state.values);
        let backend = self.backend.as_mut().ok_or_else(|| {
            "error[pure_native_backend_missing]: no active native execution backend".to_string()
        })?;
        let reply = backend.resume_frame(context, request_id, continuation_id, resume_values);
        if let Some(fragment) = consumed_mailbox_fragment {
            backend.consume_transition_value(context, fragment)?;
        }
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                let _ =
                    actors.fail_native_trace_call(owner, resume_state.trace_call, error.clone());
                return Err(error);
            }
        };
        let prepared = PreparedNativeCall {
            request_id: resume_state.request_id,
            owner_id: resume_state.owner_id,
            export_id: 0,
            result_type: resume_state.result_type,
            continuations: resume_state.continuations.into(),
            trace_source: None,
        };
        let backend = self
            .backend
            .as_deref()
            .expect("resumed native backend remains available");
        handle_reply(
            backend,
            actors,
            context,
            prepared,
            resume_state.resume_count,
            resume_state.trace_call,
            reply,
        )
    }

    /// Drives the step API synchronously for callers that only need a final value.
    #[cfg(test)]
    pub(crate) fn call_for_actor(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        function: &str,
        args: &[ReplValue],
    ) -> Result<ReplValue, String> {
        let mut execution = self.begin_call_for_actor(actors, context, function, args)?;
        loop {
            execution = match execution {
                PureNativeExecution::Complete(value) => return Ok(value),
                PureNativeExecution::Suspended(suspension) => {
                    self.resume_transition_for_actor(actors, context, *suspension)?
                }
            };
        }
    }

    fn resolve_spawn_export(&self, tag: i64) -> Result<PureNativeExportSpec, String> {
        if tag <= 0 {
            return Err(
                "error[pure_native_spawn_entry]: Spawn entry tag must be positive".to_string(),
            );
        }
        let function = format!("spawn_{tag}");
        let matches = self
            .artifact
            .as_ref()
            .into_iter()
            .flat_map(|artifact| artifact.exports.iter())
            .filter(|export| export.function == function && export.arity == 0)
            .cloned()
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [export] => Ok(export.clone()),
            [] => Err(format!(
                "error[pure_native_spawn_entry]: image has no zero-arity native export `{function}`"
            )),
            _ => Err(format!(
                "error[pure_native_spawn_entry]: image has multiple zero-arity native exports `{function}`"
            )),
        }
    }

    fn execute_spawned_child(
        &self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        child: VmProcessId,
        export: &PureNativeExportSpec,
    ) -> Result<(), String> {
        if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some() {
            eprintln!(
                "native-actor: starting process {} at {}.{}/{}",
                child.as_u64(),
                export.module,
                export.function,
                export.arity
            );
        }
        let backend = self
            .backend
            .as_ref()
            .ok_or_else(|| {
                "error[pure_native_backend_missing]: no backend available for spawned actor"
                    .to_string()
            })?
            .fork_box()?;
        let mut boundary = PureNativeBoundary {
            artifact: self.artifact.clone(),
            backend: Some(backend),
            call_cache: None,
        };
        let function = format!("{}.{}", export.module, export.function);
        let result: Result<bool, String> = (|| {
            let mut child_context = context.reborrow(child);
            let mut execution =
                boundary.begin_call_for_actor(actors, &mut child_context, &function, &[])?;
            loop {
                execution = match execution {
                    PureNativeExecution::Complete(_) => return Ok(true),
                    PureNativeExecution::Suspended(suspension) => {
                        if matches!(
                            suspension.operation(),
                            TvmTransitionOperation::Timer | TvmTransitionOperation::Yield
                        ) && child_context.runtime.host_schedules_spawned_work
                        {
                            child_context.park_resident_suspension(*suspension)?;
                            return Ok(false);
                        }
                        let parked_identity =
                            (suspension.request_id(), suspension.continuation_id());
                        let externally_blocked = waits_for_external_wake(&suspension.operation());
                        match boundary.resume_transition_for_actor(
                            actors,
                            &mut child_context,
                            *suspension,
                        )? {
                            PureNativeExecution::Suspended(next)
                                if (next.request_id(), next.continuation_id())
                                    == parked_identity
                                    && externally_blocked =>
                            {
                                if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some() {
                                    eprintln!(
                                        "native-actor: parked process {} at continuation {}",
                                        child.as_u64(),
                                        next.continuation_id()
                                    );
                                }
                                child_context.park_resident_suspension(*next)?;
                                return Ok(false);
                            }
                            next => next,
                        }
                    }
                };
            }
        })();
        let completed = result.as_ref().copied().unwrap_or(true);
        let release = if completed {
            let mut child_context = context.reborrow(child);
            boundary.release_owner(&mut child_context)
        } else {
            Ok(())
        };
        let shutdown = boundary.shutdown();
        let failure = result
            .err()
            .or_else(|| release.err())
            .or_else(|| shutdown.err());
        if completed || failure.is_some() {
            if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some() {
                eprintln!(
                    "native-actor: exiting process {} completed={} failure={}",
                    child.as_u64(),
                    completed,
                    failure.is_some()
                );
            }
            let reason = failure.map_or(VmExitReason::Normal, VmExitReason::Error);
            actors.exit_actor(child, reason)?;
        }
        Ok(())
    }

    /// Runs a woken spawned actor until it blocks again or exits.
    fn drive_resident_actor(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        owner_id: u64,
    ) -> Result<(), String> {
        if context.runtime.wake_mailbox_wait(owner_id) {
            return Ok(());
        }
        let Some(suspension) = context.take_resident_suspension(owner_id) else {
            return Ok(());
        };
        let owner = VmProcessId::from_native_owner(owner_id)?;
        self.drive_resident_execution(
            actors,
            context,
            owner,
            PureNativeExecution::Suspended(Box::new(suspension)),
        )?;
        Ok(())
    }

    /// Drives an externally resumed resident actor to its next park point or exit.
    pub(crate) fn drive_resident_execution(
        &mut self,
        actors: &mut VmActorRuntime,
        context: &mut PureNativeExecutionContext<'_>,
        owner: VmProcessId,
        mut execution: PureNativeExecution,
    ) -> Result<bool, String> {
        loop {
            match execution {
                PureNativeExecution::Complete(_) => {
                    if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some() {
                        eprintln!("native-actor: completed process {}", owner.as_u64());
                    }
                    let mut resident_context = context.reborrow(owner);
                    self.release_owner(&mut resident_context)?;
                    actors.exit_actor(owner, VmExitReason::Normal)?;
                    return Ok(true);
                }
                PureNativeExecution::Suspended(suspension) => {
                    if matches!(
                        suspension.operation(),
                        TvmTransitionOperation::Timer | TvmTransitionOperation::Yield
                    ) && context.runtime.host_schedules_spawned_work
                    {
                        context.park_resident_suspension(*suspension)?;
                        return Ok(false);
                    }
                    let parked_identity = (suspension.request_id(), suspension.continuation_id());
                    let externally_blocked = waits_for_external_wake(&suspension.operation());
                    let resumed = {
                        let mut resident_context = context.reborrow(owner);
                        self.resume_transition_for_actor(actors, &mut resident_context, *suspension)
                    };
                    execution = match resumed {
                        Ok(PureNativeExecution::Suspended(next))
                            if (next.request_id(), next.continuation_id()) == parked_identity
                                && externally_blocked =>
                        {
                            if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some() {
                                eprintln!(
                                    "native-actor: parked process {} at continuation {}",
                                    owner.as_u64(),
                                    next.continuation_id()
                                );
                            }
                            context.park_resident_suspension(*next)?;
                            return Ok(false);
                        }
                        Ok(next) => next,
                        Err(error) => {
                            eprintln!(
                                "error[native_actor_child]: process {} failed: {error}",
                                owner.as_u64()
                            );
                            let mut resident_context = context.reborrow(owner);
                            let release = self.release_owner(&mut resident_context);
                            let exit = actors.exit_actor(owner, VmExitReason::Error(error.clone()));
                            release?;
                            exit?;
                            // Spawned actors are isolation boundaries. Their
                            // terminal failure must not escape into the actor
                            // which happened to wake the continuation.
                            return Ok(true);
                        }
                    };
                }
            }
        }
    }
}

fn managed_capability_type(
    canonical: &str,
) -> crate::runtime::vm::VmRuntimeResult<TvmBoundaryType> {
    crate::runtime::native_image::managed::SemanticTypeId::from_canonical(canonical)
        .map(|semantic| TvmBoundaryType::Managed(semantic.bytes()))
        .map_err(|error| format!("error[pure_native_capability_argument]: {error}").into())
}

fn fixed_capability_argument_type(
    tag: i64,
    index: usize,
) -> crate::runtime::vm::VmRuntimeResult<TvmBoundaryType> {
    match (tag, index) {
        (9, 0) | (62, 0) | (65 | 66, 1) => Ok(TvmBoundaryType::Int),
        (41, 1) | (41, 2) => Ok(TvmBoundaryType::Int),
        (50, 1) => Ok(TvmBoundaryType::Bool),
        (21, 4) | (21, 5) => Ok(TvmBoundaryType::Int),
        (22, 0) => managed_capability_type("Named(std.system.Process.Command)"),
        (31, 0) => managed_capability_type("Named(std.system.Process.BatchRequest)"),
        (48, 0) => managed_capability_type("Named(std.system.Process.FramedRequest)"),
        (69, 0) => managed_capability_type("Named(std.vm.Port.Command)"),
        (70, 0) => managed_capability_type("Named(std.vm.Port.Port)"),
        (67, 0) => managed_capability_type("Named(std.system.Process.StreamRequest)"),
        (68, 0) => managed_capability_type("Named(std.system.Process.StreamAction)"),
        (54, 0) => managed_capability_type("List(Named(std.io.File.CopyPlan))"),
        (63, 0) => managed_capability_type("List(Named(std.io.File.TextWritePlan))"),
        (64, 0) => managed_capability_type("List(Named(std.io.File.BytesWritePlan))"),
        (61, 1) => Ok(TvmBoundaryType::Bytes),
        (55 | 56 | 58, 0) => managed_capability_type("List(Named(std.crypto.Hash.LabeledFile))"),
        (57, 1) => managed_capability_type("List(Named(std.crypto.Hash.LabeledFilePattern))"),
        (17, 1)
        | (24, 2)
        | (39, 2)
        | (47, 1)
        | (56, 1)
        | (57, 2)
        | (18, 0)
        | (20, 1)
        | (21, 1)
        | (21, 2)
        | (21, 3) => managed_capability_type("List(String)"),
        _ => Ok(TvmBoundaryType::String),
    }
}
