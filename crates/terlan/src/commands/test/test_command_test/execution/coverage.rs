use super::*;

/// Verifies a focused coverage gate can name its production ownership boundary.
///
/// Inputs:
/// - One subject module importing a helper module with an uncovered declaration.
/// - A focused test that executes every declaration in the subject module.
///
/// Output:
/// - Package-wide coverage detects the uncovered helper declaration.
/// - Explicit subject ownership reaches 100% without weakening execution.
///
/// Transformation:
/// - Keeps the helper in the compilation closure while restricting the
///   denominator to the production source paired with the focused test.
#[test]
fn focused_coverage_sources_exclude_unowned_transitive_declarations() {
    let root = std::env::temp_dir().join(format!(
        "terlan_focused_coverage_ownership_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(root.join("src/app")).expect("create app source dir");
    fs::create_dir_all(root.join("tests/app")).expect("create app test dir");
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "app"
version = "0.0.0"

[build]
source_roots = ["src"]
"#,
    )
    .expect("write app manifest");
    fs::write(
        root.join("src/app/Support.terl"),
        "module app.Support.\n\npub increment(value: Int): Int ->\n    value + 1.\n\npub uncovered(value: Int): Int ->\n    value - 1.\n\npub choose(covered: Bool, value: Int): Int ->\n    if {\n        covered -> increment(value);\n        _ -> uncovered(value)\n    }.\n",
    )
    .expect("write support source");
    let subject = root.join("src/app/Subject.terl");
    fs::write(
        &subject,
        "module app.Subject.\n\nimport app.Support.{choose}.\n\npub answer(): Int ->\n    choose(true, 41).\n",
    )
    .expect("write subject source");
    let test = root.join("tests/app/SubjectTest.terl");
    fs::write(
        &test,
        "module app.SubjectTest.\n\nimport app.Subject.{answer}.\n\n@test\npub answer_is_covered(): Bool ->\n    answer() == 42.\n",
    )
    .expect("write subject test");

    let command = |coverage_source: Option<&std::path::Path>| {
        let mut args = vec![
            test.to_string_lossy().into_owned(),
            "--coverage".to_string(),
            "--coverage-threshold".to_string(),
            "100".to_string(),
        ];
        if let Some(source) = coverage_source {
            args.push("--coverage-source".to_string());
            args.push(source.to_string_lossy().into_owned());
        }
        CliCommand {
            verb: Some("test".to_string()),
            args,
        }
    };
    let package_result = run(command(None), CliState::default());
    let focused_result = run(command(Some(&subject)), CliState::default());
    let _ = fs::remove_dir_all(&root);

    assert_eq!(package_result, ExitCode::from(1));
    assert_eq!(focused_result, ExitCode::SUCCESS);
}

/// Verifies explicit multi-project paths share one command-level coverage gate.
///
/// The application test covers one dependency declaration and the dependency's
/// own test covers the other. Neither project image reaches 100% alone, while
/// their combined command evidence does.
#[test]
fn explicit_multi_project_paths_aggregate_coverage_before_threshold() {
    let root = std::env::temp_dir().join(format!(
        "terlan_multi_project_coverage_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let app = root.join("app");
    let dependency = root.join("dependency");
    for directory in [
        app.join("src/app"),
        app.join("tests/app"),
        dependency.join("src/dependency"),
        dependency.join("tests/dependency"),
    ] {
        fs::create_dir_all(directory).expect("create coverage fixture directory");
    }
    fs::write(
        app.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\"]\n\n[dependencies]\ndependency = { path = \"../dependency\" }\n",
    )
    .expect("write app manifest");
    fs::write(
        dependency.join("terlan.toml"),
        "[package]\nname = \"dependency\"\nversion = \"0.0.0\"\nnamespace = \"dependency\"\n\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n",
    )
    .expect("write dependency manifest");
    let dependency_source = dependency.join("src/dependency/Values.terl");
    fs::write(
        &dependency_source,
        "module dependency.Values.\n\npub first(): Int -> 1.\n\npub second(): Int -> 2.\n",
    )
    .expect("write dependency source");
    let app_source = app.join("src/app/Main.terl");
    fs::write(
        &app_source,
        "module app.Main.\n\nimport dependency.Values.{first}.\n\npub use_first(): Int -> first().\n",
    )
    .expect("write app source");
    let app_test = app.join("tests/app/MainTest.terl");
    fs::write(
        &app_test,
        "module app.MainTest.\n\nimport app.Main.{use_first}.\n\n@test\npub first_is_covered(): Bool -> use_first() == 1.\n",
    )
    .expect("write app test");
    let dependency_test = dependency.join("tests/dependency/ValuesTest.terl");
    fs::write(
        &dependency_test,
        "module dependency.ValuesTest.\n\nimport dependency.Values.{second}.\n\n@test\npub second_is_covered(): Bool -> second() == 2.\n",
    )
    .expect("write dependency test");

    let result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                app_test.to_string_lossy().into_owned(),
                dependency_test.to_string_lossy().into_owned(),
                "--coverage".to_string(),
                "--coverage-source".to_string(),
                app_source.to_string_lossy().into_owned(),
                "--coverage-source".to_string(),
                dependency_source.to_string_lossy().into_owned(),
                "--coverage-threshold".to_string(),
                "100".to_string(),
            ],
        },
        CliState::default(),
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(result, ExitCode::SUCCESS);
}

/// Verifies isolated same-project images contribute to one coverage decision.
#[test]
fn explicit_same_project_paths_aggregate_coverage_before_threshold() {
    let root = std::env::temp_dir().join(format!(
        "terlan_same_project_coverage_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(root.join("src/app")).expect("create app source dir");
    fs::create_dir_all(root.join("tests/app")).expect("create app test dir");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\"]\n",
    )
    .expect("write app manifest");
    let first_source = root.join("src/app/First.terl");
    let second_source = root.join("src/app/Second.terl");
    fs::write(
        &first_source,
        "module app.First.\n\npub value(): Int -> 1.\n",
    )
    .expect("write first source");
    fs::write(
        &second_source,
        "module app.Second.\n\npub value(): Int -> 2.\n",
    )
    .expect("write second source");
    let first_test = root.join("tests/app/FirstTest.terl");
    let second_test = root.join("tests/app/SecondTest.terl");
    fs::write(
        &first_test,
        "module app.FirstTest.\n\nimport app.First.{value}.\n\n@test\npub first_is_covered(): Bool -> value() == 1.\n",
    )
    .expect("write first test");
    fs::write(
        &second_test,
        "module app.SecondTest.\n\nimport app.Second.{value}.\n\n@test\npub second_is_covered(): Bool -> value() == 2.\n",
    )
    .expect("write second test");

    let result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                first_test.to_string_lossy().into_owned(),
                second_test.to_string_lossy().into_owned(),
                "--coverage-source".to_string(),
                first_source.to_string_lossy().into_owned(),
                "--coverage-source".to_string(),
                second_source.to_string_lossy().into_owned(),
                "--coverage-threshold".to_string(),
                "100".to_string(),
            ],
        },
        CliState::default(),
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(result, ExitCode::SUCCESS);
}

