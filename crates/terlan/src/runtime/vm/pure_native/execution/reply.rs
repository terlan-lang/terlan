use super::*;

pub(super) fn handle_reply(
    backend: &dyn super::super::NativeImageBackend,
    actors: &mut VmActorRuntime,
    context: &PureNativeExecutionContext<'_>,
    prepared: PreparedNativeCall,
    mut resume_count: usize,
    trace_call: VmNativeTraceCall,
    reply: TvmControlFrame,
) -> Result<PureNativeExecution, String> {
    match reply {
        TvmControlFrame::Success {
            request_id,
            owner_id,
            value,
        } => {
            validate_request_id(request_id, prepared.request_id)?;
            validate_owner_id(owner_id, prepared.owner_id)?;
            match backend.decode_result(context, &prepared.result_type, value) {
                Ok(value) => {
                    actors.complete_native_trace_call(
                        VmProcessId::from_native_owner(owner_id)?,
                        trace_call,
                    )?;
                    Ok(PureNativeExecution::Complete(value))
                }
                Err(error) => {
                    let _ = actors.fail_native_trace_call(
                        VmProcessId::from_native_owner(owner_id)?,
                        trace_call,
                        error.clone(),
                    );
                    Err(error)
                }
            }
        }
        TvmControlFrame::Failure {
            request_id,
            owner_id,
            status,
        } => {
            validate_request_id(request_id, prepared.request_id)?;
            validate_owner_id(owner_id, prepared.owner_id)?;
            let error = native_status_error(status);
            let _ = actors.fail_native_trace_call(
                VmProcessId::from_native_owner(owner_id)?,
                trace_call,
                error.clone(),
            );
            Err(error)
        }
        TvmControlFrame::Transition {
            request_id,
            owner_id,
            continuation_id,
            operation,
            arguments,
            values,
        } => {
            validate_request_id(request_id, prepared.request_id)?;
            validate_owner_id(owner_id, prepared.owner_id)?;
            validate_transition_arguments(&operation, &arguments)?;
            resume_count = resume_count.saturating_add(1);
            let resume_limit = max_native_resume_count();
            if resume_count > resume_limit {
                return Err(format!("error[pure_native_resume_budget]: native call exceeded {resume_limit} continuation resumes at {continuation_id} while executing {operation:?}"));
            }
            let continuations = prepared.continuations.as_ref().ok_or_else(|| "error[pure_native_continuation_metadata]: transition has no admitted continuation table".to_string())?;
            let continuation = continuations.get(continuation_id).ok_or_else(|| format!("error[pure_native_continuation_unknown]: image yielded undeclared continuation {continuation_id}"))?;
            if std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some()
                && (resume_count < 64 || resume_count.is_multiple_of(10_000))
            {
                eprintln!(
                    "native-actor: parked process {owner_id} count={resume_count} operation={operation:?} continuation={continuation_id} parameters={} transported={}",
                    continuation.parameters.len(),
                    values.len()
                );
            }
            validate_transition_continuation(
                continuation,
                &prepared.result_type,
                &operation,
                &arguments,
                &values,
                backend.admits_compact_managed_continuation_captures(),
            )?;
            actors.park_native_continuation(owner_id, request_id, continuation_id)?;
            Ok(PureNativeExecution::Suspended(Box::new(
                PureNativeSuspension::new(
                    super::super::thread_neutral::NativeContinuationIdentity {
                        request_id,
                        owner_id,
                        continuation_id,
                    },
                    super::super::thread_neutral::OwnedNativeTransition {
                        #[cfg(any(
                            test,
                            not(feature = "serve-runtime-bin"),
                            feature = "native-codegen"
                        ))]
                        capture_types: transition_capture_types(
                            continuation,
                            &operation,
                            &arguments,
                        )?,
                        operation,
                        arguments,
                        values,
                    },
                    super::super::thread_neutral::OwnedNativeResumeProgram {
                        result_type: prepared.result_type,
                        continuations: continuations.clone(),
                        resume_count,
                    },
                    trace_call,
                ),
            )))
        }
        _ => Err("error[pure_native_continuation_reply]: unexpected control frame".to_string()),
    }
}
