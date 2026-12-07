//! Execute the production preparation recipe with fixture-owned external services.
#![cfg(unix)]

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
            "source-extension-check",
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
        "\t@TERLAN_PREPARE_STAGE=$@ \"$(FIXTURE_CHILD)\" --exact publish_prepare_make::preparation_leaf --nocapture\n";
    for stage in [
        "publish-source-preflight",
        "terlan-compiler-bootstrap",
        "release-version-metadata-check",
        "publish-evidence-plan-check",
        "publish-evidence-refresh-plan-check",
        "publish-evidence-check",
        "release-boundary-check",
        "source-extension-check",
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
    make.push_str("release-version-metadata-check source-extension-check terlan-release-promotion-bootstrap: terlan-compiler-bootstrap\n");
    for suffix in ["check", "refresh"] {
        make.push_str(&format!(
            "release-readiness-attestation-{suffix}:\n\t@TERLAN_PREPARE_STAGE=readiness \"$(FIXTURE_CHILD)\" --exact publish_prepare_make::preparation_leaf --nocapture\nrelease-staged-distribution-verification-{suffix}: release-readiness-attestation-{suffix}\n\t@TERLAN_PREPARE_STAGE=distribution \"$(FIXTURE_CHILD)\" --exact publish_prepare_make::preparation_leaf --nocapture\n"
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

#[path = "publish_prepare_make/reuse.rs"]
mod reuse;
#[path = "publish_prepare_make/routing.rs"]
mod routing;
