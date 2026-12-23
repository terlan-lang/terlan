use std::collections::HashMap;
use std::time::Instant;

use super::super::super::{
    call_composition::{DynamicCallProfiles, DynamicCallSignature},
    ComposedCallProfile, NativeContinuation, NativeExpr,
};

/// Uses one profile rule for ordinary functions and lifted closure targets.
/// An empty profile requires positive evidence, including through lexical scopes.
pub(super) fn callable_profile(
    body: &NativeExpr,
    continuations: &[NativeContinuation],
    profiles: &HashMap<usize, ComposedCallProfile>,
    dynamic: &DynamicCallProfiles,
    suspending: &std::collections::HashSet<usize>,
) -> Option<ComposedCallProfile> {
    ComposedCallProfile::with_dynamic_targets(body, continuations, profiles, dynamic)
        .or_else(|| forwarded_dynamic_profile(body, dynamic))
        .or_else(|| forwarded_named_profile(body, profiles, dynamic, suspending))
        .or_else(|| {
            super::super::super::call_composition::is_non_suspending_with_profiles(
                body, suspending, profiles, dynamic,
            )
            .then(ComposedCallProfile::pure)
        })
}

/// A lexical prefix may construct callbacks before forwarding a tail call.
/// Preserve the target's completion-only profile only when evaluating that
/// prefix and the call arguments cannot itself suspend.
fn forwarded_named_profile(
    body: &NativeExpr,
    profiles: &HashMap<usize, ComposedCallProfile>,
    dynamic: &DynamicCallProfiles,
    suspending: &std::collections::HashSet<usize>,
) -> Option<ComposedCallProfile> {
    let pure = |value: &NativeExpr| {
        super::super::super::call_composition::is_non_suspending_with_profiles(
            value, suspending, profiles, dynamic,
        )
    };
    match body {
        NativeExpr::TailCall {
            function,
            args,
            yield_continuation_id: None,
        } if args.iter().all(pure) => profiles.get(function).cloned(),
        NativeExpr::Let { bindings, body } if bindings.iter().all(pure) => {
            forwarded_named_profile(body, profiles, dynamic, suspending)
        }
        _ => None,
    }
}

pub(super) fn trace_native_aot(started: Instant, phase: &str, detail: impl std::fmt::Display) {
    let verbose = std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some();
    let profile = std::env::var_os("TERLAN_NATIVE_AOT_PROFILE_TRACE").is_some();
    // Keep aggregate phase timings available with normal cache reuse. The
    // detailed trace modes deliberately force fresh lowering.
    let summary = matches!(
        phase,
        "analysis"
            | "profile-order"
            | "module-environments"
            | "environment-keys"
            | "recursive-profile-seeds"
            | "dynamic-profile-seeds"
            | "profile-phase"
            | "profiles-converged"
            | "profile-contracts-start"
            | "profile-contracts-complete"
            | "continuations-shared"
    ) && crate::compiler_timings::native_enabled();
    if summary || verbose || (profile && !matches!(phase, "profile-gap-uncomposed" | "profile-gap"))
    {
        eprintln!(
            "terlc native-aot: {phase}: elapsed={}ms {detail}",
            started.elapsed().as_millis()
        );
    }
}

pub(super) fn profile_widths(profiles: &HashMap<usize, ComposedCallProfile>) -> (usize, usize) {
    profiles.values().fold((0, 0), |(total, maximum), profile| {
        (
            total.saturating_add(profile.continuations.len()),
            maximum.max(profile.continuations.len()),
        )
    })
}

pub(super) fn widest_profile_labels(
    profiles: &HashMap<usize, ComposedCallProfile>,
    labels: &HashMap<usize, String>,
) -> String {
    let mut widths = profiles
        .iter()
        .map(|(owner, profile)| {
            (
                profile.continuations.len(),
                labels
                    .get(owner)
                    .cloned()
                    .unwrap_or_else(|| owner.to_string()),
            )
        })
        .collect::<Vec<_>>();
    widths.sort_by(|left, right| right.cmp(left));
    widths
        .into_iter()
        .take(12)
        .map(|(width, label)| format!("{label}={width}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Resolves a tail dynamic call to the merged profile of its closed-world
/// compatible targets. Pure targets intentionally produce an empty profile.
pub(super) fn forwarded_dynamic_profile(
    body: &NativeExpr,
    profiles: &DynamicCallProfiles,
) -> Option<ComposedCallProfile> {
    let (parameters, result) = match body {
        NativeExpr::InvokeClosure {
            parameter_types,
            result_type,
            ..
        }
        | NativeExpr::InvokeClosureThen {
            parameter_types,
            result_type,
            ..
        } => (parameter_types, *result_type),
        NativeExpr::Let { body, .. } => return forwarded_dynamic_profile(body, profiles),
        _ => return None,
    };
    let targets = profiles.get(&DynamicCallSignature {
        parameters: parameters.clone(),
        result,
    })?;
    let mut targets = targets.iter();
    let mut merged = targets.next()?.profile.clone();
    for target in targets {
        merged.merge_recursive_component_profile(&target.profile);
    }
    Some(merged)
}
