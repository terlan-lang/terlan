//! Two prepends must retain the tuple schema through lexical lowering.
use std::fs;
use std::process::Command;

#[test]
fn typed_prepend_supports_direct_and_fallible_consumers() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("probe")).unwrap();
    let file = dir.path().join("probe/ConsTest.terl");
    let source = r#"
module probe.ConsTest.

import std.core.Option.{Some}.

cash(n: Int): Int -> n + 2.

matches(xs: List[{Int, Int}]): Bool ->
    case xs {
        [{_, _}, {_, first}, {_, second}, {_, third}] ->
            first == 27 and second == 2 and third == 3;
        _ -> false
    }.

@test
pub inline(): Bool ->
    when {
        Some(dividends) <- Some(3);
        Some(wages) <- Some(4);
        Some(rent) <- Some(5);
        costs <- [{wages, cash(0)}, {rent, cash(1)}];
        debits <- [{dividends, cash(25)} | costs];
        Some(ok) <- Some(matches([{rent, cash(1)} | debits]))
    } else {
        _ -> false
    };
    ok.
"#;
    for body in [
        source.to_string(),
        source
            .replace(
                ";\n        Some(ok) <- Some(matches([{rent, cash(1)} | debits]))",
                "",
            )
            .replace("    ok.", "    matches([{rent, cash(1)} | debits])."),
        source.replace(
            "debits <- [{dividends, cash(25)}",
            "amount <- cash(25);\n        debits <- [{dividends, amount}",
        ),
    ] {
        fs::write(&file, body).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .arg("test")
            .arg(&file)
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{report}");
        assert!(report.contains("test inline ... ok"), "{report}");
    }
}

#[test]
fn reverse_preserves_generic_elements_in_packaged_scripts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Reverse.terls"),
        r#"import std.core.Unit.
import std.core.Option.{Some}.
import std.collections.List.

ascending(left: Int, values: List[Int]): List[Int] ->
    if {
        left == 0 -> values;
        _ -> ascending(left - 1, [left | values])
    }.

let first = {"first", {1, [1, 2]}};
let second = {"second", {2, [3, 4]}};
let input = [first, second, second];
let output = input.reverse();
assert(List[Int]().reverse().is_empty());
assert([first].reverse() == [first]);
assert(output == [second, second, first]);
assert(input == [first, second, second]);
assert(output.reverse() == input);
let values = ascending(32_768, []);
let reversed = values.reverse();
assert(reversed.first() == Some(32_768));
assert(values.first() == Some(1));
assert(reversed.length() == 32_768);
assert(reversed.reverse() == values);
Unit.
"#,
    )
    .unwrap();
    let runner = env!("CARGO_BIN_EXE_terlan-vm");
    let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(dir.path())
        .env("TERLAN_VM_RUNNER", runner)
        .args([
            "run",
            "Reverse.terls",
            "--out-dir",
            "build",
            "--cache-dir",
            "cache",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let result = Command::new(runner)
        .current_dir(dir.path())
        .args(["run", "build/vm/script_Reverse.tvm", "--script-eval", "--"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}
