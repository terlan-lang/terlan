//! Fixed-point analysis for native suspension and transition-frame sizing.

use super::{NativeExpr, NativeModule};
use crate::runtime::native_image::{
    TVM_COMPLETION_TRANSITION_WORD_CAPACITY, TVM_INDIRECT_TRANSITION_WORD_CAPACITY,
};

/// Keep the application-global indices without copying IR or module metadata.
fn bodies(modules: &[NativeModule]) -> Vec<&NativeExpr> {
    modules
        .iter()
        .flat_map(|module| module.functions.iter().map(|f| &f.body))
        .collect()
}

/// Both transfer functions are monotone. Widths read all their inputs.
/// Suspension can short-circuit only once true, which is already final.
/// Record those reads in the first round instead of maintaining a second
/// expression walker. Publish each round together to preserve the ABI
/// fallback for recursive widths that still grow after N + 1 rounds.
fn solve<T: Copy + Default + Eq>(
    bodies: &[&NativeExpr],
    mut evaluate: impl FnMut(&NativeExpr, &mut dyn FnMut(usize) -> T) -> T,
) -> (Vec<T>, bool) {
    let mut callers = vec![Vec::new(); bodies.len()];
    let mut values = vec![T::default(); bodies.len()];
    let mut active = (0..bodies.len()).collect::<Vec<_>>();
    let mut queued = vec![false; bodies.len()];
    let mut updates = Vec::new();
    for round in 0..=bodies.len() {
        for caller in active.drain(..) {
            queued[caller] = false;
            let next = evaluate(bodies[caller], &mut |target| {
                if round == 0 {
                    if let Some(readers) = callers.get_mut(target) {
                        if readers.last() != Some(&caller) {
                            readers.push(caller);
                        }
                    }
                }
                values.get(target).copied().unwrap_or_default()
            });
            if next != values[caller] {
                updates.push((caller, next));
            }
        }
        if updates.is_empty() {
            return (values, true);
        }
        for (target, next) in updates.drain(..) {
            values[target] = next;
            for &caller in &callers[target] {
                if !queued[caller] {
                    queued[caller] = true;
                    active.push(caller);
                }
            }
        }
    }
    (values, false)
}

/// Projection needs only the suspension bit for each global function.
pub(super) fn suspension_flags(modules: &[NativeModule]) -> Vec<bool> {
    solve(&bodies(modules), suspends_with).0
}

pub(super) fn checked_suspension_flags(
    modules: &[NativeModule],
) -> super::NativeIrResult<Vec<bool>> {
    checked_flags(&bodies(modules))
}

fn checked_flags(bodies: &[&NativeExpr]) -> super::NativeIrResult<Vec<bool>> {
    let (flags, converged) = solve(bodies, suspends_with);
    if !converged {
        return Err(
            "error[cranelift.suspension_fixed_point]: suspension analysis did not converge"
                .to_string()
                .into(),
        );
    }
    Ok(flags)
}

/// Computes which functions suspend and their maximum transition value count.
pub(super) fn suspension_profile(
    modules: &[NativeModule],
) -> super::NativeIrResult<(Vec<bool>, Vec<usize>)> {
    let bodies = bodies(modules);
    let flags = checked_flags(&bodies)?;
    let (mut widths, converged) = solve(&bodies, width_with);
    if !converged {
        for (width, &suspends) in widths.iter_mut().zip(&flags) {
            *width = if suspends {
                TVM_COMPLETION_TRANSITION_WORD_CAPACITY
            } else {
                0
            };
        }
    }
    Ok((flags, widths))
}

/// Gives every fused tail-component entry the capacity required by its widest
/// member while rejecting a component that cannot share one suspension ABI.
pub(super) fn normalize_tail_component_profiles(
    suspending: &[bool],
    transition_counts: &mut [usize],
    components: &[Vec<usize>],
) -> super::NativeIrResult<()> {
    for component in components {
        let Some(first) = component.first().copied() else {
            continue;
        };
        let expected = suspending.get(first).copied().ok_or_else(|| {
            format!("error[cranelift.tail_component]: function {first} is unavailable")
        })?;
        if component
            .iter()
            .any(|member| suspending.get(*member).copied() != Some(expected))
        {
            return Err(format!(
                "error[cranelift.tail_component_suspension]: component {component:?} mixes suspending and non-suspending functions"
            ).into());
        }
        let capacity = component
            .iter()
            .filter_map(|member| transition_counts.get(*member).copied())
            .max()
            .unwrap_or_default();
        for member in component {
            let count = transition_counts.get_mut(*member).ok_or_else(|| {
                format!("error[cranelift.tail_component]: function {member} is unavailable")
            })?;
            *count = capacity;
        }
    }
    Ok(())
}

/// Reserves transition storage up to the ABI completion-stack bound. Appending
/// a completion still checks the actual live frame width at runtime.
pub(super) fn suspension_value_count(body: &NativeExpr, function_counts: &[usize]) -> usize {
    width_with(body, &mut |index| {
        function_counts.get(index).copied().unwrap_or(0)
    })
}

