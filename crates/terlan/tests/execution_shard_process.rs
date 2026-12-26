use std::process::Command;

#[test]
fn native_shard_abort_is_attributed_without_aborting_the_supervisor() {
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let crashed = Command::new(vm)
        .arg("--execution-shard-crash-probe")
        .output()
        .expect("launch shard crash probe");
    assert_eq!(crashed.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&crashed.stderr);
    assert!(
        diagnostic.contains("error[execution_shard.crash]"),
        "{diagnostic}"
    );

    let healthy = Command::new(vm)
        .arg("version")
        .output()
        .expect("launch VM after isolated crash");
    assert!(
        healthy.status.success(),
        "VM failed after isolated shard crash: {}",
        String::from_utf8_lossy(&healthy.stderr)
    );
}

#[test]
fn native_shard_memory_fault_is_attributed_without_killing_the_supervisor() {
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let crashed = Command::new(vm)
        .arg("--execution-shard-memory-fault-probe")
        .output()
        .expect("launch shard memory-fault probe");
    assert_eq!(crashed.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&crashed.stderr);
    assert!(
        diagnostic.contains("error[execution_shard.crash]"),
        "{diagnostic}"
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(diagnostic.contains("signal 11"), "{diagnostic}");

    let healthy = Command::new(vm)
        .arg("version")
        .output()
        .expect("launch VM after isolated memory fault");
    assert!(
        healthy.status.success(),
        "VM failed after isolated shard memory fault: {}",
        String::from_utf8_lossy(&healthy.stderr)
    );
}

#[test]
fn repeated_native_shard_crashes_exhaust_restart_budget_and_quarantine() {
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let quarantined = Command::new(vm)
        .arg("--execution-shard-restart-probe")
        .output()
        .expect("launch shard restart probe");
    assert_eq!(quarantined.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&quarantined.stderr);
    assert!(
        diagnostic.contains("lifecycle_phase=Quarantined"),
        "{diagnostic}"
    );

    let healthy = Command::new(vm)
        .arg("version")
        .output()
        .expect("launch VM after quarantining failed shard");
    assert!(healthy.status.success());
}

#[cfg(target_os = "linux")]
#[test]
fn terminating_a_run_reaps_the_shard_even_during_request_delivery() {
    use rustix::process::{kill_process, Pid, Signal};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let stub = dir.path().join("blocked-shard");
    let ready = dir.path().join("ready");
    // Simulate a shard that started a helper but has stopped reading stdin.
    // The helper inherits the output pipes, so joining both readers also
    // requires the supervisor to terminate the entire isolated group.
    fs::write(&stub, "#!/bin/sh\nsleep 30 &\necho $$ > \"$READY\"\nwait\n").unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
    let mut launcher = Command::new(env!("CARGO_BIN_EXE_terlan-vm"))
        .env("TERLAN_VM_RUNNER", &stub)
        .env("READY", &ready)
        .args(["run", "blocked.tvm", "--"])
        .args(std::iter::repeat_n("x".repeat(8192), 32))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let shard = loop {
        if let Some(pid) = fs::read_to_string(&ready)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "shard did not start");
        std::thread::sleep(Duration::from_millis(10));
    };
    kill_process(Pid::from_raw(launcher.id() as i32).unwrap(), Signal::TERM).unwrap();
    while launcher.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "launcher did not stop its helper"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = launcher.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("execution_shard.terminate"));
    assert!(!std::path::Path::new(&format!("/proc/{shard}")).exists());
}

