use super::*;

/// A shared image failure must leave every module pending on the next run.
#[test]
fn failed_native_image_never_caches_unexecuted_tests() {
    let dir = crate::support::test_fs::TestDirectory::new("native_suite", "failed_image");
    let root = dir.path();
    let tests = root.join("tests");
    fs::create_dir_all(tests.join("app")).expect("create tests");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"tests\"]\n",
    )
    .expect("write manifest");
    for module in ["FirstTest", "SecondTest"] {
        fs::write(
            tests.join(format!("app/{module}.terl")),
            format!("module app.{module}.\n\n@test\npub passes(): Bool -> true.\n"),
        )
        .expect("write test");
    }
    let state = CliState {
        out_dir: root.join("out"),
        cache_dir: Some(root.join(".terlan")),
        ..CliState::default()
    };
    let execute = || {
        run(
            CliCommand {
                verb: Some("test".into()),
                args: vec![tests.to_string_lossy().into_owned()],
            },
            state.clone(),
        )
    };
    let workspace = state.out_dir.join("test-aot");
    fs::create_dir_all(&state.out_dir).expect("create output");
    fs::write(&workspace, b"occupied").expect("block native image construction");
    let results = root.join(".terlan/test-results/terlan-vm");
    for _ in 0..2 {
        assert_eq!(execute(), ExitCode::from(1));
        assert!(!results.exists() || fs::read_dir(&results).unwrap().next().is_none());
    }
    fs::remove_file(&workspace).expect("unblock native image construction");
    assert_eq!(execute(), ExitCode::SUCCESS);
    assert_eq!(fs::read_dir(&results).expect("completed tests").count(), 2);
    fs::remove_dir_all(&workspace).expect("remove image");
    assert_eq!(execute(), ExitCode::SUCCESS);
    assert!(
        !workspace.exists(),
        "successful modules must remain reusable"
    );
}

/// Verifies `--no-run` admits the native test image without executing it.
#[test]
fn native_no_run_compiles_failing_test_without_claiming_execution() {
    let dir = crate::support::test_fs::TestDirectory::new("native_no_run", "compile_only");
    let source = dir.path().join("CompileOnlyTest.terl");
    fs::write(
        &source,
        "module compile_only.\n\n@test\npub fails_if_executed(): Bool -> false.\n",
    )
    .expect("write compile-only fixture");
    let state = CliState {
        out_dir: dir.path().join("out"),
        cache_dir: Some(dir.path().join("cache")),
        native_policy: NativePolicy::NativeBoundaryOptional,
        ..CliState::default()
    };

    assert_eq!(
        run(
            CliCommand {
                verb: Some("test".into()),
                args: vec![source.to_string_lossy().into_owned(), "--no-run".into()],
            },
            state,
        ),
        ExitCode::SUCCESS
    );
}

#[test]
fn native_declarations_execute_inferred_regex_bindings_on_fresh_and_cached_images() {
    let dir = crate::support::test_fs::TestDirectory::new("native_declarations", "regex_execution");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../std/regex/RegexTest.terl");
    let state = CliState {
        out_dir: dir.path().join("out"),
        cache_dir: Some(dir.path().join("cache")),
        native_policy: NativePolicy::NativeBoundaryOptional,
        ..CliState::default()
    };
    let command = || CliCommand {
        verb: Some("test".into()),
        args: vec![
            source.to_string_lossy().into_owned(),
            "--target".into(),
            "terlan-vm".into(),
            "--name".into(),
            "matching_line_numbers_preserves_one_based_source_order".into(),
            "--name".into(),
            "compile_reports_invalid_pattern".into(),
        ],
    };
    assert_eq!(run(command(), state.clone()), ExitCode::SUCCESS);
    assert_eq!(run(command(), state), ExitCode::SUCCESS);
}

