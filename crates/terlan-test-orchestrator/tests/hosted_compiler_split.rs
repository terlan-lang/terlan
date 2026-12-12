//! Prime one candidate cache before distributed hosted suite ownership.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .unwrap()
        .to_path_buf()
}

#[test]
fn hook_rejects_unknown_hosted_suite_modes_before_planning() {
    let root = repository_root();
    let output = Command::new("bash")
        .current_dir(&root)
        .arg("scripts/git_hooks/check.sh")
        .args(["missing-changes", "missing-base"])
        .env("TERLAN_HOSTED_WORKSPACE_SUITE_MODE", "unknown")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "unsupported hosted workspace suite mode: unknown\n"
    );
}

#[test]
fn compiler_gate_uses_one_harness_and_an_immutable_owner() {
    let root = repository_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    let hook = fs::read_to_string(root.join("scripts/git_hooks/check.sh")).unwrap();
    let suite = fs::read_to_string(root.join("mk/rust-quality-checks.mk")).unwrap();
    let clippy = workflow
        .split("  clippy:\n")
        .nth(1)
        .unwrap()
        .split("  direct-aot-platform:\n")
        .next()
        .unwrap();
    let check = workflow
        .split("  check:\n")
        .nth(1)
        .unwrap()
        .split("  attest-compiler-coverage:\n")
        .next()
        .unwrap();
    let prepare = workflow
        .split("  rust-suite-prepare:\n")
        .nth(1)
        .unwrap()
        .split("  rust-suite-owners:\n")
        .next()
        .unwrap();
    let owners = workflow
        .split("  rust-suite-owners:\n")
        .nth(1)
        .unwrap()
        .split("  clippy:\n")
        .next()
        .unwrap();
    let lint = workflow
        .split("  rust-lint:\n")
        .nth(1)
        .unwrap()
        .split("  rust-suite-prepare:\n")
        .next()
        .unwrap();
    assert!(workflow.contains("Prepare the union-feature library harness"));
    assert!(workflow.contains("Validate the disjoint compiler owner"));
    assert!(workflow.contains("make --no-print-directory \"${{ matrix.target }}\""));
    assert_eq!(
        workflow
            .matches("target: hosted-rust-library-shard-")
            .count(),
        14
    );
    assert!(workflow.contains(
        "orchestrator=\"$GITHUB_WORKSPACE/target/validation-tools/terlan-test-orchestrator\""
    ));
    assert!(workflow
        .contains("target/debug/terlan-test-orchestrator --install-snapshot \"$orchestrator\""));
    assert!(prepare.contains("target/debug/terlan-test-orchestrator --prepare-library-harness"));
    assert!(prepare.contains("target/validation-tools/terlan-library-harness.json"));
    assert!(workflow.contains(
        "echo \"TERLAN_RUST_ORCHESTRATOR=$GITHUB_WORKSPACE/target/validation-tools/terlan-test-orchestrator\""
    ));
    assert!(workflow.contains(
        "echo \"TERLAN_CARGO_METADATA_OWNER=$GITHUB_WORKSPACE/target/validation-tools/terlan-test-orchestrator\""
    ));
    assert!(!workflow.contains(
        "TERLAN_RUST_ORCHESTRATOR=$GITHUB_WORKSPACE/target/debug/terlan-test-orchestrator"
    ));
    assert!(!workflow.contains("  library-shards:\n"));
    assert!(!workflow.contains("  library-suite:\n"));
    assert!(!workflow.contains("  workspace-suite:\n"));
    assert!(workflow.contains("LINT_RESULT: ${{ needs['rust-lint'].result }}"));
    assert!(workflow.contains("TERLAN_TEST_REQUIRE_SHARD_RECEIPTS: \"1\""));
    assert!(suite.contains("TERLAN_HOSTED_RUST_SHARDS := 1 2 3 4 5 6 7 8 9 10 11 12 13 14"));
    assert!(suite.contains(
        "TERLAN_HOSTED_RUST_WORKSPACE_SCOPES := support integration-terlan integration-support platform"
    ));
    assert!(suite.contains("+TERLAN_VALIDATION_BOOTSTRAPPED=1 \\"));
    assert!(suite.contains("TERLAN_TEST_SUITE_SCOPE=contracts"));
    assert!(suite.contains("TERLAN_TEST_SUITE_SCOPE=\"library-shard-$*\""));
    assert!(suite.contains("TERLAN_TEST_SUITE_SCOPE=\"workspace-$*\""));
    assert!(suite.contains("TERLAN_RELEASE_COVERAGE_OWNS_TERLC_TESTS=1"));
    assert!(prepare.contains("Build or restore exact candidate toolchain"));
    assert!(prepare.contains("needs: [changes]"));
    assert!(!prepare.contains("needs: [changes, source-preflight]"));
    assert!(
        prepare.find("Install Rust toolchain").unwrap()
            < prepare
                .find("Build or restore exact candidate toolchain")
                .unwrap()
    );
    assert!(prepare.contains("Prepare the union-feature library harness"));
    assert!(owners.contains("Require the exact prepared cache"));
    assert!(owners.contains("test \"$EXACT_CACHE_HIT\" = true"));
    assert!(owners.contains(
        "TERLAN_RUST_SUITE_PREPARED_HARNESS=$GITHUB_WORKSPACE/target/validation-tools/terlan-library-harness.json"
    ));
    assert!(owners.contains("Upload completed owner evidence"));
    assert!(owners.contains("target: hosted-rust-contracts-check"));
    assert!(clippy.contains("Require every compiler suite owner"));
    assert!(clippy.contains("OWNER_RESULT: ${{ needs['rust-suite-owners'].result }}"));
    assert!(clippy.contains("always() && !cancelled()"));
    assert!(check.contains("always() && !cancelled()"));
    assert!(clippy.contains("cache-profile: compiler-suite-ready"));
    assert!(!clippy.contains("Prepare the union-feature library harness"));
    assert!(!clippy.contains("Deny Rust warnings"));
    assert!(lint.contains("Deny Rust warnings"));
    assert!(lint.contains("cache-save: \"false\""));
    assert!(!lint.contains("Restore exact candidate toolchain"));
    assert!(!workflow.contains("Prepare exact candidate toolchain"));

    assert!(hook.contains("complete|only|skip"));
    assert!(hook.contains("run|skip"));
    assert!(hook.contains("canonical hosted suites own affected Rust lane"));
    assert!(hook.contains("run isolated hosted Rust suite"));
    assert!(hook.contains("canonical Rust suite owned by parallel hosted jobs"));
}

