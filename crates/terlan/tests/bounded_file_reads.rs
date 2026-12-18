//! Exercise the file provider, managed Result allocation and VM from Terlan source.

use crate::aot_fixture_directory::FixtureDirectory;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;

fn run(root: &Path, heap_bytes: usize, source: &str) {
    fs::write(root.join("BoundedTest.terl"), source).unwrap();
    let report = root.join(format!("results-{heap_bytes}.json"));
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .env(
            "TERLAN_STDLIB_ROOT",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std"),
        )
        .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
        .env("TERLAN_VM_MANAGED_HARD_HEAP_BYTES", heap_bytes.to_string())
        .args([
            "test",
            "--target",
            "terlan-vm",
            "--emit-test-result-manifest",
        ])
        .arg(&report)
        .arg("BoundedTest.terl")
        .output()
        .expect("run Terlan file tests");
    assert!(
        output.status.success(),
        "bounded read with {heap_bytes} bytes failed\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
    assert_eq!(result["passed"], source.matches("@test").count());
    assert_eq!(result["not_executed"], 0);
}

#[test]
fn bounded_reads_respect_caller_and_actor_limits_across_the_inline_boundary() {
    let directory = FixtureDirectory::new("bounded-reads");
    let root = directory.path();
    let mut source = String::from(
        r#"module probe.BoundedTest.
import std.core.Result.Ok.
import std.io.File.{read_bytes_bounded, read_text_bounded}.
import std.vm.Bytes.
"#,
    );
    let inline = 16 * 1024 * 1024 - 8;
    for size in [inline - 1, inline, inline + 1, 78_509_043] {
        let path = format!("sample-{size}");
        let mut file = File::create(root.join(&path)).unwrap();
        file.seek(SeekFrom::Start(size - 1)).unwrap();
        file.write_all(b"Z").unwrap();
        source.push_str(&format!(r#"
@test
pub text_{size}(): Bool ->
    case read_text_bounded("{path}", 80000000) {{
        Ok(value) -> value.byte_size() == {size} and value.utf8_byte_at({size} - 1) == 90;
        _ -> false
    }}.

@test
pub bytes_{size}(): Bool ->
    case read_bytes_bounded("{path}", 80000000) {{
        Ok(value) -> value.length() == {size} and value.slice({size} - 1, 1) == Bytes.from_list([90]);
        _ -> false
    }}.
"#));
    }
    run(root, 512 * 1024 * 1024, &source);
    run(
        root,
        32 * 1024 * 1024,
        r#"module probe.BoundedTest.
import std.core.Result.Err.
import std.io.File.{InvalidLimit, LimitExceeded, read_bytes_bounded, read_text_bounded}.

@test
pub actor_bound_text(): Bool ->
    case read_text_bounded("sample-78509043", 80000000) {
        Err(reason) -> reason.code == LimitExceeded and reason.path == "sample-78509043";
        _ -> false
    }.

@test
pub actor_bound_bytes(): Bool ->
    case read_bytes_bounded("sample-78509043", 80000000) {
        Err(reason) -> reason.code == LimitExceeded and reason.path == "sample-78509043";
        _ -> false
    }.

@test
pub caller_bound(): Bool ->
    case read_bytes_bounded("sample-16777208", 16777207) {
        Err(reason) -> reason.code == LimitExceeded;
        _ -> false
    }.

@test
pub invalid_limit_stays_invalid(): Bool ->
    case read_text_bounded("sample-16777208", 1073741825) {
        Err(reason) -> reason.code == InvalidLimit;
        _ -> false
    }.
"#,
    );
    directory.close();
}
