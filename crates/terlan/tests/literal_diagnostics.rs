//! Numeric literals must follow the generated grammar at both CLI entry points.

use std::fs;
use std::process::Command;

#[test]
fn float_separators_report_the_complete_literal_in_fmt_and_test() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::write(
        root.path().join("terlan.toml"),
        r#"[package]
name = "literal"
version = "0.1.0"

[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .unwrap();
    fs::create_dir_all(root.path().join("tests/literal")).unwrap();
    let file = "tests/literal/LiteralTest.terl";
    let prefix = "module literal.LiteralTest.\n\npub price(): Float -> ";
    let message = "floating-point literals cannot contain underscores";
    for literal in ["1_000_000.0", "1.00_1", "1_2e3", "1.2e+1_0"] {
        let source = format!("{prefix}{literal}.\n");
        fs::write(root.path().join(file), &source).unwrap();
        for command in ["fmt", "test"] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(root.path())
                .args([command, file])
                .output()
                .unwrap();
            let report = String::from_utf8(output.stderr).unwrap();
            assert_eq!(output.status.code(), Some(1), "{command}: {report}");
            assert!(report.contains(message), "{command}: {report}");
            assert!(
                report.contains("LiteralTest.terl:3:23"),
                "{command}: {report}"
            );
            assert!(report.contains(literal), "{command}: {report}");
            assert!(
                report.contains(&"^".repeat(literal.len())),
                "{command}: {report}"
            );
        }
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root.path())
            .args(["--diagnostic-format", "json", "test", file])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let diagnostic: serde_json::Value = serde_json::from_slice(&output.stderr)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        assert_eq!(diagnostic["kind"], "parse_error");
        assert_eq!(diagnostic["start"], prefix.len());
        assert_eq!(diagnostic["end"], prefix.len() + literal.len());
        assert_eq!(fs::read_to_string(root.path().join(file)).unwrap(), source);
    }
}

#[test]
fn integer_separators_and_ungrouped_floats_are_valid() {
    let root = tempfile::tempdir().unwrap();
    let file = "Numbers.terl";
    fs::write(root.path().join(file),
        "module literal.Numbers.\npub count(): Int -> 1_000_000.\npub price(): Float -> 1000000.0.\npub scale(): Float -> 2.5e-4.\n"
    ).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root.path())
        .args(["fmt", file])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn signed_integer_patterns_survive_formatting_and_native_execution() {
    let dir = tempfile::tempdir().unwrap();
    let file = "SignedPattern.terls";
    let path = dir.path().join(file);
    fs::write(
        &path,
        r#"import std.core.Option.{Some}.
import std.core.Unit.

accept(n: Int): Bool ->
    when { Some([42, -7]) <- Some([42, n]) } else { _ -> false };
    true.

limits(n: Int): Int ->
    case n {
        -0x8000_0000_0000_0000 -> 1;
        9_223_372_036_854_775_807 -> 2;
        - 0b1_010 -> 3;
        _ -> 0
    }.

assert(accept(-7));
assert(not accept(7));
assert(limits(-9_223_372_036_854_775_808) == 1);
assert(limits(9223372036854775807) == 2);
assert(limits(0 - 10) == 3);
assert(limits(10) == 0);
Unit.
"#,
    )
    .unwrap();
    for args in [
        &["check", file][..],
        &["run", file],
        &["fmt", "--write", file],
        &["fmt", "--check", file],
        &["run", file],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let formatted = fs::read_to_string(path).unwrap();
    assert!(
        formatted.contains("-9_223_372_036_854_775_808"),
        "{formatted}"
    );
}

#[test]
fn out_of_range_integers_cannot_become_variable_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let file = "Overflow.terl";
    for literal in [
        "9223372036854775808",
        "-9_223_372_036_854_775_809",
        "-0x8000_0000_0000_0001",
    ] {
        let prefix = "module literal.Overflow.\npub matches(n: Int): Bool -> case n { ";
        let source = format!("{prefix}{literal} -> true; _ -> false }}.\n");
        fs::write(dir.path().join(file), &source).unwrap();
        let checked = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["--diagnostic-format", "json", "check", file])
            .output()
            .unwrap();
        assert_eq!(checked.status.code(), Some(1), "{literal}");
        let report = String::from_utf8_lossy(&checked.stdout);
        let diagnostic: serde_json::Value =
            serde_json::from_slice(&checked.stdout).unwrap_or_else(|_| panic!("{report}"));
        assert_eq!(diagnostic["kind"], "parse_error", "{report}");
        assert_eq!(diagnostic["start"], prefix.len(), "{report}");
        assert_eq!(diagnostic["end"], prefix.len() + literal.len(), "{report}");

        let formatted = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["fmt", "--write", file])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&formatted.stderr);
        assert_eq!(formatted.status.code(), Some(1), "{literal}: {log}");
        assert!(
            log.contains("integer pattern is outside the Int range"),
            "{log}"
        );
        assert!(log.contains(&"^".repeat(literal.len())), "{log}");
        assert_eq!(fs::read_to_string(dir.path().join(file)).unwrap(), source);
    }
}
