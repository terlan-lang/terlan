//! Exercise receiver selection through the compiler's ordinary module and package paths.
use std::{fs, path::Path, process::Command};

fn package(root: &Path, name: &str, dependencies: &str) {
    fs::create_dir_all(root.join("src").join(name)).unwrap();
    fs::write(
        root.join("terlan.toml"),
        format!(
            r#"[package]
name = "{name}"
namespace = "{name}"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
{dependencies}"#
        ),
    )
    .unwrap();
}

fn selectors(separate: bool) {
    let dir = tempfile::tempdir().unwrap();
    let client = dir.path().join("client");
    let (owner, namespace, dependencies) = if separate {
        let owner = dir.path().join("owner");
        package(&owner, "owner", "");
        (
            owner,
            "owner",
            "[dependencies]\nowner = { path = \"../owner\" }\n",
        )
    } else {
        (client.clone(), "client", "")
    };
    package(&client, "client", dependencies);
    let provider = owner.join(format!("src/{namespace}/Cell.terl"));
    fs::write(
        &provider,
        format!(
            r#"module {namespace}.Cell.
pub struct Cell {{ value: Int }}.
pub sample(): Cell -> Cell {{ value: 42 }}.
(c: Cell) secret(): Int -> c.value.
pub (c: Cell) visible(): Int -> c.secret().
"#
        ),
    )
    .unwrap();
    let path = "src/client/Use.terl";
    fs::write(
        client.join("Check.terls"),
        "import client.Use.{answer}. import std.core.Unit. assert(answer() == 42); Unit.",
    )
    .unwrap();
    let verify = |items: &str, method: &str, problem: Option<&str>| {
        let source = format!("module client.Use.\nimport {namespace}.Cell.{{{items}}}.\npub read(c: Cell): Int -> c.{method}().\npub answer(): Int -> read(sample()).\n");
        fs::write(client.join(path), &source).unwrap();
        for (command, input) in [("check", path), ("run", "Check.terls")] {
            let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(&client)
                .args([command, input, "--cache-dir", "cache"])
                .output()
                .unwrap();
            let log = String::from_utf8([result.stdout, result.stderr].concat()).unwrap();
            assert_eq!(
                result.status.code(),
                Some(i32::from(problem.is_some())),
                "{command} {source}\n{log}"
            );
            if let Some(message) = problem {
                assert!(
                    log.contains(message)
                        && log.contains("Use.terl:2:")
                        && !log.contains("Check the method import")
                        && !log.contains("native_ir."),
                    "{command} {source}\n{log}"
                );
            }
        }
    };
    verify("Cell, sample", "visible", None);
    for (selector, reason) in [("secret", "is private"), ("mystery", "unknown import")] {
        verify(&format!("Cell, sample, {selector}"), selector, Some(reason));
        verify(
            &format!("Cell, sample, {selector} as unused"),
            "visible",
            Some(reason),
        );
    }
    verify("Cell, sample, visible as read_value", "read_value", None);
}

#[test]
fn validate_selected_receivers_in_one_package() {
    selectors(false);
}

#[test]
fn validate_selected_receivers_across_packages() {
    selectors(true);
}

