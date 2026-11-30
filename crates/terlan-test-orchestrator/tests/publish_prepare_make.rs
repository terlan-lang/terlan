//! Execute the production preparation recipe with fixture-owned external services.
#![cfg(unix)]

mod support;

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use terlan_process_owner::ProcessControl;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Each service records its real invocation; repeated producers are errors.
#[test]
fn preparation_leaf() {
    let Some(root) = std::env::var_os("TERLAN_PREPARE_FIXTURE") else {
        return;
    };
    let root = PathBuf::from(root);
    let stage = std::env::var("TERLAN_PREPARE_STAGE").unwrap();
    let mode = std::env::var("TERLAN_PREPARE_MODE").unwrap();
    let fault = std::env::var("TERLAN_PREPARE_FAULT").unwrap();
    let hang_stage = std::env::var("TERLAN_PREPARE_HANG").unwrap_or_default();
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("events"))
        .unwrap()
        .write_all(format!("{stage}\n").as_bytes())
        .unwrap();
    if hang_stage == stage {
        let child = Command::new("/bin/sh")
            .args(["-c", "trap '' TERM; sleep 300"])
            .spawn()
            .expect("hanging preparation descendant starts");
        let child_id = child.id();
        std::thread::spawn(move || {
            let mut child = child;
            let _ = child.wait();
        });
        fs::write(root.join("descendant"), child_id.to_string()).unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    let started = root.join(format!("started-{stage}"));
    if (mode == "warm" || mode == "resume") && started.is_file() {
        if root.join(format!("passed-{stage}")).is_file() {
            return;
        }
        assert_eq!(
            mode, "resume",
            "warm reuse observed an incomplete producer: {stage}"
        );
        fs::remove_file(&started).expect("interrupted producer marker is removable");
    }
    if stage == "publish-evidence-check" {
        assert!(
            mode == "warm" || root.join("passed-publish-evidence-refresh").is_file(),
            "cold evidence requires refresh"
        );
        assert_ne!(fault, "post-verification", "refreshed evidence rejected");
        return;
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&started)
        .expect("equivalent preparation producer ran twice");
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("producer-events"))
        .unwrap()
        .write_all(format!("{stage}\n").as_bytes())
        .unwrap();
    if stage == "distribution" || stage == "publish-evidence-refresh" {
        let dependency = if stage == "distribution" {
            "readiness"
        } else {
            "distribution"
        };
        assert!(root.join(format!("passed-{dependency}")).is_file());
    }
    if stage == "release-preflight" {
        for dependency in [
            "distribution",
            "release-boundary-check",
            "publish-cache-prune",
        ] {
            assert!(
                root.join(format!("passed-{dependency}")).is_file(),
                "{dependency}"
            );
        }
    }
    assert_ne!(stage, fault, "injected preparation service failure");
    fs::write(root.join(format!("passed-{stage}")), b"pass").unwrap();
}

fn executable(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn make_recipe(source: &str, target: &str) -> String {
    let prefix = format!("{target}:");
    let lines = source.lines().collect::<Vec<_>>();
    for (index, line) in lines.iter().enumerate() {
        if !line.starts_with(&prefix) || line[prefix.len()..].starts_with('=') {
            continue;
        }
        let end = lines[index + 1..]
            .iter()
            .position(|candidate| !candidate.starts_with('\t'))
            .map_or(lines.len(), |offset| index + 1 + offset);
        if lines[index + 1..end]
            .iter()
            .any(|candidate| candidate.starts_with('\t'))
        {
            return format!("{}\n", lines[index..end].join("\n"));
        }
    }
    panic!("{target} has no recipe");
}

fn make_declarations(source: &str, target: &str) -> String {
    let prefix = format!("{target}:");
    let mut declarations = source
        .lines()
        .filter(|line| line.starts_with(&prefix))
        .collect::<Vec<_>>();
    assert!(!declarations.is_empty(), "{target} is not declared");
    declarations.push("");
    declarations.join("\n")
}

fn source_line(source: &str, prefix: &str) -> String {
    format!(
        "{}\n",
        source
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing Make source line: {prefix}"))
    )
}

fn preparation_goal_guard(source: &str) -> String {
    let start = source
        .find("ifneq ($(filter publish-preparation-cold,$(MAKECMDGOALS)),)")
        .expect("cold preparation goal guard is declared");
    let end = source[start..]
        .find("\n.PHONY: terlan-build-owner-bootstrap")
        .expect("preparation goal guard has a boundary")
        + start;
    format!("{}\n", &source[start..end])
}

fn successful_owner_outputs(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut outputs = fs::read_dir(root)
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with("passed-") {
                return None;
            }
            fs::read(entry.path()).ok().map(|bytes| (name, bytes))
        })
        .collect::<Vec<_>>();
    outputs.sort_by(|left, right| left.0.cmp(&right.0));
    outputs
}

