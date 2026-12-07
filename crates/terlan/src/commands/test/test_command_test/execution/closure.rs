use super::*;

/// Tests inside a source root have one application owner, even with overlapping roots.
#[test]
fn run_project_test_inside_source_root_compiles_active_module_once() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_test_source_owner_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos(),
    ));
    fs::create_dir_all(root.join("src/app")).expect("source root");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\", \"src/.\"]\n",
    )
    .expect("project manifest");
    fs::write(
        root.join("src/app/Math.terl"),
        "module app.Math.\npub answer(): Int -> 42.\n",
    )
    .expect("support source");
    let test = root.join("src/app/MathTest.terl");
    fs::write(
        &test,
        "module app.MathTest.\nimport app.Math.\n@test\npub answer_is_correct(): Bool -> Math.answer() == 42.\n",
    )
    .expect("test source");
    let result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![test.to_string_lossy().into_owned()],
        },
        CliState {
            out_dir: root.join("out"),
            ..CliState::default()
        },
    );
    fs::remove_dir_all(root).expect("remove private project and AOT workspace");
    assert_eq!(result, ExitCode::SUCCESS);
}

/// Verifies focused project tests compile only their transitive import closure.
#[test]
fn focused_project_test_skips_unreachable_source_modules() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_focused_test_closure_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos(),
    ));
    fs::create_dir_all(root.join("src/app")).expect("source root");
    fs::create_dir_all(root.join("tests/app")).expect("test root");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\"]\n",
    )
    .expect("project manifest");
    fs::write(
        root.join("src/app/Leaf.terl"),
        "module app.Leaf.\npub answer(): Int -> 42.\n",
    )
    .expect("transitive source");
    fs::write(
        root.join("src/app/Used.terl"),
        "module app.Used.\nimport app.Leaf.\npub answer(): Int -> Leaf.answer().\n",
    )
    .expect("direct source");
    fs::write(
        root.join("src/app/Unused.terl"),
        "module app.Unused.\npub broken(): Int -> \"not an int\".\n",
    )
    .expect("unreachable invalid source");
    let test = root.join("tests/app/FocusedTest.terl");
    fs::write(
        &test,
        concat!(
            "module app.FocusedTest.\n",
            "import app.Used.\n\n",
            "@test\n",
            "pub imported_closure_executes(): Bool -> Used.answer() == 42.\n",
        ),
    )
    .expect("focused test");
    let second_test = root.join("tests/app/SecondFocusedTest.terl");
    fs::write(
        &second_test,
        concat!(
            "module app.SecondFocusedTest.\n",
            "import app.Used.\n\n",
            "@test\n",
            "pub answer_is_still_correct(): Bool -> Used.answer() == 42.\n",
        ),
    )
    .expect("second focused test");

    let result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                test.to_string_lossy().into_owned(),
                second_test.to_string_lossy().into_owned(),
            ],
        },
        CliState {
            out_dir: root.join("out"),
            cache_dir: Some(root.join(".terlan")),
            ..CliState::default()
        },
    );
    fs::remove_dir_all(root).expect("remove focused test fixture");
    assert_eq!(result, ExitCode::SUCCESS);
}

/// Verifies a focused test can import a non-test sibling support module.
#[test]
fn focused_project_test_loads_transitive_test_support() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_test_support_closure_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos(),
    ));
    fs::create_dir_all(root.join("src/app")).expect("production source root");
    fs::create_dir_all(root.join("tests/app")).expect("test source root");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\"]\n",
    )
    .expect("project manifest");
    let support = root.join("tests/app/Fixture.terl");
    fs::write(&support, "module app.Fixture.\npub answer(): Int -> 42.\n").expect("support source");
    let test = root.join("tests/app/SupportConsumerTest.terl");
    fs::write(
        &test,
        concat!(
            "module app.SupportConsumerTest.\n",
            "import app.Fixture.{answer}.\n\n",
            "@test\n",
            "pub imported_support_executes(): Bool -> answer() == 42.\n",
        ),
    )
    .expect("consumer test");

    let transitive_result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![test.to_string_lossy().into_owned()],
        },
        CliState {
            out_dir: root.join("transitive-out"),
            cache_dir: Some(root.join(".terlan-transitive")),
            ..CliState::default()
        },
    );
    let explicit_result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![
                test.to_string_lossy().into_owned(),
                support.to_string_lossy().into_owned(),
            ],
        },
        CliState {
            out_dir: root.join("explicit-out"),
            cache_dir: Some(root.join(".terlan-explicit")),
            ..CliState::default()
        },
    );
    fs::remove_dir_all(root).expect("remove test support fixture");

    assert_eq!(explicit_result, ExitCode::SUCCESS);
    assert_eq!(transitive_result, ExitCode::SUCCESS);
}

