//! Close converged continuation contracts and assemble modules in source order.

use super::support::{profile_widths, widest_profile_labels};
use super::*;
use crate::compiler::native_ir::{
    call_composition::DynamicCallProfiles, ComposedCallProfile, NativeFunction, NativeIrError,
};

type ModuleOutput = (Option<NativeModule>, Vec<NativeFunction>, Vec<u64>);

pub(super) fn emit_modules(
    cores: &[&CoreModule],
    lower_core: impl Fn(usize) -> Result<ModuleOutput, NativeIrError> + Sync,
) -> Result<(Vec<NativeModule>, Vec<NativeFunction>), NativeIrError> {
    let workers = crate::compiler_workers::limit(cores.len(), 16);
    let chunk_size = cores.len().max(1).div_ceil(workers);
    let chunk_results = std::thread::scope(|scope| {
        let workers = (0..cores.len())
            .step_by(chunk_size)
            .enumerate()
            .map(|(worker_index, start)| {
                let end = (start + chunk_size).min(cores.len());
                let lower_core = &lower_core;
                crate::compiler_workers::spawn_scoped(
                    scope,
                    format!("terlc-native-emit-{worker_index}"),
                    move || {
                        let mut outputs = Vec::with_capacity(end - start);
                        for core_index in start..end {
                            outputs.push((core_index, lower_core(core_index)?));
                        }
                        Ok::<_, NativeIrError>(outputs)
                    },
                )
                .map_err(|error| format!("error[native_ir.worker_start]: {error}"))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok::<_, String>(
            workers
                .into_iter()
                .map(|handle| handle.join())
                .collect::<Vec<_>>(),
        )
    })
    .map_err(NativeIrError::from)?;
    let mut export_ids = HashSet::new();
    let mut modules = Vec::new();
    let mut lifted_functions = Vec::new();
    for chunk_result in chunk_results {
        let outputs = match chunk_result {
            Ok(Ok(outputs)) => outputs,
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err(
                    "error[native_ir.application_emission_worker_panic]: native module emission worker panicked"
                        .to_string()
                        .into(),
                )
            }
        };
        for (core_index, (module, mut local_lifted, local_export_ids)) in outputs {
            module_assembly::merge_export_ids(
                &mut export_ids,
                local_export_ids,
                &cores[core_index].module,
            )?;
            lifted_functions.append(&mut local_lifted);
            if let Some(module) = module {
                modules.push(module);
            }
        }
    }
    Ok((modules, lifted_functions))
}

pub(super) fn record_attempts(attempts: Vec<AtomicUsize>, reuse: Option<&FunctionReuse>) {
    let candidates = attempts.len();
    let mut lowered = 0;
    let mut calls = 0;
    for count in attempts.into_iter().map(AtomicUsize::into_inner) {
        lowered += usize::from(count != 0);
        calls += count;
    }
    if let Some(cache) = reuse {
        let _ = cache.work.set((candidates, lowered, calls));
    } else if crate::compiler_timings::native_enabled() {
        eprintln!("terlc native-aot: candidate-lowering: candidates={candidates} lowered={lowered} attempts={calls}");
    }
}

pub(super) fn close_profiles(
    call_profiles: &mut HashMap<usize, ComposedCallProfile>,
    dynamic_call_profiles: &DynamicCallProfiles,
    profile_lowerings: &mut HashMap<usize, CachedProfileLowering>,
) {
    let final_profiles = call_profiles.clone();
    for profile in call_profiles.values_mut() {
        for continuation in std::sync::Arc::make_mut(&mut profile.continuations) {
            crate::compiler::native_ir::call_composition::close_call_contracts(
                &mut continuation.body,
                &final_profiles,
                dynamic_call_profiles,
            );
        }
    }
    for (native, continuations, _, _) in profile_lowerings.values_mut() {
        crate::compiler::native_ir::call_composition::close_call_contracts(
            &mut native.body,
            &final_profiles,
            dynamic_call_profiles,
        );
        for continuation in continuations {
            crate::compiler::native_ir::call_composition::close_call_contracts(
                &mut continuation.body,
                &final_profiles,
                dynamic_call_profiles,
            );
        }
    }
}

pub(super) fn active_suspensions(
    initial: &HashSet<usize>,
    opaque_dynamic_boundaries: &HashSet<usize>,
    referenced_dynamic_targets: &HashSet<u64>,
    candidates: &[Candidate<'_>],
) -> HashSet<usize> {
    let mut suspending = initial.clone();
    // A public entry can also be passed as a value inside this image. Its
    // indirect callers need a composed profile even without a direct call.
    suspending.retain(|index| {
        if !opaque_dynamic_boundaries.contains(index) {
            return true;
        }
        let candidate = &candidates[*index];
        referenced_dynamic_targets.contains(&crate::compiler::native_ir::stable_export_id(
            &candidate.core.module,
            &candidate.function.name,
            candidate.function.arity,
        ))
    });
    suspending
}

pub(super) fn trace_phase(
    started: Instant,
    phase: usize,
    phase_lowered: usize,
    phase_cache_hits: usize,
    call_profiles: &HashMap<usize, ComposedCallProfile>,
    native_function_labels: &HashMap<usize, String>,
    converged: bool,
) {
    if converged {
        let (total, maximum) = profile_widths(call_profiles);
        trace_native_aot(
                started,
                "profiles-converged",
                format_args!(
                    "phase={phase} profiles={} total-continuations={total} maximum-width={maximum} lowered={phase_lowered} cache-hits={phase_cache_hits} widest=[{}]",
                    call_profiles.len(),
                    widest_profile_labels(call_profiles, native_function_labels)
                ),
            );
        return;
    }
    let (total, maximum) = profile_widths(call_profiles);
    trace_native_aot(
            started,
            "profile-phase",
            format_args!(
                "phase={phase} profiles={} total-continuations={total} maximum-width={maximum} lowered={phase_lowered} cache-hits={phase_cache_hits}",
                call_profiles.len()
            ),
        );
}

pub(super) fn trace_emitted(started: Instant, candidate: &Candidate<'_>, count: usize) {
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() && count >= 100 {
        trace_native_aot(
            started,
            "function-emitted",
            format_args!(
                "function={}.{}:{} continuations={}",
                candidate.core.module, candidate.function.name, candidate.function.arity, count
            ),
        );
    }
}