fn descendant_stopped(root: &Path) {
    let pid: u32 = fs::read_to_string(root.join("descendant"))
        .expect("hanging descendant marker")
        .trim()
        .parse()
        .expect("hanging descendant pid");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Ok(stat) if stat.rsplit_once(") ").unwrap().1.starts_with('Z') => return,
            _ => assert!(
                std::time::Instant::now() < deadline,
                "full candidate descendant {pid} still running"
            ),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "terlan-publish-prepare-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let fixture = Fixture(root);
    for directory in ["bin", "dist", "scripts"] {
        fs::create_dir(fixture.0.join(directory)).unwrap();
    }
    executable(
        &fixture.0.join("scripts/publication_process_preflight.sh"),
        "#!/bin/sh\nexit 0\n",
    );
    for tool in [
        "cargo",
        "rustc",
        "node",
        "npm",
        "jq",
        "lake",
        "clang",
        "flock",
        "sha256sum",
        "realpath",
        "timeout",
        "java",
    ] {
        executable(&fixture.0.join("bin").join(tool), "#!/bin/sh\nexit 0\n");
    }
    executable(
        &fixture.0.join("bin/cargo"),
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'cargo 1.96.0'; fi\nexit 0\n",
    );
    executable(
        &fixture.0.join("bin/rustc"),
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'rustc 1.96.0'; fi\nexit 0\n",
    );
    fs::write(
        fixture.0.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.96.0\"\n",
    )
    .unwrap();
    executable(
        &fixture.0.join("bin/git"),
        "#!/bin/sh\ntest \"$*\" = 'rev-parse HEAD' || exit 1\nprintf 'fixture-revision\\n'\n",
    );
    executable(
        &fixture.0.join("dist/terlc"),
        "#!/bin/sh\ntest \"$1\" = --version\n",
    );
    executable(
        &fixture
            .0
            .join("scripts/download_validated_release_artifacts.sh"),
        "#!/bin/sh\ntest \"$1\" = fixture-revision\n",
    );
    let source = crate::support::read_make_sources();
    let publication_input_timeout = source
        .lines()
        .find(|line| line.starts_with("TERLAN_PUBLICATION_INPUT_TIMEOUT_SECONDS ?="))
        .expect("publication input timeout default is declared");
    let mut make = format!(
        "SHELL := /bin/bash\nVERSION := fixture\n{publication_input_timeout}\n{}{}{}{}{}{}{}",
        make_recipe(&source, "publish-prepare"),
        make_recipe(&source, "publish-prepare-locked"),
        make_recipe(&source, "publish-preparation-verified"),
        make_declarations(&source, "publish-preparation-checks"),
        make_declarations(&source, "publish-preparation-cold"),
        make_declarations(&source, "publish-preparation-warm"),
        preparation_goal_guard(&source),
    );
    let recipe =
        "\t@TERLAN_PREPARE_STAGE=$@ \"$(FIXTURE_CHILD)\" --exact preparation_leaf --nocapture\n";
    for stage in [
        "publish-source-preflight",
        "terlan-compiler-bootstrap",
        "release-version-metadata-check",
        "publish-evidence-plan-check",
        "publish-evidence-refresh-plan-check",
        "publish-evidence-check",
        "release-boundary-check",
        "terlan-release-promotion-bootstrap",
        "publish-preparation-admission",
        "publish-cache-prune",
        "release-preflight",
    ] {
        make.push_str(&format!(".PHONY: {stage}\n{stage}:\n{recipe}"));
    }
    // Model the existing enclosing graph and focused repair with distinct Make
    // nodes but the same observed readiness/installation producer identities.
    make.push_str(&format!(
        "publish-evidence-refresh: release-version-metadata-check terlan-compiler-bootstrap release-staged-distribution-verification-check\n{recipe}"
    ));
    make.push_str(
        "release-version-metadata-check terlan-release-promotion-bootstrap: terlan-compiler-bootstrap\n",
    );
    for suffix in ["check", "refresh"] {
        make.push_str(&format!(
            "release-readiness-attestation-{suffix}:\n\t@TERLAN_PREPARE_STAGE=readiness \"$(FIXTURE_CHILD)\" --exact preparation_leaf --nocapture\nrelease-staged-distribution-verification-{suffix}: release-readiness-attestation-{suffix}\n\t@TERLAN_PREPARE_STAGE=distribution \"$(FIXTURE_CHILD)\" --exact preparation_leaf --nocapture\n"
        ));
    }
    make.push_str(
        "publish-staged-distribution-prepare: release-staged-distribution-verification-refresh\n",
    );
    fs::write(fixture.0.join("Makefile"), make).unwrap();
    fixture
}

