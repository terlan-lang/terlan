//! A project check must validate the implementation behind an imported signature.

use std::{fs, process::Command};

#[test]
fn script_checks_revalidate_imported_bodies_before_reporting_success() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = root.join("src/example");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "ticket"
namespace = "example"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "terlan-vm"
"#,
    )
    .unwrap();
    fs::write(
        src.join("Owner.terl"),
        r#"module example.Owner.
pub struct Ticket { id: Int, }.
pub constructor Ticket {
    (id: Int): Ticket -> Ticket { id: id }
}.
"#,
    )
    .unwrap();
    let set_body = |body: &str| {
        fs::write(src.join("Consumer.terl"), format!(
            "module example.Consumer.\nimport example.Owner.{{Ticket}}.\npub issue(): Ticket -> {body}.\n"
        )).unwrap();
    };
    fs::write(
        src.join("Desk.terl"),
        r#"module example.Desk.
import example.Consumer.{issue}.
import example.Owner.{Ticket}.
pub ready(): Bool -> issue() == Ticket(3).
"#,
    )
    .unwrap();
    fs::write(
        root.join("Check.terls"),
        "import example.Desk.{ready}.\nimport std.core.Unit.\nassert(ready());\nUnit.\n",
    )
    .unwrap();
    let invoke = |args: &[&str], expected: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args(args)
            .arg("--cache-dir")
            .arg(root.join("cache"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(expected), "{args:?}: {stderr}");
        if expected != 0 {
            assert!(
                stderr.contains("Consumer.terl:3:")
                    && stderr.contains("cannot raw-construct imported struct example.Owner.Ticket"),
                "{args:?}: {stderr}"
            );
        }
    };
    set_body("Ticket(3)");
    invoke(&["check", "Check.terls"], 0);
    invoke(&["run", "Check.terls"], 0);

    // Keep every public signature and the already checked script unchanged.
    set_body("Ticket {id: 3}");
    invoke(&["check", "Check.terls"], 1);
    invoke(&["check", "src/example/Desk.terl"], 1);
    invoke(
        &[
            "check",
            "Check.terls",
            "--emit-phase-manifest",
            "report.json",
        ],
        1,
    );
    assert!(fs::read_to_string(root.join("report.json"))
        .unwrap()
        .contains("Consumer.terl"));
    invoke(&["check", "src"], 1);
    invoke(&["run", "Check.terls"], 1);

    set_body("Ticket(3)");
    fs::write(
        src.join("Unused.terl"),
        "module example.Unused.\npub invalid(): Int -> missing().\n",
    )
    .unwrap();
    invoke(
        &[
            "check",
            "Check.terls",
            "--emit-phase-manifest",
            "report.json",
        ],
        0,
    );
    assert!(fs::read_to_string(root.join("report.json"))
        .unwrap()
        .contains("Check.terls"));
    invoke(
        &[
            "check",
            "Check.terls",
            "src/example/Desk.terl",
            "--emit-phase-manifest",
            "phases",
        ],
        0,
    );
    let phases = root.join("phases");
    assert!(phases.join("Check.phase-manifest.json").is_file());
    assert!(phases.join("example.Desk.phase-manifest.json").is_file());
    assert_eq!(fs::read_dir(phases).unwrap().count(), 2);
}

#[test]
fn explicit_report_records_parse_failures_before_project_checking() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"broken\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("Broken.terls"),
        "import std.core.Unit.\nlet = bad;\nUnit.\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args([
            "check",
            "Broken.terls",
            "--emit-phase-manifest",
            "report.json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    let phases = report["phases"].as_array().unwrap();
    let phase = |name: &str| phases.iter().find(|p| p["name"] == name).unwrap();
    assert_eq!(phase("parse")["status"], "error");
    assert_eq!(phase("parse")["diagnostics"][0]["code"], "parse_error");
    assert_eq!(phase("core")["status"], "skipped");
}
