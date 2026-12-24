//! Preserve both typed exits of a protected call across native suspension.
//! Completion parameters are the owner captures followed by the result or
//! the signed failure status. Cleanup may itself park before returning either.

use super::super::{
    control::YieldLoweringEnvironment, model::NativeFailureExit, stable_composed_completion_id,
    NativeCallResume, NativeContinuation, NativeExpr, NativeType,
};
use crate::terlan_typeck::CoreExpr;
use std::collections::HashSet;

pub(in crate::compiler::native_ir) fn lower(
    expression: &CoreExpr,
    names: &[String],
    parameters: &[NativeType],
    env: &YieldLoweringEnvironment<'_>,
    ids: &mut HashSet<u64>,
) -> Result<(NativeExpr, Vec<NativeContinuation>), String> {
    let CoreExpr::Try {
        body,
        of_clauses,
        catch_clauses,
        after_clause,
    } = expression
    else {
        return Err("error[native_ir.try_region]: expected protected expression".into());
    };
    let [handler] = catch_clauses.as_slice() else {
        return Err("error[native_ir.try_region]: missing handler region".into());
    };
    if !of_clauses.is_empty() {
        return Err("error[native_ir.try_region]: protected clauses have not been outlined".into());
    }
    let arity = parameters.len();
    let captures: Vec<_> = (0..arity).map(NativeExpr::Param).collect();
    let mut exits = Vec::new();
    let mut add = |mut captured: Vec<NativeType>,
                   labels: Vec<String>,
                   input: NativeType,
                   body: NativeExpr|
     -> Result<u64, String> {
        let id = stable_composed_completion_id(env.module, env.function, env.arity, exits.len());
        if !ids.insert(id) {
            return Err(format!(
                "error[native_ir.continuation_id_collision]: duplicate protected exit {id}"
            ));
        }
        captured.push(input);
        exits.push(NativeContinuation {
            id,
            source_module: env.module.to_string(),
            source_function: env.function.to_string(),
            source_arity: env.arity,
            source_span: None,
            capture_names: labels,
            params: captured,
            return_type: env.return_type,
            body,
        });
        Ok(id)
    };
    let result = NativeExpr::Param(arity);
    let (success, propagate) = if let Some(after) = after_clause {
        // Cleanup is outside the handler. A failed cleanup supersedes the
        // earlier outcome, and a yielding cleanup keeps that outcome rooted.
        let returned = add(
            vec![env.return_type],
            vec!["$result".into()],
            NativeType::Unit,
            NativeExpr::Param(0),
        )?;
        let failed = add(
            vec![super::FAILURE_STATUS_TYPE],
            vec!["$status".into()],
            NativeType::Unit,
            NativeExpr::Reraise(Box::new(NativeExpr::Param(0))),
        )?;
        let cleanup = |target| {
            call(
                env,
                &after.trigger,
                captures.clone(),
                vec![result.clone()],
                target,
                None,
            )
        };
        let propagate = add(
            parameters.to_vec(),
            names.to_vec(),
            super::FAILURE_STATUS_TYPE,
            cleanup(failed)?,
        )?;
        (cleanup(returned)?, Some(propagate))
    } else {
        (result.clone(), None)
    };
    let complete = add(
        parameters.to_vec(),
        names.to_vec(),
        env.return_type,
        success,
    )?;
    let mut handler_args = captures.clone();
    handler_args.push(result);
    let recovery = call(
        env,
        &handler.body,
        handler_args,
        captures.clone(),
        complete,
        propagate,
    )?;
    let catch = add(
        parameters.to_vec(),
        names.to_vec(),
        super::FAILURE_STATUS_TYPE,
        recovery,
    )?;
    Ok((
        call(env, body, captures.clone(), captures, complete, Some(catch))?,
        exits,
    ))
}

fn call(
    env: &YieldLoweringEnvironment<'_>,
    expression: &CoreExpr,
    args: Vec<NativeExpr>,
    values: Vec<NativeExpr>,
    completion: u64,
    failure: Option<u64>,
) -> Result<NativeExpr, String> {
    let CoreExpr::Call {
        function,
        args: source_args,
        ..
    } = expression
    else {
        return Err("error[native_ir.try_region]: expected outlined call".into());
    };
    let key = (function.clone(), args.len());
    let index = env
        .functions
        .get(&key)
        .copied()
        .filter(|_| source_args.len() == args.len())
        .ok_or_else(|| {
            format!(
                "error[native_ir.try_region]: unknown region {function}/{}",
                args.len()
            )
        })?;
    let mut resumes = Vec::new();
    if let Some(profile) = env.terminal_profiles.get(&index) {
        for entry in profile.entries.iter() {
            let target = profile
                .continuations
                .iter()
                .find(|c| c.id == *entry && !c.completion_result)
                .ok_or_else(|| {
                    format!("error[native_ir.call_then]: invalid entry {entry} for {function}")
                })?;
            resumes.push(NativeCallResume {
                callee_continuation_id: *entry,
                callee_capture_count: target.params.len(),
                continuation_id: completion,
                caller_value_start: 0,
            });
        }
    } else if env.suspending_functions.contains(&key) {
        return Err(format!(
            "error[native_ir.call_then]: protected call {function} has no continuation profile"
        ));
    }
    Ok(NativeExpr::CallThen {
        function: index,
        args,
        resumes,
        values,
        completion_continuation_id: completion,
        completion_function: None,
        failure: failure.map(|id| NativeFailureExit { id, function: None }),
    })
}
