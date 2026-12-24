//! Application-wide NativeIR admission and symbol resolution.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreImportKind, CoreModule, CorePattern, CoreType,
};

use super::{
    aggregate_types::{managed_aggregate_layouts, managed_expression_layouts},
    atom_inventory::application_atom_identities,
    collections::CollectionInventory,
    expr_calls_are_supported, is_composable_suspending_body, is_scalar_candidate,
    native_return_type_with_constructors, native_type_with_constructors, ComposedCallProfile,
    NativeCallableShape, NativeContinuation, NativeModule, NativeType, RecursiveReductionMember,
};

use super::LocalFunctionIdentity as CallIdentity;

#[path = "application/admission_diagnostics.rs"]
mod admission_diagnostics;
mod analysis;
mod callable_metadata;
mod function_reuse;
pub(crate) use function_reuse::{FunctionReuse, LoweringProofs};
pub(super) mod dynamic_targets;
mod list_builder_recursion;
pub(super) mod mutable_receivers;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use mutable_receivers::resolve_typed_mutable_receiver_calls;
mod native_packages;
#[cfg(test)]
mod native_packages_test;
mod normalization;
mod overloads;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use overloads::resolve_selected_imports;
pub(in crate::compiler::native_ir) use overloads::{
    receiver_type_evidence, take_receiver_type_evidence,
};
pub(super) mod record_forwarders;
mod remote_calls;
mod source_constructors;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod typed_calls;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use typed_calls::resolve_typed_source_calls;
mod persistence;
mod struct_instances;
mod structural_patterns;
pub(super) mod transparent_aliases;

use admission_diagnostics::candidate_admission_summary;
use analysis::*;
use callable_metadata::*;
pub(super) use native_packages::is_native_handle;
use native_packages::{
    canonicalize_native_package_types, lower_compiler_native_declarations, native_handle_layouts,
    native_package_aliases, native_transparent_record_layouts,
};
use normalization::normalize_dynamic_callable_aliases;
use remote_calls::{normalize_remote_calls, RemoteCallPhase};

#[derive(Clone, Copy)]
struct Candidate<'a> {
    core: &'a CoreModule,
    function: &'a CoreFunction,
}

struct ApplicationLoweringTimings {
    enabled: bool,
    started: Instant,
    previous: Instant,
}

type ApplicationFunctionIdentity = (String, String, usize);
type ApplicationFunctionBodies = HashMap<ApplicationFunctionIdentity, Vec<Option<CoreExpr>>>;

fn application_function_bodies(cores: &[CoreModule]) -> ApplicationFunctionBodies {
    cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().map(|function| {
                (
                    (core.module.clone(), function.name.clone(), function.arity),
                    function
                        .clauses
                        .iter()
                        .map(|clause| clause.body.core_expr.clone())
                        .collect(),
                )
            })
        })
        .collect()
}

fn changed_application_function_bodies(
    cores: &[CoreModule],
    baseline: &ApplicationFunctionBodies,
) -> HashSet<ApplicationFunctionIdentity> {
    cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().filter_map(|function| {
                let identity = (core.module.clone(), function.name.clone(), function.arity);
                let unchanged = baseline.get(&identity).is_some_and(|bodies| {
                    bodies.len() == function.clauses.len()
                        && bodies
                            .iter()
                            .zip(&function.clauses)
                            .all(|(body, clause)| body == &clause.body.core_expr)
                });
                (!unchanged).then_some(identity)
            })
        })
        .collect()
}

impl ApplicationLoweringTimings {
    fn begin() -> Self {
        let started = Instant::now();
        Self {
            enabled: crate::compiler_timings::native_enabled(),
            started,
            previous: started,
        }
    }

    fn inventory(&self, phase: &str, cores: &[CoreModule]) {
        if self.enabled {
            let functions: usize = cores.iter().map(|core| core.functions.len()).sum();
            let types: usize = cores.iter().map(|core| core.types.len()).sum();
            eprintln!("terlc native-aot: application.inventory: phase={phase} modules={} functions={functions} types={types}", cores.len());
        }
    }