/// Verifies focused native imports with nested generic results stay bounded.
///
/// Inputs:
/// - A native-declaration provider, one reachable domain module returning
///   `Result[Option[Batch], Failure]`, and one unreachable invalid module.
/// - A focused test importing the native operation and every nested nominal
///   payload type explicitly.
///
/// Output:
/// - Successful focused test execution without compiling the unreachable
///   source module.
///
/// Transformation:
/// - Exercises the package-native/type-inference shape that formerly retained
///   and cloned a complete project graph, while the invalid sentinel proves
///   closure compilation remains limited to the selected test's imports.
#[test]
fn focused_native_import_nested_generic_test_uses_reachable_closure() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_focused_native_nested_generic_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos(),
    ));
    fs::create_dir_all(root.join("src/app")).expect("application source root");
    fs::create_dir_all(root.join("src/native_probe")).expect("native source root");
    fs::create_dir_all(root.join("tests/app")).expect("focused test root");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[build]\nsource_roots = [\"src\"]\n",
    )
    .expect("project manifest");
    fs::write(
        root.join("src/native_probe/Frame.terl"),
        concat!(
            "module native_probe.Frame.\n\n",
            "pub opaque type Frame.\n\n",
            "@compiler.native {native_probe.frame.dispose}\n",
            "pub (_frame: Frame) dispose(): Unit ->\n",
            "    native.\n",
        ),
    )
    .expect("native declaration provider");
    fs::write(
        root.join("src/app/Batch.terl"),
        concat!(
            "module app.Batch.\n\n",
            "import std.core.Option.{Some}.\n",
            "import std.core.Result.{Ok}.\n\n",
            "import type std.collections.List.{List}.\n",
            "import type std.core.Option.{Option}.\n",
            "import type std.core.Result.{Result}.\n",
            "import type native_probe.Frame.{Frame}.\n\n",
            "pub struct Bar {\n",
            "    sequence: Int,\n",
            "}.\n\n",
            "pub struct Batch {\n",
            "    completed_bars: List[Bar],\n",
            "}.\n\n",
            "pub (batch: Batch) completed_bars(): List[Bar] ->\n",
            "    batch.completed_bars.\n\n",
            "pub type Failure = Atom[\"failed\"].\n\n",
            "pub inspect(_frame: Frame): Result[Option[Batch], Failure] ->\n",
            "    Ok(Some(Batch { completed_bars: [Bar { sequence: 7 }] })).\n\n",
            "pub sample(): Result[Option[Batch], Failure] ->\n",
            "    Ok(Some(Batch { completed_bars: [Bar { sequence: 7 }] })).\n",
        ),
    )
    .expect("nested generic domain source");
    fs::write(
        root.join("src/app/Unused.terl"),
        "module app.Unused.\npub broken(): Int -> \"unreachable\".\n",
    )
    .expect("unreachable invalid source");
    let test = root.join("tests/app/FocusedNativeTest.terl");
    fs::write(
        &test,
        concat!(
            "module app.FocusedNativeTest.\n\n",
            "import app.Batch.{sample}.\n",
            "import native_probe.Frame.{dispose}.\n",
            "import std.core.Option.{Some}.\n",
            "import std.core.Result.{Ok}.\n\n",
            "import type app.Batch.{Bar, Batch, Failure}.\n",
            "import type native_probe.Frame.{Frame}.\n",
            "import type std.collections.List.{List}.\n",
            "import type std.core.Option.{Option}.\n",
            "import type std.core.Result.{Result}.\n\n",
            "@test\n",
            "pub nested_result_preserves_nominal_payload(): Bool ->\n",
            "    when {\n",
            "        Ok(Some(batch)) <- sample();\n",
            "        [bar] <- batch.completed_bars()\n",
            "    } else {\n",
            "        _ -> false\n",
            "    };\n",
            "    bar.sequence == 7.\n",
        ),
    )
    .expect("focused native test");

    let result = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![test.to_string_lossy().into_owned()],
        },
        CliState {
            out_dir: root.join("out"),
            cache_dir: Some(root.join(".terlan")),
            ..CliState::default()
        },
    );
    fs::remove_dir_all(root).expect("remove focused native fixture");
    assert_eq!(result, ExitCode::SUCCESS);
}

