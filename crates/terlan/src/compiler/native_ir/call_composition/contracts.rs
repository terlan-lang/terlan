//! Closure and validation of composed-call continuation contracts.

use std::collections::{HashMap, HashSet};

use super::{walk_native_expr, ComposedCallProfile, DynamicCallProfiles, DynamicCallSignature};
use crate::compiler::native_ir::NativeExpr;

#[cfg(test)]
#[path = "contract_closure_test.rs"]
mod closure_tests;

impl ComposedCallProfile {
    /// Merges another member's converged graph into one recursive component.
    pub(in crate::compiler::native_ir) fn merge_recursive_component_profile(
        &mut self,
        other: &Self,
    ) {
        let entries = std::sync::Arc::make_mut(&mut self.entries);
        entries.extend(other.entries.iter().copied());
        entries.sort_unstable();
        entries.dedup();
        let continuations = std::sync::Arc::make_mut(&mut self.continuations);
        // Wide recursive profiles are merged repeatedly during convergence.
        // Index identities once so merging remains linear in profile width.
        let mut continuation_indexes = HashMap::new();
        for (index, continuation) in continuations.iter().enumerate() {
            continuation_indexes.entry(continuation.id).or_insert(index);
        }
        for continuation in other.continuations.iter() {
            if let Some(index) = continuation_indexes.get(&continuation.id).copied() {
                let existing = &mut continuations[index];
                // Completion is a profile-local role. An identity exposed by
                // any member is outward in the merged component.
                existing.completion_result &= continuation.completion_result;
                merge_expr_contracts(&mut existing.body, &continuation.body);
            } else {
                continuation_indexes.insert(continuation.id, continuations.len());
                continuations.push(continuation.clone());
            }
        }
        let tail_entries = std::sync::Arc::make_mut(&mut self.tail_entries).entries_mut();
        for (target, entries) in other.tail_entries.entries() {
            let merged = tail_entries.entry(*target).or_default();
            merged.extend(entries.iter().copied());
            merged.sort_unstable();
            merged.dedup();
        }
    }

    /// Makes every recursive edge accept every outward component yield.
    pub(in crate::compiler::native_ir) fn refresh_recursive_component_contract(
        &mut self,
        functions: &[usize],
    ) -> Vec<(u64, usize)> {
        let by_id = self
            .continuations
            .iter()
            .map(|continuation| (continuation.id, continuation.params.len()))
            .collect::<HashMap<_, _>>();
        let entries = self
            .entries
            .iter()
            .filter_map(|id| by_id.get(id).map(|count| (*id, *count)))
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return entries;
        }
        let tail_entries = std::sync::Arc::make_mut(&mut self.tail_entries).entries_mut();
        for function in functions {
            tail_entries.insert(*function, entries.clone());
        }
        let functions = functions.iter().copied().collect::<HashSet<_>>();
        for continuation in std::sync::Arc::make_mut(&mut self.continuations) {
            refresh_recursive_call_contracts(&mut continuation.body, &functions, &entries);
        }
        entries
    }
}