    fn mark(&mut self, phase: &str) {
        crate::compiler_timings::phase_completed(format!("native-application.after.{phase}"));
        let now = Instant::now();
        if let Some(line) = crate::compiler_timings::timing_line(
            self.enabled,
            "terlc native-aot: application",
            phase,
            now.duration_since(self.previous).as_millis(),
            now.duration_since(self.started).as_millis(),
        ) {
            eprintln!("{line}");
        }
        self.previous = now;
    }
}

pub(super) fn normalize_application_remote_calls(
    cores: &mut [CoreModule],
    preserve_receivers: bool,
) {
    normalize_application_calls(
        cores,
        if preserve_receivers {
            RemoteCallPhase::Early
        } else {
            RemoteCallPhase::Final
        },
    );
}

fn normalize_application_calls(cores: &mut [CoreModule], phase: RemoteCallPhase) {
    let mut public_by_import = HashMap::<String, Vec<(String, String, usize, String)>>::new();
    for core in cores.iter() {
        for function in &core.functions {
            let qualified = format!("{}.{}", core.module, function.name);
            if function.public {
                let candidate = (
                    core.module.clone(),
                    function.name.clone(),
                    function.arity,
                    qualified,
                );
                public_by_import
                    .entry(core.module.clone())
                    .or_default()
                    .push(candidate.clone());
                public_by_import
                    .entry(format!("{}.{}", core.module, function.name))
                    .or_default()
                    .push(candidate);
            }
        }
    }
    for core in cores.iter_mut() {
        let mut imported = HashMap::<(String, usize), Option<String>>::new();
        let mut seen = HashSet::<(String, String, usize)>::new();
        for import in core
            .imports
            .iter()
            .filter(|import| import.kind == CoreImportKind::Module)
        {
            for (provider, name, arity, qualified) in
                public_by_import.get(&import.module).into_iter().flatten()
            {
                if provider == &core.module
                    || !seen.insert((provider.clone(), name.clone(), *arity))
                {
                    continue;
                }
                let identity = (name.clone(), *arity);
                imported
                    .entry(identity)
                    .and_modify(|target| *target = None)
                    .or_insert_with(|| Some(qualified.clone()));
            }
        }
        normalize_remote_calls(core, phase, &imported);
    }
}

impl NativeModule {
    pub(crate) fn validate_restored_application(modules: &[Self]) -> Result<(), String> {
        super::application_admission::validate_continuation_graph(modules)
    }

    /// Lowers one checked CoreIR closure against one application-wide symbol table.
    pub(crate) fn lower_application(cores: &[&CoreModule]) -> Result<Vec<Self>, String> {
        Self::lower_owned_application(cores.iter().map(|core| (*core).clone()).collect())
    }

    /// Lowers an owned checked CoreIR closure without cloning its function bodies.
    pub(crate) fn lower_owned_application(cores: Vec<CoreModule>) -> Result<Vec<Self>, String> {
        Self::lower_owned_application_with_policy(cores, super::NativeCodegenPolicy::Development)
    }

    /// Explicit coverage needs a callable for each executed source declaration.
    pub(crate) fn lower_owned_application_with_policy(
        cores: Vec<CoreModule>,
        policy: super::NativeCodegenPolicy,
    ) -> Result<Vec<Self>, String> {
        Self::lower_incremental_application(cores, policy, None)
    }

