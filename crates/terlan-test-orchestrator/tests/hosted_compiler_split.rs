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
fn compiler_gate_requires_all_parallel_suite_owners() {
    let root = repository_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    let hook = fs::read_to_string(root.join("scripts/git_hooks/check.sh")).unwrap();
    let clippy = workflow
        .split("  clippy:\n")
        .nth(1)
        .unwrap()
        .split("  direct-aot-platform:\n")
        .next()
        .unwrap();
    let support = workflow
        .split("  validation-support:\n")
        .nth(1)
        .unwrap()
        .split("  library-shards:\n")
        .next()
        .unwrap();

    for job in [
        "validation-support",
        "library-shards",
        "library-suite",
        "workspace-suite",
    ] {
        assert!(workflow.contains(&format!("  {job}:\n")));
    }
    for result in [
        "SUPPORT_RESULT",
        "SHARDS_RESULT",
        "LIBRARY_RESULT",
        "WORKSPACE_RESULT",
    ] {
        assert!(workflow.contains(&format!("test \"${result}\" = success")));
    }
    assert_eq!(
        workflow
            .matches("library-shard-${{ matrix.shard }}")
            .count(),
        1
    );
    assert!(workflow.contains("matrix:\n        shard: [1, 2, 3, 4]"));
    assert!(
        workflow.contains("needs: [changes, source-preflight, validation-support, library-shards]")
    );
    assert!(workflow.contains(
        "needs: [changes, validation-support, library-shards, library-suite, workspace-suite]"
    ));
    assert!(workflow.contains(
        "if: ${{ github.event_name == 'workflow_dispatch' && needs.changes.outputs.compiler == 'true' }}"
    ));
    assert!(workflow.contains("test \"$LIBRARY_RESULT\" = skipped"));
    assert!(workflow.contains("Prime the union-feature library harness"));
    assert!(workflow.contains("cache-save: \"false\""));
    assert!(workflow.contains("needs: [changes, source-preflight, clippy, validation-support]"));
    assert!(workflow.contains("Restore every admitted shard receipt"));
    assert!(workflow.contains("Aggregate complete compiler library evidence"));
    assert!(workflow.contains("TERLAN_TEST_REQUIRE_SHARD_RECEIPTS: \"1\""));
    assert!(workflow.contains("TERLAN_TEST_SUITE_SCOPE: library"));
    assert!(workflow.contains("TERLAN_TEST_SUITE_SCOPE: workspace"));
    assert!(workflow.contains("TERLAN_RELEASE_COVERAGE_OWNS_TERLC_TESTS: \"1\""));
    assert!(workflow.contains("TERLAN_HOSTED_WORKSPACE_SUITE_MODE: skip"));
    assert!(workflow.contains("TERLAN_HOSTED_AFFECTED_RUST_LANES: skip"));
    assert!(workflow.contains(
        "ln -f \"${{ steps.script-runner.outputs.quality }}\" target/debug/terlan-quality"
    ));
    assert!(clippy.contains("Restore exact candidate toolchain"));
    assert!(clippy.contains("Prime the union-feature library harness"));
    assert!(clippy.contains("cache-profile: compiler-suite-ready"));
    assert!(support.contains("cache-save: \"false\""));
    assert!(!support.contains("Prime the union-feature library harness"));
    assert!(!support.contains("Preserve failed support cache"));
    assert!(!workflow.contains("TERLAN_HOSTED_WORKSPACE_SUITE_MODE: only"));

    assert!(hook.contains("complete|only|skip"));
    assert!(hook.contains("run|skip"));
    assert!(hook.contains("canonical hosted suites own affected Rust lane"));
    assert!(hook.contains("run isolated hosted Rust suite"));
    assert!(hook.contains("canonical Rust suite owned by parallel hosted jobs"));
}