/// Monotonically combines resume tables from two generations of one stable
/// continuation body.
fn merge_expr_contracts(existing: &mut NativeExpr, other: &NativeExpr) {
    match (existing, other) {
        (
            NativeExpr::CallThen {
                function: existing_function,
                args: existing_args,
                resumes: existing_resumes,
                values: existing_values,
                ..
            },
            NativeExpr::CallThen {
                function: other_function,
                args: other_args,
                resumes: other_resumes,
                values: other_values,
                ..
            },
        ) if existing_function == other_function => {
            for resume in other_resumes {
                if !existing_resumes.iter().any(|existing| {
                    existing.callee_continuation_id == resume.callee_continuation_id
                }) {
                    existing_resumes.push(*resume);
                }
            }
            merge_expr_slices(existing_args, other_args);
            merge_expr_slices(existing_values, other_values);
        }
        (
            NativeExpr::InvokeClosureThen {
                callee: existing_callee,
                args: existing_args,
                resumes: existing_resumes,
                values: existing_values,
                ..
            },
            NativeExpr::InvokeClosureThen {
                callee: other_callee,
                args: other_args,
                resumes: other_resumes,
                values: other_values,
                ..
            },
        ) => {
            for resume in other_resumes {
                if !existing_resumes.iter().any(|existing| {
                    existing.callee_export_id == resume.callee_export_id
                        && existing.callee_continuation_id == resume.callee_continuation_id
                }) {
                    existing_resumes.push(*resume);
                }
            }
            merge_expr_contracts(existing_callee, other_callee);
            merge_expr_slices(existing_args, other_args);
            merge_expr_slices(existing_values, other_values);
        }
        (
            NativeExpr::ManagedOperation { args: existing, .. }
            | NativeExpr::Call { args: existing, .. }
            | NativeExpr::TailCall { args: existing, .. }
            | NativeExpr::ContinuationTailCall { args: existing, .. },
            NativeExpr::ManagedOperation { args: other, .. }
            | NativeExpr::Call { args: other, .. }
            | NativeExpr::TailCall { args: other, .. }
            | NativeExpr::ContinuationTailCall { args: other, .. },
        ) => merge_expr_slices(existing, other),
        (
            NativeExpr::MakeClosure {
                captures: existing, ..
            },
            NativeExpr::MakeClosure {
                captures: other, ..
            },
        )
        | (
            NativeExpr::Construct {
                fields: existing, ..
            },
            NativeExpr::Construct { fields: other, .. },
        ) => merge_expr_slices(existing, other),
        (
            NativeExpr::InvokeClosure {
                callee: existing_callee,
                args: existing_args,
                ..
            },
            NativeExpr::InvokeClosure {
                callee: other_callee,
                args: other_args,
                ..
            },
        ) => {
            merge_expr_contracts(existing_callee, other_callee);
            merge_expr_slices(existing_args, other_args);
        }
        (
            NativeExpr::Suspend {
                arguments: existing_arguments,
                values: existing_values,
                ..
            },
            NativeExpr::Suspend {
                arguments: other_arguments,
                values: other_values,
                ..
            },
        ) => {
            merge_expr_slices(existing_arguments, other_arguments);
            merge_expr_slices(existing_values, other_values);
        }
        (NativeExpr::Neg(existing), NativeExpr::Neg(other))
        | (NativeExpr::FloatNeg(existing), NativeExpr::FloatNeg(other))
        | (NativeExpr::FloatFloor(existing), NativeExpr::FloatFloor(other))
        | (NativeExpr::FloatCeil(existing), NativeExpr::FloatCeil(other))
        | (NativeExpr::Reraise(existing), NativeExpr::Reraise(other))
        | (NativeExpr::IntToFloat(existing), NativeExpr::IntToFloat(other))
        | (NativeExpr::Not(existing), NativeExpr::Not(other)) => {
            merge_expr_contracts(existing, other);
        }
        (
            NativeExpr::Binary {
                left: existing_left,
                right: existing_right,
                ..
            },
            NativeExpr::Binary {
                left: other_left,
                right: other_right,
                ..
            },
        ) => {
            merge_expr_contracts(existing_left, other_left);
            merge_expr_contracts(existing_right, other_right);
        }
        (
            NativeExpr::Let {
                bindings: existing_bindings,
                body: existing_body,
            },
            NativeExpr::Let {
                bindings: other_bindings,
                body: other_body,
            },
        ) => {
            merge_expr_slices(existing_bindings, other_bindings);
            merge_expr_contracts(existing_body, other_body);
        }
        (NativeExpr::If { clauses: existing }, NativeExpr::If { clauses: other }) => {
            for ((existing_condition, existing_body), (other_condition, other_body)) in
                existing.iter_mut().zip(other)
            {
                merge_expr_contracts(existing_condition, other_condition);
                merge_expr_contracts(existing_body, other_body);
            }
        }
        (
            NativeExpr::Try {
                protected: existing_protected,
                success: existing_success,
                failure: existing_failure,
                cleanup: existing_cleanup,
            },
            NativeExpr::Try {
                protected: other_protected,
                success: other_success,
                failure: other_failure,
                cleanup: other_cleanup,
            },
        ) => {
            merge_expr_contracts(existing_protected, other_protected);
            merge_expr_contracts(existing_success, other_success);
            merge_expr_contracts(existing_failure, other_failure);
            merge_expr_slices(existing_cleanup, other_cleanup);
        }
        _ => {}
    }
}

