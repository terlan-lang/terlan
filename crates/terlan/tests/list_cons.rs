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

#[test]
fn nested_prepend_keeps_the_tail_contract() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.core.Unit.
import std.collections.List.{List}.
prepend(rest: List[Int]): List[Int] -> [0 | rest].
row(a: Int, b: Int, rest: List[Int]): List[Int] -> [b | [a | [0 | rest]]].
accept(items: List[Int]): List[Int] -> items.
argument(a: Int, b: Int, rest: List[Int]): List[Int] ->
    accept([b | [a | [0 | rest]]]).
pairs(a: Int, b: Int, rest: List[{Int, Int}]): List[{Int, Int}] ->
    [{a, b} | [{0, 0} | rest]].
assert(prepend([4]) == [0, 4]);
assert(row(2, 3, [4]) == [3, 2, 0, 4]);
assert(argument(2, 3, [4]) == [3, 2, 0, 4]);
assert(pairs(2, 3, [{4, 5}]) == [{2, 3}, {0, 0}, {4, 5}]);
Unit.
"#;
    let check = |program: &str, expected: Option<&str>| {
        fs::write(dir.path().join("Cons.terls"), program).unwrap();
        for action in ["check", "run"] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .args([action, "Cons.terls", "--cache-dir", "cache"])
                .output()
                .unwrap();
            let log = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
            assert_eq!(
                output.status.code(),
                Some(i32::from(expected.is_some())),
                "{action} {program}\n{log}"
            );
            if let Some(message) = expected {
                assert!(
                    log.contains(message) && !log.contains("native_ir."),
                    "{action} {program}\n{log}"
                );
            }
        }
    };
    check(source, None);
    check(
        &source.replace("[0 | rest]", "[\"bad\" | rest]"),
        Some("list cons tail"),
    );
    for (input, result) in [("Int", "0"), ("Int | String", "Int")] {
        let program = source.replace(
            "prepend(rest: List[Int]): List[Int]",
            &format!("prepend(rest: List[{input}]): List[{result}]"),
        );
        check(&program, Some("type mismatch"));
    }
    // Supplying an untyped value where a concrete list layout is required
    // must fail during checking, before the VM allocates the list.
    for (input, expression, argument, diagnostic) in [
        ("Dynamic", "[x | rest]", r#""bad""#, "list cons tail"),
        ("Dynamic", "[0 | x]", r#""bad""#, "list cons tail"),
        ("Dynamic", "[x]", r#""bad""#, "type mismatch"),
        ("List[Dynamic]", "[0 | x]", r#"["bad"]"#, "type mismatch"),
    ] {
        let program = format!(
            r#"import std.core.Unit.
import std.collections.List.{{List}}.
build(x: {input}, rest: List[Int]): List[Int] -> {expression}.
assert(build({argument}, [4]).length() > 0);
Unit.
"#
        );
        check(&program, Some(diagnostic));
    }
}

/// Concrete component contracts must hold both at construction and when
/// a value is passed to another function. An explicit Dynamic annotation
/// supplies no evidence that the stored value is an integer.
#[test]
fn aggregate_layouts_require_proven_components() {
    let dir = tempfile::tempdir().unwrap();
    let prelude = r#"import std.core.Unit.
import std.collections.List.
import std.core.Option.{Option, Some}.
length(xs: List[Int]): Int -> xs.length().
left(xs: {Int, Int}): Int -> case xs { {a, _} -> a }.
first(xs: Array[2, Int]): Int -> xs[0].
"#;
    for (result, expression, expected) in [
        ("{Int, Int}", "{x, 1}", "{2, 1}"),
        ("Array[2, Int]", "#[x, x]", "#[2, 2]"),
        ("Option[Int]", "Some(x)", "Some(2)"),
        ("List[Int]", "[x]", "[2]"),
        ("{count: Int}", "{count: x}", "{count: 2}"),
        ("Int", "length([x])", "1"),
        ("Int", "left({x, 1})", "2"),
        ("Int", "first(#[x, x])", "2"),
    ] {
        for (input, call, valid) in [("Int", "2", true), ("Dynamic", r#""bad""#, false)] {
            let program = format!(
                "{prelude}create(x: {input}): {result} -> {expression}.\nassert(create({call}) == {expected});\nUnit.\n"
            );
            fs::write(dir.path().join("Evidence.terls"), &program).unwrap();
            for action in ["check", "run"] {
                let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                    .current_dir(dir.path())
                    .args([action, "Evidence.terls", "--cache-dir", "cache"])
                    .output()
                    .unwrap();
                let log = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(!valid)),
                    "{action} {program}\n{log}"
                );
                if !valid {
                    assert!(
                        log.contains("Dynamic")
                            && log.contains("Int")
                            && !log.contains("native_ir.")
                            && !log.contains("managed_execution."),
                        "{action} {program}\n{log}"
                    );
                }
            }
        }
    }
}
