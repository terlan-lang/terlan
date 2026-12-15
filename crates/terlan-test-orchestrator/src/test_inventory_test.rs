use super::*;
use crate::phase_plan::{ignored_std_collection_phase, terlan_integration_phase};
use crate::test_orchestrator_test::temporary_fixture;
use std::fs;

fn names(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn normal_phases() -> Vec<TestPhase> {
    vec![terlan_integration_phase(), terlan_library_phase()]
}

#[test]
fn library_partitions_cover_every_namespace_once_including_future_modules() {
    let mut all = names(&[
        "commands::serve::probe",
        "commands::build::probe",
        "commands::build::build_test::probe",
        "commands::build::build_test::tests::args_test::probe",
        "commands::build::build_test::tests::artifact_test::browser_artifacts::probe",
        "commands::build::build_test::tests::artifact_test::vm_artifacts::probe",
        "commands::build::build_test::tests::debug_info_artifact_test::probe",
        "commands::build::build_test::tests::dependency_test::probe",
        "commands::build::build_test::tests::project_layout_test::probe",
        "commands::build::build_test::tests::js_target_diagnostics_test::probe",
        "commands::build::project_manifest::probe",
        "commands::build::vm_artifact::probe",
        "commands::build::build_orchestration::probe",
        "commands::build::css::probe",
        "commands::build::js_browser::js_browser_test::asset_and_response_manifests::discover_web_handlers_probe",
        "commands::build::js_browser::js_browser_test::asset_and_response_manifests::write_browser_manifest_probe",
        "commands::build::js_browser::js_browser_test::asset_and_response_manifests::write_browser_package_probe",
        "commands::build::js_browser::js_browser_test::callback_source_execution::probe",
        "commands::build::js_browser::js_browser_test::route_fixtures::discover_web_handlers_probe",
        "commands::build::js_browser::js_browser_test::route_fixtures::discover_web_route_manifest_probe",
        "commands::build::js_browser::js_browser_test::route_fixtures::write_browser_package_probe",
        "commands::build::js_browser::js_browser_test::vm_source_routes::probe",
        "commands::build::js_browser::js_browser_test::websocket_source_execution::probe",
        "commands::build::package_registry_solver::probe",
        "commands::build::package_publish::probe",
        "commands::bind::probe",
        "commands::bind::c_abi_binding_generator::probe",
        "commands::bind::cpp_binding_generator::probe",
        "commands::lint::probe",
        "commands::db::probe",
        "commands::test::probe",
        "commands::serve::serve_test::arguments_and_fixtures::probe",
        "commands::serve::serve_test::dynamic_dispatch::probe",
        "commands::serve::serve_test::observability_and_packages::probe",
        "commands::serve::serve_test::route_dispatch::probe",
        "commands::serve::serve_test::static_fallbacks::probe",
        "commands::serve::serve_test::upgrades_and_acme::probe",
        "commands::serve::handler_cache::invocation::probe",
        "commands::serve::handler_cache::response_policy_test::probe",
        "commands::serve::handler_cache::request_projection::probe",
        "commands::serve::handler_cache::handler_cache_generation_test::probe",
        "commands::serve::handler_cache::protocol_capability::probe",
        "commands::serve::handler::probe",
        "commands::serve::handler::response_bridge::probe",
        "commands::serve::handler::websocket_invocation::probe",
        "commands::serve::tls::acme_runtime::tls_test::cache_custody::probe",
        "commands::serve::tls::acme_runtime::tls_test::tls_and_acme_fixtures::probe",
        "commands::serve::hyper_server::hyper_server_test::json_body::probe",
        "commands::serve::hyper_server::hyper_server_test::sse_source::probe",
        "commands::serve::hyper_server::probe",
        "commands::emit_js::template_runtime::template_runtime_test::generated_js_template_runtime_matches_vm_shared_fixture_corpus",
        "commands::compiler::native_ir::probe",
        "compiler::native_ir::probe",
        "compiler::native_ir::compiler::typeck::probe",
        "compiler::typeck::probe",
        "compiler::typeck::runtime::probe",
        "compiler::new_module::probe",
        "compiler::template_runtime::probe",
        "runtime::vm::probe",
        "new_top_level::probe",
        "quality::probe",
        "compiler::comprehension::probe",
    ]);
    for (prefix, additional) in [
        ("commands::bind::c_abi_binding_generator::future_", 3),
        ("commands::bind::cpp_binding_generator::future_", 3),
        ("commands::lint::future_", 3),
        ("commands::emit_js::future_", 3),
        ("commands::db::future_", 2),
        ("commands::test::future_", 2),
        ("commands::future_", 31),
        ("compiler::native_ir::future_", 30),
        ("compiler::typeck::future_", 30),
        ("compiler::future_", 30),
        ("runtime::future_", 31),
        ("new_top_level_", 31),
    ] {
        for index in 0..additional {
            all.insert(format!("{prefix}{index}::probe"));
        }
    }
    let mut phases = crate::phase_plan::terlan_library_partitions();
    phases.push(terlan_integration_phase());
    let expected = validate(&all, &BTreeSet::new(), &phases, false, TIER_INVENTORY).unwrap();
    assert_eq!(
        expected
            .values()
            .map(|selection| selection.passed.len())
            .sum::<usize>(),
        all.len()
    );
    let selected_by = |prefix: &str| {
        expected
            .iter()
            .filter(|(phase, _)| phase.starts_with(prefix))
            .map(|(_, selection)| selection.passed.len())
            .sum::<usize>()
    };
    assert_eq!(selected_by("Terlan library remainder shard "), 32);
    assert_eq!(expected["Terlan build arguments"].passed.len(), 1);
    assert_eq!(expected["Terlan browser build artifacts"].passed.len(), 1);
    assert_eq!(expected["Terlan VM build artifacts"].passed.len(), 1);
    assert_eq!(expected["Terlan build debug evidence"].passed.len(), 1);
    assert_eq!(expected["Terlan build dependency closure"].passed.len(), 1);
    assert_eq!(expected["Terlan build project layout"].passed.len(), 1);
    assert_eq!(expected["Terlan JavaScript build shapes"].passed.len(), 1);
    assert_eq!(expected["Terlan build test remainder"].passed.len(), 1);
    assert_eq!(expected["Terlan build manifests"].passed.len(), 1);
    assert_eq!(expected["Terlan VM artifact builds"].passed.len(), 1);
    assert_eq!(expected["Terlan build orchestration"].passed.len(), 1);
    assert_eq!(expected["Terlan browser build primitives"].passed.len(), 1);
    assert_eq!(
        expected["Terlan browser manifest discovery"].passed.len(),
        1
    );
    assert_eq!(
        expected["Terlan browser manifest validation"].passed.len(),
        1
    );
    assert_eq!(expected["Terlan browser package source"].passed.len(), 1);
    assert_eq!(expected["Terlan browser callbacks"].passed.len(), 1);
    assert_eq!(expected["Terlan browser handler routes"].passed.len(), 1);
    assert_eq!(expected["Terlan browser route manifests"].passed.len(), 1);
    assert_eq!(
        expected["Terlan browser route serialization"].passed.len(),
        1
    );
    assert_eq!(expected["Terlan browser VM routes"].passed.len(), 1);
    assert_eq!(expected["Terlan browser WebSockets"].passed.len(), 1);
    assert_eq!(expected["Terlan package registry builds"].passed.len(), 1);
    assert_eq!(
        expected["Terlan package publication builds"].passed.len(),
        1
    );
    assert_eq!(expected["Terlan build command remainder"].passed.len(), 1);
    for phase in [
        "Terlan serve arguments",
        "Terlan dynamic serve dispatch",
        "Terlan serve package validation",
        "Terlan serve route dispatch",
        "Terlan serve static fallbacks",
        "Terlan serve upgrades",
        "Terlan serve response policy",
        "Terlan serve request routing",
        "Terlan serve cache generation",
        "Terlan serve cache protocols",
        "Terlan serve response bridge",
        "Terlan serve WebSocket invocation",
        "Terlan serve handler remainder",
        "Terlan TLS cache custody",
        "Terlan TLS and ACME fixtures",
        "Terlan Hyper JSON bodies",
        "Terlan Hyper SSE source",
        "Terlan Hyper remainder",
    ] {
        assert_eq!(expected[phase].passed.len(), 1, "{phase}");
    }
    assert_eq!(expected["Terlan serve cache invocation"].passed.len(), 1);
    assert_eq!(expected["Terlan serve command remainder"].passed.len(), 1);
    assert_eq!(selected_by("Terlan C bindings shard "), 4);
    assert_eq!(selected_by("Terlan C++ bindings shard "), 4);
    assert_eq!(expected["Terlan binding command remainder"].passed.len(), 1);
    assert_eq!(selected_by("Terlan lint commands shard "), 4);
    assert_eq!(selected_by("Terlan JavaScript emission shard "), 4);
    assert_eq!(selected_by("Terlan database commands shard "), 3);
    assert_eq!(selected_by("Terlan test commands shard "), 3);
    assert_eq!(selected_by("Terlan command remainder shard "), 32);
    assert_eq!(selected_by("Terlan native IR shard "), 32);
    assert_eq!(selected_by("Terlan type checker shard "), 32);
    assert_eq!(selected_by("Terlan compiler shard "), 32);
    assert_eq!(selected_by("Terlan runtime shard "), 32);
    phases[0].args.push("runtime::");
    assert!(validate(&all, &BTreeSet::new(), &phases, false, TIER_INVENTORY).is_err());
}

#[test]
fn native_http_execution_has_one_integration_owner() {
    let executions = names(&[
        "commands::serve::serve_test::dynamic_dispatch::hyper_request_handler_executes_dynamic_handler_with_vm_runtime",
        "commands::serve::serve_test::dynamic_dispatch::vm_stream_request_executes_dynamic_handler_without_hyper",
    ]);
    let mut all = executions.clone();
    let fallback = "commands::serve::serve_test::dynamic_dispatch::hyper_request_handler_prefers_dynamic_handler_over_file_fallback";
    all.insert(fallback.to_owned());
    let phases = normal_phases();
    let expected = validate(&all, &BTreeSet::new(), &phases, false, TIER_INVENTORY).unwrap();
    assert_eq!(
        expected["Terlan union-feature integration"].passed,
        executions
    );
    assert_eq!(expected["Terlan library"].passed, names(&[fallback]));
    assert_eq!(phases[0].tier, ValidationTier::Integration);
}

#[test]
fn inventory_parser_rejects_malformed_or_duplicate_records() {
    for output in [
        b"probe: test\nprobe: test\n".as_slice(),
        b"probe: benchmark\n",
        b": test\n",
        b"white space: test\n",
        b"test result: ok. 0 passed\n",
        b"\xff: test\n",
        b"\n",
    ] {
        assert!(parse(output).is_err(), "unexpectedly accepted {output:?}");
    }
    assert_eq!(
        parse(b"one: test\r\ntwo: test\r\n").unwrap(),
        names(&["one", "two"])
    );
    assert!(parse(b"").unwrap().is_empty());
}

#[test]
fn selection_matches_exact_filters_or_filters_and_skips() {
    let inventory = names(&["a", "ab", "b", "quality::probe"]);
    assert_eq!(
        select(&inventory, &["a", "b", "--skip", "ab"]).unwrap(),
        vec![
            &"a".to_string(),
            &"b".to_string(),
            &"quality::probe".to_string()
        ]
    );
    assert_eq!(
        select(&inventory, &["a", "--exact"]).unwrap(),
        vec![&"a".to_string()]
    );
    assert_eq!(
        select(&inventory, &["--exact", "--skip", "a"])
            .unwrap()
            .len(),
        3
    );
    for invalid in [&["--skip"][..], &["--include-ignored"][..], &["--list"][..]] {
        assert!(select(&inventory, invalid).is_err());
    }
}

#[test]
fn phase_expectations_include_selected_ignores_but_exclude_filtered_names() {
    let all = names(&["unit", "future", "quality::probe", "quality::future"]);
    let ignored = names(&["future", "quality::future"]);
    let tiers = "selector\ttier\towner\tisolation\nfuture\tintegration\texternal\tfixture\nquality::future\tintegration\texternal\tfixture\n";
    let expected = validate(&all, &ignored, &normal_phases(), false, tiers).unwrap();
    assert_eq!(expected["Terlan library"].passed, names(&["unit"]));
    assert_eq!(expected["Terlan library"].ignored, names(&["future"]));
    assert_eq!(expected["Terlan library"].filtered, 2);
    assert_eq!(
        expected["Terlan union-feature integration"].passed,
        names(&["quality::probe"])
    );
    assert_eq!(
        expected["Terlan union-feature integration"].ignored,
        names(&["quality::future"])
    );
    assert_eq!(expected["Terlan union-feature integration"].filtered, 2);
}

#[test]
fn compiled_inventory_requires_complete_nonoverlapping_nonempty_phases() {
    let all = names(&["unit", "quality::probe", "lsp::probe"]);
    let ignored = BTreeSet::new();
    validate(&all, &ignored, &normal_phases(), false, TIER_INVENTORY).unwrap();
    validate(
        &all,
        &ignored,
        &[terlan_integration_phase()],
        true,
        TIER_INVENTORY,
    )
    .unwrap();
    assert!(validate(
        &all,
        &ignored,
        &[terlan_integration_phase()],
        false,
        TIER_INVENTORY
    )
    .is_err());
    assert!(validate(&all, &ignored, &normal_phases(), true, TIER_INVENTORY).is_err());
    assert!(validate(&BTreeSet::new(), &ignored, &[], false, TIER_INVENTORY).is_err());
    assert!(validate(&all, &names(&["missing"]), &[], false, TIER_INVENTORY).is_err());
    let mut duplicate = normal_phases();
    duplicate.push(terlan_integration_phase());
    assert!(validate(&all, &ignored, &duplicate, false, TIER_INVENTORY).is_err());
    let mut stale = normal_phases();
    stale.push(ignored_std_collection_phase());
    assert!(validate(&all, &ignored, &stale, false, TIER_INVENTORY)
        .unwrap_err()
        .detail
        .contains("zero runnable tests"));
}

#[test]
fn ignored_ownership_must_agree_with_the_declared_tier() {
    let phase = ignored_std_collection_phase();
    let selector = phase.args[0];
    let all = names(&["unit", "quality::probe", selector]);
    let ignored = names(&[selector]);
    let mut phases = normal_phases();
    phases.push(phase);
    validate(&all, &ignored, &phases, false, TIER_INVENTORY).unwrap();
    assert!(validate(&all, &ignored, &normal_phases(), false, TIER_INVENTORY).is_err());
    assert!(validate(&all, &BTreeSet::new(), &phases, false, TIER_INVENTORY).is_err());
    for row in [
        format!("{selector}\tintegration\tother-owner\tisolation"),
        format!("{selector}\tfast-unit\tterlan-test-orchestrator\tisolation"),
        format!("{selector}\tintegration\tterlan-test-orchestrator"),
        String::new(),
    ] {
        let tiers = format!("selector\ttier\towner\tisolation\n{row}\n");
        assert!(validate(&all, &ignored, &phases, false, &tiers).is_err());
    }
}

#[test]
fn scoped_execution_retains_complete_ignored_ownership() {
    let platform = crate::phase_plan::test_phases(false)
        .into_iter()
        .find(|phase| phase.name == "generated C++ package evidence")
        .unwrap();
    let selector = platform.args[0];
    let all = names(&["unit", "quality::probe", selector]);
    let ignored = names(&[selector]);
    let selected = normal_phases();
    let mut ownership = selected.clone();
    ownership.push(platform);
    validate_with_ownership(&all, &ignored, &selected, &ownership, false, TIER_INVENTORY).unwrap();
    assert!(validate(&all, &ignored, &selected, false, TIER_INVENTORY).is_err());

    let mut duplicated = ownership.clone();
    duplicated.push(ownership.last().unwrap().clone());
    assert!(validate_with_ownership(
        &all,
        &ignored,
        &selected,
        &duplicated,
        false,
        TIER_INVENTORY,
    )
    .unwrap_err()
    .detail
    .contains("duplicate declared owners"));

    let mut wrong_selection = selected.clone();
    let mut wrong_platform = ownership.last().unwrap().clone();
    wrong_platform.tier = ValidationTier::Integration;
    wrong_selection.push(wrong_platform);
    assert!(validate_with_ownership(
        &all,
        &ignored,
        &wrong_selection,
        &ownership,
        false,
        TIER_INVENTORY,
    )
    .unwrap_err()
    .detail
    .contains("selected outside its declared owner"));
}

#[test]
fn one_hosted_library_shard_retains_complete_canonical_ownership() {
    let all = names(&[
        "unit_a", "unit_b", "unit_c", "unit_d", "unit_e", "unit_f", "unit_g", "unit_h",
    ]);
    let ownership = crate::phase_plan::terlan_library_shards();
    let selected = vec![ownership[0].clone()];
    let first_shard_names = all
        .iter()
        .step_by(crate::phase_plan::LIBRARY_SHARD_COUNT)
        .cloned()
        .collect::<BTreeSet<_>>();
    let expected = validate_with_ownership(
        &all,
        &BTreeSet::new(),
        &selected,
        &ownership,
        false,
        TIER_INVENTORY,
    )
    .unwrap();

    assert_eq!(expected.len(), 1);
    assert_eq!(expected[ownership[0].name].passed, first_shard_names);
}

#[test]
fn external_library_coverage_replaces_internal_shard_ownership() {
    let external = canonical_ownership_phases(true, None).unwrap();
    let internal = canonical_ownership_phases(false, None).unwrap();

    assert!(!external
        .iter()
        .any(|phase| phase.name.starts_with("Terlan library shard ")));
    assert_eq!(
        internal
            .iter()
            .filter(|phase| phase.name.starts_with("Terlan library shard "))
            .count(),
        crate::phase_plan::LIBRARY_SHARD_COUNT
    );
}

#[test]
fn external_ignored_tests_are_declared_but_not_replayed() {
    let selector = "commands::serve::handler_cache::multicore_performance_test::multicore_runtime_width_matrix_records_workloads_and_owner_overlap";
    validate(
        &names(&["unit", "quality::probe", selector]),
        &names(&[selector]),
        &normal_phases(),
        false,
        TIER_INVENTORY,
    )
    .unwrap();
    let unknown = "undeclared_ignored_test";
    assert!(validate(
        &names(&["unit", "quality::probe", unknown]),
        &names(&[unknown]),
        &normal_phases(),
        false,
        TIER_INVENTORY
    )
    .is_err());
}

#[test]
fn real_compiled_inventory_checks_selectors_without_executing_tests() {
    let fixture = temporary_fixture("test-inventory");
    fs::write(fixture.0.join("Cargo.toml"), "[package]\nname = \"terlan\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[lib]\npath = \"lib.rs\"\n[workspace]\n").unwrap();
    fs::write(
        fixture.0.join("lib.rs"),
        concat!(
            "#[test] fn unit() { panic!(\"inventory must not execute tests\"); }\n",
            "mod quality { #[test] fn probe() { panic!(\"not an execution phase\"); } }\n",
            "#[test] #[ignore] fn separate_owner() { panic!(\"ignored\"); }\n",
        ),
    )
    .unwrap();
    let output = run_closed_command_captured(
        Command::new(cargo_program())
            .current_dir(&fixture.0)
            .args([
                "test",
                "--offline",
                "--lib",
                "--no-run",
                "--message-format=json",
                "--target-dir",
            ])
            .arg(fixture.0.join("target")),
        Duration::from_secs(30),
    )
    .unwrap();
    let harness = crate::cargo_harness_admission::select(
        &output,
        &fixture.0,
        ProcessControl::new(Duration::from_secs(5)),
    )
    .unwrap()
    .executable;
    let mut launches = 0;
    let mut observe = |pid| {
        assert!(pid > 0);
        launches += 1;
        Ok(())
    };
    let control = ProcessControl::new(Duration::from_secs(5));
    let environment = execution_environment::ExecutionEnvironment::capture().unwrap();
    let all = list(&harness, false, &environment, control, &mut observe).unwrap();
    let ignored = list(&harness, true, &environment, control, &mut observe).unwrap();
    assert_eq!(launches, 2);
    assert_eq!(all, names(&["unit", "quality::probe", "separate_owner"]));
    let inventory = fixture.0.join("owners.txt");
    publish_for_owners(&harness, &inventory, &environment, control).unwrap();
    assert_eq!(parse(&fs::read(&inventory).unwrap()).unwrap(), all);
    assert_eq!(ignored, names(&["separate_owner"]));
    let tiers =
        "selector\ttier\towner\tisolation\nseparate_owner\tintegration\texternal\tfixture\n";
    validate(&all, &ignored, &normal_phases(), false, tiers).unwrap();
    let mut stale = normal_phases();
    stale.push(ignored_std_collection_phase());
    assert!(validate(&all, &ignored, &stale, false, tiers).is_err());
}

#[cfg(unix)]
#[test]
fn empty_successful_executable_fails_before_test_phases() {
    let fixture = temporary_fixture("empty-inventory");
    let report = fixture.0.join("report.json");
    let mut ledger = launch_ledger::LaunchLedger::new(&report, 1, Duration::from_secs(5)).unwrap();
    let control = ProcessControl::new(Duration::from_secs(5));
    let mut executables = crate::executable_binding::ExecutableBinding::capture(
        &[("fixture", Path::new("/bin/true").to_path_buf())],
        control,
    )
    .unwrap();
    executables
        .bind_harness(Path::new("/bin/true"), control)
        .unwrap();
    let error = prepare(
        &normal_phases(),
        false,
        ProcessControl::new(Duration::from_secs(5)),
        &executables,
        &execution_environment::ExecutionEnvironment::capture().unwrap(),
        &mut ledger,
    )
    .unwrap_err();
    assert_eq!(error.outcome, "test-inventory-failed");
    assert!(ledger.finish().is_err());
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&report).unwrap()).unwrap();
    assert_eq!(value["decision"], "fail");
    assert_eq!(value["direct_process_launch_count"], 2);
    assert_eq!(value["direct_cargo_launch_count"], 0);
    assert_eq!(value["phases"][1]["outcome"], "test-inventory-failed");
}