    pub(crate) fn lower_incremental_application(
        mut normalized_cores: Vec<CoreModule>,
        policy: super::NativeCodegenPolicy,
        reuse: Option<&FunctionReuse>,
    ) -> Result<Vec<Self>, String> {
        fn for_each_module(
            modules: &mut [CoreModule],
            operation: impl Fn(&mut CoreModule) -> Result<(), String> + Sync,
        ) -> Result<(), String> {
            crate::compiler_workers::for_each_mut("native-ir-application", modules, 16, operation)
        }

        let mut timings = ApplicationLoweringTimings::begin();
        normalized_cores.sort_by(|left, right| left.module.cmp(&right.module));
        if let Some(duplicate) = normalized_cores
            .windows(2)
            .find(|pair| pair[0].module == pair[1].module)
        {
            return Err(super::application_admission::duplicate_module_diagnostic(
                &duplicate[0].module,
            ));
        }
        // A selected overload can compare a provider's local return type
        // with another provider's imported parameter. Resolve both owners
        // before any dispatch, while keeping transparent aliases intact.
        super::nominal_identity::qualify_application_nominal_types(&mut normalized_cores);
        overloads::resolve_selected_imports(&mut normalized_cores)?;
        super::application_admission::reject_ambiguous_source_import_calls(&normalized_cores)?;
        timings.mark("selected-imports-and-admission");
        timings.inventory("selected-imports-and-admission", &normalized_cores);
        // Expose constructor-chain bases before resolving executable bodies or
        // expanding transparent aliases, just as for direct constructor calls.
        for_each_module(&mut normalized_cores, |core| {
            super::constructor_chain::lower_constructor_chains(core);
            Ok(())
        })?;
        source_constructors::lower(&mut normalized_cores)?;
        for_each_module(&mut normalized_cores, |core| {
            for function in &mut core.functions {
                function.source = Some(function.source_declaration(&core.module));
            }
            Ok(())
        })?;
        timings.mark("source-constructors");
        super::atom_alias_values::lower_atom_alias_values(&mut normalized_cores);
        super::generic_specialization::materialize_nominal_parameters(&mut normalized_cores);
        timings.mark("nominal-and-atom-identities");
        // Resolve source receiver names before overloads rename their declarations.
        // Otherwise a method sharing a name with a free function loses its target.
        normalize_application_remote_calls(&mut normalized_cores, true);
        let mut specialization_budget =
            super::specialization_budget::SpecializationBudget::default();
        // A lexical call can be the only source of types for the body of
        // a stored lambda. Expose that binding before resolving its receivers,
        // generic applications and consumers of the call result.
        let mut local_calls = super::static_callable::LocalExpansions::default();
        for core in &mut normalized_cores {
            local_calls.expose(core, &mut specialization_budget)?;
        }
        mutable_receivers::resolve_typed_mutable_receiver_calls(&mut normalized_cores)?;
        let deferred_overloads = overloads::resolve_typed_overloads(&mut normalized_cores)?;
        timings.mark("early-calls-receivers-and-overloads");
        let native_aliases = native_package_aliases(&normalized_cores);
        for_each_module(&mut normalized_cores, lower_compiler_native_declarations)?;
        canonicalize_native_package_types(&mut normalized_cores, &native_aliases, false)?;
        timings.mark("native-package-canonicalization");
        for_each_module(&mut normalized_cores, |core| {
            super::collection_intrinsic_specialization::annotate_function_result_constructors(core);
            Ok(())
        })?;
        timings.mark("function-result-constructor-annotation");
        transparent_aliases::expand_transparent_aliases(&mut normalized_cores)?;
        timings.mark("transparent-alias-expansion");
        // Collection contextualization must see storage binders before it
        // annotates literals. Otherwise an open parameter such as List[Dynamic]
        // overwrites the element type supplied by the caller.
        super::dynamic_return::specialize_open_inputs(&mut normalized_cores);
        super::collection_intrinsic_specialization::specialize_collection_intrinsic_results(
            &mut normalized_cores,
        )?;
        timings.mark("early-collection-specialization");
        let comprehension_templates =
            super::generic_specialization::application_callable_templates(&normalized_cores);
        let template_types = super::template_values::application_types(&normalized_cores);
        for_each_module(&mut normalized_cores, |core| {
            super::generic_specialization::binding_chains::prepare(core, &comprehension_templates);
            super::list_comprehension::lower_list_comprehensions(core, &comprehension_templates)?;
            super::template_values::lower_with_types(core, &template_types)?;
            Ok(())
        })?;
        timings.mark("list-and-template-lowering");
        // Generated deferred collectors introduce checked Effect applications.
        // Resolve those new witnesses before result-only generic inference;
        // otherwise a no-argument producer can be specialized with an open T.
        transparent_aliases::expand_pre_specialization_transparent_aliases(&mut normalized_cores)?;
        timings.mark("generated-alias-expansion");
        normalize_application_calls(&mut normalized_cores, RemoteCallPhase::BeforeSpecialization);
        super::dynamic_return::propagate_scalar_returns(&mut normalized_cores);
        timings.mark("pre-specialization");
        let preserve_calls = policy == super::NativeCodegenPolicy::DeclarationCoverage;
        // Monomorphization must observe typed constructor patterns before
        // scalar case lowering erases their payload types into managed words.
        super::generic_specialization::specialize_application_generics(
            &mut normalized_cores,
            &mut specialization_budget,
            true,
            preserve_calls,
            reuse,
        )?;
        timings.mark("generic-specialization");
        timings.inventory("generic-specialization", &normalized_cores);
        deferred_overloads.resolve(&mut normalized_cores)?;
        // The first specialization pass can make a receiver concrete through
        // a generic result (including a trait-dispatched Result payload).
        // Resolve those calls while generic receiver templates are still
        // present so the closing pass can instantiate the selected method.
        mutable_receivers::resolve_typed_mutable_receiver_calls(&mut normalized_cores)?;
        // Trait overloads inside a generic helper can select their concrete
        // implementation only after the helper itself is instantiated. Keep
        // templates through that selection, then close the newly qualified
        // generic implementation calls in one bounded second pass.
        super::generic_specialization::specialize_application_generics(
            &mut normalized_cores,
            &mut specialization_budget,
            false,
            preserve_calls,
            reuse,
        )?;
        // Deferred overload selection has now converted every reachable
        // provider call into an exact implementation. Retire the other
        // provider bodies before the remaining whole-application passes so a
        // third-party package contributes only its reachable linked closure.
        // The later pruning pass remains necessary because effect and
        // higher-order specialization can introduce additional adapters.
        super::open_std_pruning::prune_unreachable_open_std_functions(&mut normalized_cores);
        timings.mark("deferred-overload-specialization-and-pruning");
        timings.inventory(
            "deferred-overload-specialization-and-pruning",
            &normalized_cores,
        );
        // Generic specialization substitutes concrete arguments into cloned
        // signatures and intrinsic payloads after the first alias pass. Run
        // the idempotent resolver again so every generated mailbox boundary
        // and continuation uses the same concrete structural identity.
        transparent_aliases::expand_generated_transparent_aliases(&mut normalized_cores)?;
        // Concrete producer signatures are available only after specialization;
        // refresh dependent run results before choosing an Effect runner ABI.
        super::collection_intrinsic_specialization::specialize_collection_intrinsic_results(
            &mut normalized_cores,
        )?;
        super::effect_execution::lower(&mut normalized_cores, &mut specialization_budget)?;
        let qualified = (!preserve_calls)
            .then(|| dynamic_targets::QualifiedReferences::collect(&normalized_cores));
        for core in &mut normalized_cores {
            // Inline private helpers only in ordinary builds. Coverage uses
            // call-site specialization below so an entry remains observable.
            if let Some(qualified) = &qualified {
                super::higher_order_specialization::specialize_higher_order_helpers_with_budget(
                    core,
                    &mut specialization_budget,
                    qualified,
                )?;
            }
            super::higher_order_context::specialize_higher_order_contexts(
                core,
                &mut specialization_budget,
            )?;
        }
        super::nested_closure_lifting::lift_nested_closure_arguments(&mut normalized_cores)?;
        list_builder_recursion::normalize_recursive_list_builders(&mut normalized_cores);
        if !preserve_calls {
            record_forwarders::inline_record_forwarders(&mut normalized_cores);
        }
        timings.mark("effect-and-higher-order-specialization");
        // Specialization can introduce concrete trait adapters that are not
        // reachable from any executable root. Remove those before requiring
        // physical layouts for their signatures; reachable unsupported values
        // must still fail normal native admission.
        super::open_std_pruning::prune_unreachable_open_std_functions(&mut normalized_cores);
        timings.mark("first-open-std-pruning");
        timings.inventory("first-open-std-pruning", &normalized_cores);
        let late_collection_baseline = application_function_bodies(&normalized_cores);
        // Resolve receiver calls while constructor patterns still retain their
        // payload types. Scalar case lowering erases that contextual evidence
        // into pattern-environment operations, so deferring this pass can no
        // longer prove the receiver of a later binding.
        mutable_receivers::resolve_typed_mutable_receiver_calls(&mut normalized_cores)?;
        timings.mark("resolved-receivers");
        structural_patterns::scalar_replace(&mut normalized_cores)?;
        timings.mark("structural-patterns");
        for_each_module(
            &mut normalized_cores,
            super::case_lowering::lower_scalar_cases,
        )?;
        timings.mark("first-scalar-case-lowering");
        normalize_application_remote_calls(&mut normalized_cores, false);
        timings.mark("first-remote-call-normalization");
        for core in &mut normalized_cores {
            local_calls.finish(core, &mut specialization_budget)?;
            normalize_dynamic_callable_aliases(core);
        }
        timings.mark("static-callable-normalization");
        normalize_application_remote_calls(&mut normalized_cores, false);
        timings.mark("second-remote-call-normalization");
        let late_collection_functions =
            changed_application_function_bodies(&normalized_cores, &late_collection_baseline);
        super::collection_intrinsic_specialization::specialize_selected_collection_intrinsic_results(
            &mut normalized_cores,
            &late_collection_functions,
        )?;
        timings.mark("late-collection-specialization");
        // Task result layouts require the concrete collection identities
        // established by the closing specialization pass above.
        super::task_values::lower(&mut normalized_cores)?;
        timings.mark("task-value-lowering");
        // Generic specialization can make collection receiver types concrete
        // only after the first target-owned normalization pass. Re-run the
        // idempotent template lowering so newly specialized template calls
        // cannot leak into final NativeIR as open stdlib calls.
        for_each_module(&mut normalized_cores, |core| {
            super::template_values::lower_with_types(core, &template_types)
        })?;
        normalize_application_remote_calls(&mut normalized_cores, false);
        mutable_receivers::resolve_typed_mutable_receiver_calls(&mut normalized_cores)?;
        timings.mark("resolved-receivers");
        structural_patterns::scalar_replace(&mut normalized_cores)?;
        timings.mark("structural-patterns");
        for_each_module(
            &mut normalized_cores,
            super::case_lowering::lower_scalar_cases,
        )?;
        normalize_application_remote_calls(&mut normalized_cores, false);
        timings.mark("second-scalar-case-lowering");
        if !preserve_calls {
            super::callee_scalar_replacement::specialize_projection_callees_with_budget(
                &mut normalized_cores,
                &mut specialization_budget,
            )?;
        }
        // Preserve generic resource arguments through specialization, then
        // admit the same concrete capability layout as nongeneric resources.
        canonicalize_native_package_types(&mut normalized_cores, &native_aliases, true)?;
        timings.mark("specialized-callees-and-packages");
        super::typed_empty_lists::annotate_empty_list_arguments(&mut normalized_cores);
        super::short_circuit_normalization::right_associate_short_circuit_chains(
            &mut normalized_cores,
        );
        super::dynamic_return::close_application_returns(&mut normalized_cores);
        super::dynamic_return::lower_numbers(&mut normalized_cores);
        // Late receiver specialization and contextual constructor annotations
        // introduce fresh Option/collection aliases after generic expansion.
        // Close those generated types before admitting managed image layouts.
        transparent_aliases::expand_storage_aliases(&mut normalized_cores)?;
        super::try_lowering::outline_nested(&mut normalized_cores);
        for_each_module(&mut normalized_cores, super::try_lowering::prepare)?;
        super::open_std_pruning::prune_unreachable_open_std_functions(&mut normalized_cores);
        for_each_module(&mut normalized_cores, |core| {
            // Specialization may clone a typed constructor-chain expression
            // after the early normalization pass. Native admission is a hard
            // boundary, so eliminate any such late chain before coverage and
            // ABI analysis rather than relying on an interpreter fallback.
            super::constructor_chain::lower_constructor_chains(core);
            core.termination = crate::terlan_typeck::analyze_core_termination(core);
            Ok(())
        })?;
        struct_instances::retain(&mut normalized_cores, &mut specialization_budget)?;
        persistence::seal(&mut normalized_cores)?;
        timings.mark("late-normalization-and-struct-retention");
        timings.inventory("late-normalization-and-struct-retention", &normalized_cores);
        let constructor_layouts =
            super::constructors::native_application_constructor_layouts(&mut normalized_cores)?;
        super::reflection::lower(&mut normalized_cores, &constructor_layouts)?;
        timings.mark("constructor-layouts");
        let ordered_cores = normalized_cores.iter().collect::<Vec<_>>();
        super::application_admission::validate_core_application(
            &normalized_cores,
            &constructor_layouts,
        )?;
        timings.mark("layout-and-admission");
        let unsupported = ordered_cores
            .iter()
            .flat_map(|core| {
                core.functions
                    .iter()
                    .filter(|function| {
                        !is_scalar_candidate(function, &constructor_layouts[&core.module])
                    })
                    .map(|function| (core.module.as_str(), function))
            })
            .next();
        if let Some((module, function)) = unsupported {
            let admission = candidate_admission_summary(function, &constructor_layouts[module]);
            return Err(format!(
                "error[native_ir.unsupported_application_function]: `{module}.{}/{}` cannot be lowered into the native application image ({admission}); runtime CoreIR interpretation has been removed",
                function.name, function.arity,
            ));
        }

        let candidates = ordered_cores
            .iter()
            .flat_map(|core| {
                let mut functions = core
                    .functions
                    .iter()
                    .filter(|function| {
                        is_scalar_candidate(function, &constructor_layouts[&core.module])
                    })
                    .collect::<Vec<_>>();
                functions.sort_by(|left, right| {
                    left.name
                        .cmp(&right.name)
                        .then_with(|| left.arity.cmp(&right.arity))
                });
                functions
                    .into_iter()
                    .map(|function| Candidate { core, function })
            })
            .collect::<Vec<_>>();
        let selected = vec![true; candidates.len()];
        timings.mark("candidate-inventory");

        let resolvers = application_resolvers(&ordered_cores, &candidates, &selected);
        if timings.enabled {
            let bindings: usize = resolvers.values().map(HashMap::len).sum();
            eprintln!(
                "terlc native-aot: resolver: modules={} candidates={} bindings={bindings}",
                resolvers.len(),
                candidates.len()
            );
        }
        timings.mark("candidate-resolution");
        let suspending = application_suspending(&candidates, &selected, &resolvers);
        timings.mark("candidate-suspension");
        let dependencies =
            lowering::ProfileDependencies::collect(&candidates, &selected, &resolvers);
        timings.mark("profile-order");
        let composable_candidates = application_composable_candidates(
            &candidates,
            &selected,
            &resolvers,
            &suspending,
            &dependencies.order,
        );
        timings.mark("candidate-composition");
        let admission_environments =
            candidate_admission_environments(&resolvers, &suspending, &composable_candidates);
        for (index, candidate) in candidates.iter().enumerate() {
            if !selected[index] {
                continue;
            }
            let resolver = &resolvers[&candidate.core.module];
            let environment = &admission_environments[candidate.core.module.as_str()];
            // Application composition is a fixed-point proof that every
            // reachable suspension has a closed continuation profile. A
            // candidate admitted by that proof may contain grouped-let
            // cases whose recursive resume is intentionally broader than
            // the scalar fast-path checker; suspension-aware lowering is
            // the authoritative shape check for those candidates.
            let supported = composable_candidates.contains(&index)
                || candidate
                    .function
                    .clauses
                    .first()
                    .and_then(|clause| clause.body.core_expr.as_ref())
                    .is_some_and(|body| {
                        // Structural scalar replacement has already run over
                        // the owned application. Admission only inspects call
                        // closure here; cloning and rewriting every body again
                        // changed neither that closure nor the final lowering.
                        expr_calls_are_supported(
                            body,
                            &environment.identities,
                            &environment.suspending,
                            &environment.composable,
                            true,
                        )
                    });
            if !supported {
                let gap = candidate
                    .function
                    .clauses
                    .first()
                    .and_then(|clause| clause.body.core_expr.as_ref())
                    .map(|body| {
                        super::call_composition::composable_suspension_gap_reason(
                            body,
                            &environment.suspending,
                            &environment.composable,
                        )
                    })
                    .unwrap_or_else(|| "missing checked body".to_string());
                let mut call_membership = Vec::new();
                if let Some(body) = candidate
                    .function
                    .clauses
                    .first()
                    .and_then(|clause| clause.body.core_expr.as_ref())
                {
                    dynamic_targets::walk_calls(body, &mut |function, args| {
                        let identity = (function.to_string(), args.len());
                        call_membership.push((
                            identity.clone(),
                            environment.suspending.contains(&identity),
                            environment.composable.contains(&identity),
                        ));
                    });
                }
                call_membership.sort();
                call_membership.dedup();
                let blocked_details = call_membership
                    .iter()
                    .filter(|(_, target_suspends, target_composes)| {
                        *target_suspends && !*target_composes
                    })
                    .filter_map(|(identity, _, _)| {
                        let target_index = *resolver.get(identity)?;
                        let target = candidates.get(target_index)?;
                        let target_environment =
                            &admission_environments[target.core.module.as_str()];
                        let target_body = target
                            .function
                            .clauses
                            .first()
                            .and_then(|clause| clause.body.core_expr.as_ref())?;
                        let target_gap = super::call_composition::composable_suspension_gap_reason(
                            target_body,
                            &target_environment.suspending,
                            &target_environment.composable,
                        );
                        let mut target_calls = Vec::new();
                        dynamic_targets::walk_calls(target_body, &mut |function, args| {
                            let called = (function.to_string(), args.len());
                            target_calls.push((
                                called.clone(),
                                target_environment.suspending.contains(&called),
                                target_environment.composable.contains(&called),
                            ));
                        });
                        target_calls.sort();
                        target_calls.dedup();
                        Some(format!(
                            "{}.{}/{}: gap={target_gap}; calls={target_calls:?}",
                            target.core.module, target.function.name, target.function.arity,
                        ))
                    })
                    .collect::<Vec<_>>();
                return Err(format!(
                        "error[native_ir.unsupported_application_function]: `{}.{}/{}` cannot be closed over the native application image; runtime CoreIR interpretation has been removed (gap={gap}; calls={call_membership:?}; blocked={blocked_details:?}; composable={:?})",
                        candidate.core.module, candidate.function.name, candidate.function.arity,
                        environment.composable,
                    ));
            }
        }
        drop(admission_environments);
        timings.mark("candidate-fixed-point");

        let modules = lower_selected_application(
            &ordered_cores,
            &candidates,
            &selected,
            &constructor_layouts,
            &resolvers,
            lowering::ProfileContext {
                suspending: &suspending,
                composable: composable_candidates,
                dependencies,
            },
            reuse,
        )?;
        super::application_admission::validate_continuation_graph(&modules)?;
        timings.mark("selected-application-lowering");
        Ok(modules)
    }
}

/// Eliminates statically known non-escaping function values from one module.
#[path = "application/lowering.rs"]
mod lowering;

use lowering::lower_selected_application;
