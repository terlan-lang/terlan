//! Declarative test-tier selectors, separate from execution and admission.

use crate::{native_worker_path, PhaseExecutor, TestPhase, ValidationTier, INTEGRATION_FILTERS};
use std::ffi::OsStr;

pub(super) const COMPACT_PHASE_PLAN_ENV: &str = "TERLAN_TEST_COMPACT_PHASE_PLAN";
pub(super) const SUITE_SCOPE_ENV: &str = "TERLAN_TEST_SUITE_SCOPE";
pub(super) const PHASE_CONTRACT_FILTER: &str = "tests::run_phase_contract_fixtures_match_golden";
pub(super) const LIBRARY_SHARD_COUNT: usize = 14;
pub(super) const COMPACT_LIBRARY_SHARD_COUNT: usize = 4;

/// Selects the recorded production or compact acceptance plan from one strict setting.
pub(super) fn selected_test_phases(
    coverage_owns_terlc: bool,
    setting: Option<&OsStr>,
    scope: Option<&OsStr>,
) -> Result<Vec<TestPhase>, crate::PhaseFailure> {
    let phases = match setting {
        None => Ok(test_phases(coverage_owns_terlc)),
        Some(value) if value.is_empty() || value == OsStr::new("0") => {
            Ok(test_phases(coverage_owns_terlc))
        }
        Some(value) if value == OsStr::new("1") => Ok(compact_test_phases(coverage_owns_terlc)),
        Some(_) => Err(crate::PhaseFailure {
            outcome: "suite-inputs-failed",
            detail: "invalid compact test phase plan setting".into(),
        }),
    }?;
    match scope {
        None => Ok(phases),
        Some(value) if value.is_empty() || value == OsStr::new("complete") => Ok(phases),
        Some(value) if value == OsStr::new("library") && !coverage_owns_terlc => {
            Ok(library_test_phases())
        }
        Some(value) if value == OsStr::new("library") => Err(crate::PhaseFailure {
            outcome: "suite-inputs-failed",
            detail: "library suite scope conflicts with external library ownership".into(),
        }),
        Some(value) if value == OsStr::new("contracts") && !coverage_owns_terlc => {
            Ok(candidate_contract_phases())
        }
        Some(value) if value == OsStr::new("contracts") => Err(crate::PhaseFailure {
            outcome: "suite-inputs-failed",
            detail: "contract suite scope conflicts with external library ownership".into(),
        }),
        Some(value) if value == OsStr::new("workspace") && coverage_owns_terlc => {
            Ok(workspace_test_phases())
        }
        Some(value) if value == OsStr::new("workspace-support") && coverage_owns_terlc => {
            Ok(vec![workspace_support_phase()])
        }
        Some(value)
            if value == OsStr::new("workspace-integration-terlan") && coverage_owns_terlc =>
        {
            Ok(vec![workspace_terlan_integration_phase()])
        }
        Some(value)
            if value == OsStr::new("workspace-integration-types") && coverage_owns_terlc =>
        {
            Ok(vec![workspace_types_integration_phase()])
        }
        Some(value)
            if value == OsStr::new("workspace-integration-support") && coverage_owns_terlc =>
        {
            Ok(vec![workspace_support_integration_phase()])
        }
        Some(value) if value == OsStr::new("workspace-platform") && coverage_owns_terlc => {
            Ok(workspace_platform_phases())
        }
        Some(value)
            if matches!(
                value.to_str(),
                Some(
                    "workspace"
                        | "workspace-support"
                        | "workspace-integration-terlan"
                        | "workspace-integration-types"
                        | "workspace-integration-support"
                        | "workspace-platform"
                )
            ) =>
        {
            Err(crate::PhaseFailure {
                outcome: "suite-inputs-failed",
                detail: "workspace suite scope requires external library ownership".into(),
            })
        }
        Some(value) if !coverage_owns_terlc => {
            let value = value.to_str().ok_or_else(|| crate::PhaseFailure {
                outcome: "suite-inputs-failed",
                detail: "test suite scope is not UTF-8".into(),
            })?;
            let Some(index) = value.strip_prefix("library-shard-") else {
                return Err(crate::PhaseFailure {
                    outcome: "suite-inputs-failed",
                    detail: "invalid test suite scope setting".into(),
                });
            };
            let index = index
                .parse::<usize>()
                .ok()
                .filter(|index| (1..=LIBRARY_SHARD_COUNT).contains(index));
            match index {
                Some(index) => Ok(vec![terlan_library_shards().remove(index - 1)]),
                None => Err(crate::PhaseFailure {
                    outcome: "suite-inputs-failed",
                    detail: "invalid library shard scope setting".into(),
                }),
            }
        }
        Some(_) => Err(crate::PhaseFailure {
            outcome: "suite-inputs-failed",
            detail: "invalid test suite scope setting".into(),
        }),
    }
}