/// Verifies standalone test inputs own their declaration coverage boundaries.
///
/// Inputs:
/// - One test module and its directory without an ancestor `terlan.toml`.
///
/// Output:
/// - File-focused and directory-focused runs satisfy 100% coverage gates.
///
/// Transformation:
/// - Uses the selected file or directory as its own coverage root without
///   admitting declarations from imported standard-library modules.
#[test]
fn standalone_test_inputs_own_their_declaration_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tests");
    fs::create_dir(&root).unwrap();
    let test = root.join("StandaloneCoverageTest.terl");
    // Ordinary lowering can erase both of these forwarders. Warming the
    // normal image must not make their calls invisible to either test path.
    fs::write(
        &test,
        r#"module tests.StandaloneCoverageTest.

identity(value: Int): Int -> value.
forward(value: Int): Int -> identity(value).

pub increment(value: Int): Int -> value + 1.

@test
pub standalone_declarations_are_covered(): Bool -> increment(forward(1)) == 2.
"#,
    )
    .unwrap();
    let execute = |path: &std::path::Path, flags: &[&str]| {
        let mut args = vec![path.display().to_string()];
        args.extend(flags.iter().map(|flag| flag.to_string()));
        run(
            CliCommand {
                verb: Some("test".into()),
                args,
            },
            CliState {
                out_dir: dir.path().join("out"),
                cache_dir: Some(dir.path().join("cache")),
                ..CliState::default()
            },
        )
    };
    assert_eq!(execute(&test, &[]), ExitCode::SUCCESS);
    assert_eq!(
        execute(&test, &["--coverage-threshold", "100"]),
        ExitCode::SUCCESS
    );
    assert_eq!(
        execute(&root, &["--coverage", "--coverage-threshold", "100"]),
        ExitCode::SUCCESS
    );
    assert_eq!(
        execute(&test, &["--coverage-threshold", "100", "--coverage"]),
        ExitCode::SUCCESS
    );
    assert_eq!(
        execute(&test, &["--coverage", "--coverage"]),
        ExitCode::from(2)
    );
}

