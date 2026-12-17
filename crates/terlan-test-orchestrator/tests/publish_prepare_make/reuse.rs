use super::*;

#[test]
fn cold_preparation_does_not_replay_distribution_and_warm_repair_still_runs() {
    for (mode, fault) in [
        ("cold", ""),
        ("warm", ""),
        ("cold", "publish-evidence-refresh"),
        ("cold", "readiness"),
        ("cold", "distribution"),
        ("cold", "post-verification"),
        ("warm", "readiness"),
        ("warm", "distribution"),
        ("cold", "release-first-party-grammar-check"),
        ("warm", "release-first-party-grammar-check"),
        ("cold", "release-boundary-check"),
        ("warm", "release-boundary-check"),
        ("cold", "release-preflight"),
        ("cold", "publish-source-preflight"),
        ("cold", "terlan-compiler-bootstrap"),
        ("warm", "terlan-compiler-bootstrap"),
        ("cold", "release-version-metadata-check"),
        ("warm", "release-version-metadata-check"),
    ] {
        let fixture = fixture();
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
            .env("TERLAN_PREPARE_FAULT", fault)
            // Caller state must never determine whether either path executes.
            .env(
                "terlan_repair_distribution",
                if mode == "cold" { "1" } else { "0" },
            );
        let result = ProcessControl::new(Duration::from_secs(120))
            .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
            .unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert_eq!(
            result.outcome.is_ok(),
            fault.is_empty(),
            "{mode}/{fault}: {stdout}"
        );
        let events = fs::read_to_string(fixture.0.join("events")).unwrap();
        let count = |stage: &str| events.lines().filter(|line| *line == stage).count();
        assert!(
            count("readiness") <= 1 && count("distribution") <= 1,
            "{events}"
        );
        if fault.is_empty() {
            assert_eq!(count("terlan-compiler-bootstrap"), 1, "{events}");
            assert_eq!(count("release-first-party-grammar-check"), 1, "{events}");
            assert_eq!(count("release-version-metadata-check"), 1, "{events}");
            assert_eq!(count("readiness"), 1, "{events}");
            assert_eq!(count("distribution"), 1, "{events}");
            assert_eq!(
                count("publish-evidence-check"),
                if mode == "cold" { 2 } else { 1 }
            );
            assert_eq!(
                count("publish-evidence-refresh"),
                usize::from(mode == "cold")
            );
            assert_eq!(count("release-preflight"), 1);
        } else if fault != "release-preflight" {
            assert_eq!(
                count("release-preflight"),
                0,
                "failed owner reached final preflight: {events}"
            );
        }
        // Independent source checks may now fail early alongside cold refresh.
        // Cache retirement and final promotion still require successful evidence.
        if fault == "post-verification" || fault == "publish-evidence-refresh" {
            assert_eq!(count("publish-cache-prune"), 0, "{events}");
        }
        if mode == "warm" && fault == "release-boundary-check" {
            assert_eq!(count("distribution"), 0, "{events}");
        }
    }
}

#[test]
fn tag_preparation_never_regenerates_candidate_evidence() {
    for fault in ["", "post-verification"] {
        let fixture = fixture();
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
            .env("TERLAN_PREPARE_MODE", "warm")
            .env("TERLAN_PREPARE_FAULT", fault)
            .env("TERLAN_TAG_PUBLICATION", "1");
        let result = ProcessControl::new(Duration::from_secs(120))
            .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
            .unwrap();
        assert_eq!(result.outcome.is_ok(), fault.is_empty());
        let events = fs::read_to_string(fixture.0.join("events")).unwrap();
        assert_eq!(
            events
                .lines()
                .filter(|event| *event == "publish-evidence-check")
                .count(),
            1,
            "{events}"
        );
        assert!(
            !events
                .lines()
                .any(|event| event == "publish-evidence-refresh"),
            "tag publication entered the cold evidence path: {events}"
        );
        if !fault.is_empty() {
            assert!(!events.lines().any(|event| event == "release-preflight"));
        }
    }
}

#[test]
fn preparation_rejects_competing_cold_and_warm_graphs_before_producers() {
    let fixture = fixture();
    let mut command = Command::new("/bin/sh");
    command
        .current_dir(&fixture.0)
        .args([
            "-c",
            "exec make \"$@\" 2>&1",
            "make",
            "--no-print-directory",
            "-j8",
            "publish-preparation-cold",
            "publish-preparation-warm",
        ])
        .env_remove("MAKEFLAGS")
        .env_remove("MAKEOVERRIDES")
        .env_remove("MFLAGS");
    let result = ProcessControl::new(Duration::from_secs(10))
        .capture_stdout_result(&mut command, 64 * 1024, |_| Ok(()))
        .unwrap();
    assert!(result.outcome.is_err());
    assert!(String::from_utf8(result.stdout)
        .unwrap()
        .contains("preparation selects either the cold or warm graph, never both"));
    assert!(!fixture.0.join("events").exists());
}

