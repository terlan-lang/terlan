use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;

fn complete_contract() -> String {
    REQUIRED_TERMS.join("\n")
}

fn complete_makefile() -> String {
    let mut text = String::from(concat!(
        "CHECK_GATES := \\\n",
        "\tcompiler-check\n\n",
        "RELEASE_EVIDENCE_GATES := \\\n",
        "\trelease-failure-reproduction-check\n\n",
        "check: rust-test-suite\n",
        "\t\t$(MAKE) --no-print-directory --jobs=4 \\\n",
        "\t\tterlan-self-validation-bootstrap\n",
        "\t$(TERLAN_RUST_ORCHESTRATOR) --with-cargo-coverage \\\n",
        "\t\t$(CURDIR)/target/quality/rust-test-suite-report.json -- \\\n",
        "\t\t$(MAKE) --no-print-directory \\\n",
        "\t\tcheck-gates $(if $(filter 1,$(TERLAN_CHECK_RELEASE_EVIDENCE)),release-evidence-compose)\n\n",
        "check-gates: $(CHECK_GATES)\n\n",
        "release-evidence-compose: $(RELEASE_EVIDENCE_GATES)\n",
        "\t@echo composed\n\n",
        "release-evidence-refresh: export TERLAN_CHECK_RELEASE_EVIDENCE := 1\n",
        "release-evidence-refresh: check\n",
        "\n",
        "release-preflight:\n",
        "\ttest -s release-evidence.json\n",
        "\tterlan-vm run release-preflight.tvm\n\n",
        "lean-proof-track-release-closeout-check: proof-repro-check\n",
        "\ttarget/debug/terlan-quality lean-proof-track\n\n",
    ));
    for &(target, prerequisite) in RELEASE_GATE_CHAIN {
        text.push_str(&format!(
            "{target}: {prerequisite}\n\tterlan-quality -- {target}\n\n"
        ));
    }
    text
}

/// Verifies an evidence composer cannot hide a missing release-only gate.
#[test]
fn release_gate_shard_resume_rejects_incomplete_composer_manifest() {
    let makefile = complete_makefile().replace(
        "RELEASE_EVIDENCE_GATES := \\\n\trelease-failure-reproduction-check",
        "RELEASE_EVIDENCE_GATES := \\\n\tcompiler-check",
    );

    let diagnostics = validate_release_makefile(&makefile);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .contains("must own the release-only `release-failure-reproduction-check` chain")),
        "diagnostics should reject an incomplete composer manifest: {diagnostics:?}"
    );
}

/// The live owner, release scope and shared graph must survive independent mutations.
#[test]
fn release_gate_shard_resume_rejects_owner_bypass_and_recursive_composition() {
    for (before, after) in [
        (
            "$(TERLAN_RUST_ORCHESTRATOR) --with-cargo-coverage",
            "TERLAN_RUST_SUITE_ALREADY_RUN=1",
        ),
        ("--with-cargo-coverage", "--cargo-coverage-report"),
        (
            "$(CURDIR)/target/quality/rust-test-suite-report.json --",
            "other-report.json --",
        ),
        (
            "release-evidence-refresh: export TERLAN_CHECK_RELEASE_EVIDENCE := 1",
            "release-evidence-refresh: export TERLAN_CHECK_RELEASE_EVIDENCE := 0",
        ),
        (
            "release-evidence-refresh: check",
            "release-evidence-refresh:\n\t$(MAKE) check",
        ),
        (
            "release-evidence-compose: $(RELEASE_EVIDENCE_GATES)",
            "release-evidence-compose:\n\t$(MAKE) $(RELEASE_EVIDENCE_GATES)",
        ),
        (
            "$(if $(filter 1,$(TERLAN_CHECK_RELEASE_EVIDENCE)),release-evidence-compose)",
            "",
        ),
    ] {
        let makefile = complete_makefile();
        assert!(makefile.contains(before));
        assert!(
            !validate_release_makefile(&makefile.replace(before, after)).is_empty(),
            "accepted {before} -> {after}"
        );
    }
}

/// Production declarations, including target-specific exports, satisfy the contract.
#[test]
fn release_gate_shard_resume_accepts_repository_live_coverage_graph() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let makefile = crate::quality::support::read_make_graph(&root).unwrap();
    assert_eq!(validate_release_makefile(&makefile), Vec::<String>::new());
}

/// Supported deadline options cannot disconnect the report or bypass ownership.
#[test]
fn release_gate_shard_resume_validates_coverage_deadline_arguments() {
    let source = complete_makefile();
    for value in [
        "1",
        "3600",
        "7200",
        "\"$(TERLAN_CHECK_GRAPH_TIMEOUT_SECONDS)\"",
    ] {
        let candidate = source.replace(
            "rust-test-suite-report.json --",
            &format!("rust-test-suite-report.json --graph-timeout-seconds {value} --"),
        );
        assert!(validate_release_makefile(&candidate).is_empty(), "{value}");
    }
    for arguments in [
        "--graph-timeout-seconds 0 --",
        "--graph-timeout-seconds 7201 --",
        "--graph-timeout-seconds -1 --",
        "--graph-timeout-seconds 18446744073709551616 --",
        "--graph-timeout-seconds --",
        "--graph-timeout-seconds 3600 --graph-timeout-seconds 3600 --",
        "--unknown 3600 --",
        "--graph-timeout-seconds 3600 ;",
        "--graph-timeout-seconds 3600 -- sh",
    ] {
        let candidate = source.replace(
            "rust-test-suite-report.json --",
            &format!("rust-test-suite-report.json {arguments}"),
        );
        assert!(
            !validate_release_makefile(&candidate).is_empty(),
            "{arguments}"
        );
    }
}