/// Returns whether a Terlan source contains public executable functions.
///
/// Inputs:
/// - `source`: Terlan module source text.
///
/// Output:
/// - `true` when a line looks like a public function or receiver method.
///
/// Transformation:
/// - Uses line starts to distinguish executable declarations from public type
///   declarations without parsing the full module in this unit test.
fn has_executable_public_function(source: &str) -> bool {
    source.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("pub (") || {
            trimmed.starts_with("pub ")
                && !trimmed.starts_with("pub mut ")
                && !trimmed.starts_with("pub type ")
                && !trimmed.starts_with("pub opaque type ")
                && !trimmed.starts_with("pub struct ")
                && !trimmed.starts_with("pub trait ")
                && trimmed.contains('(')
        }
    })
}

/// Verifies only receiver-local `mut` marks public mutable receiver methods.
#[test]
fn executable_public_function_scan_rejects_pub_mut_receiver_spelling() {
    assert!(has_executable_public_function(
        "pub (mut values: Vector[T]) push(value: T): Unit ->\n    Unit.\n"
    ));
    assert!(!has_executable_public_function(
        "pub mut (values: Vector[T]) push(value: T): Unit ->\n    Unit.\n"
    ));
}

/// Verifies test manifest JSON serialization.
///
/// Inputs:
/// - Synthetic discovered test metadata and a temporary output path.
///
/// Output:
/// - Assertions over decoded JSON fields.
///
/// Transformation:
/// - Writes a manifest file, decodes it through `serde_json`, then removes
///   the temporary file.
#[test]
fn write_test_manifest_records_source_target_and_spans() {
    let path = std::env::temp_dir().join(format!(
        "terlan_test_manifest_unit_{}_{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    write_test_manifest(
        &path,
        "tests/SampleTest.terl",
        "tests.SampleTest",
        "erlang",
        "erlang",
        &[DiscoveredTest {
            name: "sample".to_string(),
            kind: TestKind::Test,
            span_start: 12,
            span_end: 34,
            literal_bool_result: Some(true),
        }],
    )
    .expect("write manifest");

    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("manifest text"))
            .expect("manifest json");
    let _ = fs::remove_file(&path);

    assert_eq!(json["source_path"], "tests/SampleTest.terl");
    assert_eq!(json["module_name"], "tests.SampleTest");
    assert_eq!(json["target"], "erlang");
    assert_eq!(json["target_profile"], "erlang");
    assert_eq!(json["tests"][0]["name"], "sample");
    assert_eq!(json["tests"][0]["kind"], "test");
    assert_eq!(json["tests"][0]["span_start"], 12);
    assert_eq!(json["tests"][0]["span_end"], 34);
}

/// Verifies test result manifest JSON serialization.
///
/// Inputs:
/// - Synthetic execution report and a temporary output path.
///
/// Output:
/// - Assertions over decoded JSON fields.
///
/// Transformation:
/// - Writes a result manifest file, decodes it through `serde_json`, then
///   removes the temporary file.
#[test]
fn write_test_result_manifest_records_outcomes_and_spans() {
    let path = std::env::temp_dir().join(format!(
        "terlan_test_result_manifest_unit_{}_{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let report = TestRunReport {
        native_image_digest: None,
        passed: 1,
        failed: 1,
        covered_callables: Default::default(),
        results: vec![
            TestRunResult {
                entered_native_callables: Default::default(),
                name: "passes".to_string(),
                kind: TestKind::Test,
                status: TestRunStatus::Passed,
                message: None,
                execution_nanoseconds: 11,
                benchmark_samples: None,
                benchmark_min_nanoseconds: None,
                benchmark_p95_nanoseconds: None,
                span_start: 10,
                span_end: 20,
            },
            TestRunResult {
                entered_native_callables: Default::default(),
                name: "fails".to_string(),
                kind: TestKind::Test,
                status: TestRunStatus::Failed,
                message: Some("assertion returned false".to_string()),
                execution_nanoseconds: 13,
                benchmark_samples: None,
                benchmark_min_nanoseconds: None,
                benchmark_p95_nanoseconds: None,
                span_start: 30,
                span_end: 40,
            },
        ],
    };
    write_test_result_manifest(
        &path,
        "tests/SampleTest.terl",
        "tests.SampleTest",
        "erlang",
        "erlang",
        &report,
        None,
    )
    .expect("write result manifest");

    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("manifest text"))
            .expect("manifest json");
    let _ = fs::remove_file(&path);

    assert_eq!(json["source_path"], "tests/SampleTest.terl");
    assert_eq!(json["passed"], 1);
    assert_eq!(json["failed"], 1);
    assert_eq!(json["tests"][0]["name"], "passes");
    assert_eq!(json["tests"][0]["kind"], "test");
    assert_eq!(json["tests"][0]["status"], "passed");
    assert!(json["tests"][0]["message"].is_null());
    assert_eq!(json["tests"][0]["execution_nanoseconds"], 11);
    assert!(json["tests"][0]["benchmark_samples"].is_null());
    assert_eq!(json["tests"][1]["name"], "fails");
    assert_eq!(json["tests"][1]["status"], "failed");
    assert_eq!(json["tests"][1]["message"], "assertion returned false");
    assert_eq!(json["tests"][1]["execution_nanoseconds"], 13);
    assert_eq!(json["tests"][1]["span_start"], 30);
}

