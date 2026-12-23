//! Exercise the real package verifier without a network or database dependency.
use std::fs;
use std::path::Path;
use std::process::Command;

fn run(root: &Path, command: &str, args: &[&str], success: bool) -> String {
    let output = Command::new(command)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("DATABASE_URL")
        .env_remove("TERLAN_DATABASE_URL")
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{args:?} {stderr}");
    if success {
        String::from_utf8(output.stdout).unwrap()
    } else {
        stderr.into_owned()
    }
}

#[test]
fn verified_queries_keep_their_standard_error_owner() {
    let dir = tempfile::tempdir().unwrap();
    let driver = dir.path().join("driver");
    let app = dir.path().join("app");
    for name in ["driver", "app"] {
        let path = dir.path().join(name);
        fs::create_dir_all(path.join("src").join(name)).unwrap();
        fs::write(
            path.join("terlan.toml"),
            format!(
                r#"[package]
name = "{name}"
namespace = "{name}"
version = "0.0.1"
[build]
source_roots = ["src"]
artifact = "library"
"#
            ),
        )
        .unwrap();
    }
    fs::write(
        driver.join("src/driver/Driver.terl"),
        "module driver.Driver.\npub tag(): Int -> 1.\n",
    )
    .unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/validation/fixtures/postgres-verifier.wasm"),
        driver.join("sql-verifier-v1.wasm"),
    )
    .unwrap();
    let git = |args: &[&str]| run(&driver, "git", args, true);
    git(&["init", "--quiet"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Terlan Tests",
        "-c",
        "user.email=tests@example.invalid",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "--quiet",
        "-m",
        "Local SQL verifier",
    ]);
    let rev = git(&["rev-parse", "HEAD"]);
    let manifest = app.join("terlan.toml");
    let package = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        format!(
            r#"{package}sql_verifier = "driver"
[dependencies]
driver = {{ git = "{}", rev = "{}" }}
"#,
            driver.display(),
            rev.trim()
        ),
    )
    .unwrap();
    let terlc = |args: &[&str], success| run(&app, env!("CARGO_BIN_EXE_terlc"), args, success);
    let path = "src/app/Selection.terl";
    let source = r#"module app.Selection.
import std.core.Error.
import std.core.Result.{Result, Ok, Err}.
import std.core.Option.{Option, Some, None}.
struct Row { id: Int }.
query(): Result[Option[Row], Error] -> sql[Row] { SELECT id FROM users LIMIT 1 }.
pub code(): Atom ->
    case sql[Row] { SELECT id FROM users LIMIT 1 } {
        Err(e) -> e.code;
        _ -> Atom["ok"]
    }.
"#;
    fs::write(app.join(path), source).unwrap();
    terlc(&["package", "fetch", "."], true);
    terlc(&["check", path], true);
    let core = terlc(&["emit-core", path], true);
    let core: serde_json::Value = serde_json::from_str(&core).unwrap();
    let functions = core["core"]["functions"].as_array().unwrap();
    let query = functions.iter().find(|f| f["name"] == "query").unwrap();
    let sql = &query["clauses"][0]["body"]["core_expr"]["SqlQuery"];
    assert_eq!(sql["cardinality"], "optional_one");
    let result = &sql["result_core_type"]["Apply"];
    assert_eq!(result["constructor"], "std.core.Result.Result");
    assert_eq!(result["args"][1]["Named"], "std.core.Error.Error");
    for invalid in [
        source.replace("Option[Row], Error", "Option[Row], String"),
        source.replace("import std.core.Error.\n", "").replace(
            "struct Row",
            "struct Error { code: Atom, message: String }.\nstruct Row",
        ),
    ] {
        fs::write(app.join(path), invalid).unwrap();
        let error = terlc(&["check", path], false);
        assert!(
            error.contains("std.core.Error") && error.contains("type_mismatch"),
            "{error}"
        );
    }
    // No other module may register Error's record layout incidentally.
    // Build the executable without executing its database operation.
    fs::remove_file(app.join(path)).unwrap();
    fs::write(
        app.join("src/app/Main.terl"),
        r#"module app.Main.
import std.core.Result.Err.
struct Row { id: Int }.
pub main(): Bool ->
    case sql[Row] { SELECT id FROM users LIMIT 1 } {
        Err(e) -> e.code == Atom["query_failed"];
        _ -> false
    }.
"#,
    )
    .unwrap();
    terlc(
        &["build", ".", "--target", "terlan-vm", "--out-dir", "out"],
        true,
    );
    assert!(app.join("out/vm/app_Main.tvm").is_file());
}
