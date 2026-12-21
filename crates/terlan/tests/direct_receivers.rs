//! Declaration selection, argument order and defaults must agree across call forms.

use std::{fs, path::Path, process::Command};

fn run(root: &Path, command: &str, success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args([
            "--cache-dir",
            "cache",
            command,
            "src/provider/ReadTest.terl",
        ])
        .output()
        .unwrap();
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{report}");
    report
}

fn project(root: &Path) -> std::path::PathBuf {
    let src = root.join("src/provider");
    fs::create_dir_all(&src).unwrap();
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
    src
}

#[test]
fn named_arguments_belong_to_the_selected_receiver_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    let declarations = r#"
pub struct Clean { value: Int }.
pub struct Other[Item] { value: Item }.
pub other(): Other[Int] -> Other {value: 7}.
pub (item: Clean) inspect(amount: Int): Int -> item.value + amount.
pub (item: Other[Item]) inspect(factor: Int): {Item, Int} -> {item.value, factor}.
pub (item: Clean) combine(left: Int, right: Int): Int -> item.value + left + right.
pub (item: Other[Item]) combine(right: Int = 3, left: Int = 2): {Item, Int} -> {item.value, right * 10 + left}.
"#;
    fs::write(
        src.join("Items.terl"),
        format!("module provider.Items.\n{declarations}"),
    )
    .unwrap();
    for (imports, prefix) in [
        (declarations, ""),
        (
            "import provider.Items.{other, Other, inspect, combine}.",
            "",
        ),
        (
            "import provider.Items.\nimport provider.Items.{other, Other}.",
            "Items.",
        ),
    ] {
        let write = |expression: &str| {
            fs::write(
                src.join("ReadTest.terl"),
                format!(
                    r#"module provider.ReadTest.
{imports}
@test
pub read(): Bool ->
    let item = other();
    {expression}.
"#
                ),
            )
            .unwrap()
        };
        let good = format!(
            r#"{prefix}inspect(item, factor = 3) == {{7, 3}}
        and {prefix}combine(item, left = 2, right = 3) == {{7, 32}}
        and {prefix}combine(item, right = 3, left = 2) == {{7, 32}}
        and {prefix}combine(item, left = 2) == {{7, 32}}
        and {prefix}combine(item, right = 5) == {{7, 52}}
        and item.combine(left = 2, right = 3) == {{7, 32}}"#
        );
        write(&good);
        assert!(run(root, "test", true).contains("test read ... ok"));
        write(&format!("{prefix}inspect(item, amount = 3) == {{7, 3}}"));
        let error = run(root, "check", false);
        assert!(
            error.contains("unknown named argument `amount`") && error.contains("amount = 3"),
            "{error}"
        );
        write(&format!(
            r#"{prefix}combine(item, left = "bad", right = 3) == {{7, 32}}"#
        ));
        let error = run(root, "check", false);
        assert!(
            error.contains("left = \"bad\"") && error.contains("Int"),
            "{error}"
        );
        write(&good);
        run(root, "check", true);
    }
}

#[test]
fn reversed_named_arguments_preserve_overload_purity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Items.terl"),
        r#"module provider.Items.
import std.time.Clock.
pub struct Clean { value: Int }.
pub struct Effectful { value: Int }.
pub clean_sample(): Clean -> Clean {value: 4}.
pub dirty_sample(): Effectful -> Effectful {value: 2}.
@pure
pub (item: Clean) inspect(other: Effectful): Int -> item.value * 10 + other.value.
pub (item: Effectful) inspect(other: Clean): Int -> Clock.unix_time_ns().
"#,
    )
    .unwrap();
    for (imports, function) in [
        ("import provider.Items.", "Items.inspect"),
        ("import provider.Items.{inspect}.", "inspect"),
    ] {
        for (args, pure) in [
            ("other = dirty, item = clean", true),
            ("other = clean, item = dirty", false),
            ("item = clean, other = dirty", true),
            ("item = dirty, other = clean", false),
        ] {
            fs::write(
                src.join("ReadTest.terl"),
                format!(
                    r#"module provider.ReadTest.
{imports}
import provider.Items.{{Clean, Effectful, clean_sample, dirty_sample}}.
@pure
pub read(clean: Clean, dirty: Effectful): Int -> {function}({args}).
@test
pub verify(): Bool -> read(clean_sample(), dirty_sample()) == 42.
"#
                ),
            )
            .unwrap();
            if pure {
                let output = run(root, "test", true);
                assert!(output.contains("test verify ... ok"), "{output}");
            } else {
                let error = run(root, "check", false);
                assert!(
                    error.contains("effectful imported") && error.contains("@pure"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn callback_purity_follows_labels_in_every_call_form() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Items.terl"),
        r#"module provider.Items.
pub struct Clean { value: Int }.
pub sample(): Clean -> Clean {value: 4}.
@pure
pub (item: Clean) transform(callback: (Int) -> Int, other: Int): Int ->
    callback(item.value) + other.
@pure
pub plain(callback: (Int) -> Int, other: Int): Int ->
    callback(4) + other.
"#,
    )
    .unwrap();
    let calls = [
        "apply(other = 3, callback = increment)",
        "Items.transform(other = 3, callback = increment, item = value)",
        "transform(other = 3, callback = increment, item = value)",
        "value.transform(other = 3, callback = increment)",
        "Items.plain(other = 3, callback = increment)",
    ];
    let write = |operation: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.Items.
import provider.Items.{{Clean, sample, transform}}.
import std.time.Clock.
@pure
apply(callback: (Int) -> Int, other: Int): Int -> callback(4) + other.
@pure
increment(v: Int): Int -> v + 1.
sample_time(v: Int): Int -> Clock.unix_time_ns() + v.
@pure
pub read(value: Clean): Bool -> {operation}.
@test
pub verify(): Bool -> read(sample()).
"#
            ),
        )
        .unwrap()
    };
    write(&calls.map(|call| format!("{call} == 8")).join(" and "));
    let output = run(root, "test", true);
    assert!(output.contains("test verify ... ok"), "{output}");
    for call in calls {
        write(&format!(
            "{} == 8",
            call.replace("increment", "sample_time")
        ));
        let error = run(root, "check", false);
        assert!(
            error.contains("effectful") && error.contains("@pure"),
            "{error}"
        );
    }
}