/// Verifies validation-only JS reports preserve test metadata.
///
/// Inputs:
/// - Synthetic discovered test metadata.
///
/// Output:
/// - A not-executed report with validation messages and original spans.
///
/// Transformation:
/// - Converts discovered source tests into runner result entries without
///   executing target code.
#[test]
fn validation_report_does_not_count_compilation_as_execution() {
    let report = validation_report(&[DiscoveredTest {
        name: "smoke".to_string(),
        kind: TestKind::Test,
        span_start: 7,
        span_end: 19,
        literal_bool_result: Some(true),
    }]);

    assert_eq!(report.passed, 0);
    assert_eq!(report.failed, 0);
    assert!(!report.is_success());
    assert_eq!(report.results[0].name, "smoke");
    assert_eq!(report.results[0].status, TestRunStatus::NotExecuted);
    assert_eq!(
        report.results[0].message.as_deref(),
        Some("validated without runtime execution")
    );
    assert_eq!(report.results[0].span_start, 7);
    assert_eq!(report.results[0].span_end, 19);
}

/// Verifies repeated exact test selection keeps the complete named subset.
///
/// Inputs:
/// - Synthetic discovered tests and selectors `first` and `second`.
///
/// Output:
/// - A two-element selected test list in declaration order.
///
/// Transformation:
/// - Applies the same exact-name filter used by `terlc test --name`.
#[test]
fn select_tests_keeps_exact_selected_tests() {
    let selected = select_tests(
        vec![
            DiscoveredTest {
                name: "first".to_string(),
                kind: TestKind::Test,
                span_start: 1,
                span_end: 2,
                literal_bool_result: Some(true),
            },
            DiscoveredTest {
                name: "second".to_string(),
                kind: TestKind::Test,
                span_start: 3,
                span_end: 4,
                literal_bool_result: Some(true),
            },
        ],
        &["first".to_string(), "second".to_string()],
        "tests/SampleTest.terl",
        TestKind::Test,
    )
    .expect("selected tests");

    assert_eq!(
        selected
            .iter()
            .map(|test| test.name.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
}

/// Verifies missing exact test selection produces a clear diagnostic.
///
/// Inputs:
/// - Synthetic discovered tests and missing selector.
///
/// Output:
/// - Stable missing-test diagnostic.
///
/// Transformation:
/// - Applies the same exact-name filter used by `terlc test --name`.
#[test]
fn select_tests_rejects_missing_test_name() {
    let error = select_tests(
        vec![DiscoveredTest {
            name: "present".to_string(),
            kind: TestKind::Test,
            span_start: 1,
            span_end: 2,
            literal_bool_result: Some(true),
        }],
        &["present".to_string(), "missing".to_string()],
        "tests/SampleTest.terl",
        TestKind::Test,
    )
    .expect_err("missing selector");

    assert_eq!(
        error,
        "no @test declaration named `missing` found in tests/SampleTest.terl"
    );
}

/// Verifies JS validation writes source and result manifests.
///
/// Inputs:
/// - A temporary JS-compatible Terlan test module and command-local manifest
///   output flags.
///
/// Output:
/// - A nonzero command exit and manifest entries marked not executed.
///
/// Transformation:
/// - Runs the public test command entry point with `--target js`, then checks
///   that validation-only metadata is serialized with the JS target identity.
#[test]
fn run_js_tests_writes_incomplete_manifests_and_fails_closed() {
    let root = std::env::temp_dir().join(format!(
        "terlan_js_test_manifest_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp js test dir");
    let source_path = root.join("ManifestTest.terl");
    let manifest_path = root.join("test-manifest.json");
    let result_path = root.join("test-results.json");
    fs::write(
        &source_path,
        "module tests.js.ManifestTest.\n\n@test\npub smoke(): Bool ->\n    false.\n",
    )
    .expect("write js validation test source");

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                source_path.to_string_lossy().into_owned(),
                "--target".to_string(),
                "js".to_string(),
                "--emit-test-manifest".to_string(),
                manifest_path.to_string_lossy().into_owned(),
                "--emit-test-result-manifest".to_string(),
                result_path.to_string_lossy().into_owned(),
            ],
        },
        CliState {
            target_profile: TargetProfile::JsShared,
            ..CliState::default()
        },
    );
    assert_eq!(exit_code, ExitCode::from(1));

    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).expect("manifest text"))
            .expect("manifest json");
    let results: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result_path).expect("result text"))
            .expect("result json");
    let _ = fs::remove_dir_all(&root);

    assert_eq!(manifest["module_name"], "tests.js.ManifestTest");
    assert_eq!(manifest["target"], "js");
    assert_eq!(manifest["target_profile"], "js.shared");
    assert_eq!(manifest["tests"][0]["name"], "smoke");
    assert_eq!(results["target"], "js");
    assert_eq!(results["target_profile"], "js.shared");
    assert_eq!(results["passed"], 0);
    assert_eq!(results["failed"], 0);
    assert_eq!(results["not_executed"], 1);
    assert_eq!(results["tests"][0]["status"], "not_executed");
    assert!(results["native_callable_evidence"].is_null());
    assert_eq!(
        results["tests"][0]["entered_native_callables"],
        serde_json::json!([])
    );
    assert_eq!(
        results["tests"][0]["message"],
        "validated without runtime execution"
    );
}