#[test]
fn compiler_profiles_bound_codegen_fragmentation() {
    let manifest = fs::read_to_string(repository_root().join("Cargo.toml")).unwrap();

    assert_eq!(manifest.matches("codegen-units = 64").count(), 3);
    assert!(!manifest.contains("codegen-units = 256"));
}

#[test]
fn final_compiler_gate_rejects_failed_or_missing_change_classification() {
    let workflow = fs::read_to_string(repository_root().join(".github/workflows/ci.yml")).unwrap();
    let check = workflow
        .split("  check:\n")
        .nth(1)
        .unwrap()
        .split("  attest-compiler-coverage:\n")
        .next()
        .unwrap();
    let guard = check
        .split("      - name: Require a complete change classification\n")
        .nth(1)
        .unwrap()
        .split("      - name:")
        .next()
        .unwrap();
    assert!(!guard.contains("        if:"));
    assert!(guard.contains("CLASSIFICATION_RESULT: ${{ needs.changes.result }}"));
    assert!(guard.contains("COMPILER_CHANGED: ${{ needs.changes.outputs.compiler }}"));
    assert!(!check.contains("needs.changes.outputs.compiler != 'true'"));
    let script = guard
        .split("        run: |\n")
        .nth(1)
        .unwrap()
        .lines()
        .map(|line| line.strip_prefix("          ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n");
    for result in ["success", "failure", "cancelled", "skipped", ""] {
        for changed in ["true", "false", "", "unexpected"] {
            let output = Command::new("bash")
                .args(["-euc", &script])
                .env("CLASSIFICATION_RESULT", result)
                .env("COMPILER_CHANGED", changed)
                .output()
                .unwrap();
            assert_eq!(
                output.status.success(),
                result == "success" && matches!(changed, "true" | "false"),
                "classification={result:?}, compiler={changed:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
