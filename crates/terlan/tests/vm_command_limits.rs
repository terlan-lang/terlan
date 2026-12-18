//! Exercise count admission through the standalone VM process.
use std::process::Command;

fn run(args: &[&str], expected: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlan-vm"))
        .args(args)
        .output()
        .unwrap();
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{args:?}: {diagnostic}"
    );
    if expected == 0 {
        String::from_utf8(output.stdout).unwrap()
    } else {
        assert!(output.stdout.is_empty());
        diagnostic.into_owned()
    }
}

#[test]
fn actor_commands_check_sequence_and_capacity_before_materializing_events() {
    for command in ["export-persistent-actor", "restore-persistent-actor"] {
        let mut args = vec![
            command,
            "--actor",
            "actor",
            "--schema",
            "account",
            "--schema-version",
            "1",
        ];
        if command == "export-persistent-actor" {
            args.extend(["--source-machine", "dev"]);
        }
        let count = usize::MAX.to_string();
        args.extend(["--event-count", &count]);
        let error = run(&args, 1);
        assert!(
            error.contains("error[vm.command_capacity]") && error.contains("--event-count"),
            "{error}"
        );
        args.pop();
        args.push("2");
        assert!(run(&args, 0).contains("events=1,2;"));
        let last = (u64::MAX - 1).to_string();
        args.extend(["--last-sequence", &last]);
        assert!(run(&args, 1).contains("retained event sequence overflow"));
    }
}

#[test]
fn every_framing_workload_rejects_an_unrepresentable_sample_buffer() {
    for workload in ["roundtrip", "truncated", "malformed-length", "invalid-utf8"] {
        let max = usize::MAX.to_string();
        let mut args = [
            "benchmark-in-memory-framing",
            "--workload",
            workload,
            "--iterations",
            &max,
        ];
        let error = run(&args, 1);
        assert!(
            error.contains("error[vm.command_capacity]") && error.contains("--iterations"),
            "{error}"
        );
        args[4] = "2";
        let report = run(&args, 0);
        let json: serde_json::Value = serde_json::from_str(&report).unwrap();
        assert_eq!(json["workload"], workload);
        assert_eq!(json["iterations"], 2);
        assert_eq!(json["assertion"]["passed"], true);
    }
}