fn merge_expr_slices(existing: &mut [NativeExpr], other: &[NativeExpr]) {
    for (existing, other) in existing.iter_mut().zip(other) {
        merge_expr_contracts(existing, other);
    }
}

/// Refreshes every recursive target in one expression traversal.
pub(in crate::compiler::native_ir) fn refresh_recursive_call_contracts(
    expr: &mut NativeExpr,
    functions: &HashSet<usize>,
    entries: &[(u64, usize)],
) {
    if let NativeExpr::CallThen {
        function: target,
        resumes,
        completion_continuation_id,
        values,
        ..
    } = expr
    {
        // Preserve forwarding only when the existing contract proves it.
        // Non-tail recursive calls retain their caller-owned completion frame,
        // including zero-capture frames with a nontrivial result consumer.
        let forwards = values.is_empty()
            && !resumes.is_empty()
            && resumes
                .iter()
                .all(|resume| resume.continuation_id == resume.callee_continuation_id);
        if functions.contains(target) {
            for (callee_continuation_id, callee_capture_count) in entries {
                if resumes
                    .iter()
                    .any(|resume| resume.callee_continuation_id == *callee_continuation_id)
                {
                    continue;
                }
                resumes.push(crate::compiler::native_ir::NativeCallResume {
                    callee_continuation_id: *callee_continuation_id,
                    callee_capture_count: *callee_capture_count,
                    continuation_id: if forwards {
                        *callee_continuation_id
                    } else {
                        *completion_continuation_id
                    },
                    caller_value_start: 0,
                });
            }
        }
    }
    match expr {
        NativeExpr::ManagedOperation { args, .. }
        | NativeExpr::Call { args, .. }
        | NativeExpr::TailCall { args, .. }
        | NativeExpr::ContinuationTailCall { args, .. } => {
            for arg in args {
                refresh_recursive_call_contracts(arg, functions, entries);
            }
        }
        NativeExpr::MakeClosure { captures, .. } => {
            for capture in captures {
                refresh_recursive_call_contracts(capture, functions, entries);
            }
        }
        NativeExpr::Construct { fields, .. } => {
            for field in fields {
                refresh_recursive_call_contracts(field, functions, entries);
            }
        }
        NativeExpr::InvokeClosure { callee, args, .. } => {
            refresh_recursive_call_contracts(callee, functions, entries);
            for arg in args {
                refresh_recursive_call_contracts(arg, functions, entries);
            }
        }
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            values,
            ..
        } => {
            refresh_recursive_call_contracts(callee, functions, entries);
            for value in args.iter_mut().chain(values) {
                refresh_recursive_call_contracts(value, functions, entries);
            }
        }
        NativeExpr::CallThen { args, values, .. }
        | NativeExpr::Suspend {
            arguments: args,
            values,
            ..
        } => {
            for value in args.iter_mut().chain(values) {
                refresh_recursive_call_contracts(value, functions, entries);
            }
        }
        NativeExpr::Neg(value)
        | NativeExpr::FloatNeg(value)
        | NativeExpr::FloatFloor(value)
        | NativeExpr::FloatCeil(value)
        | NativeExpr::Reraise(value)
        | NativeExpr::IntToFloat(value)
        | NativeExpr::Not(value) => refresh_recursive_call_contracts(value, functions, entries),
        NativeExpr::Binary { left, right, .. } => {
            refresh_recursive_call_contracts(left, functions, entries);
            refresh_recursive_call_contracts(right, functions, entries);
        }
        NativeExpr::Let { bindings, body } => {
            for binding in bindings {
                refresh_recursive_call_contracts(binding, functions, entries);
            }
            refresh_recursive_call_contracts(body, functions, entries);
        }
        NativeExpr::If { clauses } => {
            for (condition, body) in clauses {
                refresh_recursive_call_contracts(condition, functions, entries);
                refresh_recursive_call_contracts(body, functions, entries);
            }
        }
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => {
            refresh_recursive_call_contracts(protected, functions, entries);
            refresh_recursive_call_contracts(success, functions, entries);
            refresh_recursive_call_contracts(failure, functions, entries);
            for value in cleanup {
                refresh_recursive_call_contracts(value, functions, entries);
            }
        }
        NativeExpr::Unit
        | NativeExpr::Int(_)
        | NativeExpr::Float(_)
        | NativeExpr::Bool(_)
        | NativeExpr::AtomLiteral(_)
        | NativeExpr::ManagedLiteral { .. }
        | NativeExpr::Param(_) => {}
    }
}

