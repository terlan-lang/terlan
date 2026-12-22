//! Exercise product patterns through checking, interfaces and native execution.
use std::{fs, path::Path, process::Command};

fn verify(root: &Path, path: &str, source: &str, errors: &[&str]) {
    fs::write(root.join(path), source).unwrap();
    let execute = if path.ends_with(".terls") {
        "run"
    } else {
        "test"
    };
    for action in ["check", execute] {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([action, path])
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = if errors.is_empty() { 0 } else { 1 };
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{action} {source}\n{report}"
        );
        for error in errors {
            assert!(
                report.contains(error) && !report.contains("native_ir."),
                "{action} {source}\n{report}"
            );
        }
        if action == "test" && errors.is_empty() {
            assert!(report.contains("test result: ok. 1 passed"), "{report}");
        }
    }
}

#[test]
fn product_bindings_preserve_parameters_and_nested_owners() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.core.Unit.
opaque type Pair = {Int, Int}.
opaque type Other = {Int, Int}.
opaque type Bundle[T] = {Pair, T}.
sum(pair: Pair): Int ->
    let {left, right} = pair;
    left + right.
read[T](value: Bundle[T]): T ->
    let {_, item} = value;
    item.
count(value: Bundle[Int]): Int ->
    let {pair, extra} = value;
    sum(pair) + extra.
deep(value: Bundle[Int]): Int ->
    let {{left, right}, extra} = value;
    left + right + extra.
let item = Bundle({Pair({2,3}), 4});
assert(count(item) == 9);
assert(deep(item) == 9);
assert(read(item) == 4);
assert(read(Bundle({Pair({0, 1}), "ok"})) == "ok");
Unit.
"#;
    verify(dir.path(), "Demo.terls", source, &[]);
    verify(
        dir.path(),
        "Demo.terls",
        &source.replace("sum(pair: Pair)", "sum(pair: Other)"),
        &["expected: Other", "found:    Pair"],
    );
    verify(
        dir.path(),
        "Demo.terls",
        &source.replace("let {left, right}", "let {left, right, _}"),
        &["tuple arity mismatch"],
    );
}

#[test]
fn only_the_provider_can_project_an_opaque_product() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/provider")).unwrap();
    fs::write(
        root.join("terlan.toml"),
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
        root.join("src/provider/Pairs.terl"),
        r#"module provider.Pairs.
pub opaque type Pair = {Int, Int}.
pub sample(): Pair -> Pair({2, 3}).
pub sum(pair: Pair): Int ->
    let {left, right} = pair;
    left + right.
"#,
    )
    .unwrap();
    let path = "src/provider/ClientTest.terl";
    let good = r#"module provider.ClientTest.
import provider.Pairs.{Pair as Wrapped, sample, sum}.
opaque type Pair = {Int, Int}.
@test
pub works(): Bool -> sum(sample()) == 5.
"#;
    verify(root, path, good, &[]);
    for name in ["Wrapped", "provider.Pairs.Pair"] {
        let bad = format!("{good}pub leak(value: {name}): Int -> let {{left, _}} = value; left.");
        verify(
            root,
            path,
            &bad,
            &["expected: provider.Pairs.Pair", "tuple pattern"],
        );
    }
    verify(root, path, good, &[]);
}

#[test]
fn coverage_follows_only_the_product_paths_inspected_by_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.core.Unit.
opaque type Pair = {Bool, Int}.
opaque type Wrapped = {Int, Pair}.
read(value: Wrapped): Int ->
    case value {
        {_, {true, n}} -> n;
        {_, {false, _}} -> 0
    }.
assert(read(Wrapped({0, Pair({false, 2})})) == 0);
assert(read(Wrapped({1, Pair({true, 3})})) == 3);
Unit.
"#;
    verify(dir.path(), "Demo.terls", source, &[]);
    let missing = source.replace("n;\n        {_, {false, _}} -> 0", "n");
    verify(
        dir.path(),
        "Demo.terls",
        &missing,
        &["non-exhaustive case expression", "false"],
    );
    for declaration in ["type", "opaque type"] {
        let restricted = format!(
            r#"import std.core.Unit.
{declaration} Pair = {{Int, Int}}.
read(pair: Pair): Int -> case pair {{ {{0, n}} -> n }}.
Unit.
"#
        );
        verify(
            dir.path(),
            "Demo.terls",
            &restricted,
            &["non-exhaustive case expression"],
        );
    }
}

#[test]
fn list_coordinates_are_partitioned_together() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.collections.List.{List}.
import std.core.Unit.
classify(xs: List[Int], ys: List[Int]): Int ->
    case {xs, ys} {
        {[], _} -> 0;
        {[_ | rest], []} -> 1;
        {[x | _], [y | more]} -> 2
    }.
assert(classify([], []) == 0);
assert(classify([], [1]) == 0);
assert(classify([1], []) == 1);
assert(classify([1], [1]) == 2);
assert(classify([1, 2], [3, 4]) == 2);
Unit.
"#;
    let check =
        |program: &str, errors: &[&str]| verify(dir.path(), "Product.terls", program, errors);
    check(source, &[]);
    check(
        &source.replace("{[], _}", "{[], []} -> 0; {[], [_ | _]}"),
        &[],
    );
    let gap = &[
        "non-exhaustive case expression",
        "field 1 of length 1, field 2 of length 0",
    ];
    check(&source.replace("{[_ | rest], []} -> 1;", ""), gap);
    check(&source.replace("[]} -> 1", "[]} where false -> 1"), gap);
    check(
        &source.replace("[_ | rest]", "[1 | rest]"),
        &["non-exhaustive case expression"],
    );
    // The diagonal covers both lengths in each column taken independently.
    check(
        &source
            .replace("{[], _}", "{[], []}")
            .replace("{[_ | rest], []} -> 1;", ""),
        &["field 1 of length 0, field 2 of length 1"],
    );
}

#[test]
fn tagged_products_preserve_exact_lengths_and_open_tails() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.collections.List.{List}.
import std.core.Option.{Option, None, Some}.
import std.core.Unit.
classify(value: Option[{List[Int], List[Int]}]): Int ->
    case value {
        None -> 0;
        Some({_, []}) -> 1;
        Some({[], [_ | _]}) -> 2;
        Some({[_], [_ | _]}) -> 3;
        Some({[_, _ | _], [_ | _]}) -> 4
    }.
assert(classify(None) == 0);
assert(classify(Some({[1], []})) == 1);
assert(classify(Some({[], [1]})) == 2);
assert(classify(Some({[1], [1]})) == 3);
assert(classify(Some({[1, 2, 3], [1]})) == 4);
Unit.
"#;
    verify(dir.path(), "Product.terls", source, &[]);
    verify(
        dir.path(),
        "Product.terls",
        &source.replace("Some({[_], [_ | _]}) -> 3;", ""),
        &["non-exhaustive case expression", "length 1"],
    );
}
