//! Execute compiler bootstrap through the real bounded owner and snapshot lease.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use terlan_process_owner::ProcessControl;

#[path = "support/copy.rs"]
mod support;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn executable(path: &Path, source: &str) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "terlan-compiler-bootstrap-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let fixture = Fixture(root);
    support::copy_make_sources(&fixture.0);
    fs::write(
        fixture.0.join("Cargo.toml"),
        "[workspace.package]\nversion = \"0.0.8\"\n",
    )
    .unwrap();
    // This fixture owns compiler admission/lifecycle. The separate support
    // suite exercises the real hermetic bootstrap and its cold-build boundary.
    fs::write(
        fixture.0.join("mk/hermetic-support.mk"),
        "TERLAN_BOOTSTRAP_LOCK_WAIT_SECONDS ?= 120\nhermetic-support-root:\n\tmkdir -p target/quality\n\tflock --exclusive --wait $(TERLAN_BOOTSTRAP_LOCK_WAIT_SECONDS) target/quality/bootstrap-owner.lock ./cargo build -p terlan-test-orchestrator -p terlan-build-cache </dev/null\n",
    )
    .unwrap();
    fs::create_dir_all(fixture.0.join("target/debug")).unwrap();
    fs::copy(
        env!("CARGO_BIN_EXE_terlan-test-orchestrator"),
        fixture.0.join("target/debug/terlan-test-orchestrator"),
    )
    .unwrap();
    executable(
        &fixture.0.join("target/debug/terlan-build-cache"),
        "#!/bin/sh\nset -eu\nprintf 'admission\\n' >> events\n",
    );
    executable(
        &fixture.0.join("cargo"),
        r#"#!/bin/sh
set -eu
case "$*" in
  'build -p terlan-test-orchestrator -p terlan-build-cache'|'build -p terlan-test-orchestrator')
    printf 'support\n' >> events
    if test "$BOOTSTRAP_FIXTURE_MODE" = support-failure; then exit 7; fi
    ;;
  'build -p terlan --bin terlc --bin terlan-vm --bin terlan-native-worker --bin terlan-quality --features terlan/validation-union')
    mkdir compiler-started
    printf 'compiler\n' >> events
    if read value; then exit 91; fi
    case "$BOOTSTRAP_FIXTURE_MODE" in
      failure) exit 9 ;;
      timeout) trap '' TERM; sleep 300 & echo $! > descendant; wait ;;
      slow) sleep 0.2; printf 'compiler-completed\n' ;;
      *) printf 'compiler-completed\n' ;;
    esac
    ;;
  *) exit 92 ;;
esac
"#,
    );
    fs::OpenOptions::new()
        .append(true)
        .open(fixture.0.join("Makefile"))
        .unwrap()
        .write_all(b"\nfixture-a fixture-b: terlan-compiler-bootstrap\n")
        .unwrap();
    fixture
}

fn command(fixture: &Fixture, mode: &str) -> Command {
    let mut command = Command::new("make");
    command.current_dir(&fixture.0).args([
        "--no-print-directory",
        "-j4",
        "fixture-a",
        "fixture-b",
        "CARGO=./cargo",
        "TERLAN_COMPILER_BUILD_TIMEOUT_SECONDS=1",
    ]);
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(|key| {
            key.starts_with("TERLAN_")
                || matches!(
                    key,
                    "MAKEFLAGS" | "MAKEOVERRIDES" | "MFLAGS" | "GNUMAKEFLAGS" | "MAKEFILES"
                )
        }) {
            command.env_remove(key);
        }
    }
    command.env("BOOTSTRAP_FIXTURE_MODE", mode).env(
        "TERLAN_PROCESS_ACTIVITY_LOG",
        fixture.0.join("processes.jsonl"),
    );
    command
}

