//! A runtime capability carries its result and effects into CoreIR regardless
//! of how the caller spelled the operation.
use std::{fs, process::Command};

use serde_json::{json, Value};

#[test]
fn process_receivers_preserve_runtime_identity_and_io() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("probe")).unwrap();
    let source = dir.path().join("probe/Capabilities.terl");
    fs::write(&source, r#"
module probe.Capabilities.

import std.core.Result.
import std.system.Process.
import std.system.Process.{BatchOutput, BatchRequest, Command, FramedOutput, FramedRequest, Output, ProcessError}.

pub qualified(command: Command): Result[Output, ProcessError] ->
    Process.run(command).

pub receiver(command: Command): Result[Output, ProcessError] ->
    command.run().

pub batch(request: BatchRequest): Result[BatchOutput, ProcessError] ->
    request.run_many().

pub framed(request: FramedRequest): Result[FramedOutput, ProcessError] ->
    request.run_length_framed().
"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .arg("emit-core")
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let functions = report["core"]["functions"].as_array().unwrap();
    for (name, capability, result) in [
        ("qualified", "SystemProcessRun", "Output"),
        ("receiver", "SystemProcessRun", "Output"),
        ("batch", "SystemProcessRunMany", "BatchOutput"),
        ("framed", "SystemProcessRunLengthFramed", "FramedOutput"),
    ] {
        let function = functions.iter().find(|f| f["name"] == name).unwrap();
        let body = &function["clauses"][0]["body"]["core_expr"];
        let call = &body["Intrinsic"];
        assert_eq!(call["id"]["Runtime"], capability, "{name}: {body}");
        assert_eq!(call["effects"]["effects"], json!(["io"]), "{name}");
        assert_eq!(
            call["return_type"]["Apply"],
            json!({
                "constructor": "Result",
                "args": [
                    {"Named": format!("std.system.Process.{result}")},
                    {"Named": "std.system.Process.ProcessError"}
                ]
            }),
            "{name}"
        );
    }
}