type DirectEntries = Vec<(u64, Option<usize>)>;
type DynamicEntries = Vec<(u64, u64, usize)>;

/// Closure only changes resume tables. The converged entry shapes remain
/// valid through emission, so keep those facts without retaining a second
/// owner of every continuation body.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct CallContracts {
    direct: HashMap<usize, DirectEntries>,
    dynamic: HashMap<DynamicCallSignature, DynamicEntries>,
    pub(in crate::compiler::native_ir) destinations: HashMap<u64, usize>,
}

impl CallContracts {
    pub(in crate::compiler::native_ir) fn new(
        profiles: &HashMap<usize, ComposedCallProfile>,
        dynamic: &DynamicCallProfiles,
    ) -> Self {
        let mut contracts = Self::default();
        for (&function, profile) in profiles {
            // Missing entries are diagnosed at the call site. A destination
            // in another profile cannot supply a missing callee body.
            let mut counts = HashMap::with_capacity(profile.continuations.len());
            for node in profile.continuations.iter() {
                counts.insert(node.id, node.params.len());
                contracts.destinations.insert(node.id, node.params.len());
            }
            let entries = profile
                .entries
                .iter()
                .map(|&id| (id, counts.get(&id).copied()))
                .collect();
            contracts.direct.insert(function, entries);
        }
        for (signature, targets) in dynamic {
            let entries = contracts.dynamic.entry(signature.clone()).or_default();
            for target in targets {
                let mut counts = HashMap::with_capacity(target.profile.continuations.len());
                for node in target.profile.continuations.iter() {
                    counts.entry(node.id).or_insert(node.params.len());
                }
                for &id in target.profile.entries.iter() {
                    if let Some(&count) = counts.get(&id) {
                        entries.push((target.export_id, id, count));
                    }
                }
            }
        }
        contracts
    }
}

