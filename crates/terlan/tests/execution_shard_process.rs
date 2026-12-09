use std::process::Command;

#[test]
fn native_shard_abort_is_attributed_without_aborting_the_supervisor() {
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let crashed = Command::new(vm)
        .arg("--execution-shard-crash-probe")
        .output()
        .expect("launch shard crash probe");
    assert_eq!(crashed.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&crashed.stderr);
    assert!(
        diagnostic.contains("error[execution_shard.crash]"),
        "{diagnostic}"
    );

    let healthy = Command::new(vm)
        .arg("version")
        .output()
        .expect("launch VM after isolated crash");
    assert!(
        healthy.status.success(),
        "VM failed after isolated shard crash: {}",
        String::from_utf8_lossy(&healthy.stderr)
    );
}

#[test]
fn native_shard_memory_fault_is_attributed_without_killing_the_supervisor() {
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let crashed = Command::new(vm)
        .arg("--execution-shard-memory-fault-probe")
        .output()
        .expect("launch shard memory-fault probe");
    assert_eq!(crashed.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&crashed.stderr);
    assert!(
        diagnostic.contains("error[execution_shard.crash]"),
        "{diagnostic}"
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(diagnostic.contains("signal 11"), "{diagnostic}");

    let healthy = Command::new(vm)
        .arg("version")
        .output()
        .expect("launch VM after isolated memory fault");
    assert!(
        healthy.status.success(),
        "VM failed after isolated shard memory fault: {}",
        String::from_utf8_lossy(&healthy.stderr)
    );
}

#[test]
fn repeated_native_shard_crashes_exhaust_restart_budget_and_quarantine() {
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let quarantined = Command::new(vm)
        .arg("--execution-shard-restart-probe")
        .output()
        .expect("launch shard restart probe");
    assert_eq!(quarantined.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&quarantined.stderr);
    assert!(
        diagnostic.contains("lifecycle_phase=Quarantined"),
        "{diagnostic}"
    );

    let healthy = Command::new(vm)
        .arg("version")
        .output()
        .expect("launch VM after quarantining failed shard");
    assert!(healthy.status.success());
}
