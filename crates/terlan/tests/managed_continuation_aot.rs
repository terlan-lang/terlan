//! Full-cycle managed continuation coverage for direct-AOT execution.

use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Builds one native image and executes every managed suspension graph shape.
#[test]
fn managed_values_survive_every_supported_suspension_graph() {
    let root = std::env::temp_dir().join(format!(
        "terlan-managed-continuation-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create managed continuation fixture root");
    let source = root.join("direct_aot.terl");
    let output_dir = root.join("build");
    fs::write(&source, include_str!("fixtures/direct_aot.terl"))
        .expect("write managed continuation fixture");

    let build = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .arg("build")
        .arg(&source)
        .arg("--target")
        .arg("terlan-vm")
        .arg("--out-dir")
        .arg(&output_dir)
        .output()
        .expect("start managed continuation build");
    assert!(
        build.status.success(),
        "managed continuation fixture did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    let image = output_dir.join("vm/direct_aot.tvm");
    for entry in [
        "managed_entry_resume",
        "managed_branch_left",
        "managed_branch_right",
        "managed_nested",
        "managed_repeated",
        "managed_tail",
        "managed_non_tail",
        "managed_non_tail_repeated",
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_terlan-vm"))
            .arg("run")
            .arg(&image)
            .arg("--entry")
            .arg(entry)
            .env_remove("TERLAN_NATIVE_WORKER")
            .output()
            .unwrap_or_else(|error| panic!("run {entry}: {error}"));
        assert!(
            run.status.success(),
            "managed suspension entry `{entry}` failed:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
    }

    fs::remove_dir_all(root).expect("remove managed continuation fixture root");
}

/// Evaluating the second tuple field suspends after the first field has
/// already been constructed. Its capture and the later recursive call
/// must both retain the checked Option layout.
#[test]
fn nested_option_prefix_survives_native_and_recursive_calls() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("input.txt"), "header:sample").unwrap();
    fs::write(root.join("Probe.terls"), r#"import std.core.Option.{None, Option, Some}.
import std.core.Result.{Ok}.
import std.core.String.
import std.core.Unit.
import std.io.Console.{eprintln}.
import std.io.File.
import std.crypto.Hash.
import std.system.Arguments.

walk(left: Int): Option[Int] ->
    let _progress = eprintln("tick");
    if { left == 0 -> Some(42); true -> walk(left - 1) }.

accept(value: Option[String], digest: String, prefix: Bool): Bool ->
    case value {
        None -> prefix and digest == "none";
        Some(payload) -> not prefix and payload == "sample" and digest == Hash.sha256("header:sample")
    }.

run(prefix: Bool): Bool ->
    when {
        Some({proof, digest}) <- if {
            prefix -> Some({None, "none"});
            true ->
                when {
                    Some(path) <- Arguments.get(0);
                    Ok(text) <- File.read_text_bounded(path, 40_000);
                    Some({title, body}) <- text.split_once(":");
                    true <- title == "header"
                } else { _ -> None };
                Some({Some(body), Hash.sha256(text)})
        };
        Some(answer) <- walk(2);
        true <- answer == 42
    } else { _ -> false };
    accept(proof, digest, prefix).

assert(run(Arguments.get(1) == Some("prefix")));
Unit.
"#).unwrap();
    for mode in ["prefix", "full"] {
        let run = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args(["run", "Probe.terls", "--", "input.txt", mode])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{mode}: {log}");
        assert_eq!(
            log.lines().filter(|line| *line == "tick").count(),
            3,
            "{log}"
        );
    }
}