/// Verifies project tests resolve local package dependencies through build semantics.
///
/// Inputs:
/// - A root project with one local path dependency.
/// - A root source module importing the dependency and a test importing the
///   root module.
///
/// Output:
/// - Successful VM test execution.
///
/// Transformation:
/// - Exercises dependency-first source preparation through `terlc test`,
///   proving package tests share the dependency closure used by build and run.
#[test]
fn run_project_tests_prepare_local_path_dependency_roots() {
    let root = std::env::temp_dir().join(format!(
        "terlan_vm_project_dependency_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let app = root.join("app");
    let dependency = root.join("math_dependency");
    fs::create_dir_all(app.join("src/app")).expect("create app source dir");
    fs::create_dir_all(app.join("tests/app")).expect("create app test dir");
    fs::create_dir_all(dependency.join("src/math_dependency"))
        .expect("create dependency source dir");
    fs::write(
        app.join("terlan.toml"),
        r#"[package]
name = "app"
version = "0.0.0"

[build]
source_roots = ["src"]

[dependencies]
math_dependency = { path = "../math_dependency" }
"#,
    )
    .expect("write app manifest");
    fs::write(
        dependency.join("terlan.toml"),
        r#"[package]
name = "math-dependency"
version = "0.0.0"
namespace = "math_dependency"

[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .expect("write dependency manifest");
    fs::write(
        dependency.join("src/math_dependency/Math.terl"),
        "module math_dependency.Math.\n\npub add(x: Int, y: Int): Int ->\n    x + y.\n",
    )
    .expect("write dependency source");
    fs::write(
        app.join("src/app/Calculator.terl"),
        "module app.Calculator.\n\nimport math_dependency.Math.{add}.\n\npub total(): Int ->\n    add(2, 3).\n",
    )
    .expect("write app source");
    fs::write(
        app.join("tests/app/CalculatorTest.terl"),
        "module app.CalculatorTest.\n\nimport app.Calculator.{total}.\n\n@test\npub dependency_is_available(): Bool ->\n    total() == 5.\n",
    )
    .expect("write app test");

    let exit_code = run(
        CliCommand {
            verb: Some("test".to_string()),
            args: vec![app.join("tests").to_string_lossy().into_owned()],
        },
        CliState::default(),
    );
    let _ = fs::remove_dir_all(&root);

    assert_eq!(exit_code, ExitCode::SUCCESS);
}

/// Verifies declaration coverage belongs to the selected package.
///
/// Inputs:
/// - An application with a local dependency containing one uncovered function.
/// - Package-local tests for both the application and dependency.
///
/// Output:
/// - The application reaches 100% coverage without owning dependency declarations.
/// - The dependency's own 100% gate detects its uncovered declaration.
///
/// Transformation:
/// - Keeps dependency roots in the compilation closure while restricting each
///   coverage denominator to that package's `[build].source_roots`.
#[test]
fn declaration_coverage_excludes_dependency_owned_sources() {
    let root = std::env::temp_dir().join(format!(
        "terlan_package_coverage_ownership_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let app = root.join("app");
    let dependency = root.join("math_dependency");
    fs::create_dir_all(app.join("src/app")).expect("create app source dir");
    fs::create_dir_all(app.join("tests/app")).expect("create app test dir");
    fs::create_dir_all(dependency.join("src/math_dependency"))
        .expect("create dependency source dir");
    fs::create_dir_all(dependency.join("tests/math_dependency"))
        .expect("create dependency test dir");
    fs::write(
        app.join("terlan.toml"),
        r#"[package]
name = "app"
version = "0.0.0"

[build]
source_roots = ["src"]

[dependencies]
math_dependency = { path = "../math_dependency" }
"#,
    )
    .expect("write app manifest");
    fs::write(
        dependency.join("terlan.toml"),
        r#"[package]
name = "math-dependency"
version = "0.0.0"
namespace = "math_dependency"

[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .expect("write dependency manifest");
    fs::write(
        dependency.join("src/math_dependency/Math.terl"),
        "module math_dependency.Math.\n\npub add(x: Int, y: Int): Int ->\n    x + y.\n\npub uncovered_dependency(value: Int): Int ->\n    value + 1.\n\npub choose(covered: Bool): Int ->\n    if {\n        covered -> add(2, 3);\n        _ -> uncovered_dependency(4)\n    }.\n",
    )
    .expect("write dependency source");
    fs::write(
        app.join("src/app/Calculator.terl"),
        "module app.Calculator.\n\nimport math_dependency.Math.{add}.\n\npub total(): Int ->\n    add(2, 3).\n",
    )
    .expect("write app source");
    fs::write(
        app.join("tests/app/CalculatorTest.terl"),
        "module app.CalculatorTest.\n\nimport app.Calculator.{total}.\n\n@test\npub application_is_covered(): Bool ->\n    total() == 5.\n",
    )
    .expect("write app test");
    fs::write(
        dependency.join("tests/math_dependency/MathTest.terl"),
        "module math_dependency.MathTest.\n\nimport math_dependency.Math.{choose}.\n\n@test\npub dependency_add_is_covered(): Bool ->\n    choose(true) == 5.\n",
    )
    .expect("write dependency test");

    let coverage_args = |tests: PathBuf| CliCommand {
        verb: Some("test".to_string()),
        args: vec![
            tests.to_string_lossy().into_owned(),
            "--coverage".to_string(),
            "--coverage-threshold".to_string(),
            "100".to_string(),
        ],
    };
    let app_result = run(coverage_args(app.join("tests")), CliState::default());
    let dependency_result = run(coverage_args(dependency.join("tests")), CliState::default());
    let _ = fs::remove_dir_all(&root);

    assert_eq!(app_result, ExitCode::SUCCESS);
    assert_eq!(dependency_result, ExitCode::from(1));
}