#[test]
fn streaming_script_owns_stdin_and_stdout_across_shard_admission() {
    use crate::aot_fixture_directory::FixtureDirectory;
    use std::io::Write;
    use std::process::Stdio;

    let fixture = FixtureDirectory::new("streaming-shard");
    let root = fixture.path();
    let script = root.join("echo.terls");
    std::fs::write(
        &script,
        r#"import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import std.io.Console.{read_line, println}.

echo(): Bool ->
    case read_line(128) {
        Ok(Some(line)) -> let _printed = println(line); echo();
        Ok(None) -> true;
        Err(_) -> false
    }.

assert(echo());
Unit.
"#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .env("TERLAN_RUN_STDIO", "1")
        .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
        .arg("run")
        .arg(&script)
        .arg("--out-dir")
        .arg(root.join("build"))
        .arg("--cache-dir")
        .arg(root.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = b"first\nTVMSHRQ1\nlast\n";
    child.stdin.take().unwrap().write_all(input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, input);
}

#[test]
fn script_failure_preserves_console_output_and_exit_status() {
    use crate::aot_fixture_directory::FixtureDirectory;

    let fixture = FixtureDirectory::new("failed-script-output");
    let root = fixture.path();
    let script = root.join("diagnostic.terls");
    std::fs::write(
        &script,
        r#"import std.io.Console.{eprintln, println}.

check(): Bool ->
    let _one = println("first");
    let _two = eprintln("on stderr");
    let _three = println("last");
    false.

assert(check());
println("unreachable").
"#,
    )
    .unwrap();
    for streaming in ["0", "1"] {
        let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .env("TERLAN_RUN_STDIO", streaming)
            .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
            .arg("run")
            .arg(&script)
            .arg("--out-dir")
            .arg(root.join("build"))
            .arg("--cache-dir")
            .arg(root.join("cache"))
            .output()
            .unwrap();
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{diagnostic}");
        assert_eq!(result.stdout, b"first\nlast\n", "{diagnostic}");
        assert_eq!(diagnostic.matches("on stderr").count(), 1, "{diagnostic}");
        assert_eq!(
            diagnostic
                .matches("script.diagnostic:9:1: assertion failed: assert")
                .count(),
            1,
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("error[pure_native_failure]"),
            "{diagnostic}"
        );
    }
}

#[cfg(unix)]
#[test]
fn application_progress_reaches_parent_before_shard_exit_without_tracing() {
    use std::fs;
    use std::io::{BufRead, BufReader, Read};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    let stub = dir.path().join("progress-shard");
    // The real child handles the saved request and produces the protocol frame.
    // The wrapper cannot reach it until the parent acknowledges live progress.
    fs::write(
        &stub,
        r#"#!/bin/sh
set -eu
cat >request
printf 'progress TVMSHRS1\n' >&2
left=200
until test -f acknowledged; do
    test "$left" -gt 0 || exit 73
    left=$((left - 1))
    sleep 0.025
done
printf 'public output\n'
exec "$VM" "$@" <request
"#,
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).unwrap();
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let mut launcher = Command::new(vm)
        .env_remove("TERLAN_NATIVE_ACTOR_TRACE")
        .env("TERLAN_VM_RUNNER", &stub)
        .env("VM", vm)
        .current_dir(dir.path())
        .args(["run", "missing.tvm"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(launcher.stderr.take().unwrap());
    let mut diagnostic = String::new();
    stderr.read_line(&mut diagnostic).unwrap();
    assert_eq!(diagnostic, "progress TVMSHRS1\n");
    assert!(launcher.try_wait().unwrap().is_none());
    fs::write(dir.path().join("acknowledged"), []).unwrap();
    stderr.read_to_string(&mut diagnostic).unwrap();
    let result = launcher.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(1), "{diagnostic}");
    assert_eq!(result.stdout, b"public output\n", "{diagnostic}");
    assert_eq!(diagnostic.matches("progress TVMSHRS1").count(), 1);
    assert!(
        !diagnostic.contains("execution_shard.crash"),
        "{diagnostic}"
    );
}

#[test]
fn response_markers_in_stdout_and_the_script_result_remain_application_data() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("result.terls"),
        r#"import std.io.Console.{println}.

let _printed = println("before TVMSHRS1 TVMSHRS2");
"payload TVMSHRS1 TVMSHRS2 after".
"#,
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(dir.path())
        .env("TERLAN_RUN_STDIO", "0")
        .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
        .args([
            "run",
            "result.terls",
            "--out-dir",
            "build",
            "--cache-dir",
            "cache",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        result.stdout,
        b"before TVMSHRS1 TVMSHRS2\n\"payload TVMSHRS1 TVMSHRS2 after\"\n"
    );
}

#[test]
fn response_markers_in_an_image_path_preserve_the_original_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let vm = env!("CARGO_BIN_EXE_terlan-vm");
    let result = Command::new(vm)
        .current_dir(dir.path())
        .env("TERLAN_RUN_STDIO", "0")
        .env("TERLAN_VM_RUNNER", vm)
        .args(["run", "TVMSHRS1-TVMSHRS2.tvm"])
        .output()
        .unwrap();
    let diagnostic = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(1), "{diagnostic}");
    assert!(diagnostic.contains("error[tvm.image.read]"), "{diagnostic}");
    assert!(diagnostic.contains("TVMSHRS1-TVMSHRS2.tvm"), "{diagnostic}");
    assert!(!diagnostic.contains("lifecycle_phase="), "{diagnostic}");
    assert!(result.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn native_test_keeps_its_generation_across_toolchain_publication() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn script(path: &Path, body: &str) {
        fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    for mode in [
        "siblings",
        "explicit",
        "selector-switched",
        "symlinked-parent",
    ] {
        let compiler = Path::new(env!("CARGO_BIN_EXE_terlc"));
        let dir = tempfile::tempdir_in(compiler.parent().unwrap()).unwrap();
        let root = dir.path();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        // Model the instant after exec has selected the first compiler but
        // before that process can open any explicitly configured companions.
        let original = if matches!(mode, "selector-switched" | "symlinked-parent") {
            use std::os::unix::fs::symlink;
            let public = if mode == "symlinked-parent" {
                let public = root.join("public");
                symlink(&bin, &public).unwrap();
                public
            } else {
                bin.clone()
            };
            let store = public.join(".terlan-generations");
            let first = store.join("g.first");
            let second = store.join("g.second");
            fs::create_dir_all(&first).unwrap();
            fs::create_dir(&second).unwrap();
            fs::write(first.join("share-path"), b"/unused").unwrap();
            symlink(&second, store.join("current")).unwrap();
            for name in ["terlc", "terlan-vm", "terlan-native-worker"] {
                script(&second.join(name), "exit 97");
                symlink(store.join("current").join(name), bin.join(name)).unwrap();
            }
            first
        } else {
            bin.clone()
        };
        // Publishing a new generation must leave the shared compiler inode untouched.
        fs::copy(compiler, original.join("terlc")).unwrap();
        script(
            &original.join("terlan-vm"),
            r#"
"$(dirname "$0")/terlan-native-worker"
exec "$REAL_VM" "$@""#,
        );
        script(
            &original.join("terlan-native-worker"),
            r#"echo original >> "$ROOT/workers""#,
        );
        // Link is a deterministic barrier between tool selection and shard launch.
        // Remove all the old names before the first image becomes executable.
        script(
            &bin.join("linker"),
            r#"
echo "$0" >> "$ROOT/links"
if mkdir "$ROOT/switched" 2>/dev/null; then
    for name in terlc terlan-vm terlan-native-worker linker; do
        mv "$ROOT/next-$name" "$ROOT/bin/$name"
    done
fi
exec ld "$@""#,
        );
        for name in ["terlc", "terlan-vm", "terlan-native-worker", "linker"] {
            script(&root.join(format!("next-{name}")), "exit 96");
        }
        fs::write(
            root.join("RotationTest.terl"),
            r#"module probe.RotationTest.
@test
pub runs_after_publication(): Bool -> [41, 42].length() == 2.
"#,
        )
        .unwrap();
        let mut command = Command::new(original.join("terlc"));
        command
            .current_dir(root)
            .env("ROOT", root)
            .env("REAL_VM", env!("CARGO_BIN_EXE_terlan-vm"))
            .env("TERLAN_CACHE_DIR", root.join("cache"))
            .env("TERLAN_TEST_FORCE_RERUN", "1")
            .env("TERLAN_NATIVE_LINKER", bin.join("linker"))
            .env_remove("TERLAN_VM_RUNNER")
            .env_remove("TERLAN_NATIVE_WORKER");
        if mode != "siblings" {
            command
                .env("TERLAN_VM_RUNNER", bin.join("terlan-vm"))
                .env("TERLAN_NATIVE_WORKER", bin.join("terlan-native-worker"));
        }
        let result = command
            .args([
                "test",
                "RotationTest.terl",
                "--coverage",
                "--coverage-threshold",
                "100",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "mode={mode}\n{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(fs::read_to_string(root.join("workers"))
            .unwrap()
            .contains("original"));
        let links = fs::read_to_string(root.join("links")).unwrap();
        for link in links.lines() {
            assert!(
                !Path::new(link).exists(),
                "linker generation leaked: {link}"
            );
        }
        assert_eq!(
            Command::new(bin.join("terlc"))
                .arg("version")
                .status()
                .unwrap()
                .code(),
            Some(96)
        );
    }
}

#[test]
fn compiler_forwards_script_progress_before_success_and_failure() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;

    for (finish, code) in [("true", 0), ("false", 1)] {
        let dir = tempfile::tempdir().unwrap();
        // Cross the response frame limit with a scalar spanning the
        // read buffer boundary. The receiver checks one line at a time.
        let line = format!("{}🚀", "x".repeat(8189));
        let repeats = if code == 0 { 2049 } else { 0 };
        let script = r#"import std.core.Unit.
import std.io.Console.{eprintln, println}.
import std.io.File.{exists}.
import std.time.Clock.{sleep_ms}.

emit(left: Int): Unit ->
    if {
        left <= 0 -> eprintln("finished");
        _ -> let _sent = eprintln("LINE"); emit(left - 1)
    }.

acknowledged(left: Int): Bool ->
    if {
        exists("received") -> true;
        left <= 0 -> false;
        _ -> let _wait = sleep_ms(25); acknowledged(left - 1)
    }.

eprintln("started");
assert(acknowledged(400));
println("data");
emit(REPEATS);
assert(FINISH);
Unit.
"#;
        std::fs::write(
            dir.path().join("Progress.terls"),
            script
                .replace("FINISH", finish)
                .replace("LINE", &line)
                .replace("REPEATS", &repeats.to_string()),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .env_remove("TERLAN_RUN_STDIO")
            .env_remove("TERLAN_NATIVE_ACTOR_TRACE")
            .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
            .current_dir(dir.path())
            .args([
                "run",
                "Progress.terls",
                "--out-dir",
                "build",
                "--cache-dir",
                "cache",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The script cannot finish normally until its parent sees the first
        // line. A buffered launcher trips the script's bounded wait.
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut diagnostic = String::new();
        stderr.read_line(&mut diagnostic).unwrap();
        let live = child.try_wait().unwrap().is_none();
        std::fs::write(dir.path().join("received"), []).unwrap();
        let mut actual = String::new();
        let expected = format!("{line}\n");
        for index in 0..repeats {
            actual.clear();
            stderr.read_line(&mut actual).unwrap();
            assert!(actual == expected, "corrupt or missing diagnostic {index}");
        }
        stderr.read_to_string(&mut diagnostic).unwrap();
        let result = child.wait_with_output().unwrap();
        assert_eq!(result.status.code(), Some(code), "{diagnostic}");
        assert!(live, "{diagnostic}");
        if code == 0 {
            assert_eq!(diagnostic, "started\nfinished\n");
        }
        assert_eq!(result.stdout, b"data\n", "{diagnostic}");
        assert!(
            diagnostic.starts_with("started\nfinished\n"),
            "{diagnostic}"
        );
        assert_eq!(diagnostic.matches("started").count(), 1);
        assert_eq!(diagnostic.matches("finished").count(), 1);
        assert_eq!(
            diagnostic.contains("assertion failed"),
            code != 0,
            "{diagnostic}"
        );
    }
}

/// A concurrent suite hashes the shared tools, including their change time.
/// Force TMPDIR onto the same filesystem as the tools to exercise local copies.
#[cfg(unix)]
#[test]
fn command_publication_keeps_shared_tool_inodes_unchanged() {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let tools = [
        ("linker", "exec ld \"$@\""),
        (
            "terlan-vm",
            "\"$(dirname \"$0\")/terlan-native-worker\"\nexec \"$REAL_VM\" \"$@\"",
        ),
        ("terlan-native-worker", "echo worker >> \"$ROOT/used\""),
    ];
    let identities = || {
        tools.map(|(name, _)| {
            let metadata = fs::metadata(root.join(name)).unwrap();
            (
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
                metadata.nlink(),
            )
        })
    };
    for (name, body) in tools {
        let path = root.join(name);
        fs::write(&path, format!(
            "#!/bin/sh\nset -eu\nif [ \"$0\" -ef \"$ROOT/{name}\" ]; then echo '{name} shares its original inode' >&2; exit 97; fi\n{body}\n",
        )).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(
        root.join("IsolationTest.terl"),
        "module probe.IsolationTest.\n@test\npub works(): Bool -> [41, 42].length() == 2.\n",
    )
    .unwrap();
    let before = identities();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .env("ROOT", root)
        .env("TMPDIR", root)
        .env("REAL_VM", env!("CARGO_BIN_EXE_terlan-vm"))
        .env("TERLAN_CACHE_DIR", root.join("cache"))
        .env("TERLAN_VM_RUNNER", root.join("terlan-vm"))
        .env("TERLAN_NATIVE_WORKER", root.join("terlan-native-worker"))
        .env("TERLAN_NATIVE_LINKER", root.join("linker"))
        .args([
            "test",
            "IsolationTest.terl",
            "--coverage",
            "--coverage-threshold",
            "100",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(identities(), before);
    assert!(fs::read_to_string(root.join("used"))
        .unwrap()
        .contains("worker"));
}

#[test]
fn resume_budget_locates_the_fold_and_counts_only_uninterrupted_work() {
    let dir = tempfile::tempdir().unwrap();
    let run = |body: &str, limit: u32| {
        let source = format!(
            r#"import std.core.Unit.
import std.io.Console.{{eprintln, println}}.
import std.vm.Process.

struct State {{
    count: Int,
    sum: Int,
    prefixes: Int,
}}.

sum(stop: Int, state: State): State ->
    if {{
        state.count >= stop -> state;
        _ -> sum(stop, State(
            count = state.count + 1,
            sum = state.sum + state.count + 1,
            prefixes = state.prefixes + state.sum
        ))
    }}.

let initial = State(count = 0, sum = 0, prefixes = 0);
{body}
assert(total == State(count = 30000, sum = 450015000, prefixes = 4499999995000));
println("complete");
Unit.
"#
        );
        std::fs::write(dir.path().join("Fold.terls"), source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_terlc"))
            .env_remove("TERLAN_RUN_STDIO")
            .env_remove("TERLAN_NATIVE_ACTOR_TRACE")
            .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
            .env("TERLAN_VM_MAX_NATIVE_RESUMES", limit.to_string())
            .current_dir(dir.path())
            .args(["run", "Fold.terls"])
            .output()
            .unwrap()
    };
    let whole = "let total = sum(30000, initial);";
    for (prefix, reason) in [
        ("", "native entry"),
        ("eprintln(\"begin\");", "completed Capability"),
        ("Process.timer(1).sleep();", "completed Timer"),
    ] {
        let output = run(&format!("{prefix}\n{whole}"), 3);
        let report = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{report}");
        for fragment in [
            "error[pure_native_resume_budget]",
            "3 continuation resumes",
            "executing Yield",
            "script.Fold.sum/2",
            "Fold.terls",
            reason,
        ] {
            assert!(report.contains(fragment), "missing {fragment} in {report}");
        }
        assert!(output.stdout.is_empty());
    }
    let batches = |first: &str, second: &str| {
        format!(
            "let one = sum(10000, initial);\n{first};\n\
             let two = sum(20000, one);\n{second};\n\
             let total = sum(30000, two);"
        )
    };
    let published = batches(r#"eprintln("one")"#, r#"eprintln("two")"#);
    let timer = "Process.timer(1).sleep()";
    let silent = batches(timer, timer);
    let yielding = batches("Process.yield_now()", "Process.yield_now()");
    let output = run(&yielding, 3);
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(
        error.contains("error[pure_native_resume_budget]"),
        "{error}"
    );
    assert!(error.contains("native entry"), "{error}");
    assert!(output.stdout.is_empty());
    for (body, limit, diagnostics) in [
        (whole, 32, ""),
        (published.as_str(), 3, "one\ntwo\n"),
        (silent.as_str(), 3, ""),
    ] {
        let output = run(body, limit);
        let report = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{report}");
        assert_eq!(report, diagnostics);
        assert_eq!(output.stdout, b"complete\n");
    }
}

#[test]
fn a_closed_diagnostic_pipe_stops_the_producer_without_panicking() {
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    let script = r#"import std.core.Unit.
import std.io.Console.{eprintln}.
import std.io.File.{write_text}.
import std.time.Clock.{sleep_ms}.

eprintln("begin");
let _wait = sleep_ms(1500);
let _late = write_text("late", "producer kept running");
Unit.
"#;
    std::fs::write(dir.path().join("Sink.terls"), script).unwrap();
    let run = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_terlc"));
        command
            .current_dir(dir.path())
            .env_remove("TERLAN_RUN_STDIO")
            .env_remove("TERLAN_NATIVE_ACTOR_TRACE")
            .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm"))
            .args(["run", "Sink.terls"]);
        command
    };
    let late = dir.path().join("late");
    let completed = run().output().unwrap();
    assert!(
        completed.status.success(),
        "{}",
        String::from_utf8_lossy(&completed.stderr)
    );
    assert_eq!(completed.stderr, b"begin\n");
    std::fs::remove_file(&late).unwrap();

    let mut child = run().stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stderr.take());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(1));
    assert!(!late.exists());
}

#[cfg(target_os = "linux")]
#[path = "execution_shard_process/output_test.rs"]
mod output_test;

#[cfg(target_os = "linux")]
#[path = "execution_shard_process/command_timeout_test.rs"]
mod command_timeout_test;