/// Closes ordinary direct and indirect call resume tables over final fixed-point profiles.
///
/// Every outward yield of an ordinary call resumes the same caller-owned
/// completion frame. Profile discovery can add callee entries after a caller
/// body was lowered; this final monotone pass adds those identities without
/// rebuilding the already interned caller continuation.
pub(in crate::compiler::native_ir) fn close_call_contracts(
    expr: &mut NativeExpr,
    contracts: &CallContracts,
) {
    if let NativeExpr::CallThen {
        function,
        resumes,
        completion_continuation_id,
        values,
        ..
    } = expr
    {
        if let Some(entries) = contracts.direct.get(function) {
            let uniform_route = resumes.first().and_then(|first| {
                resumes
                    .iter()
                    .all(|resume| {
                        resume.continuation_id == first.continuation_id
                            && resume.caller_value_start == first.caller_value_start
                    })
                    .then_some((first.continuation_id, first.caller_value_start))
            });
            let route = uniform_route.unwrap_or((*completion_continuation_id, 0));
            if resumes.is_empty() || uniform_route.is_some() {
                let mut known = resumes
                    .iter()
                    .map(|resume| resume.callee_continuation_id)
                    .collect::<HashSet<_>>();
                for &(entry, count) in entries {
                    let Some(capture_count) = count else { continue };
                    if known.insert(entry) {
                        resumes.push(crate::compiler::native_ir::NativeCallResume {
                            callee_continuation_id: entry,
                            callee_capture_count: capture_count,
                            continuation_id: route.0,
                            caller_value_start: route.1.min(values.len()),
                        });
                    }
                }
            }
        }
    }
    if let NativeExpr::InvokeClosureThen {
        parameter_types,
        result_type,
        resumes,
        completion_continuation_id,
        ..
    } = expr
    {
        let signature = DynamicCallSignature {
            parameters: parameter_types.clone(),
            result: *result_type,
        };
        if let Some(entries) = contracts.dynamic.get(&signature) {
            let mut known = resumes
                .iter()
                .map(|resume| (resume.callee_export_id, resume.callee_continuation_id))
                .collect::<HashSet<_>>();
            for &(export, entry, count) in entries {
                if known.insert((export, entry)) {
                    resumes.push(super::super::NativeDynamicCallResume {
                        callee_export_id: export,
                        callee_continuation_id: entry,
                        callee_capture_count: count,
                        continuation_id: *completion_continuation_id,
                        caller_value_start: 0,
                    });
                }
            }
            resumes.sort_by_key(|resume| (resume.callee_export_id, resume.callee_continuation_id));
        }
    }
    match expr {
        NativeExpr::ManagedOperation { args, .. }
        | NativeExpr::Call { args, .. }
        | NativeExpr::TailCall { args, .. }
        | NativeExpr::ContinuationTailCall { args, .. } => {
            for arg in args {
                close_call_contracts(arg, contracts);
            }
        }
        NativeExpr::MakeClosure { captures, .. } => {
            for capture in captures {
                close_call_contracts(capture, contracts);
            }
        }
        NativeExpr::Construct { fields, .. } => {
            for field in fields {
                close_call_contracts(field, contracts);
            }
        }
        NativeExpr::InvokeClosure { callee, args, .. } => {
            close_call_contracts(callee, contracts);
            for arg in args {
                close_call_contracts(arg, contracts);
            }
        }
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            values,
            ..
        } => {
            close_call_contracts(callee, contracts);
            for value in args.iter_mut().chain(values) {
                close_call_contracts(value, contracts);
            }
        }
        NativeExpr::CallThen { args, values, .. }
        | NativeExpr::Suspend {
            arguments: args,
            values,
            ..
        } => {
            for value in args.iter_mut().chain(values) {
                close_call_contracts(value, contracts);
            }
        }
        NativeExpr::Neg(value)
        | NativeExpr::FloatNeg(value)
        | NativeExpr::FloatFloor(value)
        | NativeExpr::FloatCeil(value)
        | NativeExpr::Reraise(value)
        | NativeExpr::IntToFloat(value)
        | NativeExpr::Not(value) => close_call_contracts(value, contracts),
        NativeExpr::Binary { left, right, .. } => {
            close_call_contracts(left, contracts);
            close_call_contracts(right, contracts);
        }
        NativeExpr::Let { bindings, body } => {
            for binding in bindings {
                close_call_contracts(binding, contracts);
            }
            close_call_contracts(body, contracts);
        }
        NativeExpr::If { clauses } => {
            for (condition, body) in clauses {
                close_call_contracts(condition, contracts);
                close_call_contracts(body, contracts);
            }
        }
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => {
            close_call_contracts(protected, contracts);
            close_call_contracts(success, contracts);
            close_call_contracts(failure, contracts);
            for value in cleanup {
                close_call_contracts(value, contracts);
            }
        }
        NativeExpr::Unit
        | NativeExpr::Int(_)
        | NativeExpr::Float(_)
        | NativeExpr::Bool(_)
        | NativeExpr::AtomLiteral(_)
        | NativeExpr::ManagedLiteral { .. }
        | NativeExpr::Param(_) => {}
    }
}

/// Proves that every direct composed call accepts its callee's full contract.
#[cfg(test)]
pub(in crate::compiler::native_ir) fn validate_call_then_contracts(
    body: &NativeExpr,
    profiles: &HashMap<usize, ComposedCallProfile>,
    function_labels: &HashMap<usize, String>,
) -> super::super::NativeIrResult<()> {
    let contracts = CallContracts::new(profiles, &HashMap::new());
    validate_call_then_contracts_with_destinations(body, &contracts, function_labels)
}

