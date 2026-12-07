use super::*;

/// Distribution replacement and execution belong to the same candidate lease
/// as the later evidence owners, including when either external step fails.
#[cfg(target_os = "linux")]
#[test]
fn preparation_holds_lease_during_download_and_compiler_probe() {
    for failed_stage in ["", "download", "probe"] {
        let fixture = fixture();
        for tool in ["timeout", "flock"] {
            fs::copy(format!("/usr/bin/{tool}"), fixture.0.join("bin").join(tool))
                .expect("use real process deadline and kernel lease tools");
        }
        let lease_check = r#"
test "${TERLAN_PREPARATION_LOCK_HELD:-}" = 1
test /proc/self/fd/9 -ef target/quality/preparation.lock
if flock --nonblock target/quality/preparation.lock /bin/true; then
    echo 'candidate lease was not held' >&2
    exit 91
fi
"#;
        for (stage, path) in [
            (
                "download",
                "scripts/download_validated_release_artifacts.sh",
            ),
            ("probe", "dist/terlc"),
        ] {
            executable(
                &fixture.0.join(path),
                &format!(
                    "#!/bin/sh\nset -eu\n{lease_check}\nprintf '{stage}\\n' >> external-events\ntest '{stage}' != '{failed_stage}'\n"
                ),
            );
        }
        let mut command = preparation_command(&fixture);
        // Recursive Make recipes execute under -n: the owner must still leave
        // external services, its journal, and its lock directory untouched.
        let mut plan = preparation_command(&fixture);
        plan.arg("--dry-run");
        let plan_result = ProcessControl::new(Duration::from_secs(30))
            .capture_stdout_result(&mut plan, 256 * 1024, |_| Ok(()))
            .unwrap();
        assert!(plan_result.outcome.is_ok());
        assert!(String::from_utf8_lossy(&plan_result.stdout)
            .contains("download_validated_release_artifacts.sh"));
        assert!(!fixture.0.join("external-events").exists());
        assert!(!fixture.0.join("events").exists());
        assert!(!fixture.0.join("target").exists());
        let result = ProcessControl::new(Duration::from_secs(30))
            .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
            .unwrap();
        assert_eq!(
            result.outcome.is_ok(),
            failed_stage.is_empty(),
            "{failed_stage}: {}",
            String::from_utf8_lossy(&result.stdout)
        );
        assert_eq!(
            fs::read_to_string(fixture.0.join("external-events")).unwrap(),
            if failed_stage == "download" {
                "download\n"
            } else {
                "download\nprobe\n"
            }
        );
        if !failed_stage.is_empty() {
            assert!(!fixture.0.join("started-readiness").exists());
            assert!(!fixture.0.join("started-release-preflight").exists());
        }
        fs::File::open(fixture.0.join("target/quality/preparation.lock"))
            .unwrap()
            .try_lock()
            .expect("success and failure must release the candidate lease");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn preparation_rejects_symlinked_directories_before_creating_lock_storage() {
    for relative in ["target", "target/quality"] {
        let root = fixture();
        let foreign = fixture();
        let redirected = root.0.join(relative);
        fs::create_dir_all(redirected.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&foreign.0, redirected).unwrap();
        let result = ProcessControl::new(Duration::from_secs(10))
            .capture_stdout_result(&mut preparation_command(&root), 256 * 1024, |_| Ok(()))
            .unwrap();
        assert!(result.outcome.is_err());
        assert!(!foreign.0.join("quality").exists());
        assert!(!foreign.0.join("preparation.lock").exists());
        assert_eq!(
            fs::read_to_string(root.0.join("producer-events")).unwrap(),
            "publish-source-preflight\n"
        );
    }
}

#[test]
fn clean_bootstrap_uses_one_receipt_owner_and_dirty_bootstrap_falls_back_safely() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\nterlan-compiler-bootstrap:\n")
        .expect("compiler bootstrap target is declared")
        + 1;
    let end = source[start..]
        .find("\n# Seal the quality")
        .expect("compiler bootstrap target has a boundary")
        + start;
    let recipe = &source[start..end];
    assert!(recipe.contains("git diff --quiet"));
    assert!(recipe.contains("git diff --cached --quiet"));
    assert!(recipe.contains("git ls-files --others --exclude-standard"));
    assert!(recipe.contains("\"$(TERLAN_BUILD_CACHE)\" owner"));
    assert!(recipe.contains("--receipt \"target/quality/preparation/bootstrap/"));
    assert!(recipe.contains("--output \"$(TERLAN_BOOTSTRAP_COMPILER)\""));
    assert!(recipe.contains("--output \"$(TERLAN_BOOTSTRAP_VM)\""));
    assert!(recipe.contains("--output \"$(patsubst $(CURDIR)/%,%,$(TERLAN_RUST_ORCHESTRATOR))\""));
    assert!(recipe.contains("--run-owned --timeout-seconds"));
}

#[test]
fn aot_release_default_feature_check_records_an_owned_cargo_launch() {
    let source = crate::support::read_make_sources();
    assert!(source.contains(
        "AOT_RELEASE_CARGO_CHECK := $(TERLAN_RUST_ORCHESTRATOR) --run-owned --timeout-seconds"
    ));
    assert!(source.contains("-- env -u RUSTFLAGS $(CARGO) check -p terlan"));
}

#[test]
fn proof_release_uses_direct_execution_without_evidence_composers() {
    let source = crate::support::read_make_sources();
    assert!(source.contains("release-proof-evidence-check: proof-repro-check"));
    assert!(source.contains("lean-proof-lanes-check: proof-repro-check"));
    assert!(!source.contains("TERLAN_OWNED_PROOF_"));
    assert!(!source.contains("terlan-proof-release-bootstrap"));
}

#[test]
fn every_typed_aot_release_producer_declares_the_compiler_owner() {
    let source = crate::support::read_make_sources();
    let producers = [
        "terlan-artifact-measurement-bootstrap",
        "terlan-make-recipe-bootstrap",
        "terlan-ebnf-validator-bootstrap",
        "terlan-shared-helper-bootstrap",
        "terlan-external-package-matrix-bootstrap",
        "terlan-tvm-package-consumer-bootstrap",
        "terlan-tvm-platform-matrix-bootstrap",
        "terlan-rust-quality-bootstrap",
        "terlan-release-promotion-bootstrap",
        "terlan-release-closeout-image-bootstrap",
        "terlan-web-manifest-preflight-bootstrap",
        "terlan-self-validation-checkout-bootstrap",
        "terlan-stdlib-validation-bootstrap",
        "terlan-docs-static-release-parity-bootstrap",
        "terlan-repository-validation-bootstrap",
    ];
    for producer in producers {
        let declaration = format!("{producer}: terlan-compiler-bootstrap");
        assert!(
            source.contains(&declaration),
            "typed AOT producer {producer} must wait for the compiler owner"
        );
    }
}

/// Execute the production dependency edges with fixture-owned leaf commands.
#[test]
fn hosted_proof_failure_blocks_parallel_distribution() {
    let source = crate::support::read_make_sources();
    let stages = [
        "publish-evidence-source-prerequisites",
        "lean-proof-track-runtime-check",
        "proof-repro-check",
        "lean-proof-track-pr-gate",
        "lean-proof-track-regression-check",
        "lean-proof-lanes-check",
        "publish-evidence-staged-inputs",
    ];
    let mut graph = format!(".PHONY: {}\n", stages.join(" "));
    for line in source.lines() {
        let Some((target, dependencies)) = line.split_once(':') else {
            continue;
        };
        if !stages.contains(&target) || dependencies.contains('=') {
            continue;
        }
        let selected = dependencies
            .split_whitespace()
            .take_while(|value| *value != "|")
            .filter(|value| stages.contains(value))
            .collect::<Vec<_>>();
        graph.push_str(&format!("{target}: {}\n", selected.join(" ")));
    }
    for stage in stages {
        let prerequisite = match stage {
            "proof-repro-check" => Some("lean-proof-track-runtime-check"),
            "lean-proof-track-regression-check" => Some("lean-proof-track-pr-gate"),
            "lean-proof-lanes-check" => Some("proof-repro-check"),
            "publish-evidence-staged-inputs" => Some("lean-proof-lanes-check"),
            _ => None,
        };
        graph.push_str(&format!("{stage}:\n"));
        if let Some(prerequisite) = prerequisite {
            graph.push_str(&format!("\ttest -s passed-{prerequisite}\n"));
        }
        graph.push_str(&format!(
            "\ttest \"$(FAULT)\" != \"{stage}\"\n\tprintf 'pass\\n' > passed-{stage}\n"
        ));
    }
    for fault in ["", "proof-repro-check"] {
        let fixture = fixture();
        fs::write(fixture.0.join("Proof.mk"), &graph).unwrap();
        let mut command = Command::new("make");
        command
            .current_dir(&fixture.0)
            .args([
                "--no-print-directory",
                "-f",
                "Proof.mk",
                "-j8",
                "-k",
                "publish-evidence-staged-inputs",
                "lean-proof-lanes-check",
            ])
            .arg(format!("FAULT={fault}"))
            .env_remove("MAKEFLAGS")
            .env_remove("MAKEOVERRIDES")
            .env_remove("MFLAGS");
        let result = ProcessControl::new(Duration::from_secs(30))
            .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
            .unwrap();
        assert_eq!(result.outcome.is_ok(), fault.is_empty());
        assert_eq!(
            fixture
                .0
                .join("passed-publish-evidence-staged-inputs")
                .is_file(),
            fault.is_empty(),
            "distribution must wait for all proof consumers"
        );
    }
}

#[test]
fn owner_graph_closeout_has_one_entry_point_for_every_rehearsal() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("release-preparation-owner-graph-check:")
        .expect("owner graph closeout target is declared");
    let end = source[start..]
        .find("\n\n")
        .map(|offset| start + offset)
        .unwrap_or(source.len());
    let recipe = &source[start..end];
    for target in [
        "release-preparation-recovery-check",
        "release-preparation-contract-check",
        "release-preparation-aot-check",
        "release-preparation-release-reports-check",
        "release-preparation-local-reports-check",
        "release-preparation-multicore-check",
        "release-preparation-readiness-check",
        "release-preparation-staged-distribution-check",
        "release-preparation-proof-check",
        "release-preparation-proof-smoke-check",
        "release-preparation-proof-native-boundary-check",
        "release-preparation-proof-lanes-check",
    ] {
        assert!(
            recipe.contains(target),
            "owner graph closeout must include {target}"
        );
    }
}