/// Verifies scalar Terlan VM tests execute from a native image.
///
/// Inputs:
/// - A temporary `*Test.terl` module with multiple passing boolean `@test`
///   declarations.
///
/// Output:
/// - Successful command exit code.
///
/// Transformation:
/// - Runs two repeated exact-name selectors through the public command entry
///   point and verifies that their shared native closure emits one `.tvm`
///   image without transitional JSON.
#[test]
fn run_terlan_vm_tests_executes_bool_test() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_test_exec_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp vm test dir");
    let source_path = root.join("VmSmokeTest.terl");
    fs::write(
        &source_path,
        r#"module tests.vm.VmSmokeTest.

pub add_one(value: Int): Int ->
    value + 1.

pub actual_values(): List[Int] ->
    [add_one(1)].

pub expected_values(): List[Int] ->
    [2].

@test
pub smoke(): Bool ->
    1 + 2 == 3.

@test
pub float_smoke(): Bool ->
    1.5 + 2.25 > 3.0.

@test
pub managed_smoke(): Bool ->
    actual_values() == expected_values().
"#,
    )
    .expect("write vm test source");

    let out_dir = root.join("build");
    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                source_path.to_string_lossy().into_owned(),
                "--target".to_string(),
                "terlan-vm".to_string(),
                "--name".to_string(),
                "smoke".to_string(),
                "--name".to_string(),
                "managed_smoke".to_string(),
            ],
        },
        CliState {
            out_dir: out_dir.clone(),
            cache_dir: Some(root.join("cache")),
            ..CliState::default()
        },
    );
    let image = out_dir.join("test-aot/tests_vm_VmSmokeTest/vm/tests_vm_VmSmokeTest.tvm");
    assert!(
        image.is_file(),
        "missing native test image: {}",
        image.display()
    );
    assert!(
        !image.with_extension("tvm.json").exists(),
        "native test execution emitted transitional JSON"
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(exit_code, ExitCode::SUCCESS);
}