/// Validates one emitted body against the complete application continuation
/// table.
///
/// A top-level test or command can own local wrappers without itself exposing a
/// reusable suspension profile. Its `CallThen` destinations are therefore
/// present in the emitted module, but intentionally absent from `profiles`.
/// Final application admission supplies those local destinations here while
/// still using profiles to validate every callee entry contract.
pub(in crate::compiler::native_ir) fn validate_call_then_contracts_with_destinations(
    body: &NativeExpr,
    contracts: &CallContracts,
    function_labels: &HashMap<usize, String>,
) -> super::super::NativeIrResult<()> {
    let mut failure = None;
    walk_native_expr(body, &mut |expr| {
        if failure.is_some() {
            return;
        }
        let NativeExpr::CallThen {
            function,
            resumes,
            values,
            ..
        } = expr
        else {
            return;
        };
        let label = function_labels.get(function).map_or("", String::as_str);
        let Some(entries) = contracts.direct.get(function) else {
            failure = Some(format!(
                "call-then target {function} ({label}) has no converged suspension profile"
            ));
            return;
        };
        // Keep the first route for each entry, as in source-order lookup.
        // Validate every destination below, including additional routes.
        let mut by_entry = HashMap::with_capacity(resumes.len());
        for resume in resumes {
            by_entry
                .entry(resume.callee_continuation_id)
                .or_insert(resume);
        }
        for (entry, count) in entries {
            let Some(expected_capture_count) = count else {
                failure = Some(format!(
                    "callee {function} ({label}) advertises continuation {entry} without a body"
                ));
                return;
            };
            match by_entry.get(entry) {
                Some(resume) if resume.callee_capture_count == *expected_capture_count => {}
                Some(resume) => {
                    failure = Some(format!(
                        "call-then target {function} ({label}) continuation {entry} expects {expected_capture_count} captures but records {}",
                        resume.callee_capture_count
                    ));
                    return;
                }
                None => {
                    failure = Some(format!(
                        "call-then target {function} ({label}) omits continuation {entry} with {expected_capture_count} captures"
                    ));
                    return;
                }
            }
        }
        for resume in resumes {
            // A tail-recursive reduction edge forwards the callee-owned
            // parked frame under its existing identity. It does not create a
            // caller completion frame and therefore retains the callee's
            // capture shape verbatim.
            if resume.continuation_id == resume.callee_continuation_id {
                match contracts.destinations.get(&resume.continuation_id) {
                    Some(actual) if *actual == resume.callee_capture_count => continue,
                    Some(actual) => {
                        failure = Some(format!(
                            "call-then target {function} ({label}) forwards callee continuation {} with {} captures to the same identity with {actual} parameters",
                            resume.callee_continuation_id, resume.callee_capture_count
                        ));
                        return;
                    }
                    None => {
                        failure = Some(format!(
                            "call-then target {function} ({label}) forwards callee continuation {} to an absent identity",
                            resume.callee_continuation_id
                        ));
                        return;
                    }
                }
            }
            if resume.caller_value_start > values.len() {
                failure = Some(format!(
                    "call-then target {function} ({label}) caller value offset {} exceeds frame width {}",
                    resume.caller_value_start,
                    values.len()
                ));
                return;
            }
            let appended_value_count = values.len().saturating_sub(resume.caller_value_start);
            // The destination is a VM-owned completion frame: caller
            // captures followed by the callee result.  Callee captures remain
            // owned by the original continuation and are not flattened into
            // the destination signature.
            let expected_destination_count = appended_value_count.saturating_add(1);
            match contracts.destinations.get(&resume.continuation_id) {
                Some(actual) if *actual == expected_destination_count => {}
                Some(actual) => {
                    failure = Some(format!(
                        "call-then target {function} ({label}) maps callee continuation {} with {} captures to completion {} with {actual} parameters, but {} caller values plus the result require {expected_destination_count}",
                        resume.callee_continuation_id,
                        resume.callee_capture_count,
                        resume.continuation_id,
                        appended_value_count
                    ));
                    return;
                }
                None => {
                    failure = Some(format!(
                        "call-then target {function} ({label}) maps callee continuation {} to absent continuation {}",
                        resume.callee_continuation_id, resume.continuation_id
                    ));
                    return;
                }
            }
        }
    });
    failure.map_or(Ok(()), |error| Err(error.into()))
}