#[test]
fn quality_tools_bootstrap_uses_shared_receipt_owner_for_clean_candidates() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\nterlan-quality-tools-bootstrap:")
        .expect("quality-tools bootstrap target is declared")
        + 1;
    let end = source[start..]
        .find("\nterlan-benchmark-release-bootstrap:")
        .expect("quality-tools bootstrap target has a boundary")
        + start;
    let recipe = &source[start..end];
    assert!(recipe.contains("terlan-quality-tools-bootstrap: | terlan-build-owner-bootstrap"));
    assert!(recipe.contains("git diff --quiet"));
    assert!(recipe.contains("git diff --cached --quiet"));
    assert!(recipe.contains("git ls-files --others --exclude-standard"));
    assert!(recipe.contains("\"$(TERLAN_BUILD_CACHE)\" owner"));
    assert!(recipe.contains("quality-tools.json"));
    for binary in [
        "terlan-quality",
        "terlan-native-target-feasibility",
        "terlan-rust-boundary-audit",
    ] {
        assert!(
            recipe.contains(&format!("--output target/debug/{binary}")),
            "quality-tools owner must bind {binary}"
        );
    }
    assert!(recipe.contains("--run-owned --timeout-seconds"));
}

#[test]
fn benchmark_release_bootstrap_binds_all_release_binaries_to_one_owner() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\nterlan-benchmark-release-bootstrap:")
        .expect("benchmark bootstrap target is declared")
        + 1;
    let end = source[start..]
        .find("\n# GNU Make 4.3")
        .expect("benchmark bootstrap target has a boundary")
        + start;
    let recipe = &source[start..end];
    assert!(recipe.contains("terlan-benchmark-release-bootstrap: | terlan-build-owner-bootstrap"));
    assert!(recipe.contains("benchmark-release.json"));
    for binary in ["terlc", "terlan-vm", "terlan-benchmark"] {
        assert!(
            recipe.contains(&format!("--output target/release/{binary}")),
            "benchmark owner must bind target/release/{binary}"
        );
    }
    assert!(recipe.contains("--run-owned --timeout-seconds"));
}