fn descendant_stopped(root: &Path) {
    let pid = fs::read_to_string(root.join("descendant")).unwrap();
    let path = format!("/proc/{}/stat", pid.trim());
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Ok(stat) if stat.rsplit_once(") ").unwrap().1.starts_with('Z') => return,
            _ => assert!(
                Instant::now() < deadline,
                "compiler descendant remains live"
            ),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn compiler_bootstrap_shares_support_and_owns_success_failure_timeout_and_stdin() {
    for mode in ["success", "failure", "timeout", "support-failure"] {
        let fixture = fixture();
        let output = ProcessControl::new(Duration::from_secs(15))
            .capture_stdout_result(&mut command(&fixture, mode), 64 * 1024, |_| Ok(()))
            .unwrap();
        assert_eq!(
            output.outcome.is_ok(),
            mode == "success",
            "{mode}: {output:?}"
        );
        let events = fs::read_to_string(fixture.0.join("events")).unwrap();
        assert_eq!(
            events,
            if mode == "support-failure" {
                "support\n"
            } else {
                "support\nadmission\ncompiler\n"
            }
        );
        let rows: Vec<serde_json::Value> = fs::read_to_string(fixture.0.join("processes.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let cargo: Vec<_> = rows
            .iter()
            .filter(|row| row["program_kind"] == "cargo")
            .collect();
        if mode == "support-failure" {
            assert!(cargo.is_empty());
            continue;
        }
        assert_eq!(cargo.len(), 3, "{rows:?}");
        assert_eq!(cargo[0]["state"], "started");
        assert_eq!(cargo[1]["state"], "spawned");
        assert_eq!(cargo[2]["state"], "reaped");
        assert_eq!(cargo[2]["exit_success"], mode == "success");
        assert!(cargo
            .iter()
            .all(|row| row["attempt"] == cargo[0]["attempt"]));
        assert!(fixture
            .0
            .join("target/validation-tools/terlan-test-orchestrator")
            .is_file());
        if mode == "timeout" {
            descendant_stopped(&fixture.0);
        }
    }
}

/// Exercise the production non-Linux Make branch on a bounded host fixture.
/// This is recipe coverage, not macOS or Windows runtime certification.
#[test]
fn non_linux_bootstrap_runs_compiler_and_propagates_failure() {
    for platform in ["Darwin", "MINGW64_NT-10.0"] {
        for mode in ["success", "failure"] {
            let fixture = fixture();
            executable(
                &fixture.0.join("uname"),
                &format!("#!/bin/sh\nprintf '%s\\n' '{platform}'\n"),
            );
            let mut paths = vec![fixture.0.clone()];
            paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let mut command = command(&fixture, mode);
            command.env("PATH", std::env::join_paths(paths).unwrap());
            let output = ProcessControl::new(Duration::from_secs(15))
                .capture_stdout_result(&mut command, 64 * 1024, |_| Ok(()))
                .unwrap();
            assert_eq!(
                output.outcome.is_ok(),
                mode == "success",
                "{platform}: {output:?}"
            );
            assert_eq!(
                fs::read_to_string(fixture.0.join("events")).unwrap(),
                "support\ncompiler\n",
                "{platform}: compiler skipped or Linux admission selected"
            );
        }
    }
}

#[test]
fn compiler_execution_outlives_lock_acquisition_deadline() {
    let fixture = fixture();
    let mut command = command(&fixture, "slow");
    command.arg("TERLAN_BOOTSTRAP_LOCK_WAIT_SECONDS=0.05");
    let started = Instant::now();
    let output = ProcessControl::new(Duration::from_secs(15))
        .capture_stdout_result(&mut command, 64 * 1024, |_| Ok(()))
        .unwrap();
    assert!(output.outcome.is_ok(), "{output:?}");
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert_eq!(
        fs::read_to_string(fixture.0.join("events")).unwrap(),
        "support\nadmission\ncompiler\n"
    );
}

#[test]
fn bootstrapped_validation_does_not_create_a_local_compiler_profile() {
    let fixture = fixture();
    fs::remove_dir_all(fixture.0.join("target")).unwrap();
    executable(&fixture.0.join("prebuilt-terlc"), "#!/bin/sh\nexit 0\n");
    let mut command = command(&fixture, "success");
    command.args(["TERLAN_VALIDATION_BOOTSTRAPPED=1", "TERLC=./prebuilt-terlc"]);
    let output = ProcessControl::new(Duration::from_secs(15))
        .capture_stdout_result(&mut command, 64 * 1024, |_| Ok(()))
        .unwrap();
    assert!(output.outcome.is_ok(), "{output:?}");
    assert!(!fixture.0.join("events").exists());
    assert!(!fixture.0.join("target").exists());
}

#[test]
fn occupied_bootstrap_lock_expires_without_launching_a_producer() {
    let fixture = fixture();
    fs::create_dir_all(fixture.0.join("target/quality")).unwrap();
    let lock = fs::File::create(fixture.0.join("target/quality/bootstrap-owner.lock")).unwrap();
    lock.lock().unwrap();
    let mut command = command(&fixture, "success");
    command.arg("TERLAN_BOOTSTRAP_LOCK_WAIT_SECONDS=0.05");
    let output = ProcessControl::new(Duration::from_secs(15))
        .capture_stdout_result(&mut command, 64 * 1024, |_| Ok(()))
        .unwrap();
    lock.unlock().unwrap();
    assert!(output.outcome.is_err(), "{output:?}");
    assert!(!fixture.0.join("events").exists());
}
