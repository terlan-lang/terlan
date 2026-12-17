//! Exercise the production hosted-release Make graph with instrumented leaf work.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use terlan_process_owner::ProcessControl;

use crate::support;

#[cfg(target_os = "linux")]
#[path = "hosted_release_make/download_scratch.rs"]
mod download_scratch;

#[path = "hosted_release_make/execution_policy.rs"]
mod execution_policy;

const GOALS: [&str; 10] = [
    "release-hosted-validation-check",
    "release-hosted-multicore-evidence-check",
    "release-hosted-publication-verifier",
    "tvm-aot-platform-aggregate-check",
    "release-artifact-set-check",
    "vm-multicore-release-contract-check",
    "tvm-aot-release-closeout-contract-check",
    "tvm-aot-platform-matrix-contract-check",
    "tvm-aot-thread-sanitizer-contract-check",
    "terlan-compiler-bootstrap",
];

const LEAVES: [&str; 15] = [
    "compiler-bootstrap",
    "matrix-bootstrap",
    "repository-bootstrap",
    "self-test",
    "ReleaseChecksumsTest.terl",
    "ReleasePackageTest.terl",
    "LinuxCompatibilityTest.terl",
    "ReleaseCleanupTest.terl",
    "aggregate",
    "release-artifact-set",
    "multicore-release-self-test",
    "multicore-memory-model",
    "multicore-release-record",
    "tsan-self-test",
    "release-self-test",
];

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rule(source: &str, name: &str) -> String {
    let prefix = format!("\n{name}:");
    let mut fallback = None;
    for (offset, _) in source.match_indices(&prefix) {
        let start = offset + 1;
        let end = source[start..]
            .find("\n\n")
            .map_or(source.len(), |length| start + length);
        let rule = format!("{}\n\n", &source[start..end]);
        fallback.get_or_insert_with(|| rule.clone());
        if rule.lines().any(|line| line.starts_with('\t')) {
            return rule;
        }
    }
    fallback.unwrap_or_else(|| panic!("production rule `{name}`"))
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "terlan-hosted-release-make-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let fixture = Fixture(root);
    fs::create_dir(fixture.0.join("seen")).unwrap();
    fs::create_dir(fixture.0.join("passed")).unwrap();
    fs::create_dir_all(fixture.0.join("target/quality")).unwrap();
    // Every leaf claims its own marker exclusively. A duplicate invocation
    // fails even under parallel Make rather than being hidden by a counter race.
    let worker = fixture.0.join("worker");
    fs::write(
        &worker,
        r#"#!/bin/sh
set -eu
role=$1
if [ "$role" = test ]; then
  role=${2##*/}
fi
mkdir "seen/$role"
case "$role" in
  compiler-bootstrap) ;;
  matrix-bootstrap)
    test -d passed/compiler-bootstrap
    mkdir -p target
    printf 'verifier image\n' > target/verifier.tvm
    printf 'verifier seal\n' > target/verifier.tvm.inputs.sha256
    ;;
  repository-bootstrap) test -d passed/compiler-bootstrap ;;
  release-artifact-set)
    test -d passed/repository-bootstrap
    test "$2" = archives
    ;;
  aggregate)
    test -d passed/matrix-bootstrap
    test -d passed/self-test
    test "$2" = reports
    ;;
  release-self-test)
    test -d passed/matrix-bootstrap
    test -d passed/self-test
    test -d passed/tsan-self-test
    ;;
  ReleaseChecksumsTest.terl)
    test -d passed/self-test
    test "${3##*/}" = SelfTest.terl
    ;;
  ReleasePackageTest.terl)
    test -d passed/ReleaseChecksumsTest.terl
    test "$TERLAN_RELEASE_TEST_COMPILER" = "$PWD/worker"
    ;;
  LinuxCompatibilityTest.terl|ReleaseCleanupTest.terl)
    test -d passed/ReleasePackageTest.terl
    ;;
  self-test|tsan-self-test|multicore-release-self-test)
    test -d passed/matrix-bootstrap
    ;;
  multicore-memory-model) ;;
  multicore-release-record)
    test -d passed/multicore-memory-model
    test -d passed/multicore-release-self-test
    ;;
  *) exit 90 ;;
