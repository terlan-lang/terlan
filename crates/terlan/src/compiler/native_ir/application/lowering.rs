#[path = "lowering/candidate_analysis.rs"]
mod candidate_analysis;

#[path = "lowering/profile_inputs.rs"]
mod profile_inputs;
#[path = "lowering/profile_validation.rs"]
mod profile_validation;

use super::super::call_composition::{walk_native_expr, CallContracts};
use super::super::model::NativeExpr;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

#[path = "lowering/module_assembly.rs"]
mod module_assembly;
#[path = "lowering/support.rs"]
mod support;
use module_assembly::{
    assemble_native_module, finalize_native_application, ApplicationFinalizationContext,
    ModuleAssemblyContext,
};
use profile_inputs::{profile_input_snapshot, CachedProfileLowering};
use support::{callable_profile, trace_native_aot};
#[path = "lowering/emission.rs"]
mod emission;

#[path = "lowering/profile_order.rs"]
mod profile_order;
pub(super) use profile_order::ProfileDependencies;

pub(super) struct ProfileContext<'a> {
    pub(super) callbacks: dynamic_targets::CallbackFlow,
    pub(super) recursion: &'a CandidateRecursion,
    pub(super) immediate: ImmediateCalls,
    pub(super) suspending: &'a HashSet<usize>,
    pub(super) composable: HashSet<usize>,
    pub(super) dependencies: ProfileDependencies,
}