fn width_with(body: &NativeExpr, width: &mut dyn FnMut(usize) -> usize) -> usize {
    match body {
        NativeExpr::Suspend {
            arguments, values, ..
        } => arguments.len().saturating_add(values.len()),
        NativeExpr::TailCall {
            function,
            args,
            yield_continuation_id,
        } => {
            // A reduction yield captures arguments, but the resumed callee
            // still needs its own frame, including in zero-arity loops.
            let callee = width(*function);
            if yield_continuation_id.is_some() {
                args.len().max(callee)
            } else {
                callee
            }
        }
        NativeExpr::ContinuationTailCall { .. } => 0,
        NativeExpr::CallThen {
            function,
            resumes,
            completion_function,
            failure,
            values,
            ..
        } => {
            let handler = failure
                .and_then(|exit| exit.function)
                .map(&mut *width)
                .unwrap_or(0);
            let completed = completion_function.map(&mut *width).unwrap_or(0);
            let callee = width(*function);
            if resumes.is_empty() {
                return callee.max(completed).max(handler);
            }
            let trailer = if failure.is_some() { 4 } else { 2 };
            let parked = resumes
                .iter()
                .map(|resume| {
                    resume
                        .callee_capture_count
                        .saturating_add(values.len().saturating_sub(resume.caller_value_start))
                })
                .max()
                .unwrap_or(0)
                .max(callee.saturating_add(values.len()))
                .saturating_add(trailer);
            parked.max(completed).max(handler)
        }
        NativeExpr::InvokeClosureThen {
            resumes,
            completion_function,
            ..
        } if resumes.is_empty() => completion_function.map(&mut *width).unwrap_or(0),
        NativeExpr::InvokeClosureThen {
            resumes,
            completion_function,
            values,
            ..
        } => resumes
            .iter()
            .map(|resume| resume.callee_capture_count)
            .max()
            .unwrap_or(0)
            .saturating_add(values.len())
            .saturating_add(2)
            .max(completion_function.map(&mut *width).unwrap_or(0))
            .max(TVM_INDIRECT_TRANSITION_WORD_CAPACITY),
        NativeExpr::InvokeClosure { .. } => TVM_INDIRECT_TRANSITION_WORD_CAPACITY,
        NativeExpr::Let { body, .. } => width_with(body, width),
        NativeExpr::If { clauses } => clauses
            .iter()
            .map(|(_, body)| width_with(body, width))
            .max()
            .unwrap_or(0),
        NativeExpr::Try { .. } => 0,
        _ => 0,
    }
    .min(TVM_COMPLETION_TRANSITION_WORD_CAPACITY)
}

#[cfg(test)]
#[path = "suspension_test.rs"]
mod tests;

/// Returns whether an expression can park its actor or call one that can.
pub(super) fn is_suspending(body: &NativeExpr, function_suspending: &[bool]) -> bool {
    suspends_with(body, &mut |index| {
        function_suspending.get(index).copied().unwrap_or(false)
    })
}

fn suspends_with(body: &NativeExpr, suspends: &mut dyn FnMut(usize) -> bool) -> bool {
    match body {
        NativeExpr::Suspend { .. } => true,
        NativeExpr::TailCall {
            function,
            yield_continuation_id,
            ..
        } => yield_continuation_id.is_some() || suspends(*function),
        NativeExpr::ContinuationTailCall { .. } => false,
        NativeExpr::Call { function, .. } => suspends(*function),
        // A protected call has two terminal exits. Even a synchronous
        // protected child may enter a suspending handler.
        NativeExpr::CallThen {
            failure: Some(_), ..
        } => true,
        NativeExpr::CallThen {
            function,
            resumes,
            completion_function,
            ..
        } if resumes.is_empty() => suspends(*function) || completion_function.is_some_and(suspends),
        NativeExpr::InvokeClosureThen {
            resumes,
            completion_function,
            ..
        } if resumes.is_empty() => completion_function.is_some_and(suspends),
        NativeExpr::CallThen { .. } | NativeExpr::InvokeClosureThen { .. } => true,
        NativeExpr::InvokeClosure { .. } => true,
        NativeExpr::Let { body, .. } => suspends_with(body, suspends),
        NativeExpr::If { clauses } => clauses
            .iter()
            .any(|(_, body)| suspends_with(body, suspends)),
        NativeExpr::Try { .. } => false,
        _ => false,
    }
}

/// Reports whether this body owns a compiler-inserted reduction-yield edge.
pub(super) fn has_reduction_yield(body: &NativeExpr) -> bool {
    match body {
        NativeExpr::TailCall {
            yield_continuation_id,
            ..
        } => yield_continuation_id.is_some(),
        NativeExpr::Let { body, .. } => has_reduction_yield(body),
        NativeExpr::If { clauses } => clauses.iter().any(|(_, body)| has_reduction_yield(body)),
        NativeExpr::Try {
            success,
            failure,
            cleanup,
            ..
        } if cleanup.is_empty() => has_reduction_yield(success) || has_reduction_yield(failure),
        _ => false,
    }
}
