//! Exercise the real compiler, standalone VM and console sinks in both modes.
use std::fs;
use std::process::{Command, Output};

fn run(root: &std::path::Path, streaming: bool, dest: fs::File) -> Output {
    Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .env("TERLAN_RUN_STDIO", if streaming { "1" } else { "0" })
        .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
        .env("RUST_BACKTRACE", "1")
        .args(["--cache-dir", "cache", "run", "Receipt.terls"])
        .stdout(dest)
        .output()
        .unwrap()
}

fn check_output(streaming: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let receipt = root.join("receipt");
    for (script, expected) in [
        (
            "import std.io.Console.{println}.\nprintln(\"receipt é\\r\\nsecond\").\n",
            "receipt é\r\nsecond\n",
        ),
        ("42.\n", "42\n"),
    ] {
        fs::write(root.join("Receipt.terls"), script).unwrap();
        let normal = run(root, streaming, fs::File::create(&receipt).unwrap());
        assert!(
            normal.status.success(),
            "{}",
            String::from_utf8_lossy(&normal.stderr)
        );
        assert_eq!(fs::read(&receipt).unwrap(), expected.as_bytes());

        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let failed = run(root, streaming, full);
        let err = String::from_utf8_lossy(&failed.stderr);
        assert_eq!(failed.status.code(), Some(1), "{err}");
        assert!(
            err.contains("stdout") && err.contains("os error 28"),
            "{err}"
        );
        assert!(
            !err.contains("panicked") && !err.contains("backtrace") && !err.contains("receipt é"),
            "{err}"
        );
    }
}

#[test]
fn forwarded_output_reports_failed_writes() {
    check_output(false);
}

#[test]
fn streaming_output_reports_failed_writes() {
    check_output(true);
}

#[test]
fn storage_exhaustion_is_a_typed_file_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Receipt.terls"),
        r#"import std.core.Unit.
import std.core.Result.{Result, Ok, Err}.
import std.io.File.{FileError, StorageFull, write_text, append_text, write_bytes}.
import std.vm.Bytes.
exhausted(result: Result[Unit, FileError]): Bool ->
    case result {
        Err(reason) -> reason.code == StorageFull and reason.path == "/dev/full"
            and reason.message.contains("os error 28");
        Ok(_) -> false
    }.
assert(exhausted(write_text("/dev/full", "report")));
assert(exhausted(append_text("/dev/full", "report")));
assert(exhausted(write_bytes("/dev/full", Bytes.from_utf8("report"))));
Unit.
"#,
    )
    .unwrap();
    let output = run(root, false, fs::File::create(root.join("out")).unwrap());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