#[test]
fn run_wasm_tests_executes_scalar_contract_from_source() {
    let root = std::env::temp_dir().join(format!(
        "terlan_wasm_test_exec_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp Wasm test dir");
    let source_path = root.join("AbiTest.terl");
    fs::write(
        &source_path,
        "module tests.wasm.AbiTest.\n\nimport std.wasm.Abi.{F32, F64, I32, I64}.\n\npub identity_i32(value: I32): I32 -> value.\npub identity_i64(value: I64): I64 -> value.\npub identity_f32(value: F32): F32 -> value.\npub identity_f64(value: F64): F64 -> value.\n\n@test\npub scalar_contract_executes(): Bool -> 20 + 22 == 42.\n",
    )
    .expect("write Wasm test source");
    let state = CliState {
        out_dir: root.join("build"),
        ..CliState::default()
    };

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                source_path.to_string_lossy().into_owned(),
                "--target".to_string(),
                "wasm".to_string(),
            ],
        },
        state,
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(exit_code, ExitCode::SUCCESS);
}

/// Verifies bare `terlc test <file>` uses the Terlan VM by default.
///
/// Inputs:
/// - A temporary `*Test.terl` module with one VM-supported boolean `@test`.
///
/// Output:
/// - Successful command exit code without passing `--target`.
///
/// Transformation:
/// - Runs the public test command entry point through the default target
///   selection, proving the implicit lane is the compiler-owned VM rather than
///   Vm.
#[test]
fn run_test_defaults_to_terlan_vm_execution() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_test_default_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp default vm test dir");
    let source_path = root.join("DefaultVmTest.terl");
    fs::write(
        &source_path,
        "module tests.vm.DefaultVmTest.\n\n@test\npub smoke(): Bool ->\n    2 + 2 == 4.\n",
    )
    .expect("write default vm test source");

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![source_path.to_string_lossy().into_owned()],
        },
        CliState::default(),
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(exit_code, ExitCode::SUCCESS);
}

/// Verifies project-directory tests use the VM default lane.
///
/// Inputs:
/// - A temporary Terlan project with `terlan.toml`, one `src` module, and one
///   `tests` module importing that source-root module.
///
/// Output:
/// - Successful command exit code without passing `--target`.
///
/// Transformation:
/// - Runs the public `terlc test <project>/tests` entry point so project
///   source-root preparation and directory test execution both happen on the
///   compiler-owned VM default lane.
#[test]
fn run_project_directory_tests_default_to_vm_and_prepare_source_roots() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_project_test_default_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(root.join("src/app")).expect("create project source dir");
    fs::create_dir_all(root.join("tests/app")).expect("create project test dir");
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "app"
version = "0.0.0"

