use super::*;

pub(super) fn handle_reply(
    backend: &dyn super::super::NativeImageBackend,
    actors: &mut VmActorRuntime,
    context: &PureNativeExecutionContext<'_>,
    prepared: PreparedNativeCall,
    mut interval: super::super::thread_neutral::ResumeInterval,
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
            interval.count = next_resume_count(
                interval.count,
                max_native_resume_count(),
                continuation_id,
                &operation,
            )
            .map_err(|error| {
                let source = backend
                    .continuation_location(continuation_id)
                    .unwrap_or("unavailable");
                let reset = interval.reset.as_ref().map_or_else(
                    || "native entry".to_string(),
                    |op| format!("completed {op:?}"),
                );
                format!("{error} Source: {source}. Last interval reset: {reset}.")
            })?;
            let resume_count = interval.count;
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
            let _capture_types = validate_transition_continuation(
                continuation,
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
                        capture_types: _capture_types.to_vec(),
                        operation,
                        arguments,
                        values,
                    },
                    super::super::thread_neutral::OwnedNativeResumeProgram {
                        result_type: prepared.result_type,
                        continuations: continuations.clone(),
                        interval,
                    },
                    trace_call,
                ),
            )))
        }
        _ => Err("error[pure_native_continuation_reply]: unexpected control frame".to_string()),
    }
}

pub(super) fn next_resume_count(
    count: usize,
    limit: usize,
    continuation_id: u64,
    operation: &TvmTransitionOperation,
) -> Result<usize, String> {
    if count >= limit {
        return Err(format!(
            "error[pure_native_resume_budget]: native call exceeded {limit} continuation resumes at {continuation_id} while executing {operation:?}. \
             Split long reductions into batches and carry the accumulator across batches. \
             For CPU-only work, use Process.timer(1).sleep() between batches. \
             A completed capability, timer or receive starts a new interval. \
             Yield and pending retries do not reset the count."
        ));
    }
    Ok(count + 1)
}