/// Verifies final composition cannot acquire an expensive prerequisite graph.
#[test]
fn release_gate_shard_resume_rejects_preflight_replay() {
    let makefile = complete_makefile().replace(
        "release-preflight:\n",
        "release-preflight: check\n\t$(MAKE) check-gates\n",
    );

    let diagnostics = validate_release_makefile(&makefile);

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .contains("must compose existing evidence without prerequisite gates")),
        "diagnostics should reject preflight prerequisites: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("must not execute `$(MAKE)`")),
        "diagnostics should reject preflight sub-makes: {diagnostics:?}"
    );
}

/// Verifies release-only gates cannot leak back into ordinary validation.
#[test]
fn release_gate_shard_resume_rejects_release_chain_in_check() {
    let makefile = complete_makefile().replace(
        "CHECK_GATES := \\\n\tcompiler-check",
        "CHECK_GATES := \\\n\tcompiler-check \\\n\trelease-failure-reproduction-check",
    );

    let diagnostics = validate_release_makefile(&makefile);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic
                .contains("ordinary `CHECK_GATES` must not own release-only")),
        "diagnostics should reject release-only work in ordinary checks: {diagnostics:?}"
    );
}

/// Verifies the release closeout cannot reintroduce a second full Rust suite.
#[test]
fn release_gate_shard_resume_rejects_duplicate_closeout_suite() {
    let makefile = complete_makefile().replace(
        "\ttarget/debug/terlan-quality lean-proof-track\n",
        "\t$(RUST_TEST) --locked -p terlan --lib --features quality-tools\n\ttarget/debug/terlan-quality lean-proof-track\n",
    );

    let diagnostics = validate_release_makefile(&makefile);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("must not rerun the complete Rust library suite")),
        "diagnostics should reject duplicate suite ownership: {diagnostics:?}"
    );
}

/// Verifies the release gate shard/resume gate writes the roadmap-required
/// report.
#[test]
fn release_gate_shard_resume_writes_report() {
    let repo = TempRepo::new("release_gate_shard_resume_writes_report");
    repo.write(
        "docs/release/RELEASE_GATE_SHARD_RESUME.md",
        &complete_contract(),
    );
    repo.write("Makefile", "include mk/checks.mk\n");
    repo.write("mk/checks.mk", &complete_makefile());

    let summary =
        run_release_gate_shard_resume(repo.path()).expect("release gate shard/resume gate");

    assert_eq!(REQUIRED_TERMS.len(), summary.required_term_count);
    assert_eq!(FORBIDDEN_CLAIMS.len(), summary.forbidden_claim_count);
    assert_eq!(
        "target/quality/release-gate-shard-resume-report.json",
        summary.report_path
    );
    let report = fs::read_to_string(
        repo.path()
            .join("target/quality/release-gate-shard-resume-report.json"),
    )
    .expect("read release gate shard/resume report");
    assert!(report.contains("terlan.release-gate-shard-resume"));
    assert!(report.contains("release gate shard/resume contract"));
    assert!(report.contains("gate_dag"));
}

/// Verifies completed release gates cannot regress to recursive sub-makes.
#[test]
fn release_gate_shard_resume_rejects_recursive_completed_gate() {
    let makefile = complete_makefile().replace(
        "package-registry-publish-check: package-resolver-reproducibility-check\n",
        "package-registry-publish-check:\n\t$(MAKE) package-resolver-reproducibility-check\n",
    );

    let diagnostics = validate_release_makefile(&makefile);

    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.contains(
            "`package-registry-publish-check` must declare `package-resolver-reproducibility-check`"
        )
        }),
        "diagnostics should reject a recursive completed gate: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic
                .contains("must not recursively invoke completed release gates")),
        "diagnostics should reject recursive sub-makes: {diagnostics:?}"
    );
}

/// Verifies repeated rerun claims are rejected.
#[test]
fn release_gate_shard_resume_rejects_redundant_rerun_claims() {
    let text = format!(
        "{}\nrepeated release invocations re-run completed gates without an input change",
        complete_contract()
    );

    let diagnostics = validate_release_gate_shard_resume_text(&text);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("re-run completed gates")),
        "diagnostics should reject redundant rerun claims: {diagnostics:?}"
    );
}

/// Verifies gate DAG report evidence is required.
#[test]
fn release_gate_shard_resume_rejects_missing_gate_dag() {
    let text = REQUIRED_TERMS
        .iter()
        .copied()
        .filter(|term| *term != "gate DAG")
        .collect::<Vec<_>>()
        .join("\n");

    let diagnostics = validate_release_gate_shard_resume_text(&text);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("gate DAG")),
        "diagnostics should reject missing gate DAG evidence: {diagnostics:?}"
    );
}

/// Verifies placeholder shard/resume text is rejected.
#[test]
fn release_gate_shard_resume_rejects_placeholder_text() {
    let text = format!("{}\nTODO: define shard resume later", complete_contract());

    let diagnostics = validate_release_gate_shard_resume_text(&text);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("placeholder release gate shard/resume text")),
        "diagnostics should reject placeholder text: {diagnostics:?}"
    );
}

struct TempRepo {
    path: PathBuf,
}

impl TempRepo {
    fn new(name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("terlan_{name}_{stamp}"));
        fs::create_dir_all(&path).expect("create temp repo");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative_path: &str, text: &str) {
        let path = self.path.join(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write fixture");
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