esac
test "${TERLAN_HOSTED_FAIL:-}" != "$role"
mkdir "passed/$role"
"#,
    )
    .unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700)).unwrap();
    let source = support::read_make_sources();
    let mut make = String::from(
        "TERLAN_TVM_CONTRACT_BOOTSTRAP := terlan-tvm-platform-matrix-bootstrap\n\
         TERLAN_BOOTSTRAP_COMPILER := ./worker\n\
         TERLAN_TVM_CONTRACT_CHECK := ./worker\n\
         TERLAN_TVM_PLATFORM_MATRIX := ./worker\n\
         TERLAN_TVM_PLATFORM_MATRIX_IMAGE := target/verifier.tvm\n\
         TERLAN_REPOSITORY_VALIDATION := ./worker\n\
         TERLAN_TVM_PLATFORM_REPORT_ROOT := reports\n\
         RELEASE_ARTIFACT_SET_ROOT := archives\n\
         .PHONY: terlan-tvm-platform-matrix-bootstrap terlan-repository-validation-bootstrap vm-multicore-memory-model-check vm-multicore-release-record\n\
         terlan-compiler-bootstrap:\n\t./worker compiler-bootstrap\n\
         terlan-tvm-platform-matrix-bootstrap: terlan-compiler-bootstrap\n\t./worker matrix-bootstrap\n\
         terlan-repository-validation-bootstrap: terlan-compiler-bootstrap\n\t./worker repository-bootstrap\n\
         vm-multicore-memory-model-check:\n\t./worker multicore-memory-model\n\
         vm-multicore-release-record:\n\t./worker multicore-release-record\n",
    );
    for goal in &GOALS[..GOALS.len() - 1] {
        make.push_str(&rule(&source, goal));
    }
    make.push_str(&format!(".PHONY: {}\n", GOALS.join(" ")));
    fs::write(fixture.0.join("Makefile"), make).unwrap();
    fixture
}

fn run(fixture: &Fixture, failure: &str, parallel: bool) -> bool {
    let mut command = Command::new("make");
    command
        .current_dir(&fixture.0)
        .args(["--no-print-directory", if parallel { "-j8" } else { "-j1" }])
        .arg("release-hosted-validation-check")
        .env_remove("MAKEFLAGS")
        .env_remove("MAKEOVERRIDES")
        .env_remove("MFLAGS")
        .env("TERLAN_HOSTED_FAIL", failure);
    ProcessControl::new(Duration::from_secs(30))
        .run(&mut command, |_| Ok(()))
        .is_ok()
}

#[test]
fn hosted_release_shares_bootstrap_and_executes_every_check_once() {
    for parallel in [false, true] {
        let fixture = fixture();
        assert!(run(&fixture, "", parallel));
        for leaf in LEAVES {
            assert!(
                fixture.0.join("passed").join(leaf).is_dir(),
                "missing {leaf}"
            );
        }
        assert_eq!(
            fs::read_dir(fixture.0.join("seen")).unwrap().count(),
            LEAVES.len()
        );
        assert_eq!(
            fs::read_to_string(
                fixture
                    .0
                    .join("target/quality/tvm-aot-platform-matrix-verifier.tvm"),
            )
            .unwrap(),
            "verifier image\n"
        );
        assert_eq!(
            fs::read_to_string(
                fixture
                    .0
                    .join("target/quality/tvm-aot-platform-matrix-verifier.tvm.inputs.sha256"),
            )
            .unwrap(),
            "verifier seal\n"
        );
        let manifest = fs::read_to_string(
            fixture
                .0
                .join("target/quality/tvm-aot-platform-matrix-verifier.sha256"),
        )
        .unwrap();
        assert_eq!(manifest.lines().count(), 2);
        assert!(manifest.contains("  tvm-aot-platform-matrix-verifier.tvm\n"));
        assert!(manifest.contains("  tvm-aot-platform-matrix-verifier.tvm.inputs.sha256\n"));
    }
}

#[test]
fn release_closeout_requires_both_platform_and_thread_sanitizer_contracts() {
    let source = support::read_make_sources();
    let closeout = rule(&source, "tvm-aot-release-closeout-contract-check");
    let prerequisites = closeout
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>();
    for prerequisite in [
        "tvm-aot-platform-matrix-contract-check",
        "tvm-aot-thread-sanitizer-contract-check",
    ] {
        assert!(
            prerequisites.contains(&prerequisite),
            "closeout must wait for {prerequisite}"
        );
    }
}

#[test]
fn every_hosted_release_leaf_failure_fails_the_aggregate() {
    for leaf in LEAVES {
        let fixture = fixture();
        assert!(!run(&fixture, leaf, true), "lost failure of {leaf}");
        assert!(
            fixture.0.join("seen").join(leaf).is_dir(),
            "injected leaf {leaf} was never reached"
        );
        assert!(!fixture.0.join("passed").join(leaf).exists());
    }
}

