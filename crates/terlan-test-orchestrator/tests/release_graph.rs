//! Inspect the actual Make expansion, including fragment order and coverage routing.
#![cfg(unix)]

use std::process::Command;

fn plan(args: &[&str]) -> String {
    let output = Command::new("make")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .env_remove("MAKEFLAGS")
        .env_remove("MFLAGS")
        .env_remove("MAKEOVERRIDES")
        .env_remove("TERLAN_RUST_COVERAGE_SCOPE")
        .args(["-nrR", "TERLAN_RUST_COVERAGE_CONTEXT=plan-only"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn local_release_uses_the_complete_declared_gate_list() {
    let database = plan(&["-p", "TERLAN_CHECK_RELEASE_EVIDENCE=1", "cli-help"]);
    let declared = database
        .lines()
        .find_map(|line| line.strip_prefix("RELEASE_EVIDENCE_GATES := "))
        .unwrap();
    let expanded = database
        .lines()
        .find_map(|line| line.strip_prefix("release-evidence-compose: "))
        .unwrap();
    assert!(declared.contains("release-generated-artifacts-check"));
    assert_eq!(expanded, declared);
}

#[test]
fn hosted_refresh_checks_source_before_sealing_restored_artifacts() {
    let commands = plan(&[
        "TERLAN_RUST_COVERAGE_SCOPE=hosted-source",
        "publish-evidence-covered-gates",
    ]);
    let mut remaining = commands.as_str();
    for action in [
        "--coverage-request",
        "check -p terlan",
        "hosted-release-stage",
        "prepare-release-reports",
        "--restore",
        "release-artifact-matrix",
        "prepare-readiness",
        "prepare-staged-distribution",
    ] {
        remaining = remaining
            .split_once(action)
            .unwrap_or_else(|| panic!("missing or misplaced {action} in {commands}"))
            .1;
    }
}

#[test]
fn development_profiles_run_the_current_tools() {
    for (target, actions) in [
        ("dev-check", ["std-test-honesty", "cli-exact-selectors"]),
        (
            "dev-vm-check",
            ["commands::run::run_test::", "vm-diagnostics-quality"],
        ),
        (
            "dev-web-check",
            ["tree-sitter", "commands::build::web_toolchain::tests"],
        ),
    ] {
        let commands = plan(&[target]);
        for action in actions {
            assert!(commands.contains(action), "{target} omitted {action}");
        }
    }
}

#[test]
fn vm_suites_share_a_binary_check_and_keep_their_own_tests() {
    let commands = plan(&["vm-iovec-check", "vm-scheduler-contention-check"]);
    assert_eq!(
        commands.matches("check -p terlan --bin terlan-vm").count(),
        1
    );
    assert!(commands.contains("iovec_beam_suite_parity_test"));
    assert!(commands.contains("contention_beam_suite_parity_test"));
}

#[test]
fn abi_pre_freeze_exercises_image_admission_and_resource_ownership() {
    let commands = plan(&[
        "abi1-pre-freeze-check",
        "terlan-vm-artifact-format-check",
        "native-boundary-runtime-adversarial-check",
    ]);
    for action in [
        "--lib native_image_test",
        "runtime::native_boundary::resource::resource_test",
        "runtime_rejects_cross_process_resource_access",
        "abi1-pre-freeze",
    ] {
        assert_eq!(commands.matches(action).count(), 1, "{action}");
    }
}

#[test]
fn multicore_release_selects_executable_runtime_checks() {
    let database = plan(&["-p", "cli-help"]);
    let gates = database
        .lines()
        .find_map(|line| line.strip_prefix("VM_MULTICORE_RELEASE_LOCAL_GATES := "))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>();
    assert!(gates.contains(&"vm-multicore-memory-model-check"));
    assert!(gates.contains(&"vm-actor-mutator-ownership-check"));
    for gate in gates {
        let target = format!("{gate}:");
        assert!(
            database.lines().any(|line| line.starts_with(&target)),
            "{gate}"
        );
    }
}