[build]
source_roots = ["src"]
"#,
    )
    .expect("write project manifest");
    fs::write(
        root.join("src/app/Math.terl"),
        concat!(
            "module app.Math.\n\n",
            "import std.vm.Bytes.\n\n",
            "pub add(x: Int, y: Int): Int ->\n",
            "    x + y.\n\n",
            "pub values(): List[Int] ->\n",
            "    [4, 5].\n\n",
            "pub second(): Int ->\n",
            "    values()[1].\n\n",
            "pub bytes_second(): Int ->\n",
            "    Bytes.from_list(values()).to_list()[1].\n",
        ),
    )
    .expect("write project source");
    fs::write(
        root.join("tests/app/MathTest.terl"),
        concat!(
            "module app.MathTest.\n\n",
            "import app.Math.\n\n",
            "@test\n",
            "pub project_source_import_is_available(): Bool ->\n",
            "    Math.add(2, 3) == 5.\n\n",
            "@test\n",
            "pub project_source_list_index_is_available(): Bool ->\n",
            "    Math.second() == 5.\n\n",
            "@test\n",
            "pub project_source_bytes_round_trip_is_available(): Bool ->\n",
            "    Math.bytes_second() == 5.\n",
        ),
    )
    .expect("write project test");
    fs::write(
        root.join("tests/app/SecondTest.terl"),
        concat!(
            "module app.SecondTest.\n\n",
            "import app.Math.\n\n",
            "@test\n",
            "pub second_module_uses_shared_source(): Bool ->\n",
            "    Math.add(20, 22) == 42.\n",
        ),
    )
    .expect("write second project test");

    let command = || CliCommand {
        verb: Some("test".to_string()),
        args: vec![root.join("tests").to_string_lossy().into_owned()],
    };
    let state = CliState {
        out_dir: root.join("out"),
        cache_dir: Some(root.join(".terlan")),
        ..CliState::default()
    };
    let unused_source = root.join("src/app/Unused.terl");
    fs::write(
        &unused_source,
        "module app.Unused.\npub invalid(): Int -> \"not an int\".\n",
    )
    .expect("write invalid unimported project source");
    let reachable_state = CliState {
        out_dir: root.join("reachable-out"),
        cache_dir: Some(root.join(".terlan-reachable")),
        ..CliState::default()
    };
    let reachable_exit_code = run(command(), reachable_state);
    let coverage_command = || CliCommand {
        verb: Some("test".to_string()),
        args: vec![
            root.join("tests").to_string_lossy().into_owned(),
            "--coverage".to_string(),
            "--coverage-threshold".to_string(),
            "0".to_string(),
        ],
    };
    let coverage_state = CliState {
        out_dir: root.join("coverage-out"),
        cache_dir: Some(root.join(".terlan-coverage")),
        ..CliState::default()
    };
    assert_eq!(
        run(coverage_command(), coverage_state),
        ExitCode::from(1),
        "directory coverage must validate every project implementation"
    );
    fs::write(
        &unused_source,
        "module app.Unused.\npub valid(): Int -> 7.\n",
    )
    .expect("repair unimported project source");
    let exit_code = run(command(), state.clone());
    let suite_workspaces = fs::read_dir(root.join("out/test-aot"))
        .expect("shared suite output")
        .count();
    assert_eq!(suite_workspaces, 1, "directory tests must build one suite");

    fs::remove_dir_all(root.join("out/test-aot")).expect("remove suite output");
    let cached_exit_code = run(command(), state.clone());
    assert!(
        !root.join("out/test-aot").exists(),
        "unchanged test modules must not rebuild a native suite"
    );
    fs::write(
        root.join("tests/app/SecondTest.terl"),
        concat!(
            "module app.SecondTest.\n\n",
            "import app.Math.\n\n",
            "@test\n",
            "pub second_module_uses_shared_source(): Bool ->\n",
            "    Math.add(21, 21) == 42.\n",
        ),
    )
    .expect("change one test module");
    let changed_exit_code = run(command(), state);
    assert!(
        root.join("out/test-aot").is_dir(),
        "a changed test module must rebuild the suite"
    );
    assert_eq!(
        fs::read_dir(root.join(".terlan/test-results/terlan-vm"))
            .expect("test result cache")
            .count(),
        3,
        "changing one test must preserve the sibling module result"
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(exit_code, ExitCode::SUCCESS);
    assert_eq!(reachable_exit_code, ExitCode::SUCCESS);
    assert_eq!(cached_exit_code, ExitCode::SUCCESS);
    assert_eq!(changed_exit_code, ExitCode::SUCCESS);
}
