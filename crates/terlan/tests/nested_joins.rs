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

#[test]
fn empty_list_in_optional_tuple_keeps_the_other_fields_receiver_type() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.collections.List.{List, reverse}.
import std.core.Option.{None, Option, Some}.
import std.core.Unit.

roll(xs: List[List[Int]], n: Int): Option[List[List[Int]]] ->
    when {
        Some({start, keep}) <- if {
            BRANCHES
        };
        true <- start == [] or start == [1]
    } else { _ -> None };
    let updated = [[n] | keep.reverse()];
    Some(updated.reverse()).

assert(roll([[1]], 2) == Some([[1], [2]]));
assert(roll([[1], [2]], 3) == Some([[2], [3]]));
assert(roll([], 3) == None);
Unit.
"#;
    let empty = "Some({[], xs})";
    let split = "case xs { [old | rest] -> Some({old, rest}); [] -> None }";
    for branches in [
        format!("n <= 2 -> {empty}; true -> {split}"),
        format!("n > 2 -> {split}; true -> {empty}"),
    ] {
        fs::write(
            dir.path().join("Reverse.terls"),
            script.replace("BRANCHES", &branches),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["--cache-dir", "cache", "run", "Reverse.terls"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{branches}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Neither signature names the three-way union produced inside the let.
/// Both the constructor and a completed function call own a narrower layout.
#[test]
fn local_join_rebuilds_completed_results_in_both_branch_orders() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/provider");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
        r#"[package]
name = "provider"
namespace = "provider"
version = "0.0.1"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .unwrap();
    fs::write(
        src.join("Count.terl"),
        r#"module provider.Count.
import std.core.Result.{Result, Ok, Err}.

pub struct Count { value: Int }.

pub constructor Count {
    (n: Int): Result[Count, Int] ->
        if { n < 0 -> Err(n); _ -> Ok(Count {value: n}) }
}.
"#,
    )
    .unwrap();
    let source = r#"module provider.ReadTest.
import provider.Count.{Count}.
import std.core.Int.{checked_add}.
import std.core.Option.{None, Option, Some}.
import std.core.Result.{Result, Ok, Err}.

make(n: Int): Result[Count, Int] -> Count(n).

combine(previous: Option[Count], amount: Int): Option[Int] ->
    let result = case previous {
        BRANCHES
    };
    case result { Ok(value) -> Some(value.value); Err(reason) -> Some(reason); _ -> None }.

@test
pub check(): Bool ->
    let first = case Count(40) { Ok(value) -> Some(value); _ -> None };
    let last = case Count(9_223_372_036_854_775_807) { Ok(value) -> Some(value); _ -> None };
    combine(None, 40) == Some(40)
        and combine(first, 2) == Some(42)
        and combine(None, -7) == Some(-7)
        and combine(first, -41) == Some(-1)
        and combine(last, 1) == None.
"#;
    let initial = "None -> Count(amount)";
    let update = "Some(prior) ->
            when { Some(sum) <- prior.value.checked_add(amount) } else { _ -> None };
            Count(sum)";
    for branches in [
        format!("{initial}; {update}"),
        format!("{update}; {initial}").replace("Count(", "make("),
    ] {
        fs::write(
            src.join("ReadTest.terl"),
            source.replace("BRANCHES", &branches),
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["--cache-dir", "cache", "test", "src/provider/ReadTest.terl"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{branches}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// A literal pair is a narrower instance of an existing list element.
/// Neither list matching nor destructuring may invent a common element type.
#[test]
fn list_of_pairs_joins_before_destructuring() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.collections.List.{List}.
import std.core.Unit.

first(value: Int, prior: List[{Int, Int}]): Int ->
    let history = if { BRANCHES };
    when { [recent | _] <- history } else { _ -> 0 };
    let {a, b} = recent;
    a + b.

assert(first(3, []) == 3);
assert(first(0, [{2, 5}]) == 7);
assert(first(0, []) == 0);
Unit.
"#;
    let run = |branches: &str, success: bool| {
        fs::write(
            dir.path().join("Pairs.terls"),
            script.replace("BRANCHES", branches),
        )
        .unwrap();
        for command in ["check", "run"] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .args(["--cache-dir", "cache", command, "Pairs.terls"])
                .output()
                .unwrap();
            let diagnostic = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.code(),
                Some(i32::from(!success)),
                "{command} {branches}: {diagnostic}"
            );
            if !success {
                assert!(
                    diagnostic.contains("list pattern requires one unambiguous List member"),
                    "{command} {branches}: {diagnostic}"
                );
            }
        }
    };
    for element in [
        "{value, 0}",
        "{0, value}",
        "{value, \"text\"}",
        "{value, 0, 0}",
    ] {
        let valid = matches!(element, "{value, 0}" | "{0, value}");
        run(&format!("value > 0 -> [{element}]; true -> prior"), valid);
        run(&format!("value <= 0 -> prior; true -> [{element}]"), valid);
    }
}

/// A runtime transition under an argument must resume at the call without
/// evaluating either the selected effect twice or the unselected branch.
#[test]
fn conditional_io_arguments_run_once_in_the_selected_branch() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.core.Option.{None, Option, Some}.
import std.core.Unit.
import std.io.Console.{eprintln}.
import std.system.Arguments.

struct Count { value: Int }.

accept(n: Int, s: Option[String]): Bool ->
    case s { None -> n == 0; Some(text) -> n == 1 and text == "x" }.

(count: Count) matches(s: Option[String]): Bool ->
    accept(count.value, s).

check(): Bool ->
    let n = Arguments.count();
    let count = Count {value: n};
    CALL.

assert(check());
Unit.
"#;
    let read = r#"let _tick = eprintln("reading argument"); Arguments.get(0)"#;
    let calls = [
        "accept(n, if { n == 1 -> Arguments.get(0); true -> None })".to_owned(),
        format!("accept(n, if {{ n == 1 -> {read}; true -> None }})"),
        format!("count.matches(if {{ n == 0 -> None; true -> {read} }})"),
    ];
    for call in calls {
        fs::write(
            dir.path().join("IfGet.terls"),
            script.replace("CALL", &call),
        )
        .unwrap();
        for args in [&["x"][..], &[]] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .args(["--cache-dir", "cache", "run", "IfGet.terls", "--"])
                .args(args)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{call} {args:?}: {stderr}");
            let expected = usize::from(call.contains(read) && !args.is_empty());
            assert_eq!(
                stderr
                    .lines()
                    .filter(|line| *line == "reading argument")
                    .count(),
                expected,
                "{call} {args:?}: {stderr}"
            );
        }
    }
}

/// An effect in a gated right operand cannot be lifted out of its branch.
/// The enclosing opposite operator must wait for the Boolean result.
#[test]
fn mixed_short_circuits_resume_when_bindings_in_both_modes() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.core.Option.{Some}.
import std.core.Unit.
import std.system.Arguments.

valid(): Bool ->
    let first = Arguments.get(0) == Some("first");
    when {
        Some(_) <- Arguments.get(1);
        true <- (first and Arguments.count() == 20)
            or (Arguments.get(0) == Some("second") and Arguments.count() == 14)
    } else { _ -> false };
    true.

let expected = Arguments.get(1) == Some("accept");
assert(valid() == expected);
Unit.
"#;
    fs::write(dir.path().join("Modes.terls"), script).unwrap();
    for (mode, count, accepted) in [
        ("first", 20, true),
        ("second", 14, true),
        ("first", 14, false),
        ("second", 20, false),
        ("unknown", 14, false),
        ("first", 1, false),
    ] {
        let mut args = vec![mode];
        if count > 1 {
            args.push(if accepted { "accept" } else { "reject" });
            args.resize(count, "x");
        }
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["--cache-dir", "cache", "run", "Modes.terls", "--"])
            .args(&args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}/{count}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn mixed_short_circuits_preserve_effect_order_and_skip_unselected_paths() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.core.Option.{Some}.
import std.core.Unit.
import std.io.Console.{eprintln}.
import std.system.Arguments.

seen(tag: String, result: Bool): Bool ->
    let _printed = eprintln(tag);
    result.

check(): Bool ->
    let first = Arguments.get(0) == Some("first");
    if {
        (first or seen("visit:left", Arguments.count() == 2))
            and seen("visit:right", Arguments.count() == 1) -> first;
        _ -> not first
    }.

assert(check());
Unit.
"#;
    fs::write(dir.path().join("Trace.terls"), script).unwrap();
    for (args, visits) in [
        (&["first"][..], &["visit:right"][..]),
        (&["second", "x"][..], &["visit:left", "visit:right"][..]),
        (&[][..], &["visit:left"][..]),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["--cache-dir", "cache", "run", "Trace.terls", "--"])
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {stderr}");
        assert_eq!(
            stderr
                .lines()
                .filter(|line| line.starts_with("visit:"))
                .collect::<Vec<_>>(),
            visits,
            "{args:?}"
        );
    }
}