#[test]
fn http_benchmark_bootstrap_binds_all_comparison_binaries_to_one_owner() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\nterlan-http-benchmark-release-bootstrap:")
        .expect("HTTP benchmark bootstrap target is declared")
        + 1;
    let end = source[start..]
        .find("\ndocs-light-check:")
        .expect("HTTP benchmark bootstrap target has a boundary")
        + start;
    let recipe = &source[start..end];
    assert!(
        recipe.contains("terlan-http-benchmark-release-bootstrap: | terlan-build-owner-bootstrap")
    );
    assert!(recipe.contains("http-benchmark-release.json"));
    for binary in [
        "terlan-axum-baseline",
        "terlan-hyper-baseline",
        "terlan-http-framework-benchmark",
        "terlan-http-paired-benchmark",
    ] {
        assert!(
            recipe.contains(&format!("--output target/release/{binary}")),
            "HTTP benchmark owner must bind target/release/{binary}"
        );
    }
    assert!(recipe.contains("--run-owned --timeout-seconds"));
}

#[test]
fn serve_runtime_bootstrap_binds_profile_binary_to_one_owner() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\nterlan-serve-runtime-bootstrap:")
        .expect("serve runtime bootstrap target is declared")
        + 1;
    let end = source[start..]
        .find("\nifneq ($(TERLAN_VALIDATION_BOOTSTRAPPED),1)")
        .expect("serve runtime bootstrap target has a boundary")
        + start;
    let recipe = &source[start..end];
    assert!(recipe.contains("terlan-serve-runtime-bootstrap: | terlan-build-owner-bootstrap"));
    assert!(recipe.contains("serve-runtime.json"));
    assert!(recipe.contains("TERLAN_SERVE_RUNTIME_REL_BIN"));
    assert!(recipe.contains("\"$(TERLAN_BUILD_CACHE)\" owner"));
    assert!(recipe.contains("--run-owned --timeout-seconds"));
}

