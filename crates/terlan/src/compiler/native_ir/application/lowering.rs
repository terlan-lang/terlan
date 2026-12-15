#[path = "lowering/candidate_analysis.rs"]
mod candidate_analysis;

#[path = "lowering/profile_inputs.rs"]
mod profile_inputs;
#[path = "lowering/profile_validation.rs"]
mod profile_validation;

use super::super::{call_composition::walk_native_expr, model::NativeExpr};
use super::*;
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
use support::{callable_profile, profile_widths, trace_native_aot, widest_profile_labels};

#[path = "lowering/profile_order.rs"]
mod profile_order;
use profile_order::profile_dependency_order;

pub(super) fn lower_selected_application(
    cores: &[&CoreModule],
    candidates: &[Candidate<'_>],
    selected: &[bool],
    constructor_layouts: &HashMap<String, super::super::constructors::NativeConstructorLayouts>,
    candidate_resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    application_suspending_candidates: &HashSet<usize>,
    precomputed_composable_candidates: &HashSet<usize>,
) -> Result<Vec<NativeModule>, super::super::NativeIrError> {
    let started = Instant::now();
    let atoms = application_atom_identities(cores);
    let candidate_analysis::CandidateAnalysis {
        candidate_to_native,
        native_function_labels,
        closure_factories,
        opaque_dynamic_boundaries,
        profile_dependencies,
    } = candidate_analysis::analyze_candidates(candidates, selected, candidate_resolvers);
    let candidate_core_types = candidate_core_types(candidates);
    let dynamic_targets::CallbackTargets {
        by_candidate: dynamic_parameter_targets,
        referenced: referenced_dynamic_targets,
    } = dynamic_targets::callback_targets(candidates, selected, candidate_resolvers);
    let mut suspending = application_suspending_candidates.clone();
    let suspension_count = suspending.len();
    suspending.retain(|candidate| !opaque_dynamic_boundaries.contains(candidate));
    let suspending_native = suspending
        .iter()
        .filter_map(|candidate| candidate_to_native.get(candidate).copied())
        .collect::<HashSet<_>>();
    let suspending_targets =
        candidate_analysis::suspending_targets(&suspending, &candidate_to_native, candidates);
    let composable_candidates = if suspending.len() == suspension_count {
        precomputed_composable_candidates.clone()
    } else {
        application_composable_candidates(candidates, selected, candidate_resolvers, &suspending)
    };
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
    let profile_order = profile_dependency_order(candidates, selected, candidate_resolvers);
    trace_native_aot(
        started,
        "profile-order",
        format_args!("candidates={}", profile_order.len()),
    );
    let module_lowering_environments = module_lowering_environments(
        cores,
        candidate_resolvers,
        &candidate_to_native,
        candidates,
        constructor_layouts,
        &candidate_core_types,
        &suspending,
    );
    trace_native_aot(
        started,
        "module-environments",
        format_args!("modules={}", module_lowering_environments.len()),
    );
    let candidate_analysis::RecursiveProfileSeeds {
        recursive_components,
        mut call_profiles,
    } = candidate_analysis::seed_recursive_profiles(
        candidates,
        selected,
        &suspending,
        &composable_candidates,
        &candidate_to_native,
        constructor_layouts,
        started,
    );
    let recursive_seed_profiles = call_profiles.keys().copied().collect::<HashSet<_>>();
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
        &referenced_dynamic_targets,
    )?;
    let mut dynamic_profile_generation = profile_generation;
    let mut dynamic_signature_generations = dynamic_call_profiles
        .keys()
        .map(|signature| (signature.clone(), profile_generation))
        .collect::<HashMap<_, _>>();
    trace_native_aot(
        started,
        "dynamic-profile-seeds",
        format_args!("signatures={}", dynamic_call_profiles.len()),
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
        .saturating_add(closure_factories.len())
        .saturating_add(4);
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
                if !selected[candidate_index] {
                    continue;
                }
                // Ordinary pure candidates have no continuation profile to
                // converge. A pure factory still produces lifted callbacks;
                // their profiles must exist before validating their callers.
                let pure_factory = !suspending.contains(&candidate_index)
                    && closure_factories.contains(&candidate_index);
                if !suspending.contains(&candidate_index) && !pure_factory {
                    continue;
                }
                let candidate = &candidates[candidate_index];
                let native_index = candidate_to_native[&candidate_index];
                let recursive_seed = recursive_seed_profiles.contains(&native_index);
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
                let mut profile_ids = HashSet::new();
                let mut profile_lifted = Vec::new();
                let candidate_dynamic_profiles = dynamic_targets::restrict_profiles(
                    &dynamic_call_profiles,
                    dynamic_parameter_targets.get(&candidate_index),
                );
                let mut relevant_profiles = profile_dependencies[candidate_index].clone();
                relevant_profiles.extend(recursive_component_natives.iter().copied());
                relevant_profiles.sort_unstable();
                relevant_profiles.dedup();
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
                    recursive_components: &recursive_components,
                    referenced_dynamic_targets: &referenced_dynamic_targets,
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
                let recursive_profile_inputs = profile_inputs::recursive_profile_inputs(
                    recursive_seed,
                    &recursive_component_natives,
                    &call_profiles,
                    &recursive_seed_call_profiles,
                );
                let profile_inputs = recursive_profile_inputs.as_ref().unwrap_or(&call_profiles);
                profile_input_snapshots.insert(native_index, input_snapshot);
                phase_lowered = phase_lowered.saturating_add(1);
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
                                call_profile_generations.insert(native_index, profile_generation);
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
                    let merged = merge_dynamic_call_profile(
                        &mut dynamic_call_profiles,
                        signature.clone(),
                        lifted.export_id,
                        format!(
                            "{}.{}/{}",
                            lifted.source_module, lifted.source_function, lifted.source_arity
                        ),
                        profile,
                    )?;
                    if merged {
                        profile_generation = profile_generation.saturating_add(1);
                        dynamic_profile_generation = profile_generation;
                        dynamic_signature_generations.insert(signature, profile_generation);
                        dynamic_progress = true;
                    }
                    dynamic_profile_gaps.remove(&lifted.export_id);
                }
                if pure_factory {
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
                        let recursive_reduction = candidate
                            .core
                            .termination
                            .function(&candidate.function.name, candidate.function.arity)
                            .is_some_and(|evidence| {
                                evidence
                                    .recursive_calls
                                    .iter()
                                    .any(|edge| edge.tail_position)
                            });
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
                    let dynamic_target = referenced_dynamic_targets.contains(&native.export_id);
                    let merged_dynamic = if dynamic_target {
                        merge_dynamic_call_profile(
                            &mut dynamic_call_profiles,
                            dynamic_signature.clone(),
                            native.export_id,
                            format!(
                                "{}.{}/{}",
                                candidate.core.module,
                                candidate.function.name,
                                candidate.function.arity
                            ),
                            profile.clone(),
                        )?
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
                    if recursive_seed_profiles.contains(&native_index) {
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
        if stable_generation == Some(profile_generation) {
            profiles_converged = true;
            let (total, maximum) = profile_widths(&call_profiles);
            trace_native_aot(
                started,
                "profiles-converged",
                format_args!(
                    "phase={phase} profiles={} total-continuations={total} maximum-width={maximum} lowered={phase_lowered} cache-hits={phase_cache_hits} widest=[{}]",
                    call_profiles.len(),
                    widest_profile_labels(&call_profiles, &native_function_labels)
                ),
            );
            break;
        }
        let (total, maximum) = profile_widths(&call_profiles);
        trace_native_aot(
            started,
            "profile-phase",
            format_args!(
                "phase={phase} profiles={} total-continuations={total} maximum-width={maximum} lowered={phase_lowered} cache-hits={phase_cache_hits}",
                call_profiles.len()
            ),
        );
    }
    if !profiles_converged {
        return Err(format!(
            "error[native_ir.call_profile_convergence]: suspension profiles did not converge after {maximum_profile_phases} bounded phases"
        )
        .into());
    }
    candidate_analysis::validate_profile_completeness(
        &candidate_to_native,
        candidates,
        &suspending,
        &call_profiles,
        &call_profile_gaps,
    )?;
    let final_profiles = call_profiles.clone();
    for profile in call_profiles.values_mut() {
        for continuation in std::sync::Arc::make_mut(&mut profile.continuations) {
            super::super::call_composition::close_call_contracts(
                &mut continuation.body,
                &final_profiles,
                &dynamic_call_profiles,
            );
        }
    }
    for (native, continuations, _, _) in profile_lowerings.values_mut() {
        super::super::call_composition::close_call_contracts(
            &mut native.body,
            &final_profiles,
            &dynamic_call_profiles,
        );
        for continuation in continuations {
            super::super::call_composition::close_call_contracts(
                &mut continuation.body,
                &final_profiles,
                &dynamic_call_profiles,
            );
        }
    }
    profile_validation::validate_profiles(started, &call_profiles, &native_function_labels)?;
    // Move each cached lowering into its single owner during final emission,
    // avoiding a second retained copy of every suspending closure.
    let profile_lowerings = Mutex::new(profile_lowerings);
    let module_candidate_indices = selected_module_candidate_indices(cores, candidates, selected);
    let lower_core = |core_index: usize| {
        let core = cores[core_index];
        trace_native_aot(started, "module-start", &core.module);
        let resolver = &candidate_resolvers[&core.module];
        let identities = native_resolver(resolver, &candidate_to_native);
        let function_types = native_function_types(
            resolver,
            &candidate_to_native,
            candidates,
            &constructor_layouts[&core.module],
        );
        let function_core_types =
            native_function_core_types(resolver, &candidate_to_native, &candidate_core_types);
        let callable_shapes = native_callable_shapes(
            resolver,
            &candidate_to_native,
            candidates,
            &constructor_layouts[&core.module],
        );
        let suspending_names = resolved_names(resolver, &suspending);
        let mut export_ids = HashSet::new();
        let mut functions = Vec::new();
        let mut continuations = Vec::<NativeContinuation>::new();
        let mut lifted_functions = Vec::new();
        for candidate_index in module_candidate_indices[core_index].iter().copied() {
            let candidate = &candidates[candidate_index];
            let native_index = candidate_to_native[&candidate_index];
            dynamic_targets::validate_profiles(
                &dynamic_call_profiles,
                dynamic_parameter_targets.get(&candidate_index),
                &format!(
                    "{}.{}/{}",
                    candidate.core.module, candidate.function.name, candidate.function.arity
                ),
                &dynamic_profile_gaps,
            )?;
            let candidate_dynamic_profiles = dynamic_targets::restrict_profiles(
                &dynamic_call_profiles,
                dynamic_parameter_targets.get(&candidate_index),
            );
            // Reuse the converged suspending lowering and its interned
            // continuations. Pure functions still lower once here.
            let cached_lowering = profile_lowerings
                .lock()
                .map_err(|_| {
                    super::super::NativeIrError::from(
                        "error[native_ir.profile_cache]: converged lowering cache is poisoned"
                            .to_string(),
                    )
                })?
                .remove(&native_index);
            let lifted_start = lifted_functions.len();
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
                super::super::lower_native_function_with_callables(
                    &core.module,
                    candidate.function,
                    super::super::NativeFunctionLoweringEnvironment {
                        identities: &identities,
                        function_types: &function_types,
                        function_core_types: &function_core_types,
                        callable_shapes: &callable_shapes,
                        constructors: &constructor_layouts[&core.module],
                        suspending_functions: &suspending_names,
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
            if !reused_converged_lowering && !recursive_seed_profiles.contains(&native_index) {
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
            functions.push(function);
            if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some()
                && function_continuations.len() >= 100
            {
                trace_native_aot(
                    started,
                    "function-emitted",
                    format_args!(
                        "function={}.{}:{} continuations={}",
                        core.module,
                        candidate.function.name,
                        candidate.function.arity,
                        function_continuations.len()
                    ),
                );
            }
            continuations.append(&mut function_continuations);
        }
        let module = assemble_native_module(
            ModuleAssemblyContext {
                started,
                core,
                candidates,
                selected,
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
                        Ok::<_, super::super::NativeIrError>(outputs)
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
    .map_err(super::super::NativeIrError::from)?;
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
    finalize_native_application(
        ApplicationFinalizationContext {
            started,
            atoms: &atoms,
            call_profiles: &call_profiles,
            function_labels: &native_function_labels,
            suspending_native: &suspending_native,
            suspending_targets: &suspending_targets,
        },
        modules,
        lifted_functions,
    )
}
