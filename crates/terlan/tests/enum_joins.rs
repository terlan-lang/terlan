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

#[test]
fn case_inside_when_retains_nominal_payloads() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.core.Option.{None, Option, Some}.
import std.core.Unit.

pub type Color: Int = RED = 1 | GREEN = 2.
pub type State: Int = STOP = 1 | GO = 2.
pub struct Pixel { color: Color }.

decode(code: String): Option[Pixel] ->
    when {
        Some(shade) <- case code {
            "R" -> Some(Color.RED);
            "G" -> Some(Color.GREEN);
            _ -> None
        }
    } else { _ -> None };
    Some(Pixel { color: shade }).

assert(decode("R") == Some(Pixel { color: Color.RED }));
assert(decode("G") == Some(Pixel { color: Color.GREEN }));
assert(decode("?") == None);
Unit.
"#;
    let run = |program: &str, valid: bool| {
        fs::write(dir.path().join("Color.terls"), program).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["run", "Color.terls"])
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(if valid { 0 } else { 1 }),
            "{report}"
        );
        if !valid {
            assert!(
                report.contains("IMPLICIT_VALUED_UNION_CONVERSION"),
                "{report}"
            );
            assert!(report.contains("color: shade"), "{report}");
        }
    };
    run(source, true);
    let qualified = source
        .replace(
            "import std.core.Option.{None, Option, Some}.",
            "import std.core.Option.\nimport std.core.Option.{Option, Some}.",
        )
        .replace("None", "Option.None");
    run(&qualified, true);
    let aliased = r#"import std.core.Option.{None as Absent, Option, Some as Present}.
import std.core.Result.{Ok as Success, Err as Failure}.
import std.core.Unit.

pub type Color: Int = RED = 1 | GREEN = 2.
pub struct Pixel { color: Color }.

decode(code: String): Option[Pixel] ->
    when {
        Success(Present(shade)) <- case code {
            "-" -> Success(Absent);
            "G" -> Success(Present(Color.GREEN));
            _ -> Failure("invalid")
        }
    } else { _ -> Absent };
    Present(Pixel { color: shade }).

assert(decode("G") == Present(Pixel { color: Color.GREEN }));
assert(decode("-") == Absent);
assert(decode("?") == Absent);
Unit.
"#;
    run(aliased, true);
    run(
        &aliased.replace("Present(Color.GREEN)", "Present(2)"),
        false,
    );
    // Without an empty arm the scrutinee is an exact product in NativeIR.
    run(
        &source
            .replace("_ -> None\n", "_ -> Some(Color.GREEN)\n")
            .replace("decode(\"?\") == None", "decode(\"?\") == decode(\"G\")"),
        true,
    );
    for (red, green) in [("1", "2"), ("Color.RED", "2"), ("State.STOP", "State.GO")] {
        run(
            &source
                .replace("Some(Color.RED)", &format!("Some({red})"))
                .replace("Some(Color.GREEN)", &format!("Some({green})")),
            false,
        );
    }
}