pub(super) fn lower_selected_application(
    cores: &[&CoreModule],
    candidates: &[Candidate<'_>],
    selected: &[bool],
    constructor_layouts: &super::super::constructors::ApplicationLayouts,
    candidate_resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    profiles: ProfileContext<'_>,
    reuse: Option<&FunctionReuse>,
) -> Result<Vec<NativeModule>, super::super::NativeIrError> {
    let started = Instant::now();
    let atoms = application_atom_identities(cores);
    let profile_order = profiles.dependencies.order;
    let calls = profiles.dependencies.calls;
    let candidate_analysis::CandidateAnalysis {
        candidate_to_native,
        native_function_labels,
        opaque_dynamic_boundaries,
        profile_dependencies,
    } = candidate_analysis::analyze_candidates(candidates, selected, calls);
    let candidate_core_types = candidate_core_types(candidates);
    let mut callbacks = profiles.callbacks.finish(
        candidates,
        candidate_resolvers,
        profiles.immediate.reuse_scopes(),
    );
    let suspending = emission::active_suspensions(
        profiles.suspending,
        &opaque_dynamic_boundaries,
        &callbacks.referenced,
        candidates,
    );
    let suspending_native = suspending
        .iter()
        .filter_map(|candidate| candidate_to_native.get(candidate).copied())
        .collect::<HashSet<_>>();
    let suspending_targets =
        candidate_analysis::suspending_targets(&suspending, &candidate_to_native, candidates);
    let composable_candidates = if suspending.len() == profiles.suspending.len() {
        profiles.composable
    } else {
        profiles
            .immediate
            .composable_candidates(profiles.recursion, &suspending, &profile_order)
    };
    let scopes = profiles.immediate.into_reuse_scopes();
    trace_native_aot(
        started,
        "analysis",
        format_args!(
            "candidates={} suspending={} composable={}",
            candidate_to_native.len(),
            suspending.len(),
            composable_candidates.len()
        ),
    );
    let module_lowering_environments = module_lowering_environments(
        cores,
        candidate_resolvers,
        &candidate_to_native,
        candidates,
        constructor_layouts,
        &candidate_core_types,
        &suspending,
    )?;
    trace_native_aot(
        started,
        "module-environments",
        format_args!("modules={}", module_lowering_environments.len()),
    );
    let keys = reuse.and_then(|_| {
        function_reuse::environment_keys(
            &module_lowering_environments,
            constructor_layouts,
            &native_function_labels,
            &suspending_native,
        )
    });
    trace_native_aot(
        started,
        "environment-keys",
        format_args!("enabled={}", keys.is_some()),
    );
    let inputs = reuse.zip(keys.as_ref()).and_then(|(cache, keys)| {
        function_reuse::CandidateInput::bind_selected(cache, keys, candidates, selected, scopes)
    });
    let reuse_input = |native: usize| inputs.as_ref().map(|inputs| &inputs[native]);
    let mut suspension_hits = 0usize;
    // Both profile convergence and final emission can lower a candidate.
    // Count actual calls, including retries, against the same dense index.
    let attempts = (0..candidate_to_native.len())
        .map(|_| AtomicUsize::new(0))
        .collect::<Vec<_>>();
    let mut suspension_attempts = 0usize;
    let recursive_components = &profiles.recursion.components;
    let mut call_profiles = candidate_analysis::seed_recursive_profiles(
        candidates,
        recursive_components,
        &suspending,
        &composable_candidates,
        &candidate_to_native,
        constructor_layouts,
        started,
    );
    let recursive_seed_call_profiles = call_profiles.clone();
    let mut profile_generation = 0_u64;
    let mut call_profile_generations = call_profiles
        .keys()
        .map(|native| (*native, profile_generation))
        .collect::<HashMap<_, _>>();
    let mut call_profile_gaps = HashMap::new();
    let mut dynamic_call_profiles = dynamic_targets::seed_profiles(
        candidates,
        selected,
        constructor_layouts,
        &callbacks.referenced,
    );
    let mut dynamic_profile_generation = profile_generation;
    let mut dynamic_signature_generations = dynamic_call_profiles
        .all()
        .keys()
        .map(|signature| (signature.clone(), profile_generation))
        .collect::<HashMap<_, _>>();
    trace_native_aot(
        started,
        "dynamic-profile-seeds",
        format_args!("signatures={}", dynamic_call_profiles.all().len()),
    );
    let mut dynamic_profile_gaps = HashMap::new();
    let mut refined_recursive_profiles = HashSet::new();
    let mut profile_lowerings = HashMap::<usize, CachedProfileLowering>::new();
    let mut profile_input_snapshots = HashMap::new();
    let mut profile_dynamic_signatures =
        HashMap::<usize, Vec<super::super::call_composition::DynamicCallSignature>>::new();
    // Refresh synthetic recursive seeds and ordinary callers to a fixed point;
    // candidate order is not dependency order.
    let maximum_profile_phases = suspending
        .len()
        .saturating_add(callbacks.closure_factories.len())
        .saturating_add(4);
    let mut profile_digests = function_reuse::ProfileDigests::default();
    let mut profiles_converged = false;
    for phase in 0..maximum_profile_phases {
        let stable_generation = (phase >= 3).then_some(profile_generation);
        if phase == 2 {
            refined_recursive_profiles.clear();
        }
        let mut phase_refreshed = HashSet::new();
        let mut phase_lowered = 0_usize;
        let mut phase_cache_hits = 0_usize;
        loop {
            let mut progress = false;
            for (position, candidate_index) in profile_order.iter().copied().enumerate() {
                if position % 256 == 0 {
                    trace_native_aot(
                        started,
                        "profile-progress",
                        format_args!(
                            "phase={phase} position={position} candidate={candidate_index}"
                        ),
                    );
                }
                // Ordinary pure candidates have no continuation profile to
                // converge. A pure factory still produces lifted callbacks;
                // their profiles must exist before validating their callers.
                let pure_factory = !suspending.contains(&candidate_index);
                if pure_factory && !callbacks.closure_factories.contains(&candidate_index) {
                    continue;
                }
                let candidate = &candidates[candidate_index];
                let native_index = candidate_to_native[&candidate_index];
                let recursive_seed = recursive_seed_call_profiles.contains_key(&native_index);
                let skip = if pure_factory {
                    phase_refreshed.contains(&native_index)
                } else {
                    match phase {
                        0 => {
                            call_profiles.contains_key(&native_index)
                                && (!recursive_seed
                                    || refined_recursive_profiles.contains(&native_index))
                        }
                        1 => recursive_seed || phase_refreshed.contains(&native_index),
                        2 => !recursive_seed || refined_recursive_profiles.contains(&native_index),
                        3.. => phase_refreshed.contains(&native_index),
                    }
                };
                if skip {
                    continue;
                }
                let recursive_component_natives = recursive_seed
                    .then(|| recursive_components[candidate_index].as_deref())
                    .flatten()
                    .into_iter()
                    .flatten()
                    .filter_map(|member| candidate_to_native.get(member).copied())
                    .collect::<Vec<_>>();
                let (
                    identities,
                    function_types,
                    function_core_types,
                    callable_shapes,
                    suspending_names,
                ) = &module_lowering_environments[candidate.core.module.as_str()];
                let relevant_profiles = profile_inputs::relevant_profiles(
                    candidate_index,
                    &recursive_component_natives,
                    &profile_dependencies,
                );
                let input_snapshot = profile_input_snapshot(
                    &relevant_profiles,
                    profile_dynamic_signatures
                        .get(&native_index)
                        .map(Vec::as_slice),
                    &call_profiles,
                    &call_profile_generations,
                    dynamic_profile_generation,
                    &dynamic_signature_generations,
                );
                if profile_input_snapshots.get(&native_index) == Some(&input_snapshot)
                    && profile_lowerings.contains_key(&native_index)
                {
                    phase_cache_hits = phase_cache_hits.saturating_add(1);
                    phase_refreshed.insert(native_index);
                    continue;
                }
                let component_refresh = profile_inputs::RecursiveComponentRefresh {
                    candidates,
                    candidate_to_native: &candidate_to_native,
                    recursive_components,
                    referenced_dynamic_targets: &callbacks.referenced,
                    profile_dependencies: &profile_dependencies,
                    profile_dynamic_signatures: &profile_dynamic_signatures,
                    recursive_seed_call_profiles: &recursive_seed_call_profiles,
                    dynamic_profile_generation,
                    dynamic_signature_generations: &dynamic_signature_generations,
                    profile_lowerings: &mut profile_lowerings,
                    profile_input_snapshots: &mut profile_input_snapshots,
                    call_profiles: &mut call_profiles,
                    profile_generation: &mut profile_generation,
                    call_profile_generations: &mut call_profile_generations,
                    phase_refreshed: &mut phase_refreshed,
                    refined_recursive_profiles: &mut refined_recursive_profiles,
                }
                .apply(
                    recursive_seed,
                    candidate_index,
                    &recursive_component_natives,
                );
                if let Some(component_changed) = component_refresh {
                    progress |= component_changed;
                    continue;
                }
                let mut profile_ids = HashSet::new();
                let mut profile_lifted = Vec::new();
                let candidate_dynamic_profiles = dynamic_call_profiles
                    .restrict(callbacks.restriction(candidate_index).as_deref());
                let recursive_profile_inputs = profile_inputs::recursive_profile_inputs(
                    recursive_seed,
                    &recursive_component_natives,
                    &call_profiles,
                    &recursive_seed_call_profiles,
                );
                let profile_inputs = recursive_profile_inputs.as_ref().unwrap_or(&call_profiles);
                profile_input_snapshots.insert(native_index, input_snapshot);
                // Key indirect invocations on the current, restricted target set.
                // All hits still participate in profile convergence below.
                let branch = reuse_input(native_index)
                    .and_then(|input| {
                        input.profile_branch(|| match &candidate_dynamic_profiles {
                            std::borrow::Cow::Borrowed(all) => {
                                profile_digests.unrestricted(dynamic_profile_generation, all)
                            }
                            std::borrow::Cow::Owned(subset) => {
                                function_reuse::dynamic_digest(subset)
                            }
                        })
                    })
                    .and_then(|branch| {
                        branch.with_profiles(
                            &relevant_profiles,
                            profile_inputs,
                            &mut profile_digests,
                        )
                    });
                suspension_attempts += 1;
                let (mut native, mut continuations) = if let Some(hit) =
                    branch.as_ref().and_then(|b| b.restore_suspension())
                {
                    suspension_hits += 1;
                    call_profile_gaps.remove(&native_index);
                    profile_lifted = hit.2;
                    profile_ids.extend(hit.3);
                    (hit.0, hit.1)
                } else {
                    phase_lowered = phase_lowered.saturating_add(1);
                    attempts[native_index].fetch_add(1, Ordering::Relaxed);
                    let lowered = super::super::lower_native_function_with_callables(
                        &candidate.core.module,
                        candidate.function,
                        super::super::NativeFunctionLoweringEnvironment {
                            identities,
                            function_types,
                            function_core_types,
                            callable_shapes,
                            constructors: &constructor_layouts[&candidate.core.module],
                            suspending_functions: suspending_names,
                            call_profiles: profile_inputs,
                            dynamic_call_profiles: &candidate_dynamic_profiles,
                        },
                        super::super::NativeFunctionLoweringOutputs {
                            lifted_functions: &mut profile_lifted,
                            stable_ids: &mut profile_ids,
                        },
                    );
                    let (mut native, mut continuations) = match lowered {
                        Ok(lowered) => {
                            call_profile_gaps.remove(&native_index);
                            lowered
                        }
                        Err(error) => {
                            call_profile_gaps
                                .insert(native_index, format!("native lowering failed: {error}"));
                            if !recursive_seed {
                                if call_profiles.remove(&native_index).is_some() {
                                    profile_generation = profile_generation.saturating_add(1);
                                    call_profile_generations
                                        .insert(native_index, profile_generation);
                                    progress = true;
                                }
                                profile_lowerings.remove(&native_index);
                            }
                            phase_refreshed.insert(native_index);
                            continue;
                        }
                    };
                    super::super::continuation_sharing::intern_function_continuations(
                        &mut native.body,
                        &mut profile_lifted,
                        &mut continuations,
                    );
                    if let Some(branch) = branch {
                        if profile_ids.contains(&native.export_id) {
                            branch.record_suspension(
                                &native,
                                &continuations,
                                &profile_lifted,
                                &profile_ids,
                            );
                        }
                    }
                    (native, continuations)
                };
                let mut candidate_dynamic_signatures = Vec::new();
                let mut collect_dynamic_signature = |expr: &NativeExpr| {
                    let (parameters, result) = match expr {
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
                        _ => return,
                    };
                    let signature = super::super::call_composition::DynamicCallSignature {
                        parameters: parameters.clone(),
                        result,
                    };
                    if !candidate_dynamic_signatures.contains(&signature) {
                        candidate_dynamic_signatures.push(signature);
                    }
                };
                walk_native_expr(&native.body, &mut collect_dynamic_signature);
                for continuation in &continuations {
                    walk_native_expr(&continuation.body, &mut collect_dynamic_signature);
                }
                for lifted in &profile_lifted {
                    walk_native_expr(&lifted.body, &mut collect_dynamic_signature);
                }
                profile_dynamic_signatures.insert(native_index, candidate_dynamic_signatures);
                let lifted_profiles = profile_lifted
                    .iter()
                    .map(|lifted| {
                        callable_profile(
                            &lifted.body,
                            &continuations,
                            profile_inputs,
                            &candidate_dynamic_profiles,
                            &suspending_native,
                        )
                    })
                    .collect::<Vec<_>>();
                let native_profile = callable_profile(
                    &native.body,
                    &continuations,
                    profile_inputs,
                    &candidate_dynamic_profiles,
                    &suspending_native,
                );
                drop(candidate_dynamic_profiles);
                let mut dynamic_progress = false;
                for (lifted, profile) in profile_lifted.iter().zip(lifted_profiles) {
                    let profile = match profile {
                        Some(profile) => profile,
                        None => {
                            dynamic_profile_gaps.insert(
                                lifted.export_id,
                                super::super::call_composition::profile_gap_reason(
                                    &lifted.body,
                                    &continuations,
                                    profile_inputs,
                                    &native_function_labels,
                                    &call_profile_gaps,
                                ),
                            );
                            continue;
                        }
                    };
                    let signature = super::super::call_composition::DynamicCallSignature {
                        parameters: lifted.params[lifted.callable_captures.len()..].to_vec(),
                        result: lifted.return_type,
                    };
                    let merged = dynamic_call_profiles.merge(
                        &signature,
                        lifted.export_id,
                        || {
                            format!(
                                "{}.{}/{}",
                                lifted.source_module, lifted.source_function, lifted.source_arity
                            )
                        },
                        profile,
                    );
                    if merged {
                        profile_generation = profile_generation.saturating_add(1);
                        dynamic_profile_generation = profile_generation;
                        dynamic_signature_generations.insert(signature, profile_generation);
                        dynamic_progress = true;
                    }
                    dynamic_profile_gaps.remove(&lifted.export_id);
                }
                if pure_factory {
                    callbacks.observe_factory(
                        candidate_index,
                        &native.body,
                        &profile_lifted,
                        &dynamic_profile_gaps,
                    );
                    // Keep the real lowered callbacks, including their yield
                    // contracts, rather than manufacturing pure target seeds.
                    // Final emission reuses this converged lowering once.
                    profile_lowerings.insert(
                        native_index,
                        (native, continuations, profile_lifted, profile_ids),
                    );
                    profile_input_snapshots.insert(
                        native_index,
                        profile_input_snapshot(
                            &relevant_profiles,
                            profile_dynamic_signatures
                                .get(&native_index)
                                .map(Vec::as_slice),
                            &call_profiles,
                            &call_profile_generations,
                            dynamic_profile_generation,
                            &dynamic_signature_generations,
                        ),
                    );
                    phase_refreshed.insert(native_index);
                    progress |= dynamic_progress;
                    continue;
                }
                if !composable_candidates.contains(&candidate_index) {
                    let body = candidate
                        .function
                        .clauses
                        .first()
                        .and_then(|clause| clause.body.core_expr.as_ref());
                    let mut blocked = Vec::new();
                    if let Some(body) = body {
                        dynamic_targets::walk_calls(body, &mut |function, args| {
                            let identity = (function.to_string(), args.len());
                            let Some(target) =
                                candidate_resolvers[&candidate.core.module].get(&identity)
                            else {
                                return;
                            };
                            if suspending.contains(target)
                                && !composable_candidates.contains(target)
                            {
                                blocked.push(
                                    native_function_labels
                                        .get(&candidate_to_native[target])
                                        .cloned()
                                        .unwrap_or_else(|| format!("candidate {target}")),
                                );
                            }
                        });
                    }
                    blocked.sort();
                    blocked.dedup();
                    let reason = if blocked.is_empty() {
                        let composable_names = candidate_resolvers[&candidate.core.module]
                            .iter()
                            .filter(|(_, index)| composable_candidates.contains(*index))
                            .map(|(identity, _)| identity.clone())
                            .collect::<HashSet<_>>();
                        let admission_gap =
                            super::super::call_composition::composable_suspension_gap_reason(
                                body.expect("selected native candidate has a checked body"),
                                suspending_names,
                                &composable_names,
                            );
                        let native_operation = candidate.function.native_operation.is_some();
                        let direct_yield = body.is_some_and(super::super::contains_process_yield);
                        let recursive_reduction = profiles.recursion.tail_calls[candidate_index];
                        format!(
                            "{admission_gap}; suspension seeds: native_operation={native_operation}, direct_yield={direct_yield}, recursive_reduction={recursive_reduction}"
                        )
                    } else {
                        format!(
                            "candidate depends on non-composable suspension targets [{}]",
                            blocked.join(", ")
                        )
                    };
                    call_profile_gaps.insert(native_index, reason);
                    if !recursive_seed {
                        if call_profiles.remove(&native_index).is_some() {
                            profile_generation = profile_generation.saturating_add(1);
                            call_profile_generations.insert(native_index, profile_generation);
                            progress = true;
                        }
                        profile_lowerings.remove(&native_index);
                    }
                    phase_refreshed.insert(native_index);
                    progress |= dynamic_progress;
                    continue;
                }
                if super::super::has_uncomposed_suspending_call(&native.body, &suspending_native)
                    || continuations.iter().any(|continuation| {
                        super::super::has_uncomposed_suspending_call(
                            &continuation.body,
                            &suspending_native,
                        )
                    })
                {
                    let uncomposed_continuations = continuations
                        .iter()
                        .filter(|continuation| {
                            super::super::has_uncomposed_suspending_call(
                                &continuation.body,
                                &suspending_native,
                            )
                        })
                        .map(|continuation| format!("{}={:#?}", continuation.id, continuation.body))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let mut uncomposed_targets = Vec::new();
                    let mut record_target = |expr: &NativeExpr| {
                        let NativeExpr::Call { function, .. } = expr else {
                            return;
                        };
                        if suspending_native.contains(function) {
                            uncomposed_targets.push(
                                native_function_labels
                                    .get(function)
                                    .cloned()
                                    .unwrap_or_else(|| function.to_string()),
                            );
                        }
                    };
                    walk_native_expr(&native.body, &mut record_target);
                    for continuation in &continuations {
                        walk_native_expr(&continuation.body, &mut record_target);
                    }
                    uncomposed_targets.sort();
                    uncomposed_targets.dedup();
                    trace_native_aot(
                        started,
                        "profile-gap-uncomposed",
                        format_args!(
                            "function={} targets=[{}] body={:#?} uncomposed-continuations=[{}]",
                            native_function_labels
                                .get(&native_index)
                                .map(String::as_str)
                                .unwrap_or("<unknown>"),
                            uncomposed_targets.join(","),
                            native.body,
                            uncomposed_continuations
                        ),
                    );
                    call_profile_gaps.insert(
                        native_index,
                        "lowered body retains an uncomposed suspending call".to_string(),
                    );
                    if !recursive_seed {
                        if call_profiles.remove(&native_index).is_some() {
                            profile_generation = profile_generation.saturating_add(1);
                            call_profile_generations.insert(native_index, profile_generation);
                            progress = true;
                        }
                        profile_lowerings.remove(&native_index);
                    }
                    phase_refreshed.insert(native_index);
                    continue;
                }
                if let Some(mut profile) = native_profile {
                    call_profile_gaps.remove(&native_index);
                    if recursive_seed {
                        for member in &recursive_component_natives {
                            if let Some(seed) = recursive_seed_call_profiles.get(member) {
                                profile.merge_recursive_component_profile(seed);
                            }
                            if let Some(refined) = call_profiles.get(member) {
                                profile.merge_recursive_component_profile(refined);
                            }
                        }
                        let entries = profile
                            .refresh_recursive_component_contract(&recursive_component_natives);
                        let recursive_component_natives = recursive_component_natives
                            .iter()
                            .copied()
                            .collect::<HashSet<_>>();
                        super::super::call_composition::refresh_recursive_call_contracts(
                            &mut native.body,
                            &recursive_component_natives,
                            &entries,
                        );
                        for continuation in &mut continuations {
                            super::super::call_composition::refresh_recursive_call_contracts(
                                &mut continuation.body,
                                &recursive_component_natives,
                                &entries,
                            );
                        }
                    }
                    let dynamic_signature = super::super::call_composition::DynamicCallSignature {
                        parameters: native.params.clone(),
                        result: native.return_type,
                    };
                    let dynamic_target = callbacks.referenced.contains(&native.export_id);
                    let merged_dynamic = if dynamic_target {
                        dynamic_call_profiles.merge(
                            &dynamic_signature,
                            native.export_id,
                            || {
                                format!(
                                    "{}.{}/{}",
                                    candidate.core.module,
                                    candidate.function.name,
                                    candidate.function.arity
                                )
                            },
                            profile.clone(),
                        )
                    } else {
                        false
                    };
                    if merged_dynamic {
                        profile_generation = profile_generation.saturating_add(1);
                        dynamic_profile_generation = profile_generation;
                        dynamic_signature_generations.insert(dynamic_signature, profile_generation);
                        dynamic_progress = true;
                    }
                    let profile_changed = call_profiles.get(&native_index) != Some(&profile);
                    if profile_changed {
                        profile_generation = profile_generation.saturating_add(1);
                        call_profile_generations.insert(native_index, profile_generation);
                        call_profiles.insert(native_index, profile);
                    }
                    profile_lowerings.insert(
                        native_index,
                        (native, continuations, profile_lifted, profile_ids),
                    );
                    profile_input_snapshots.insert(
                        native_index,
                        profile_input_snapshot(
                            &relevant_profiles,
                            profile_dynamic_signatures
                                .get(&native_index)
                                .map(Vec::as_slice),
                            &call_profiles,
                            &call_profile_generations,
                            dynamic_profile_generation,
                            &dynamic_signature_generations,
                        ),
                    );
                    phase_refreshed.insert(native_index);
                    if recursive_seed {
                        refined_recursive_profiles.insert(native_index);
                    }
                    progress |= profile_changed || dynamic_progress;
                } else {
                    let reason = super::super::call_composition::profile_gap_reason(
                        &native.body,
                        &continuations,
                        profile_inputs,
                        &native_function_labels,
                        &call_profile_gaps,
                    );
                    trace_native_aot(
                        started,
                        "profile-gap",
                        format_args!(
                            "function={} reason={} body={:#?}",
                            native_function_labels
                                .get(&native_index)
                                .map(String::as_str)
                                .unwrap_or("<unknown>"),
                            reason,
                            native.body,
                        ),
                    );
                    call_profile_gaps.insert(native_index, reason);
                    if !recursive_seed {
                        if call_profiles.remove(&native_index).is_some() {
                            profile_generation = profile_generation.saturating_add(1);
                            call_profile_generations.insert(native_index, profile_generation);
                            progress = true;
                        }
                        profile_lowerings.remove(&native_index);
                    }
                    phase_refreshed.insert(native_index);
                    if dynamic_progress {
                        progress = true;
                    }
                }
            }
            if !progress {
                break;
            }
        }
        profiles_converged = stable_generation == Some(profile_generation);
        emission::trace_phase(
            started,
            phase,
            phase_lowered,
            phase_cache_hits,
            &call_profiles,
            &native_function_labels,
            profiles_converged,
        );
        if profiles_converged {
            break;
        }
    }
    if crate::compiler_timings::native_enabled() {
        eprintln!("terlc native-aot: suspension-reuse: visited={suspension_attempts} reused={suspension_hits}");
    }
    if !profiles_converged {
        return Err(format!(
            "error[native_ir.call_profile_convergence]: suspension profiles did not converge after {maximum_profile_phases} bounded phases"
        )
        .into());
    }
    candidate_analysis::complete_profiles(
        &candidate_to_native,
        candidates,
        &suspending,
        &mut call_profiles,
        &call_profile_gaps,
    )?;
    let contracts = CallContracts::new(&call_profiles, dynamic_call_profiles.all());
    emission::close_profiles(&mut call_profiles, &contracts, &mut profile_lowerings);
    profile_validation::validate_profiles(
        started,
        &call_profiles,
        &native_function_labels,
        &contracts,
    )?;
    // Move each cached lowering into its single owner during final emission,
    // avoiding a second retained copy of every suspending closure.
    let profile_lowerings = Mutex::new(profile_lowerings);
    let module_candidate_indices = selected_module_candidate_indices(cores, candidates, selected);
    let lower_core = |core_index: usize| {
        if module_candidate_indices[core_index].is_empty() {
            return Ok((None, Vec::new(), Vec::new()));
        }
        let core = cores[core_index];
        trace_native_aot(started, "module-start", &core.module);
        let (identities, function_types, function_core_types, callable_shapes, suspending_names) =
            &module_lowering_environments[core.module.as_str()];
        let mut export_ids = HashSet::new();
        let mut functions = Vec::new();
        let mut continuations = Vec::<NativeContinuation>::new();
        let mut lifted_functions = Vec::new();
        for candidate_index in module_candidate_indices[core_index].iter().copied() {
            let candidate = &candidates[candidate_index];
            let native_index = candidate_to_native[&candidate_index];
            dynamic_call_profiles.validate(
                callbacks.by_candidate.get(&candidate_index),
                &native_function_labels[&native_index],
                &dynamic_profile_gaps,
            )?;
            // Reuse the converged suspending lowering and its interned
            // continuations. Direct synchronous functions may also have a
            // verified prior lowering from an independent branch.
            let cached_lowering = profile_lowerings
                .lock()
                .map_err(|_| {
                    super::super::NativeIrError::from(
                        "error[native_ir.profile_cache]: converged lowering cache is poisoned"
                            .to_string(),
                    )
                })?
                .remove(&native_index);
            let branch = reuse_input(native_index).and_then(|input| {
                if cached_lowering.is_some()
                    || suspending.contains(&candidate_index)
                    || profile_dependencies[candidate_index]
                        .iter()
                        .any(|n| call_profiles.contains_key(n))
                {
                    return None;
                }
                input.direct_branch()
            });
            if let Some(hit) = branch.as_ref().and_then(|branch| branch.restore()) {
                if !export_ids.insert(hit.export_id) {
                    return Err(format!(
                        "error[native_ir.export_identity]: duplicate export identity {}",
                        hit.export_id
                    )
                    .into());
                }
                functions.push(hit);
                continue;
            }
            let lifted_start = lifted_functions.len();
            // A cache hit still requires validation of known targets, but
            // only fresh lowering consumes a filtered copy of their profiles.
            let candidate_dynamic_profiles = std::cell::LazyCell::new(|| {
                dynamic_call_profiles.restrict(callbacks.restriction(candidate_index).as_deref())
            });
            let reused_converged_lowering = cached_lowering.is_some();
            let (mut function, mut function_continuations) = if let Some((
                function,
                continuations,
                cached_lifted,
                cached_ids,
            )) = cached_lowering
            {
                for id in cached_ids {
                    if !export_ids.insert(id) {
                        return Err(format!(
                            "error[native_ir.export_identity]: cached lowering for `{}.{}/{}` duplicates export identity {id}",
                            core.module, candidate.function.name, candidate.function.arity
                        )
                        .into());
                    }
                }
                lifted_functions.extend(cached_lifted);
                (function, continuations)
            } else {
                attempts[native_index].fetch_add(1, Ordering::Relaxed);
                super::super::lower_native_function_with_callables(
                    &core.module,
                    candidate.function,
                    super::super::NativeFunctionLoweringEnvironment {
                        identities,
                        function_types,
                        function_core_types,
                        callable_shapes,
                        constructors: &constructor_layouts[&core.module],
                        suspending_functions: suspending_names,
                        call_profiles: &call_profiles,
                        dynamic_call_profiles: &candidate_dynamic_profiles,
                    },
                    super::super::NativeFunctionLoweringOutputs {
                        lifted_functions: &mut lifted_functions,
                        stable_ids: &mut export_ids,
                    },
                )
                .map_err(|error| {
                    format!(
                        "{error}; while lowering `{}.{}/{}`",
                        core.module, candidate.function.name, candidate.function.arity
                    )
                })?
            };
            if !reused_converged_lowering {
                super::super::continuation_sharing::intern_function_continuations(
                    &mut function.body,
                    &mut lifted_functions[lifted_start..],
                    &mut function_continuations,
                );
            }
            if !reused_converged_lowering
                && !recursive_seed_call_profiles.contains_key(&native_index)
            {
                if let Some(expected) = call_profiles.get(&native_index) {
                    let emitted = callable_profile(
                        &function.body,
                        &function_continuations,
                        &call_profiles,
                        &candidate_dynamic_profiles,
                        &suspending_native,
                    )
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.profile_emission]: final lowering for `{}.{}/{}` has no suspension profile",
                            core.module, candidate.function.name, candidate.function.arity
                        )
                    })?;
                    profile_validation::validate_emitted(candidate, expected, &emitted)?;
                }
            }
            if let Some(branch) = branch {
                if function_continuations.is_empty() && lifted_start == lifted_functions.len() {
                    branch.record(&function);
                }
            }
            functions.push(function);
            emission::trace_emitted(started, candidate, function_continuations.len());
            continuations.append(&mut function_continuations);
        }
        let module = assemble_native_module(
            ModuleAssemblyContext {
                started,
                core,
                candidates,
                indices: &module_candidate_indices[core_index],
                constructor_layouts,
                atoms: &atoms,
            },
            functions,
            continuations,
        )?;
        if module.is_some() {
            trace_native_aot(
                started,
                "module-lowered",
                format_args!("module={} module-index={core_index}", core.module),
            );
        }
        let mut ordered_export_ids = export_ids.into_iter().collect::<Vec<_>>();
        ordered_export_ids.sort_unstable();
        Ok::<_, super::super::NativeIrError>((module, lifted_functions, ordered_export_ids))
    };
    let (modules, lifted_functions) = emission::emit_modules(cores, lower_core)?;
    emission::record_attempts(attempts, reuse);
    finalize_native_application(
        ApplicationFinalizationContext {
            started,
            atoms: &atoms,
            contracts,
            function_labels: &native_function_labels,
            suspending_native: &suspending_native,
            suspending_targets: &suspending_targets,
        },
        modules,
        lifted_functions,
    )
}
