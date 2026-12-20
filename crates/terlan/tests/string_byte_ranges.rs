//! Byte ranges are checked in application code, including after a native reply.

use std::{fs, process::Command};

#[test]
fn string_byte_ranges_report_the_current_call_site() {
    let dir = tempfile::tempdir().unwrap();
    let run = |source: &str| {
        fs::write(dir.path().join("Slice.terls"), source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
            .args([
                "run",
                "Slice.terls",
                "--out-dir",
                "build",
                "--cache-dir",
                "cache",
            ])
            .output()
            .unwrap()
    };
    let direct = r#"import std.core.String.
import std.core.Unit.
import std.io.Console.{println}.

println("2020-11-27T17:59:00Z".utf8_slice(16, 20));
Unit.
"#;
    let resumed = direct.replace(
        "\n\nprintln",
        "\nimport std.crypto.Hash.{sha256}.\n\nassert(sha256(\"abc\").byte_size() == 64);\nprintln",
    );
    // Moving only the source position must update reused native diagnostics.
    for (source, location) in [
        (direct, "script.Slice:5:9"),
        (&format!("\n{direct}"), "script.Slice:6:9"),
        (resumed.as_str(), "script.Slice:7:9"),
    ] {
        let result = run(source);
        let message = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{message}");
        for expected in [
            location,
            "tvm.string.bounds",
            "String.utf8_slice",
            "start 16, length 20, available 4",
        ] {
            assert!(message.contains(expected), "{message}");
        }
        for wrong in [
            "aggregate_field",
            "managed_execution.allocate",
            "incompatible value",
            "sha256",
            "native_helper_resume",
        ] {
            assert!(!message.contains(wrong), "{message}");
        }
    }
    for source in [direct, &resumed] {
        let result = run(&source.replace("16, 20", "16, 4"));
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b":00Z\n");
    }
}