/// Declares each correctness tier once, preserving execution order.
pub(super) fn test_phases(coverage_owns_terlc: bool) -> Vec<TestPhase> {
    test_phases_with_library_shards(coverage_owns_terlc, LIBRARY_SHARD_COUNT)
}

fn test_phases_with_library_shards(
    coverage_owns_terlc: bool,
    library_shard_count: usize,
) -> Vec<TestPhase> {
    let mut phases = candidate_contract_phases();
    if !coverage_owns_terlc {
        phases.extend(shard_phase(terlan_library_phase(), library_shard_count));
    }
    phases.extend(workspace_test_phases());
    phases
}

/// Keeps synthetic acceptance workspaces on the canonical production plan.
pub(super) fn compact_test_phases(coverage_owns_terlc: bool) -> Vec<TestPhase> {
    test_phases_with_library_shards(coverage_owns_terlc, COMPACT_LIBRARY_SHARD_COUNT)
}

/// Owns every test compiled into the shared Terlan harness without replaying
/// independent workspace, doctest, or host-platform targets.
fn library_test_phases() -> Vec<TestPhase> {
    let mut phases = candidate_contract_phases();
    phases.extend(terlan_library_shards());
    phases
}

/// Owns workspace and host-platform targets after an external library owner
/// has admitted the complete Terlan harness inventory.
fn workspace_test_phases() -> Vec<TestPhase> {
    let mut phases = vec![workspace_support_phase(), workspace_integration_phase()];
    phases.extend(workspace_platform_phases());
    phases
}

/// Owns doctests and host integration evidence independently from Cargo tests.
fn workspace_platform_phases() -> Vec<TestPhase> {
    let mut phases = vec![workspace_doctest_phase()];
    phases.extend(platform_evidence_phases());
    phases
}

/// Splits the canonical library inventory across independent hosted owners.
/// The shard selector is part of every phase identity, so their admitted
/// union is complete and disjoint while each runner remains bounded.
pub(super) fn terlan_library_shards() -> Vec<TestPhase> {
    shard_phase(terlan_library_phase(), LIBRARY_SHARD_COUNT)
}

/// Cheap deterministic contracts run immediately after the shared build.
/// Keeping them in one list makes it impossible to add a candidate contract
/// after broad compiler suites without changing this explicit boundary.
fn candidate_contract_phases() -> Vec<TestPhase> {
    vec![
        phase_contract_phase(),
        terlan_integration_phase(),
        ignored_std_collection_phase(),
    ]
}

/// Host, linker, and process-bound evidence remains after source correctness.
fn platform_evidence_phases() -> Vec<TestPhase> {
    let mut phases = vec![
        generated_cpp_package_phase(),
        capability_worker_transport_phase(),
        capability_worker_sandbox_phase(),
        capability_event_pump_phase(),
        capability_protocol_reactor_phase(),
        logical_node_bootstrap_phase(),
    ];
    // Keep the branch in every target's lint/type-check graph. These phase
    // constructors are target-neutral; only their selection is Linux-only.
    // Attribute-removing this branch makes `phases` appear immutable on
    // macOS and lets host-specific warning drift reach the release matrix.
    if cfg!(target_os = "linux") {
        phases.push(capability_storage_phase());
        phases.push(public_storage_phase());
    }
    phases
}

