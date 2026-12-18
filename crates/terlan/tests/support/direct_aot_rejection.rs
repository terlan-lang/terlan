//! Fail-closed direct-AOT source rejection assertions.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// Build through the public compiler command after checking the source independently.
fn build(root: &Path, source: &str) -> Output {
    let path = root.join("example.terl");
    fs::write(&path, source).expect("write direct-AOT source");
    let checked = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .arg("check")
        .arg(&path)
        .output()
        .expect("check direct-AOT source");
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    Command::new(env!("CARGO_BIN_EXE_terlc"))
        .arg("build")
        .arg(&path)
        .args(["--target", "terlan-vm", "--out-dir"])
        .arg(root.join("build"))
        .output()
        .expect("start direct-AOT build")
}

/// An exported identity has no caller from which to recover a concrete ABI.
#[test]
fn direct_aot_rejects_an_unsupported_application_without_runtime_fallback() {
    let root = tempfile::tempdir().unwrap();
    let result = build(
        root.path(),
        r#"module direct_aot_rejection.

pub entry(value: Dynamic): Dynamic -> value.
"#,
    );
    assert!(
        !result.status.success(),
        "open signature unexpectedly built"
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("error[native_ir.unsupported_application_function]")
            && stderr.contains("direct_aot_rejection.entry/1")
            && stderr.contains("runtime CoreIR interpretation has been removed"),
        "unsupported application did not fail closed:\n{stderr}"
    );
    assert!(!root
        .path()
        .join("build/vm/direct_aot_rejection.tvm")
        .exists());
}

/// Execute a built predicate in the VM and require its success.
fn execute_contract(module: &str, source: &str) {
    let root = tempfile::tempdir().unwrap();
    let result = build(root.path(), source);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let execution = Command::new(env!("CARGO_BIN_EXE_terlan-vm"))
        .arg("run")
        .arg(root.path().join(format!("build/vm/{module}.tvm")))
        .arg("--entry")
        .arg(format!("{module}.contract"))
        .arg("--test-eval")
        .output()
        .expect("execute direct-AOT contract");
    assert!(
        execution.status.success(),
        "{}",
        String::from_utf8_lossy(&execution.stderr)
    );
}

/// A fixed array has a closed element type and length at the call boundary.
#[test]
fn direct_aot_executes_fixed_array_result() {
    execute_contract(
        "fixed_array",
        r#"module fixed_array.

pub entry(): Array[1, Int] -> #[1].
pub contract(): Bool -> entry()[0] == 1.
"#,
    );
}

/// The formerly unsupported nested condition must now execute through the VM.
#[test]
fn direct_aot_executes_deep_condition_composition() {
    execute_contract(
        "deep_condition",
        r#"module deep_condition.
import std.vm.Process.

pub condition(
    a: Bool, b: Bool, c: Bool, d: Bool, e: Bool,
    f: Bool, g: Bool, h: Bool, i: Bool, value: Bool
): Int ->
    if {
        a and (b or (c and (d or (e and (f or (g and (h or (i and
            (Process.yield_now(); value))))))))) -> 66;
        true -> 67
    }.

pub contract(): Bool ->
    condition(true, false, true, false, true, false, true, false, true, true) == 66
        and condition(true, false, true, false, true, false, true, false, true, false) == 67
        and condition(false, false, true, false, true, false, true, false, true, true) == 67
        and condition(true, true, true, false, true, false, true, false, true, false) == 66.
"#,
    );
}
