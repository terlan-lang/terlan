use std::fs;
use std::process::ExitCode;

use crate::{CliCommand, CliState};

#[test]
fn assertion_diagnostics_retain_values_and_do_not_hide_earlier_failures() {
    let directory = tempfile::tempdir().expect("assertion diagnostics fixture");
    let root = directory.path();
    fs::create_dir_all(root.join("src/app")).unwrap();
    fs::create_dir_all(root.join("tests/app")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname=\"app\"\nversion=\"0.0.1\"\n[build]\nsource_roots=[\"src\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("src/app/Main.terl"),
        "module app.Main.\npub fib(n: Int): Int -> if { n <= 2 -> 1; _ -> fib(n-1) + fib(n-2) }.\n",
    )
    .unwrap();
    let source = root.join("tests/app/AssertionsTest.terl");
    fs::write(&source, r#"module app.AssertionsTest.
import std.test.Test.{assert_equal as check_equal, assert_not_equal}.
import std.core.Effect.
import app.Main.{fib}.

@test
pub wrong_fibonacci(): Bool -> check_equal(7, fib(3)).
@test
pub wrong_string(): Bool -> check_equal("expected text", "found text").
@test
pub wrong_list(): Bool -> check_equal([1, 2], [1, 3]).
@test
pub first_assertion_fails(): Bool -> check_equal(99, fib(1)); check_equal(1, fib(2)).
@test
pub conjunction_fails(): Bool -> check_equal(1, fib(1)) and check_equal(7, fib(3)).
@test
pub inequality_fails(): Bool -> assert_not_equal(2, fib(3)).
@test
pub correct_values(): Bool -> check_equal(1, fib(1)) and check_equal(2, fib(3)).
@test
pub correct_managed_values(): Bool -> check_equal([1, 2], [1, 2]).
@test
pub contextual_managed_values_keep_original_comparison(): Bool ->
    let planned = Effect.succeed([1, 2]);
    check_equal([1, 2], Effect.run(planned)).
@test
pub boolean_predicates_keep_their_meaning(): Bool -> not check_equal(1, 2) and (check_equal(7, 2) or true).
"#).unwrap();
    let manifest = root.join("results.json");
    let status = super::run(
        CliCommand {
            verb: Some("test".into()),
            args: vec![
                source.display().to_string(),
                "--emit-test-result-manifest".into(),
                manifest.display().to_string(),
            ],
        },
        CliState {
            out_dir: root.join("out"),
            cache_dir: Some(root.join("cache")),
            ..CliState::default()
        },
    );
    assert_eq!(status, ExitCode::from(1));
    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(manifest).unwrap()).unwrap();
    assert_eq!(report["failed"], 6);
    assert_eq!(report["passed"], 4);
    let cases = report["tests"].as_array().unwrap();
    let message = |name: &str| {
        cases.iter().find(|case| case["name"] == name).unwrap()["message"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(message("wrong_fibonacci").contains("expected: 7"));
    assert!(message("wrong_fibonacci").contains("found: 2"));
    assert!(message("wrong_string").contains("expected text"));
    assert!(message("wrong_string").contains("found text"));
    assert!(message("wrong_list").contains("[1, 2]"));
    assert!(message("wrong_list").contains("[1, 3]"));
    assert!(message("first_assertion_fails").contains("expected: 99"));
    assert!(message("inequality_fails").contains("a value different from 2"));
}

/// Test discovery must retain the adapter when the last expression succeeds.
/// Running a passing control first also rules out a compile error masquerading
/// as a successful negative test.
#[test]
fn discovered_suites_preserve_earlier_assertions_in_every_image() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let tests = root.join("tests");
    fs::create_dir_all(tests.join("app")).unwrap();
    fs::create_dir_all(root.join("src/app")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname=\"app\"\nversion=\"0.0.1\"\n[build]\nsource_roots=[\"src\"]\n",
    )
    .unwrap();
    let source = root.join("src/app/Values.terl");
    fs::write(
        &source,
        "module app.Values.\npub first(): Int -> 1.\npub second(): Int -> 2.\n",
    )
    .unwrap();
    let first = tests.join("app/FirstTest.terl");
    let second = tests.join("app/SecondTest.terl");
    let mut cases = String::from("module app.FirstTest.\nimport app.Values.\n");
    for i in 0..super::suite::TEST_IMAGE_TARGET_ROOTS {
        cases.push_str(&format!(
            "@test\npub first_{i}(): Bool -> Values.first() == 1.\n"
        ));
    }
    fs::write(&first, cases).unwrap();
    let run = |expected: usize, coverage: bool| {
        fs::write(&second, format!("module app.SecondTest.\nimport app.Values.\nimport std.test.Test.{{assert_equal}}.\n@test\npub second(): Bool -> assert_equal({expected}, Values.second()); true.\n")).unwrap();
        let mut args = vec![tests.display().to_string()];
        if coverage {
            args.extend([
                "--coverage-source".into(),
                source.display().to_string(),
                "--coverage-threshold".into(),
                "100".into(),
            ]);
        }
        super::run(
            CliCommand {
                verb: Some("test".into()),
                args,
            },
            CliState {
                out_dir: root.join("out"),
                cache_dir: Some(root.join("cache")),
                ..CliState::default()
            },
        )
    };
    for coverage in [false, true] {
        assert_eq!(run(2, coverage), ExitCode::SUCCESS);
        assert_eq!(run(99, coverage), ExitCode::from(1));
    }
}

/// Folding a scalar's known byte count must not suppress a failing operand.
#[test]
fn memory_queries_evaluate_fallible_arguments_even_for_inline_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("MeasureTest.terl");
    fs::write(
        &source,
        r#"module tests.MeasureTest.
import std.core.Memory.

divide(n: Int): Int -> 3 / n.

@test
pub explicit(): Bool -> Memory.shallow_size[Int](divide(0)) == 8.

@test
pub inferred(): Bool -> Memory.retained_size(divide(0)) == 8.
"#,
    )
    .unwrap();
    for coverage in [false, true] {
        let report = root.join(format!("results-{coverage}.json"));
        let mut args = vec![
            source.display().to_string(),
            "--emit-test-result-manifest".into(),
            report.display().to_string(),
        ];
        if coverage {
            args.push("--coverage".into());
        }
        let status = super::run(
            CliCommand {
                verb: Some("test".into()),
                args,
            },
            CliState {
                out_dir: root.join("out"),
                cache_dir: Some(root.join("cache")),
                ..CliState::default()
            },
        );
        assert_eq!(status, ExitCode::from(1));
        let results: serde_json::Value =
            serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
        assert_eq!(results["failed"], 2);
        for case in results["tests"].as_array().unwrap() {
            assert!(
                case["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("error[division_by_zero]"),
                "{case}"
            );
        }
    }
}