#[test]
fn preparation_always_runs_locked_publication_cache_retirement() {
    let source = crate::support::read_make_sources();
    for mode in ["cold", "warm"] {
        let target = format!("publish-preparation-{mode}:");
        let line = source
            .lines()
            .find(|line| line.starts_with(&target))
            .unwrap_or_else(|| panic!("missing {target} target"));
        assert!(
            line.split_whitespace()
                .any(|dependency| dependency == "publish-cache-prune"),
            "{mode} preparation must retire obsolete publication cache generations"
        );
    }
    let start = source
        .find("\npublish-cache-prune: | terlan-release-promotion-bootstrap\n")
        .unwrap()
        + 1;
    let end = source[start..].find("\n\n# This native bootstrap").unwrap() + start;
    let recipe = &source[start..end];
    assert!(recipe.contains("flock --exclusive --nonblock target/publication-inputs.lock"));
    assert!(recipe.contains("timeout 120s $(TERLAN_RELEASE_PROMOTION) prune-publication-cache"));
}

#[test]
fn preparation_branches_share_one_resource_admission() {
    let source = crate::support::read_make_sources();
    let prepare_start = source
        .find("\npublish-prepare: publish-source-preflight\n")
        .expect("publish preparation entry point is declared");
    let prepare_end = source[prepare_start..]
        .find("\n# One Make process owns")
        .expect("publish preparation entry point has a boundary")
        + prepare_start;
    let prepare = &source[prepare_start..prepare_end];
    assert!(prepare.contains("exec 9>target/quality/preparation.lock"));
    assert!(prepare.contains("timeout 120s flock -w 120 9"));
    assert!(prepare.contains("export TERLAN_PREPARATION_LOCK_HELD=1"));
    let lock_position = prepare
        .find("timeout 120s flock -w 120 9")
        .expect("preparation lease is acquired");
    let branch_position = prepare
        .find("if test \"$(TERLAN_TAG_PUBLICATION)\" = 1")
        .expect("tag preparation branch selection is declared");
    let local_branch_position = prepare
        .find("elif $(MAKE) --no-print-directory publish-evidence-check")
        .expect("local preparation branch selection is declared");
    let final_preflight_position = prepare
        .find("$(MAKE) release-preflight RELEASE_VERSION=\"$(VERSION)\"")
        .expect("final preflight is declared");
    assert!(lock_position < branch_position);
    assert!(branch_position < local_branch_position);
    assert!(prepare.contains("refusing to regenerate immutable publication inputs"));
    assert!(branch_position < final_preflight_position);
    let checks = source
        .lines()
        .find(|line| line.starts_with("publish-preparation-checks:"))
        .expect("publication checks target is declared");
    assert!(
        checks
            .split_whitespace()
            .any(|dependency| dependency == "publish-preparation-admission"),
        "both preparation branches must pass through shared admission"
    );
    let admission = source
        .lines()
        .find(|line| line.starts_with("publish-preparation-admission:"))
        .expect("shared admission target is declared");
    assert!(admission.contains("rust-build-resource-admission"));
    let refresh = source
        .lines()
        .find(|line| line.starts_with("publish-evidence-refresh:"))
        .expect("evidence refresh target is declared");
    assert!(
        refresh
            .split_whitespace()
            .any(|dependency| dependency == "publish-preparation-admission"),
        "the canonical refresh owner must use shared admission"
    );
    let covered = source
        .lines()
        .find(|line| line.starts_with("publish-evidence-covered-gates:"))
        .expect("covered-gates target is declared");
    assert!(
        covered
            .split_whitespace()
            .any(|dependency| dependency == "lean-proof-lanes-check"),
        "the canonical refresh owner must include smoke/lane/native-boundary gates"
    );
    assert!(make_recipe(&source, "rust-build-resource-admission")
        .contains("$(TERLAN_PREPARATION_OWNER) timeout 120s"));
}

