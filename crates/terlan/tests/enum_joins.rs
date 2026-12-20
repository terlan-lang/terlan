//! Source checking must reject ambiguous enum payloads before native lowering.
use std::{fs, process::Command};

#[test]
fn matching_tags_do_not_erase_enum_owners() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/tests/types")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "tests"
namespace = "tests"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .unwrap();
    let file = "src/tests/types/EnumJoinTest.terl";
    let good = include_str!("../../../tests/types/EnumJoinTest.terl");
    let run = |cmd: &str, source: &str, ok: bool| {
        fs::write(root.join(file), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([cmd, file, "--cache-dir", "cache"])
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.status.code(),
            Some(if ok { 0 } else { 1 }),
            "{report}"
        );
        if ok {
            assert!(
                report.contains("test both_successes_and_both_failures ... ok"),
                "{report}"
            );
        } else {
            assert!(
                report.matches("ambiguous payload for tag `error`").count() == 1
                    && report.contains("Inner")
                    && report.contains("Outer"),
                "{report}"
            );
            assert!(!report.contains("native_ir."), "{report}");
        }
    };
    run("test", good, true);
    // Discarding the payload used to hide the mismatch until NativeIR.
    let ambiguous = good.to_owned()
        + r#"
pub projected(value: Option[Int]): Result[Int, Outer] ->
    let pending = case value {
        None -> Item(1);
        Some(n) ->
            when { true <- n > 0 } else { _ -> Err(Outer.REJECTED) };
            Item(n)
    };
    when { Ok(item) <- pending } else { _ -> Err(Outer.FAILED) };
    Ok(item.amount).
"#;
    run("check", &ambiguous, false);
    run("test", &ambiguous, false);
    run("test", good, true);
}