#[test]
fn unchanged_warm_preparation_reuses_the_same_candidate_without_producer_launches() {
    let fixture = fixture();
    let run = |mode: &str| {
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
            .env("TERLAN_PREPARE_FAULT", "");
        ProcessControl::new(Duration::from_secs(120))
            .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
            .unwrap()
    };

    assert!(run("cold").outcome.is_ok());
    let first_producers = fs::read_to_string(fixture.0.join("producer-events")).unwrap();
    assert!(!first_producers.is_empty());
    let first_outputs = successful_owner_outputs(&fixture.0);
    assert!(!first_outputs.is_empty());
    assert!(run("warm").outcome.is_ok());
    assert_eq!(
        fs::read_to_string(fixture.0.join("producer-events")).unwrap(),
        first_producers
    );
    assert_eq!(successful_owner_outputs(&fixture.0), first_outputs);
}

#[test]
fn full_candidate_rehearsal_covers_cold_warm_resume_and_upload_retry() {
    let fixture = fixture();
    let make_path = fixture.0.join("Makefile");
    let mut make = fs::read_to_string(&make_path).unwrap();
    let source = crate::support::read_make_sources();
    let start = source.find("\npublish-upload:\n").unwrap();
    let end = start
        + source[start..]
            .find("\npublish-release-from-dist:")
            .unwrap();
    make.push_str("\n.PHONY: publish-upload\n");
    make.push_str(&source[start..end]);
    fs::create_dir_all(fixture.0.join("scripts")).unwrap();
    fs::write(
        fixture.0.join("scripts/publish_release_from_dist.sh"),
        r#"#!/bin/sh
set -eu
test "$2" = --promote
printf 'verify\nupload\n' >> "$FIXTURE_PUBLISH_LOG"
if [ ! -e "$FIXTURE_UPLOAD_FAILED" ]; then
    : > "$FIXTURE_UPLOAD_FAILED"
    exit 1
fi
printf 'promotion\n' >> "$FIXTURE_PUBLISH_LOG"
"#,
    )
    .unwrap();
    fs::write(&make_path, make).unwrap();

    let run_preparation = |fixture: &Fixture, mode: &str, fault: &str| {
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

    assert!(run_preparation(&fixture, "cold", "").outcome.is_ok());
    let producers = fs::read_to_string(fixture.0.join("producer-events")).unwrap();
    assert!(!producers.is_empty());
    let outputs = successful_owner_outputs(&fixture.0);
    assert!(!outputs.is_empty());

    assert!(run_preparation(&fixture, "warm", "").outcome.is_ok());
    assert_eq!(
        fs::read_to_string(fixture.0.join("producer-events")).unwrap(),
        producers
    );
    assert_eq!(successful_owner_outputs(&fixture.0), outputs);

    // Start a fresh cold candidate so the injected fault actually reaches the
    // final owner, rather than failing on an earlier already-completed producer.
    let interrupted = fresh_fixture();
    assert!(run_preparation(&interrupted, "cold", "release-preflight")
        .outcome
        .is_err());
    let failed_producers = fs::read_to_string(interrupted.0.join("producer-events")).unwrap();
    assert!(failed_producers.ends_with("release-preflight\n"));
    assert_eq!(
        failed_producers
            .lines()
            .filter(|stage| *stage == "release-preflight")
            .count(),
        1
    );
    assert!(
        !interrupted.0.join("passed-release-preflight").exists(),
        "the intended final owner must fail, not an earlier duplicate producer"
    );
    assert_eq!(
        successful_owner_outputs(&interrupted.0),
        outputs
            .iter()
            .filter(|(name, _)| name != "passed-release-preflight")
            .cloned()
            .collect::<Vec<_>>()
    );
    assert!(run_preparation(&interrupted, "resume", "").outcome.is_ok());
    assert_eq!(
        fs::read_to_string(interrupted.0.join("producer-events")).unwrap(),
        format!("{failed_producers}release-preflight\n"),
        "resume must rerun only the failed final owner"
    );
    assert_eq!(successful_owner_outputs(&interrupted.0), outputs);

    let publish_log = fixture.0.join("publish-operations");
    let upload_failed = fixture.0.join("upload-failed");
    let run_publish = |log: &Path, failed: &Path| {
        let mut command = Command::new("make");
        command
            .current_dir(&fixture.0)
            .args(["--no-print-directory", "publish-upload"])
            .env("FIXTURE_PUBLISH_LOG", log)
            .env("FIXTURE_UPLOAD_FAILED", failed)
            .env_remove("MAKEFLAGS")
            .env_remove("MAKEOVERRIDES")
            .env_remove("MFLAGS");
        ProcessControl::new(Duration::from_secs(30)).run(&mut command, |_| Ok(()))
    };
    assert!(run_publish(&publish_log, &upload_failed).is_err());
    assert!(run_publish(&publish_log, &upload_failed).is_ok());
    assert_eq!(
        fs::read_to_string(&publish_log).unwrap(),
        "verify\nupload\nverify\nupload\npromotion\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("producer-events")).unwrap(),
        producers,
        "publication retry must not rerun preparation producers"
    );

    // Exercise descendant containment on the same full-candidate path. A
    // separate process-owner unit test is not enough: preparation must also
    // reap work started by a candidate producer when the enclosing owner times
    // out.
    let containment_fixture = fresh_fixture();
    let mut paths = vec![containment_fixture.0.join("bin")];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let mut command = Command::new("make");
    command
        .current_dir(&containment_fixture.0)
        .args(["--no-print-directory", "-j8", "-k", "publish-prepare"])
        .env_remove("MAKEFLAGS")
        .env_remove("MAKEOVERRIDES")
        .env_remove("MFLAGS")
        .env_remove("JAVA_HOME")
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("FIXTURE_CHILD", std::env::current_exe().unwrap())
        .env("TERLAN_PREPARE_FIXTURE", &containment_fixture.0)
        .env("TERLAN_PREPARE_MODE", "cold")
        .env("TERLAN_PREPARE_FAULT", "")
        .env("TERLAN_PREPARE_HANG", "terlan-compiler-bootstrap");
    let result = ProcessControl::new(Duration::from_secs(3)).capture_stdout_result(
        &mut command,
        256 * 1024,
        |_| Ok(()),
    );
    assert!(result.is_err(), "hanging candidate must time out");
    descendant_stopped(&containment_fixture.0);
    println!("full candidate containment rehearsal passed: hanging descendant reaped");
}

#[test]
fn mismatched_rust_channel_is_rejected_before_preparation_producers() {
    let fixture = fixture();
    let before = fs::read_to_string(fixture.0.join("producer-events")).unwrap_or_default();
    fs::write(
        fixture.0.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.95.0\"\n",
    )
    .unwrap();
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
        .env("TERLAN_PREPARE_MODE", "cold")
        .env("TERLAN_PREPARE_FAULT", "");
    let result = ProcessControl::new(Duration::from_secs(120))
        .capture_stdout_result(&mut command, 256 * 1024, |_| Ok(()))
        .unwrap();
    assert!(result.outcome.is_err());
    let producers = fs::read_to_string(fixture.0.join("producer-events")).unwrap_or_default();
    assert_eq!(producers, format!("{before}publish-source-preflight\n"));
}

#[test]
fn preparation_network_and_binary_probes_have_outer_deadlines() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\npublish-prepare: publish-source-preflight\n")
        .unwrap()
        + 1;
    let end = source[start..].find("\n# One Make process owns").unwrap() + start;
    let recipe = &source[start..end];
    assert!(source.contains("TERLAN_PUBLICATION_INPUT_TIMEOUT_SECONDS ?= 3600"));
    assert!(recipe
        .contains("timeout --kill-after=10s \"$(TERLAN_PUBLICATION_INPUT_TIMEOUT_SECONDS)s\""));
    assert!(recipe.contains("bash scripts/download_validated_release_artifacts.sh"));
    assert!(recipe.contains("timeout 30s dist/terlc --version"));
    assert!(source.contains("timeout 900s $(TERLAN_RELEASE_PROMOTION) prepare-release-reports"));
    assert!(source.contains("timeout 900s $(TERLAN_TVM_PLATFORM_MATRIX) release-artifact-matrix"));
    assert!(
        source.contains("timeout 14400s $(TERLAN_RUST_ORCHESTRATOR) --with-hosted-cargo-coverage")
    );
    assert!(
        !recipe.contains("gh auth status"),
        "local preparation must not require GitHub authentication"
    );
    assert!(
        source.contains("publish-remote-preflight: publish-source-preflight")
            && source.contains("gh auth status"),
        "publication-only preflight must retain the authentication gate"
    );
}