#[test]
fn interrupted_preparation_resumes_only_the_failed_owner() {
    let fixture = fixture();
    let run = |mode: &str, fault: &str| {
        let mut paths = vec![fixture.0.join("bin")];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let mut command = Command::new("make");
        command
            .current_dir(&fixture.0)
            .args(["--no-print-directory", "-j8", "-k", "publish-prepare"])
            .env_remove("MAKEFLAGS")
            .env_remove("MAKEOVERRIDES")
            .env_remove("MFLAGS")
            .env_remove("JAVA_HOME")
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("FIXTURE_CHILD", std::env::current_exe().unwrap())
            .env("TERLAN_PREPARE_FIXTURE", &fixture.0)
            .env("TERLAN_PREPARE_MODE", mode)
            .env("TERLAN_PREPARE_FAULT", fault);
        ProcessControl::new(Duration::from_secs(120))
            .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
            .unwrap()
    };

    assert!(
        run("cold", "release-preflight").outcome.is_err(),
        "final owner fault must interrupt preparation"
    );
    let after_failure = fs::read_to_string(fixture.0.join("producer-events")).unwrap();
    assert!(after_failure
        .lines()
        .any(|stage| stage == "release-preflight"));
    assert!(
        run("resume", "").outcome.is_ok(),
        "resume should recover the candidate"
    );
    let after_resume = fs::read_to_string(fixture.0.join("producer-events")).unwrap();
    let count = |events: &str, stage: &str| events.lines().filter(|line| *line == stage).count();
    for stage in [
        "terlan-compiler-bootstrap",
        "release-version-metadata-check",
        "readiness",
        "distribution",
        "publish-evidence-refresh",
    ] {
        assert_eq!(
            count(&after_resume, stage),
            count(&after_failure, stage),
            "{stage}"
        );
    }
    assert_eq!(count(&after_resume, "release-preflight"), 2);
}