#[test]
fn managed_list_publication_uses_a_release_producer_and_propagates_failure() {
    let source = support::read_make_sources();
    let target = "tvm-managed-list-profile-benchmark-check";
    let default = source
        .lines()
        .find(|line| line.starts_with("TERLAN_MANAGED_LIST_PROFILE_RUN ="))
        .unwrap();
    let hosted_rules = source
        .lines()
        .filter(|line| line.starts_with(&format!("{target}: ")))
        .collect::<Vec<_>>()
        .join("\n");
    for hosted in [false, true] {
        for fail in [false, true] {
            let fixture = fixture();
            fs::create_dir_all(fixture.0.join("target/quality")).unwrap();
            fs::write(
                fixture.0.join("worker"),
                r#"#!/bin/sh
set -eu
test "$1" = "$EXPECTED_PRODUCER"
printf '%s\n' "$1" > invoked
test "$FAIL_PRODUCER" = 0
printf '{}\n' > target/quality/tvm-managed-list-profile.json
"#,
            )
            .unwrap();
            fs::write(fixture.0.join("Makefile"), format!(
                "EXACT_CARGO_TEST := ./worker {}\nTERLAN_PREPARATION_OWNER :=\nTERLAN_RELEASE_PROMOTION := ./worker\n{default}\n{}\n{}\nterlan-release-promotion-bootstrap publish-preparation-lock-directory:\n",
                if hosted { "coverage-must-not-own-release" } else { "cargo" },
                rule(&source, target),
                if hosted { hosted_rules.as_str() } else { "" },
            )).unwrap();
            let mut command = Command::new("make");
            command
                .current_dir(&fixture.0)
                .args(["--no-print-directory", target])
                .env(
                    "EXPECTED_PRODUCER",
                    if hosted {
                        "prepare-managed-list-profile"
                    } else {
                        "cargo"
                    },
                )
                .env("FAIL_PRODUCER", if fail { "1" } else { "0" })
                .env_remove("MAKEFLAGS")
                .env_remove("MAKEOVERRIDES")
                .env_remove("MFLAGS");
            let result = ProcessControl::new(Duration::from_secs(10)).run(&mut command, |_| Ok(()));
            assert_eq!(result.is_ok(), !fail, "hosted={hosted}, fail={fail}");
            assert!(fixture.0.join("invoked").is_file());
            assert_eq!(
                fixture
                    .0
                    .join("target/quality/tvm-managed-list-profile.json")
                    .is_file(),
                !fail
            );
        }
    }
}

#[test]
fn repository_report_consumer_runs_once_and_propagates_failures() {
    let source = support::read_make_sources();
    for (failure, missing_report) in [("", false), ("build-release-contract", false), ("", true)] {
        let fixture = fixture();
        fs::create_dir_all(fixture.0.join("target/quality")).unwrap();
        // Policy semantics belong to the typed validator's adversarial tests.
        // This boundary invokes it once, then requires its sealed report.
        fs::write(
            fixture.0.join("validator.sh"),
            "set -eu\nprintf '%s\\n' \"$1\" >> calls\ntest \"$1\" = build-release-contract\ntest \"$1\" != \"$FAIL_VALIDATION\"\nif test \"$MISSING_REPORT\" != 1; then\n  printf 'report\\n' > target/quality/validation-build-plan-report.json\nfi\n",
        )
        .unwrap();
        fs::write(
            fixture.0.join("Makefile"),
            format!(
                "TERLAN_REPOSITORY_VALIDATION := bash validator.sh\nterlan-repository-validation-bootstrap:\n{}",
                rule(&source, "repository-build-release-contract-check"),
            ),
        )
        .unwrap();
        let mut command = Command::new("make");
        command
            .current_dir(&fixture.0)
            .args([
                "--no-print-directory",
                "repository-build-release-contract-check",
            ])
            .env_remove("MAKEFLAGS")
            .env_remove("MAKEOVERRIDES")
            .env_remove("MFLAGS")
            .env("FAIL_VALIDATION", failure)
            .env("MISSING_REPORT", if missing_report { "1" } else { "0" });
        let result = ProcessControl::new(Duration::from_secs(10)).run(&mut command, |_| Ok(()));
        assert_eq!(
            result.is_ok(),
            failure.is_empty() && !missing_report,
            "wrong validation outcome for failure={failure}, missing_report={missing_report}"
        );
        assert_eq!(
            fs::read_to_string(fixture.0.join("calls")).unwrap(),
            "build-release-contract\n"
        );
    }
}