fn fresh_fixture() -> Fixture {
    fixture()
}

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

#[cfg(target_os = "linux")]
fn preparation_command(fixture: &Fixture) -> Command {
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
        .env_remove("TERLAN_PREPARATION_LOCK_HELD")
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("FIXTURE_CHILD", std::env::current_exe().unwrap())
        .env("TERLAN_PREPARE_FIXTURE", &fixture.0)
        .env("TERLAN_PREPARE_MODE", "cold")
        .env("TERLAN_PREPARE_FAULT", "");
    command
}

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
fn release_rust_bootstrap_reuses_exact_prebuilt_harness_and_binaries() {
    let source = crate::support::read_make_sources();
    let start = source
        .find("\nterlan-release-rust-bootstrap:")
        .expect("release Rust bootstrap target is declared")
        + 1;
    let end = source[start..]
        .find("\n# Seal the quality")
        .expect("release Rust bootstrap target has a boundary")
        + start;
    let recipe = &source[start..end];
    assert!(recipe.contains("ifneq ($(TERLAN_RELEASE_HARNESS_PREBUILT),1)"));
    assert!(recipe.contains("$(CARGO) test $(TERLAN_RELEASE_VALIDATION_HARNESS_ARGS) --no-run"));
    assert!(recipe.contains("ifneq ($(TERLAN_RELEASE_BINARIES_PREBUILT),1)"));
    assert!(recipe.contains("$(CARGO) build $(TERLAN_RELEASE_VALIDATION_BUILD_ARGS)"));
    assert!(recipe.contains("test -x \"target/debug/$$binary\""));

    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let binary_manifest = fs::read_to_string(
        repository.join(".github/actions/setup-terlan-script-runner/validation-binaries.txt"),
    )
    .unwrap();
    let binaries: Vec<_> = binary_manifest.lines().collect();
    assert_eq!(binaries.len(), 13);
    for binary in binaries {
        assert!(recipe.contains(binary), "release bootstrap omits {binary}");
    }
    let workflow = fs::read_to_string(repository.join(".github/workflows/ci.yml")).unwrap();
    assert!(workflow.contains("TERLAN_RELEASE_BINARIES_PREBUILT: \"1\""));
    assert!(workflow.contains("uses: ./.github/actions/setup-terlan-release-harness"));

    let harness_action = fs::read_to_string(
        repository.join(".github/actions/setup-terlan-release-harness/action.yml"),
    )
    .unwrap();
    assert!(harness_action.contains("terlan-release-harness-v1-"));
    assert!(harness_action.contains("cargo test --locked --profile dev -p terlan --lib"));
    assert!(harness_action.contains("target/release-harness/terlan-tests"));
    assert!(harness_action.contains("TERLAN_RELEASE_HARNESS_PREBUILT=1"));
    assert!(harness_action.contains("TERLAN_RUST_SUITE_HARNESS=$GITHUB_WORKSPACE/"));

    assert!(source
        .contains("terlan-build-owner-bootstrap:\nifeq ($(TERLAN_RELEASE_HARNESS_PREBUILT),1)"));
    assert!(source.contains("\ttest -x $(TERLAN_RUST_ORCHESTRATOR)"));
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
