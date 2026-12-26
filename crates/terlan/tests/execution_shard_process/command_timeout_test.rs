//! A real shard in a separate process group must be gone when TimedOut
//! reaches the caller. Compile first so slow builds cannot satisfy the test.

use std::fs;
use std::path::Path;
use std::process::Command;

fn run(root: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .env_remove("TERLAN_RUN_STDIO")
        .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
        .env(
            "TERLAN_NATIVE_WORKER",
            env!("CARGO_BIN_EXE_terlan-native-worker"),
        )
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn command_timeout_reaps_sleeping_and_computing_execution_shards() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Worker.terls"),
        r#"import std.core.Option.{Some}.
import std.core.Result.{Ok}.
import std.io.File.
import std.system.Arguments.
import std.time.Clock.{monotonic_time_ns, sleep_ms}.

compute(deadline: Int): Bool ->
    if {
        monotonic_time_ns() >= deadline -> true;
        _ -> compute(deadline)
    }.

worker(): Bool ->
    when {
        Some(mode) <- Arguments.get(0);
        Ok(stat) <- File.read_text_bounded("/proc/self/stat", 4096);
        Ok(_) <- File.write_text(mode, stat)
    } else { _ -> false };
    let finished = if {
        mode == "sleep" -> sleep_ms(2500);
        _ -> compute(monotonic_time_ns() + 2500000000)
    };
    let _late = File.write_text("late", mode);
    finished.

assert(worker());
Unit.
"#,
    )
    .unwrap();
    fs::write(
        root.join("Owner.terls"),
        r#"import std.core.Option.{Some}.
import std.core.Result.{Err}.
import std.io.File.
import std.system.{Arguments, Environment, Process}.
import std.system.Process.{TimedOut}.

expires(): Bool ->
    when {
        Some(mode) <- Arguments.get(0);
        Some(runner) <- Environment.get("TERLAN_VM_RUNNER");
        Err(reason) <- Process.command(runner)
            .with_arguments(["run", "build/vm/script_Worker.tvm", "--script-eval", "--", mode])
            .with_timeout_ms(1000).run();
        true <- reason.code == TimedOut
    } else { _ -> false };
    File.exists(mode) and not File.exists("late").

assert(expires());
Unit.
"#,
    )
    .unwrap();
    run(root, &["build", "Worker.terls", "--out-dir", "build"]);
    for mode in ["sleep", "compute"] {
        run(root, &["run", "Owner.terls", "--", mode]);
        let marker = fs::read_to_string(root.join(mode)).unwrap();
        let pid: u32 = marker.split_whitespace().next().unwrap().parse().unwrap();
        let fields: Vec<_> = marker
            .rsplit_once(')')
            .unwrap()
            .1
            .split_whitespace()
            .collect();
        assert_eq!(
            fields[2].parse::<u32>().unwrap(),
            pid,
            "shard did not start its own process group"
        );
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "{mode} shard {pid} survived timeout"
        );
        assert!(!root.join("late").exists());
    }
}
