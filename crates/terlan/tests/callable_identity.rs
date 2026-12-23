//! Preserve the defining module while resolving callable domains and effect rows.
use std::{fs, process::Command};

fn verify(source: &str, expected_error: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("Demo.terls"), source).unwrap();
    for mode in ["check", "run"] {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args([mode, "Demo.terls"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stderr);
        if let Some(expected) = expected_error {
            assert_eq!(
                output.status.code(),
                Some(1),
                "{mode} accepted {source}\n{err}"
            );
            assert!(
                err.contains(expected)
                    && err.contains("Demo.terls:")
                    && !err.contains("native_ir."),
                "{mode} {source}\n{err}"
            );
        } else {
            assert!(output.status.success(), "{mode} {source}\n{err}");
        }
    }
}

#[test]
fn callable_effects_keep_their_declaring_module() {
    let source = r#"import std.core.Unit.
invoke_pure(callback: (Int) -> Int): Int -> callback(1).
relay(callback: Callable[{Int}, Int, ROW]): Int -> invoke_pure(callback).
inc(value: Int): Int -> value + 1.
assert(relay(inc) == 2);
Unit.
"#;
    for row in ["EmptyEffects", "std.core.Callable.EmptyEffects"] {
        verify(&source.replace("ROW", row), None);
    }
    for row in ["other.Claims.EmptyEffects", "other.Claims.Effects[Int]"] {
        verify(
            &source.replace("ROW", row),
            Some(row.split('[').next().unwrap()),
        );
    }
    let shadowed = source.replace(
        "invoke_pure(callback:",
        "opaque type EmptyEffects.\ninvoke_pure(callback:",
    );
    verify(
        &shadowed.replace("ROW", "EmptyEffects"),
        Some("type_mismatch"),
    );
    verify(
        &shadowed.replace("ROW", "std.core.Callable.EmptyEffects"),
        None,
    );
    let shadowed_row = source
        .replace(
            "invoke_pure(callback:",
            "opaque type Effects[T].\ninvoke_pure(callback:",
        )
        .replace(
            "callback: (Int) -> Int",
            "callback: Callable[{Int}, Int, std.core.Callable.Effects[Int]]",
        );
    verify(
        &shadowed_row.replace("ROW", "Effects[Int]"),
        Some("type_mismatch"),
    );
}

#[test]
fn only_standard_unit_is_an_empty_callable_domain() {
    let source = r#"import std.core.Unit.
empty(callback: Callable[DOMAIN, Int, std.core.Callable.EmptyEffects]): Int -> callback().
seed(): Int -> 2.
assert(empty(seed) == 2);
Unit.
"#;
    for domain in ["Unit", "std.core.Unit", "std.core.Unit.Unit"] {
        let source = source.replace("DOMAIN", domain);
        verify(&source, None);
        verify(&source.replace("Callable[", "std.core.Callable["), None);
    }
    verify(
        &source.replace("DOMAIN", "other.Claims.Unit"),
        Some("other.Claims.Unit"),
    );
}