/// Splits the shared harness into bounded, independently observed serial owners.
/// Keep each process serial: compiler fixtures change process-wide environment.
/// Libtest filters are substrings, so each owner excludes every earlier selector.
#[cfg(test)]
pub(super) fn terlan_library_partitions() -> Vec<TestPhase> {
    let groups: &[(&str, &[&str])] = &[
        (
            "Terlan build arguments",
            &[
                "commands::build::build_test::tests::annotation_isolation_artifact_test::",
                "commands::build::build_test::tests::args_test::",
            ],
        ),
        (
            "Terlan browser build artifacts",
            &["commands::build::build_test::tests::artifact_test::browser_artifacts::"],
        ),
        (
            "Terlan VM build artifacts",
            &["commands::build::build_test::tests::artifact_test::vm_artifacts::"],
        ),
        (
            "Terlan build debug evidence",
            &[
                "commands::build::build_test::tests::asm_labels_artifact_test::",
                "commands::build::build_test::tests::debug_info_artifact_test::",
                "commands::build::build_test::tests::deterministic_artifact_test::",
                "commands::build::build_test::tests::embedded_line_coverage_artifact_test::",
                "commands::build::build_test::tests::key_compatibility_test::",
                "commands::build::build_test::tests::latin1_source_policy_test::",
            ],
        ),
        (
            "Terlan build dependency closure",
            &[
                "commands::build::build_test::tests::dependency_test::",
                "commands::build::build_test::tests::executable_vm_artifact_test::",
                "commands::build::build_test::tests::import_constructor_test::",
            ],
        ),
        (
            "Terlan build project layout",
            &[
                "commands::build::build_test::tests::parallel_compilation_test::",
                "commands::build::build_test::tests::project_layout_test::",
            ],
        ),
        (
            "Terlan JavaScript build shapes",
            &[
                "commands::build::build_test::tests::js_target_diagnostics_test::",
                "commands::build::build_test::tests::shape_js_test::",
            ],
        ),
        ("Terlan build test remainder", &["commands::build::build_test::"]),
        (
            "Terlan build manifests",
            &["commands::build::project_manifest::"],
        ),
        (
            "Terlan VM artifact builds",
            &["commands::build::vm_artifact::"],
        ),
        (
            "Terlan build orchestration",
            &["commands::build::build_orchestration::"],
        ),
        (
            "Terlan browser build primitives",
            &[
                "commands::build::css::",
                "commands::build::js::",
                "commands::build::js_source_classification::",
            ],
        ),
        (
            "Terlan browser manifest discovery",
            &["commands::build::js_browser::js_browser_test::asset_and_response_manifests::discover_web_handlers"],
        ),
        (
            "Terlan browser manifest validation",
            &["commands::build::js_browser::js_browser_test::asset_and_response_manifests::write_browser_manifest"],
        ),
        (
            "Terlan browser package source",
            &["commands::build::js_browser::js_browser_test::asset_and_response_manifests::write_browser_package"],
        ),
        (
            "Terlan browser callbacks",
            &[
                "commands::build::js_browser::js_browser_test::callback_source_execution::",
                "commands::build::js_browser::js_browser_test::response_source_execution::",
            ],
        ),
        (
            "Terlan browser handler routes",
            &["commands::build::js_browser::js_browser_test::route_fixtures::discover_web_handlers"],
        ),
        (
            "Terlan browser route manifests",
            &["commands::build::js_browser::js_browser_test::route_fixtures::discover_web_route_manifest"],
        ),
        (
            "Terlan browser route serialization",
            &["commands::build::js_browser::js_browser_test::route_fixtures::write_browser_package"],
        ),
        (
            "Terlan browser VM routes",
            &[
                "commands::build::js_browser::js_browser_test::vm_service_staging",
                "commands::build::js_browser::js_browser_test::vm_source_routes::",
            ],
        ),
        (
            "Terlan browser WebSockets",
            &["commands::build::js_browser::js_browser_test::websocket_source_execution::"],
        ),
        (
            "Terlan package registry builds",
            &["commands::build::package_registry"],
        ),
        (
            "Terlan package publication builds",
            &[
                "commands::build::package_artifact::",
                "commands::build::package_git::",
                "commands::build::package_publish",
            ],
        ),
        ("Terlan build command remainder", &["commands::build::"]),
        (
            "Terlan serve arguments",
            &["commands::serve::serve_test::arguments_and_fixtures::"],
        ),
        (
            "Terlan dynamic serve dispatch",
            &["commands::serve::serve_test::dynamic_dispatch::"],
        ),
        (
            "Terlan serve package validation",
            &["commands::serve::serve_test::observability_and_packages::"],
        ),
        (
            "Terlan serve route dispatch",
            &["commands::serve::serve_test::route_dispatch::"],
        ),
        (
            "Terlan serve static fallbacks",
            &["commands::serve::serve_test::static_fallbacks::"],
        ),
        (
            "Terlan serve upgrades",
            &["commands::serve::serve_test::upgrades_and_acme::"],
        ),
        (
            "Terlan serve cache invocation",
            &["commands::serve::handler_cache::invocation::"],
        ),
        (
            "Terlan serve response policy",
            &["commands::serve::handler_cache::response_policy_test::"],
        ),
        (
            "Terlan serve request routing",
            &[
                "commands::serve::handler_cache::request_projection::",
                "commands::serve::handler_cache::source_router::",
            ],
        ),
        (
            "Terlan serve cache generation",
            &[
                "commands::serve::handler_cache::handler_cache_generation_test::",
                "commands::serve::handler_cache::multicore_performance_test::",
                "commands::serve::handler_cache::shard_owner::",
            ],
        ),
        (
            "Terlan serve cache protocols",
            &[
                "commands::serve::handler_cache::closure_invocation_test::",
                "commands::serve::handler_cache::protocol_capability::",
            ],
        ),
        (
            "Terlan serve response bridge",
            &["commands::serve::handler::response_bridge::"],
        ),
        (
            "Terlan serve WebSocket invocation",
            &["commands::serve::handler::websocket_invocation::"],
        ),
        ("Terlan serve handler remainder", &["commands::serve::handler::"]),
        (
            "Terlan TLS cache custody",
            &["commands::serve::tls::acme_runtime::tls_test::cache_custody::"],
        ),
        (
            "Terlan TLS and ACME fixtures",
            &["commands::serve::tls::acme_runtime::tls_test::tls_and_acme_fixtures::"],
        ),
        (
            "Terlan Hyper JSON bodies",
            &["commands::serve::hyper_server::hyper_server_test::json_body::"],
        ),
        (
            "Terlan Hyper SSE source",
            &["commands::serve::hyper_server::hyper_server_test::sse_source::"],
        ),
        ("Terlan Hyper remainder", &["commands::serve::hyper_server::"]),
        ("Terlan serve command remainder", &["commands::serve::"]),
        (
            "Terlan C bindings",
            &["commands::bind::c_abi_binding_generator::"],
        ),
        (
            "Terlan C++ bindings",
            &["commands::bind::cpp_binding_generator::"],
        ),
        ("Terlan binding command remainder", &["commands::bind::"]),
        ("Terlan lint commands", &["commands::lint::"]),
        ("Terlan JavaScript emission", &["commands::emit_js::"]),
        ("Terlan database commands", &["commands::db::"]),
        ("Terlan test commands", &["commands::test::"]),
        ("Terlan command remainder", &["commands::"]),
        ("Terlan native IR", &["compiler::native_ir::"]),
        ("Terlan type checker", &["compiler::typeck::"]),
        ("Terlan compiler", &["compiler::"]),
        ("Terlan runtime", &["runtime::"]),
        ("Terlan library remainder", &[]),
    ];
    let mut previous_filters = Vec::new();
    groups
        .iter()
        .copied()
        .map(|(name, filters)| {
            let mut phase = terlan_library_phase();
            phase.name = name;
            phase.test_threads = match name {
                "Terlan serve cache invocation"
                | "Terlan serve response policy"
                | "Terlan serve request routing"
                | "Terlan Hyper JSON bodies"
                | "Terlan Hyper SSE source" => Some(4),
                _ => None,
            };
            phase.args.extend_from_slice(filters);
            for &filter in &previous_filters {
                phase.args.extend(["--skip", filter]);
            }
            previous_filters.extend_from_slice(filters);
            phase
        })
        .flat_map(|phase| {
            let total = match phase.name {
                "Terlan C bindings"
                | "Terlan C++ bindings"
                | "Terlan lint commands"
                | "Terlan JavaScript emission" => 4,
                "Terlan database commands" | "Terlan test commands" => 3,
                "Terlan command remainder"
                | "Terlan native IR"
                | "Terlan type checker"
                | "Terlan compiler"
                | "Terlan runtime"
                | "Terlan library remainder" => 32,
                _ => 1,
            };
            shard_phase(phase, total)
        })
        .collect()
}

