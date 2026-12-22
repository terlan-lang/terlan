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
    for domain in ["Unit", "std.core.Unit.Unit"] {
        verify(&source.replace("DOMAIN", domain), None);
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
    for (name, source) in [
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
}