/// A green first file must not hide an unexecuted branch in another file.
#[test]
fn standalone_coverage_aggregates_all_inputs_in_either_order() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("FirstTest.terl");
    let second = dir.path().join("SecondTest.terl");
    fs::write(
        &first,
        "module sample.FirstTest.\n@test\npub first(): Bool -> true.\n",
    )
    .unwrap();
    fs::write(
        &second,
        r#"module sample.SecondTest.

false_branch(): Bool -> false.
choose(flag: Bool): Bool -> if { flag -> true; _ -> false_branch() }.

@test
pub second(): Bool -> choose(true).
"#,
    )
    .unwrap();
    let check = |paths: [&std::path::Path; 2], threshold: u8, focused: bool| {
        let mut args = paths.map(|p| p.display().to_string()).to_vec();
        args.extend(["--coverage-threshold".into(), threshold.to_string()]);
        if focused {
            args.extend(["--coverage-source".into(), first.display().to_string()]);
        }
        run(
            CliCommand {
                verb: Some("test".into()),
                args,
            },
            CliState {
                out_dir: dir.path().join("out"),
                cache_dir: Some(dir.path().join("cache")),
                ..CliState::default()
            },
        )
    };
    for paths in [
        [first.as_path(), second.as_path()],
        [second.as_path(), first.as_path()],
    ] {
        assert_eq!(check(paths, 75, false), ExitCode::SUCCESS);
        assert_eq!(check(paths, 76, false), ExitCode::from(1));
        assert_eq!(check(paths, 100, true), ExitCode::SUCCESS);
    }
}

/// Verifies unrelated standalone directories remain separate native suites.
#[test]
fn explicit_standalone_paths_group_by_parent_directory() {
    let root = std::env::temp_dir().join(format!(
        "terlan_standalone_group_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let first_dir = root.join("first");
    let second_dir = root.join("second");
    fs::create_dir_all(&first_dir).expect("create first suite");
    fs::create_dir_all(&second_dir).expect("create second suite");
    let first = first_dir.join("DuplicateTest.terl");
    let second = second_dir.join("DuplicateTest.terl");
    let source = "module tests.DuplicateTest.\n\n@test\npub succeeds(): Bool -> true.\n";
    fs::write(&first, source).expect("write first test");
    fs::write(&second, source).expect("write second test");

    let result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                first.to_string_lossy().into_owned(),
                second.to_string_lossy().into_owned(),
            ],
        },
        CliState::default(),
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(result, ExitCode::SUCCESS);
}

/// Verifies Terlan VM tests report boolean failures as command failures.
///
/// Inputs:
/// - A temporary `*Test.terl` module with one failing boolean `@test`.
///
/// Output:
/// - Nonzero command exit code.
///
/// Transformation:
/// - Executes the VM test lane and treats a returned `false` value as a stable
///   assertion failure rather than a backend crash.
#[test]
fn run_terlan_vm_tests_fails_false_bool_test() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_test_fail_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp vm failing test dir");
    let source_path = root.join("VmFailTest.terl");
    fs::write(
        &source_path,
        "module tests.vm.VmFailTest.\n\n@test\npub fails(): Bool ->\n    false.\n",
    )
    .expect("write vm failing test source");

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                source_path.to_string_lossy().into_owned(),
                "--target".to_string(),
                "terlan-vm".to_string(),
            ],
        },
        CliState::default(),
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(exit_code, ExitCode::from(1));
}

