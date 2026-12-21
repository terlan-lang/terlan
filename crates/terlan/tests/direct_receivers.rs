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

#[test]
fn named_arguments_belong_to_the_selected_receiver_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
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
