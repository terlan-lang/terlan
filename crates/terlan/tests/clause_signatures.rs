//! Preserve inferred contracts from the source parser through imported native calls.
use std::fs;
use std::path::Path;
use std::process::Command;

fn run(root: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args(["--cache-dir", "cache"])
        .args(args)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{args:?} {errors}");
    if success {
        String::from_utf8(output.stdout).unwrap()
    } else {
        errors.into_owned()
    }
}

fn provider_project(root: &Path) -> std::path::PathBuf {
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
fn inferred_contracts_survive_formatting_exports_and_native_specialization() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    provider_project(root);
    let provider = "src/provider/Label.terl";
    fs::write(
        root.join(provider),
        r#"module provider.Label.
pub label(0) -> "zero"; label(_) -> "other".
pub identity(value) -> value.
"#,
    )
    .unwrap();
    let caller = "src/provider/LabelTest.terl";
    fs::write(
        root.join(caller),
        r#"/** Call the inferred exports. */
module provider.LabelTest.
import provider.Label.
@test
pub inferred_calls(): Bool ->
    Label.label(0) == "zero" and Label.label(7) == "other"
        and Label.identity(41) == 41 and Label.identity("value") == "value".
"#,
    )
    .unwrap();
    for formatted in [false, true] {
        if formatted {
            run(root, &["fmt", "--write", provider], true);
            run(root, &["fmt", "--check", provider], true);
            run(root, &["fmt", "--write", caller], true);
            run(root, &["fmt", "--check", caller], true);
            let source = fs::read_to_string(root.join(caller)).unwrap();
            assert!(source.starts_with(
                "import provider.Label.\n\n/**\n * Call the inferred exports.\n */\nmodule provider.LabelTest.\n"
            ), "{source}");
            assert!(!fs::read_to_string(root.join(provider))
                .unwrap()
                .contains("Dynamic"));
        }
        let output = run(root, &["emit-core", provider], true);
        let report: serde_json::Value = serde_json::from_str(&output).unwrap();
        let interface = report["interface_source"].as_str().unwrap();
        assert!(!interface.contains("Dynamic"), "{interface}");
        let functions = report["core"]["functions"].as_array().unwrap();
        let label = functions.iter().find(|f| f["name"] == "label").unwrap();
        assert_eq!(label["params"][0]["ty"], "Int");
        assert_eq!(label["return_type"], "String");
        let identity = functions.iter().find(|f| f["name"] == "identity").unwrap();
        let generic = identity["generic_params"].as_array().unwrap();
        assert_eq!(generic.len(), 1);
        assert_eq!(identity["params"][0]["ty"], generic[0]);
        assert_eq!(identity["return_type"], generic[0]);
        let result = run(root, &["test", caller], true);
        assert!(result.contains("test inferred_calls ... ok"), "{result}");
    }
    for body in [
        "pub bad(): String -> Label.label(true).",
        "pub bad(): Int -> Label.label(0).",
        "pub bad(): String -> Label.identity(1).",
    ] {
        fs::write(
            root.join(caller),
            format!("module provider.LabelTest.\nimport provider.Label.\n{body}\n"),
        )
        .unwrap();
        let error = run(root, &["check", "src"], false);
        assert!(error.contains("type_mismatch"), "{body} {error}");
    }
}

#[test]
fn missing_evidence_never_publishes_dynamic() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for body in [
        r#"pub choose(0) -> "zero"; choose(_) -> 77."#,
        "pub choose(x) -> choose(x).",
        "pub make[T](): List[T] -> []. pub choose() -> make().",
        "pub erased(x: Dynamic): Dynamic -> x. pub choose(x) -> erased(x).",
    ] {
        fs::write(
            root.join("sample.terl"),
            format!("module sample.\n{body}\n"),
        )
        .unwrap();
        let error = run(root, &["check", "sample.terl"], false);
        assert!(error.contains("declare a typed header"), "{body} {error}");
        assert_eq!(error.matches("error[").count(), 1, "{error}");
    }
    fs::write(
        root.join("sample.terl"),
        "module sample.\npub empty() -> [].\n",
    )
    .unwrap();
    let output = run(root, &["emit-core", "sample.terl"], true);
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["core"]["functions"][0]["return_type"], "List[Never]");
    fs::write(
        root.join("sample.terl"),
        "module sample.\npub choose(x: Dynamic): Dynamic -> x.\n",
    )
    .unwrap();
    run(root, &["fmt", "--write", "sample.terl"], true);
    let output = run(root, &["emit-core", "sample.terl"], true);
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    let declared = &report["core"]["functions"][0];
    assert_eq!(declared["params"][0]["ty"], "Dynamic");
    assert_eq!(declared["return_type"], "Dynamic");
}

#[test]
fn imported_defaults_and_field_order_follow_the_selected_provider() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Layout.terl"),
        r#"module provider.Layout.
pub struct Pair[T] { first: T, second: String }.
pub number(a: Int = 1, b: Int = 2, c: Int = 3): Int -> a * 100 + b * 10 + c.
"#,
    )
    .unwrap();
    fs::write(
        src.join("Other.terl"),
        r#"module provider.Other.
pub number(c: Int = 4, a: Int = 5, b: Int = 6): Int -> a * 100 + b * 10 + c.
"#,
    )
    .unwrap();
    fs::write(
        src.join("ParamsTest.terl"),
        r#"module provider.ParamsTest.
import provider.Layout.{Pair, number}.
import provider.Other.
local(value: Int, extra: Int = 1): Int -> value + extra.
@test
pub arguments(): Bool ->
    let pair = Pair[Int](second = "two", first = local(number(c = 9)));
    pair.first == 130 and pair.second == "two"
        and Other.number(c = 9) == 569 and number() == 123 and Other.number() == 564.
"#,
    )
    .unwrap();
    let output = run(root, &["test", "src/provider/ParamsTest.terl"], true);
    assert!(output.contains("test arguments ... ok"), "{output}");
}
