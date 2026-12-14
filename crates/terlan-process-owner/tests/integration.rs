//! Test the real stage launcher with descendants that escape its process group.
#![cfg(target_os = "linux")]

use rustix::process::{set_child_subreaper, wait, Pid, WaitOptions};
use std::process::Command;

#[test]
fn self_host_stage_owns_workers_and_publication() {
    // The caller-exit cases deliberately orphan the launcher or the owner.
    // This standalone integration target reaps them instead of relying on PID 1.
    set_child_subreaper(Some(Pid::INIT)).expect("establish test boundary");
    let status = Command::new("bash")
        .arg("tests/stage_owner.sh")
        .env(
            "TERLAN_SELF_HOST_STAGE_OWNER",
            env!("CARGO_BIN_EXE_terlan-stage-owner"),
        )
        .status()
        .expect("launch self-host stage scenarios");
    loop {
        match wait(WaitOptions::NOHANG) {
            Ok(Some(_)) => continue,
            Err(rustix::io::Errno::CHILD) => break,
            other => panic!("unreaped stage child: {other:?}"),
        }
    }
    assert!(status.success(), "stage regression failed: {status}");
}