/// Verifies source-level function-head pattern misses fail through native control.
///
/// Inputs:
/// - A temporary `*Test.terl` module with a tuple-pattern function head called
///   with a scalar argument.
/// - A VM test-result manifest output path.
///
/// Output:
/// - Nonzero command exit and a failed test-result manifest entry containing
///   the stable AOT no-clause diagnostic.
///
/// Transformation:
/// - Runs `terlc test` through the public VM test command so runtime clause
///   dispatch failures from source `.terl` tests are recorded through the
///   native control-flow boundary after interpreter removal.
#[test]
fn run_test_reports_aot_function_head_pattern_miss_diagnostic() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_function_head_miss_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp function-head miss test dir");
    let source_path = root.join("PatternHeadMissTest.terl");
    let result_path = root.join("test-results.json");
    fs::write(
        &source_path,
        "module tests.vm.PatternHeadMissTest.\n\npub require_pair({0, right}: {Int, Int}): Bool ->\n    true.\n\n@test\npub pattern_head_miss_has_metadata(): Bool ->\n    require_pair({1, 2}).\n",
    )
    .expect("write function-head miss test source");

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                source_path.to_string_lossy().into_owned(),
                "--emit-test-result-manifest".to_string(),
                result_path.to_string_lossy().into_owned(),
            ],
        },
        CliState::default(),
    );
    assert_eq!(exit_code, ExitCode::from(1));

    let results: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result_path).expect("result text"))
            .expect("result json");
    let _ = fs::remove_dir_all(&root);

    assert_eq!(results["failed"], 1);
    assert_eq!(
        results["tests"][0]["name"],
        "pattern_head_miss_has_metadata"
    );
    assert_eq!(results["tests"][0]["status"], "failed");
    let message = results["tests"][0]["message"]
        .as_str()
        .expect("failure message");
    assert_eq!(message, "error[if_clause]: no native if condition matched");
}

/// Verifies Terlan VM tests write source and result manifests.
///
/// Inputs:
/// - A temporary VM-compatible test module and manifest output flags.
///
/// Output:
/// - Assertions over command success and decoded JSON target metadata.
///
/// Transformation:
/// - Runs the VM test lane through the public command entry point, then checks
///   that manifests identify the target as `terlan-vm` with `vm`.
#[test]
fn run_terlan_vm_tests_writes_runtime_manifests() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_test_manifest_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create temp vm manifest test dir");
    let source_path = root.join("VmManifestTest.terl");
    let manifest_path = root.join("test-manifest.json");
    let result_path = root.join("test-results.json");
    fs::write(
        &source_path,
        "module tests.vm.VmManifestTest.\n\n@test\npub smoke(): Bool ->\n    true.\n",
    )
    .expect("write vm manifest test source");

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                source_path.to_string_lossy().into_owned(),
                "--target".to_string(),
                "terlan-vm".to_string(),
                "--emit-test-manifest".to_string(),
                manifest_path.to_string_lossy().into_owned(),
                "--emit-test-result-manifest".to_string(),
                result_path.to_string_lossy().into_owned(),
            ],
        },
        CliState::default(),
    );
    assert_eq!(exit_code, ExitCode::SUCCESS);

    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).expect("manifest text"))
            .expect("manifest json");
    let results: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result_path).expect("result text"))
            .expect("result json");
    let _ = fs::remove_dir_all(&root);

    assert_eq!(manifest["module_name"], "tests.vm.VmManifestTest");
    assert_eq!(manifest["target"], "terlan-vm");
    assert_eq!(manifest["target_profile"], "vm");
    assert_eq!(manifest["tests"][0]["name"], "smoke");
    assert_eq!(results["target"], "terlan-vm");
    assert_eq!(results["target_profile"], "vm");
    assert_eq!(results["passed"], 1);
    assert_eq!(results["failed"], 0);
    assert_eq!(results["tests"][0]["status"], "passed");
}

/// Verifies bounded command execution preserves successful child output.
///
/// Inputs:
/// - A shell command that exits quickly after writing to stdout.
///
/// Output:
/// - Successful output object containing the child stdout.
///
/// Transformation:
/// - Runs the helper with a generous timeout and asserts it behaves like
///   `Command::output` for normal processes.
#[test]
fn run_command_with_timeout_collects_successful_output() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("printf ready");

    let output = run_command_with_timeout(&mut command, "test-shell", Duration::from_secs(2))
        .expect("command output");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ready");
}