/// Cold hosted and warm publication paths select the same checkpoint command.
#[test]
fn distribution_routing_preserves_standalone_checks_and_candidate_failure() {
    let source = crate::support::read_make_sources();
    let routing = format!(
        "{}{}{}{}{}{}",
        source_line(&source, "TERLAN_STAGED_DISTRIBUTION_RUN ="),
        source_line(&source, "TERLAN_OWNED_STAGED_DISTRIBUTION ="),
        make_recipe(&source, "release-staged-distribution-verification-check"),
        make_recipe(&source, "release-staged-distribution-verification-refresh"),
        make_declarations(&source, "publish-staged-distribution-prepare"),
        make_declarations(&source, "release-preparation-staged-distribution-check"),
    );
    let hosted = source_line(
        &source,
        "release-staged-distribution-verification-check: TERLAN_STAGED_DISTRIBUTION_RUN =",
    );
    for (goal, is_hosted, fault, owned) in [
        (
            "release-staged-distribution-verification-check",
            false,
            "",
            false,
        ),
        (
            "release-staged-distribution-verification-refresh",
            false,
            "",
            false,
        ),
        ("publish-staged-distribution-prepare", false, "", true),
        (
            "release-staged-distribution-verification-check",
            true,
            "",
            true,
        ),
        ("publish-staged-distribution-prepare", false, "verify", true),
        (
            "release-staged-distribution-verification-check",
            true,
            "verify",
            true,
        ),
        (
            "publish-staged-distribution-prepare",
            false,
            "prepare-staged-distribution",
            true,
        ),
    ] {
        let fixture = fixture();
        fs::create_dir_all(fixture.0.join("target/quality")).unwrap();
        fs::write(fixture.0.join("matrix.tvm"), b"fixture image").unwrap();
        let service = fixture.0.join("distribution-service");
        executable(
            &service,
            r#"#!/bin/sh
set -eu
printf '%s\n' "$1" >> events
test "$1" != "$TERLAN_ROUTING_FAULT" || exit 9
if [ "$1" != verify ]; then
    printf '%s\n' '{"decision": "pass", "failed_upgrade_rollback": "pass", "source_checkout_required": false}' > target/quality/release-staged-distribution-verification-report.json
fi
"#,
        );
        let mut make = format!(
            "SHELL := /bin/bash\nTERLAN_RELEASE_PROMOTION := {}\nTERLAN_TVM_PLATFORM_MATRIX := {}\nTERLAN_TVM_PLATFORM_MATRIX_IMAGE := matrix.tvm\nTERLAN_BOOTSTRAP_VM := fixture-vm\nRELEASE_VERSION := fixture\n{}\nrelease-readiness-attestation-check release-readiness-attestation-refresh terlan-tvm-platform-matrix-bootstrap terlan-release-promotion-bootstrap:\n\t@true\n",
            service.display(),
            service.display(),
            routing
        );
        if is_hosted {
            make.push_str(&hosted);
        }
        fs::write(fixture.0.join("Makefile"), make).unwrap();
        let mut command = Command::new("make");
        command
            .current_dir(&fixture.0)
            .args(["--no-print-directory", "-j8", "-k", goal])
            .env_remove("MAKEFLAGS")
            .env_remove("MAKEOVERRIDES")
            .env_remove("MFLAGS")
            .env("TERLAN_ROUTING_FAULT", fault);
        let output = ProcessControl::new(Duration::from_secs(30))
            .capture_stdout_result(&mut command, 128 * 1024, |_| Ok(()))
            .unwrap();
        assert_eq!(
            output.outcome.is_ok(),
            fault.is_empty(),
            "{goal}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let events = fs::read_to_string(fixture.0.join("events")).unwrap();
        if fault == "verify" {
            assert_eq!(events, "verify\n");
        } else {
            assert_eq!(
                events,
                if owned {
                    "verify\nprepare-staged-distribution\n"
                } else {
                    "verify\nrelease-staged-distribution\n"
                }
            );
        }
    }
}

#[test]
fn readiness_routing_uses_one_owned_producer_and_stops_on_failure() {
    let source = crate::support::read_make_sources();
    let start = source.find("\nTERLAN_READINESS_RUN =").unwrap() + 1;
    let end = source[start..]
        .find("\nTERLAN_STAGED_DISTRIBUTION_RUN =")
        .unwrap()
        + start;
    for (goal, hosted, fault, owned) in [
        ("release-readiness-attestation-check", false, false, false),
        ("release-readiness-attestation-refresh", false, false, false),
        ("publish-staged-distribution-prepare", false, false, true),
        ("release-readiness-attestation-check", true, false, true),
        ("publish-staged-distribution-prepare", false, true, true),
        ("release-readiness-attestation-check", true, true, true),
    ] {
        let fixture = fixture();
        fs::create_dir_all(fixture.0.join("target/quality")).unwrap();
        fs::write(fixture.0.join("promotion.tvm"), b"fixture image").unwrap();
        executable(&fixture.0.join("fixture-vm"), "#!/bin/sh\nexit 99\n");
        let service = fixture.0.join("readiness-service");
        executable(
            &service,
            r#"#!/bin/sh
set -eu
printf '%s\n' "$1" >> events
test "$TERLAN_READINESS_FAULT" = 0 || exit 9
printf '%s\n' '{"decision": "pass", "publication_required": false}' > target/quality/release-readiness-attestation-report.json
"#,
        );
        let mut make = format!(
            "SHELL := /bin/bash\nTERLAN_RELEASE_PROMOTION := {}\nTERLAN_RELEASE_PROMOTION_IMAGE := promotion.tvm\nTERLAN_BOOTSTRAP_VM := fixture-vm\nRELEASE_VERSION := fixture\n{}\nrelease-example-projects-check release-project-upgrade-matrix-check release-reference-app-suite-check release-notes-accuracy-check release-fault-injection-check terlan-release-promotion-bootstrap:\n\t@true\npublish-staged-distribution-prepare: release-readiness-attestation-refresh\nfixture-accepted: {goal}\n\t@touch accepted\n",
            service.display(),
            &source[start..end]
        );
        for line in source.lines().filter(|line| {
            line.starts_with("publish-staged-distribution-prepare: TERLAN_READINESS_RUN =")
                || (hosted
                    && line
                        .starts_with("release-readiness-attestation-check: TERLAN_READINESS_RUN ="))
        }) {
            make.push_str(line);
            make.push('\n');
        }
        fs::write(fixture.0.join("Makefile"), make).unwrap();
        let mut command = Command::new("make");
        command
            .current_dir(&fixture.0)
            .args(["--no-print-directory", "-j8", "-k", "fixture-accepted"])
            .env_remove("MAKEFLAGS")
            .env_remove("MAKEOVERRIDES")
            .env_remove("MFLAGS")
            .env("TERLAN_READINESS_FAULT", if fault { "1" } else { "0" });
        let output = ProcessControl::new(Duration::from_secs(30))
            .capture_stdout_result(&mut command, 128 * 1024, |_| Ok(()))
            .unwrap();
        assert_eq!(
            output.outcome.is_ok(),
            !fault,
            "{goal}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(fixture.0.join("accepted").exists(), !fault);
        assert_eq!(
            fs::read_to_string(fixture.0.join("events")).unwrap(),
            if owned {
                "prepare-readiness\n"
            } else {
                "readiness\n"
            }
        );
    }
}