/// A provider's owner and an intrinsic type can have different arities.
/// Keep the nominal result for dispatch and the fixed array in the signature.
#[test]
fn selecting_receiver_operations_preserves_fixed_arrays() {
    let dir = tempfile::tempdir().unwrap();
    let client = dir.path().join("client");
    let owner = dir.path().join("owner");
    package(&owner, "owner", "");
    package(
        &client,
        "client",
        "[dependencies]\nowner = { path = \"../owner\" }\n",
    );
    fs::write(
        owner.join("src/owner/Array.terl"),
        r#"module owner.Array.
pub opaque type Array = {Int, Int}.
pub sample(): Array -> Array({20, 22}).
pub (v: Array) sum(): Int ->
    let {x, y} = v;
    x + y.
"#,
    )
    .unwrap();
    fs::write(
        client.join("Check.terls"),
        r#"import client.Use.{answer}.
import std.core.Unit.
assert(answer() == 42);
Unit.
"#,
    )
    .unwrap();
    for (items, binding, read) in [
        ("sample, sum", "", "sample().sum()"),
        (
            "Array as NativeArray, sample, sum",
            "total(value: NativeArray): Int -> value.sum().",
            "total(sample())",
        ),
    ] {
        let source = format!(
            r#"module client.Use.
import owner.Array.{{{items}}}.
import std.core.Option.{{Some, None}}.
pub pairs(): Option[List[Array[2, Int]]] ->
    Some([#[20,22]]).
{binding}
pub answer(): Int ->
    let expected = {read};
    case pairs() {{
        Some([row | _]) -> if {{ row[0] + row[1] == expected -> expected; _ -> 0 }};
        _ -> 0
    }}.
"#
        );
        fs::write(client.join("src/client/Use.terl"), &source).unwrap();
        for action in ["check", "run"] {
            let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(&client)
                .args([action, "Check.terls", "--cache-dir", "cache"])
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{action} {source}\n{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}

#[test]
fn selecting_valued_union_arms_across_packages() {
    let dir = tempfile::tempdir().unwrap();
    let client = dir.path().join("client");
    let owner = dir.path().join("owner");
    package(&owner, "owner", "");
    package(
        &client,
        "client",
        "[dependencies]\nowner = { path = \"../owner\" }\n",
    );
    fs::write(
        owner.join("src/owner/Mode.terl"),
        r#"module owner.Mode.
pub type Mode: Int = PASS = 1 | HALT = 2.
pub valid(mode: Mode): Bool -> mode == Mode.PASS.
"#,
    )
    .unwrap();
    fs::write(
        client.join("Check.terls"),
        "import client.Use.{selected}. import std.core.Unit. assert(selected()); Unit.",
    )
    .unwrap();
    for (items, value, missing) in [
        ("PASS", "PASS", false),
        ("PASS as ACTIVE", "ACTIVE", false),
        ("MADE_UP", "Mode.PASS", true),
        ("HALT", "Mode.PASS", false),
    ] {
        let source = format!(
            r#"module client.Use.
import owner.Mode.{{{items}}}.
import owner.Mode.{{Mode, valid}}.
read(): Mode -> {value}.
pub selected(): Bool -> valid(read()).
"#
        );
        fs::write(client.join("src/client/Use.terl"), &source).unwrap();
        for action in ["check", "run"] {
            let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(&client)
                .args([action, "Check.terls", "--cache-dir", "cache"])
                .output()
                .unwrap();
            let log = String::from_utf8([result.stdout, result.stderr].concat()).unwrap();
            assert_eq!(
                result.status.code(),
                Some(i32::from(missing)),
                "{action} {source}\n{log}"
            );
            if missing {
                assert!(log.contains("unknown import `owner.Mode.MADE_UP`"), "{log}");
            }
        }
    }
}

#[test]
fn selecting_receiver_from_a_public_implementation() {
    let dir = tempfile::tempdir().unwrap();
    let client = dir.path().join("client");
    let owner = dir.path().join("owner");
    package(&owner, "owner", "");
    package(
        &client,
        "client",
        "[dependencies]\nowner = { path = \"../owner\" }\n",
    );
    fs::write(
        owner.join("src/owner/Validate.terl"),
        r#"module owner.Validate.
pub trait Validate[T] {
    (value: T) validate(): Bool.
}.
"#,
    )
    .unwrap();
    fs::write(
        owner.join("src/owner/Cell.terl"),
        r#"module owner.Cell.
import owner.Validate.
pub struct Cell { value: Int }.
pub sample(): Cell -> Cell { value: 42 }.
pub impl Validate for Cell {
    (cell: Cell) validate(): Bool -> cell.value == 42.
}.
"#,
    )
    .unwrap();
    fs::write(
        client.join("Check.terls"),
        "import client.Use.{selected}. import std.core.Unit. assert(selected()); Unit.",
    )
    .unwrap();
    for (selector, valid) in [("validate", true), ("imaginary", false)] {
        let source = format!(
            r#"module client.Use.
import owner.Cell.{{Cell, sample, {selector}}}.
pub selected(): Bool ->
    let cell = sample();
    cell.validate().
"#
        );
        fs::write(client.join("src/client/Use.terl"), &source).unwrap();
        for action in ["check", "run"] {
            let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(&client)
                .args([action, "Check.terls", "--cache-dir", "cache"])
                .output()
                .unwrap();
            let log = String::from_utf8([result.stdout, result.stderr].concat()).unwrap();
            assert_eq!(
                result.status.code(),
                Some(i32::from(!valid)),
                "{action} {source}\n{log}"
            );
            if !valid {
                assert!(
                    log.contains("unknown import `owner.Cell.imaginary`"),
                    "{log}"
                );
            }
        }
    }
}