/// Verifies bounded command execution kills long-running children.
///
/// Inputs:
/// - A shell command that sleeps longer than the supplied timeout.
///
/// Output:
/// - Timeout diagnostic naming the command label.
///
/// Transformation:
/// - Runs the helper with a short timeout and asserts the caller gets a stable
///   error instead of an unbounded wait.
#[test]
fn run_command_with_timeout_reports_timeout() {
    let mut command = Command::new("sh");
    command.arg("-c").arg("sleep 2");

    let message = run_command_with_timeout(&mut command, "test-shell", Duration::from_millis(50))
        .expect_err("timeout diagnostic");

    assert!(
        message.contains("test-shell timed out after 50 milliseconds"),
        "{message}"
    );
}

#[test]
fn empty_constructor_calls_count_toward_test_fixture_coverage() {
    let root = tempfile::tempdir().expect("create test project");
    let tests = root.path().join("tests/probe");
    fs::create_dir_all(&tests).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::write(
        root.path().join("terlan.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.0.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    let fixture = tests.join("Fixture.terl");
    fs::write(
        &fixture,
        r#"
module probe.Fixture.
pub struct Fixture {}.
pub constructor Fixture {
    (): Fixture -> Fixture {}
}.
pub (fixture: Fixture) score(): Int -> 9.
"#,
    )
    .unwrap();
    let test = tests.join("FixtureTest.terl");
    fs::write(
        &test,
        r#"
module probe.FixtureTest.
import probe.Fixture.{Fixture}.
@test
pub reads_value(): Bool -> Fixture().score() == 9.
"#,
    )
    .unwrap();
    let command = CliCommand {
        verb: Some("test".into()),
        args: vec![
            test.to_string_lossy().into_owned(),
            "--coverage-source".into(),
            fixture.to_string_lossy().into_owned(),
            "--coverage-threshold".into(),
            "100".into(),
        ],
    };
    assert_eq!(run(command, CliState::default()), ExitCode::SUCCESS);
}

#[test]
fn explicit_source_coverage_counts_pruned_generic_receivers() {
    let root = tempfile::tempdir().expect("create test project");
    let tests = root.path().join("tests/probe");
    let src = root.path().join("src/probe");
    fs::create_dir_all(&tests).unwrap();
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.path().join("terlan.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.0.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    let fixture = src.join("Sample.terl");
    fs::write(
        &fixture,
        r#"
module probe.Sample.
pub struct Sample[T] { data: T, count: Int }.
pub (sample: Sample[T]) ready[T](): Bool -> sample.count > 0.
pub (sample: Sample[T]) first[T](): Bool -> sample.count == 1.
"#,
    )
    .unwrap();
    let test = tests.join("SampleTest.terl");
    fs::write(
        &test,
        r#"
module probe.SampleTest.
import probe.Sample.{Sample, ready, first}.
@test
pub checks_ready(): Bool -> Sample { data: 1, count: 2 }.ready().
@test
pub checks_first(): Bool -> Sample { data: "a", count: 1 }.first().
"#,
    )
    .unwrap();
    let check = |source: &std::path::Path, filter: bool| {
        let mut args = vec![
            test.to_string_lossy().into_owned(),
            "--coverage-source".into(),
            source.to_string_lossy().into_owned(),
            "--coverage-threshold".into(),
            "100".into(),
        ];
        if filter {
            args.extend(["--name".into(), "checks_ready".into()]);
        }
        run(
            CliCommand {
                verb: Some("test".into()),
                args,
            },
            CliState::default(),
        )
    };
    assert_eq!(check(&fixture, false), ExitCode::SUCCESS);
    assert_eq!(check(&fixture, true), ExitCode::FAILURE);
    assert_eq!(check(&src, true), ExitCode::FAILURE);
    assert_eq!(check(&src, false), ExitCode::SUCCESS);
}

#[test]
fn generic_constructor_coverage_groups_instances_and_preserves_unused_arities() {
    let root = tempfile::tempdir().unwrap();
    let tests = root.path().join("tests/demo");
    let src = root.path().join("src/demo");
    fs::create_dir_all(&tests).unwrap();
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.path().join("terlan.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    let source = src.join("Box.terl");
    let test = tests.join("BoxTest.terl");
    fs::write(
        &source,
        r#"
module demo.Box.
pub struct Box[T] { value: T }.
pub constructor Box[T] {
    (value: T): Box[T] -> Box{value: value};
    (value: T, fallback: T): Box[T] -> Box{value: fallback}
}.
"#,
    )
    .unwrap();
    fs::write(
        &test,
        r#"
module demo.BoxTest.
import demo.Box.{Box}.
@test
pub read(): Bool ->
    let first = Box(7);
    let second = Box("text");
    first.value == 7 and second.value == "text".
"#,
    )
    .unwrap();
    let check = |threshold: &str| {
        run(
            CliCommand {
                verb: Some("test".into()),
                args: vec![
                    test.to_string_lossy().into_owned(),
                    "--coverage-source".into(),
                    source.to_string_lossy().into_owned(),
                    "--coverage-threshold".into(),
                    threshold.into(),
                ],
            },
            CliState::default(),
        )
    };
    assert_eq!(check("50"), ExitCode::SUCCESS);
    assert_ne!(check("51"), ExitCode::SUCCESS);
}

/// A call to one overload cannot cover another declaration of the same arity.
#[test]
fn receiver_and_free_overload_have_independent_vm_hits() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("OverloadTest.terl");
    let run_case = |body: &str, threshold: &str| {
        let program = format!(
            r#"module probe.OverloadTest.
pub struct Packet {{ code: Int }}.
pub render[T](value: T, status: Int): Int -> status.
pub (packet: Packet) render[T](value: T): Int -> packet.code.
@test
pub execute(): Bool -> {body}.
"#
        );
        fs::write(&fixture, program).unwrap();
        run(
            CliCommand {
                verb: Some("test".into()),
                args: vec![
                    fixture.display().to_string(),
                    "--coverage-source".into(),
                    fixture.display().to_string(),
                    "--coverage-threshold".into(),
                    threshold.into(),
                ],
            },
            CliState::default(),
        )
    };
    let receiver = "Packet {code: 19}.render(3) == 19";
    let free = r#"render("payload", 3) == 3"#;
    for only in [receiver, free] {
        assert_eq!(run_case(only, "66"), ExitCode::SUCCESS);
        assert_eq!(run_case(only, "67"), ExitCode::FAILURE);
    }
    assert_eq!(
        run_case(&format!("{receiver} and {free}"), "100"),
        ExitCode::SUCCESS
    );
}

/// Only the context-specialized body survives when the imported helper
/// stores a callback in each comprehension element. Count that body once.
#[test]
fn imported_callback_builder_keeps_its_source_counter() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/probe")).unwrap();
    fs::create_dir_all(root.join("tests/probe")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "coverage-hof"
version = "0.0.0"
[build]
source_roots = ["src"]
"#,
    )
    .unwrap();
    let source = root.join("src/probe/Numbers.terl");
    let test = root.join("tests/probe/NumbersTest.terl");
    fs::write(
        &source,
        r#"module probe.Numbers.
import std.collections.List.
pack(value: Int, callback: (Int) -> Int): {Int, (Int) -> Int} -> {value, callback}.
increment(value: Int): Int -> value + 1.
pub next(value: Int): List[{Int, (Int) -> Int}] -> [pack(item, increment) | item <- [value]].
"#,
    )
    .unwrap();
    let check = |body: &str| {
        fs::write(&test, format!("module probe.NumbersTest.\nimport probe.Numbers.\n@test\npub execute(): Bool -> {body}.\n")).unwrap();
        run(
            CliCommand {
                verb: Some("test".into()),
                args: vec![
                    test.display().to_string(),
                    "--coverage-source".into(),
                    source.display().to_string(),
                    "--coverage-threshold".into(),
                    "100".into(),
                ],
            },
            CliState::default(),
        )
    };
    assert_eq!(
        check("case Numbers.next(3) { [{x, _f}] -> x == 3; _ -> false }"),
        ExitCode::FAILURE
    );
    assert_eq!(
        check("case Numbers.next(3) { [{x, f}] -> f(x) == 4; _ -> false }"),
        ExitCode::SUCCESS
    );
}
