//! Exercise checked aggregate joins across fallible script continuations.

use std::{fs, process::Command};

#[test]
fn nested_option_payloads_follow_the_join_in_both_branch_orders() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.core.Int.{from_string, to_string}.
import std.core.Option.{None, Option, Some}.
import std.core.String.
import std.core.Unit.
import std.system.Arguments.

inspect(): Option[String] ->
    when {
        Some({path, through}) <- case Arguments.count() {
            BRANCHES
        }
    } else { _ -> None };
    case through {
        None -> Some(path);
        Some(n) -> Some(path.append(n.to_string()))
    }.

let expected = case Arguments.count() {
    1 -> Some("sample");
    2 -> Some("sample9");
    _ -> None
};
assert(inspect() == expected);
Unit.
"#;
    let with_number = r#"when {
                Some(raw) <- Arguments.get(0);
                Some(n) <- from_string(raw);
                Some(name) <- Arguments.get(1)
            } else { _ -> None };
            Some({name, Some(n)})"#;
    let plain = r#"when { Some(name) <- Arguments.get(0) } else { _ -> None };
            Some({name, None})"#;
    for branches in [
        format!("2 -> {with_number};\n            _ -> {plain}"),
        format!("1 -> {plain};\n            _ -> {with_number}"),
    ] {
        fs::write(
            dir.path().join("Request.terls"),
            script.replace("BRANCHES", &branches),
        )
        .unwrap();
        for args in [&["sample"][..], &["9", "sample"], &[]] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .args(["--cache-dir", "cache", "run", "Request.terls", "--"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{branches} {args:?}\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