#[test]
fn callable_domain_identity_survives_provider_interfaces() {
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
        src.join("Names.terl"),
        r#"module provider.Names.
pub struct Unit { count: Int }.
pub sample(): Unit -> Unit {count: 2}.
"#,
    )
    .unwrap();
    fs::write(
        src.join("Calls.terl"),
        r#"module provider.Calls.
import std.core.Unit.{Unit as Marker}.
pub empty(f: Callable[Marker, Int, EmptyEffects]): Int -> f().
pub apply(f: Callable[{Int}, Int, EmptyEffects], x: Int): Int -> f(x).
pub single(f: Callable[{Unit}, Int, EmptyEffects], value: Unit): Int -> f(value).
"#,
    )
    .unwrap();
    fs::write(
        src.join("Selected.terl"),
        r#"module provider.Selected.
import provider.Names.{Unit}.
pub invoke(f: Callable[Unit, Int, EmptyEffects], value: Unit): Int -> f(value).
"#,
    )
    .unwrap();
    fs::write(
        src.join("Shape.terl"),
        r#"module provider.Shape.
pub struct Callable[A, B, C] { first: A, second: B, third: C }.
pub sample(): Callable[Int, Bool, String] -> Callable { first: 3, second: true, third: "ok" }.
"#,
    )
    .unwrap();
    fs::write(
        src.join("Forward.terl"),
        r#"module provider.Forward.
pub opaque type Audit.
empty(f: Callable[Unit, Int, Effects[Audit]]): Int -> f().
pair(f: Callable[{Int, Int}, Int, Effects[Audit]]): Int -> f(2, 3).
boxed(f: Callable[{{Int, Int}}, Int, Effects[Audit]]): Int -> f({2, 3}).
pub forward_empty(f) -> empty(f).
pub forward_pair(f) -> pair(f).
pub forward_boxed(f) -> boxed(f).
"#,
    )
    .unwrap();
    for (name, source) in [
        (
            "ForwardTest",
            r#"module provider.ForwardTest.
import provider.Forward.{forward_empty, forward_pair, forward_boxed}.
import provider.Shape.{Callable, sample}.
zero(): Int -> 7.
add(a: Int, b: Int): Int -> a + b.
product(pair: {Int, Int}): Int -> let {a, b} = pair; a * b.
read(value: Callable[Int, Bool, String]): Int -> value.first.
@test
pub result(): Bool ->
    forward_empty(zero) == 7 and forward_pair(add) == 5
        and forward_boxed(product) == 6 and read(sample()) == 3.
"#,
        ),
        (
            "CallableTest",
            r#"module provider.CallableTest.
import provider.Calls.{apply}.
import provider.Shape.{Callable, sample}.
first(x: Callable[Int, Bool, String]): Int -> x.first.
inc(x: Int): Int -> x + 1.
@test
pub result(): Bool -> apply(inc, first(sample())) == 4.
"#,
        ),
        (
            "ImplicitTest",
            r#"module provider.ImplicitTest.
import provider.Names.
import provider.Calls.{empty, single}.
zero(): Int -> 3.
one(value: Unit): Int -> 4.
@test
pub result(): Bool -> empty(zero) == 3 and single(one, Unit) == 4.
"#,
        ),
        (
            "SelectedTest",
            r#"module provider.SelectedTest.
import provider.Names.{Unit as Count, sample}.
import provider.Selected.{invoke}.
read(value: Count): Int -> value.count.
@test
pub result(): Bool -> invoke(read, sample()) == 2.
"#,
        ),
    ] {
        let path = src.join(format!("{name}.terl"));
        fs::write(&path, source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .arg("test")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{name}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let reject = src.join("Reject.terl");
    fs::write(
        &reject,
        r#"module provider.Reject.
import provider.Forward.{forward_pair}.
pub opaque type Write.
pub wrong(f: Callable[{Int, Int}, Int, Effects[Write]]): Int -> forward_pair(f).
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(dir.path())
        .arg("check")
        .arg(&reject)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{err}");
    assert!(
        err.contains("type_mismatch") && err.contains("Audit") && err.contains("Write"),
        "{err}"
    );
}

#[test]
fn lexical_callable_names_are_not_function_types() {
    verify(
        r#"import std.core.Unit.
opaque type Callable[A, B, C].
invoke(value: Callable[{Int}, Int, Int]): Int -> value(2).
Unit.
"#,
        Some("unknown function value/1"),
    );
    verify(
        r#"import std.core.Unit.
struct Callable[A, B, C] { first: A, second: B, third: C }.
first(value: Callable[Int, Bool, String]): Int -> value.first.
apply(f: std.core.Callable.Callable[{Int}, Int, EmptyEffects], x: Int): Int -> f(x).
inc(x: Int): Int -> x + 1.
assert(apply(inc, first(Callable { first: 3, second: true, third: "ok" })) == 4);
Unit.
"#,
        None,
    );
    verify(
        r#"import std.core.Unit.
type Callable[A, B, C] = {A, B, C}.
first(value: Callable[Int, Bool, String]): Int -> let {n, _, _} = value; n.
assert(first({3, true, "ok"}) == 3);
Unit.
"#,
        None,
    );
}

#[test]
fn applied_parameters_infer_the_constructor_and_its_fixed_arguments() {
    verify(
        r#"import std.core.Unit.
struct Box[T] { value: T }.
keep[Callable[_]](item: Callable[Int]): Callable[Int] -> item.
assert(keep(Box { value: 3 }).value == 3);
Unit.
"#,
        None,
    );
    verify(
        r#"import std.core.Unit.
struct Pair[K, V] { key: K, value: V }.
keep[F[_], T](item: F[T]): F[T] -> item.
let value = keep(Pair { key: "left", value: 3 });
assert(value.key == "left" and value.value == 3);
Unit.
"#,
        None,
    );
    verify(
        r#"import std.core.Unit.
keep[F[_], T](item: F[T]): F[T] -> item.
assert(keep([1, 2]) == [1, 2]);
Unit.
"#,
        None,
    );
    verify(
        r#"import std.core.Unit.
struct Box[T] { value: T }.
struct Cell[T] { value: T }.
keep[F[_], T](item: F[T], other: F[T]): F[T] -> item.
let x = keep(Cell { value: 3 }, Box { value: 4 });
assert(x.value == 3);
Unit.
"#,
        Some("type_mismatch"),
    );
}

#[test]
fn open_inputs_specialize_at_each_lexical_use() {
    verify(
        r#"import std.core.Unit.
constant(value: Dynamic): Int -> 3.
inc(value: Int): Int -> value + 1.
accept(f: (Int) -> Int): Int -> f(42).
let saved = constant;
let again = saved;
assert(saved(42) == 3);
assert(again("different storage") == 3);
assert(accept(again) == 3);
let saved = inc;
assert(accept(saved) == 43);
assert(again(true) == 3);
Unit.
"#,
        None,
    );
}