fn shard_phase(phase: TestPhase, total: usize) -> Vec<TestPhase> {
    if total == 1 {
        return vec![phase];
    }
    (0..total)
        .map(|index| {
            let mut shard = phase.clone();
            shard.name = Box::leak(
                format!("{} shard {:02}/{total:02}", phase.name, index + 1).into_boxed_str(),
            );
            shard.shard = Some(crate::TestShard { index, total });
            shard
        })
        .collect()
}

/// Selects the normal library partition of the shared Terlan harness.
pub(super) fn terlan_library_phase() -> TestPhase {
    let mut args = vec!["--skip", PHASE_CONTRACT_FILTER];
    for filter in INTEGRATION_FILTERS {
        args.extend(["--skip", filter]);
    }
    TestPhase {
        name: "Terlan library",
        tier: ValidationTier::FastUnit,
        executor: PhaseExecutor::TerlanHarness,
        args,
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

/// Owns the exact phase-contract snapshot test before broad compiler suites.
fn phase_contract_phase() -> TestPhase {
    TestPhase {
        name: "Terlan phase contracts",
        tier: ValidationTier::FastUnit,
        executor: PhaseExecutor::TerlanHarness,
        args: vec![PHASE_CONTRACT_FILTER, "--exact"],
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

/// Selects the integration partition without replaying normal library tests.
pub(super) fn terlan_integration_phase() -> TestPhase {
    let mut args = Vec::new();
    args.extend(INTEGRATION_FILTERS);
    TestPhase {
        name: "Terlan union-feature integration",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::TerlanHarness,
        args,
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

fn workspace_support_phase() -> TestPhase {
    TestPhase {
        name: "workspace support unit targets",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::CargoNative,
        args: workspace_support_arguments(),
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

fn workspace_integration_phase() -> TestPhase {
    TestPhase {
        name: "workspace integration targets",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::CargoNative,
        args: workspace_integration_arguments(),
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

fn workspace_terlan_integration_phase() -> TestPhase {
    TestPhase {
        name: "workspace Terlan integration targets",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::CargoNative,
        args: workspace_terlan_integration_arguments(),
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

fn workspace_types_integration_phase() -> TestPhase {
    TestPhase {
        name: "workspace type integration targets",
        args: workspace_types_integration_arguments(),
        ..workspace_terlan_integration_phase()
    }
}

fn workspace_support_integration_phase() -> TestPhase {
    TestPhase {
        name: "workspace support integration targets",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::CargoNative,
        args: workspace_support_integration_arguments(),
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

const UNION_FEATURES: &str = "terlan/validation-union";

pub(super) fn cargo_test_arguments(selection: &[&'static str]) -> Vec<&'static str> {
    let mut arguments = vec!["test", "--profile", "dev", "--locked"];
    arguments.extend_from_slice(selection);
    arguments.push("--message-format=json");
    arguments
}

pub(super) fn union_feature_arguments(selection: &[&'static str]) -> Vec<&'static str> {
    let mut arguments = cargo_test_arguments(selection);
    arguments.splice(
        arguments.len() - 1..arguments.len() - 1,
        ["--features", UNION_FEATURES],
    );
    arguments
}

/// Builds only the directly executed library harness before its early phases.
pub(super) fn terlan_harness_arguments() -> Vec<&'static str> {
    union_feature_arguments(&["-p", "terlan", "--lib"])
}

/// Runs non-Terlan unit targets without selecting the already-owned compiler targets.
pub(super) fn workspace_support_arguments() -> Vec<&'static str> {
    cargo_test_arguments(&["--workspace", "--exclude", "terlan", "--lib", "--bins"])
}

/// Runs every integration target without selecting any package library or binary target.
pub(super) fn workspace_integration_arguments() -> Vec<&'static str> {
    union_feature_arguments(&[
        "--workspace",
        "--test",
        "integration",
        "--test",
        "integration_types",
    ])
}

/// Runs Terlan's integration targets without serializing independent tools behind them.
pub(super) fn workspace_terlan_integration_arguments() -> Vec<&'static str> {
    union_feature_arguments(&["-p", "terlan", "--test", "integration"])
}

/// The CLI type matrix grows independently of VM and runtime integration.
pub(super) fn workspace_types_integration_arguments() -> Vec<&'static str> {
    union_feature_arguments(&["-p", "terlan", "--test", "integration_types"])
}

/// Runs non-Terlan integration targets in their own hosted owner.
pub(super) fn workspace_support_integration_arguments() -> Vec<&'static str> {
    cargo_test_arguments(&[
        "--workspace",
        "--exclude",
        "terlan",
        "--test",
        "integration",
    ])
}

/// Keeps Rustdoc execution independent of the native Cargo runner.
pub(super) fn workspace_doctest_phase() -> TestPhase {
    TestPhase {
        name: "workspace support doctests",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::Cargo,
        args: vec![
            "test",
            "--locked",
            "--workspace",
            "--exclude",
            "terlan",
            "--doc",
            "--",
        ],
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

fn generated_cpp_package_phase() -> TestPhase {
    TestPhase {
        name: "generated C++ package evidence",
        tier: ValidationTier::AotNativeLink,
        executor: PhaseExecutor::TerlanHarness,
        args: vec![
            "commands::bind::cpp_package_consumer_test::generated_cpp_git_package_executes_and_rejects_stale_handles",
            "--ignored",
            "--exact",
        ],
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

/// Owns the exact ignored standard-library collection contract.
pub(super) fn ignored_std_collection_phase() -> TestPhase {
    TestPhase {
        name: "ignored std collection contract",
        tier: ValidationTier::Integration,
        executor: PhaseExecutor::TerlanHarness,
        args: vec![
            "compiler::typeck::std_contract_test::syntax_output_accepts_release_core_collection_contracts",
            "--ignored",
            "--exact",
        ],
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}

fn ignored_native_phase(
    name: &'static str,
    selector: &'static str,
    environment: Vec<(&'static str, String)>,
) -> TestPhase {
    TestPhase {
        name,
        tier: ValidationTier::AotNativeLink,
        executor: PhaseExecutor::TerlanHarness,
        args: vec![selector, "--ignored", "--exact"],
        environment,
        shard: None,
        test_threads: None,
    }
}

fn capability_worker_transport_phase() -> TestPhase {
    ignored_native_phase(
        "capability worker process transport",
        "runtime::vm::capability_worker::capability_worker_test::capability_worker_process_transport_runs_full_cycle",
        vec![("TERLAN_TEST_CAPABILITY_WORKER", native_worker_path())],
    )
}

fn capability_worker_sandbox_phase() -> TestPhase {
    ignored_native_phase(
        "capability worker sandbox descriptor closure",
        "runtime::vm::capability_worker::capability_worker_test::capability_worker_sandbox_closes_inherited_descriptor",
        vec![("TERLAN_TEST_CAPABILITY_WORKER", native_worker_path())],
    )
}

fn capability_event_pump_phase() -> TestPhase {
    ignored_native_phase(
        "generated capability event pump",
        "commands::serve::handler_cache::invocation::invocation_test::generated_capability_event_pump_executes_real_worker_full_cycle",
        vec![
            ("TERLAN_NATIVE_WORKER", native_worker_path()),
            ("TERLAN_TEST_AOT_CAPABILITY_PUMP", "1".to_string()),
            ("TERLAN_TEST_CAPABILITY_NETWORK_SANDBOX", "1".to_string()),
        ],
    )
}

/// Runs durable storage through the real sandboxed worker, never a model executor.
fn capability_storage_phase() -> TestPhase {
    ignored_native_phase(
        "capability worker durable storage",
        "runtime::vm::capability_worker::capability_worker_test::storage_process_test::capability_storage_worker_survives_restart_with_durable_checkpoint",
        vec![("TERLAN_TEST_CAPABILITY_WORKER", native_worker_path())],
    )
}

/// Proves the public source path across complete VM shutdown, using the shared build.
fn public_storage_phase() -> TestPhase {
    ignored_native_phase(
        "public durable storage AOT restart",
        "vm::main_test::storage_lifecycle_test::public_storage_aot_survives_a_complete_vm_restart",
        vec![
            ("TERLAN_TEST_COMPILER", crate::prebuilt_binary_path("terlc")),
            ("TERLAN_TEST_VM", crate::prebuilt_binary_path("terlan-vm")),
            ("TERLAN_TEST_CAPABILITY_WORKER", native_worker_path()),
        ],
    )
}

fn capability_protocol_reactor_phase() -> TestPhase {
    ignored_native_phase(
        "capability protocol reactor wakeup",
        "commands::serve::handler_cache::invocation::invocation_protocol_test::protocol_reactor_capability_worker_wakes_and_resumes_exact_actor",
        vec![("TERLAN_NATIVE_WORKER", native_worker_path())],
    )
}

fn logical_node_bootstrap_phase() -> TestPhase {
    TestPhase {
        name: "Logical node discovery transport full cycle",
        tier: ValidationTier::ControlledHost,
        executor: PhaseExecutor::TerlanHarness,
        args: vec![
            "runtime::vm::logical_node::logical_node_test::logical_node_bootstrap_runs_discovery_transport_and_shutdown_full_cycle",
            "--ignored",
            "--exact",
        ],
        environment: Vec::new(),
        shard: None,
        test_threads: None,
    }
}
