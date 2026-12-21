//! Compile with Terlan, deploy one native file, and execute without build inputs.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use terlan_process_owner::{OwnedChild, ProcessControl};

const CLI: &str = r#"module app.Main.
import std.core.Option.{None, Some}.
import std.io.Console.
import std.system.Arguments.
pub main(): Unit -> Console.println(case Arguments.get(0) {
    Some(value) -> value;
    None -> "single executable"
}).
"#;

const COMBINED: &str = r#"module app.Main.
import std.io.Console.
import std.system.Arguments.
import std.core.Option.{Some, None}.
pub type ExitStatus = {Atom["exit_status"], code: Int}.
pub main(): ExitStatus ->
    let printed = Console.println("42");
    case Arguments.get(0) {
        Some("probe") -> ExitStatus(17);
        _ -> ExitStatus(2)
    }.
"#;

const SERVICE: &str = r#"module app.Web.
import std.http.{Request, Response, Router}.
import std.http.{Request, Response, Router}.
pub health(_request: Request): Response -> Response.text("single executable service", 200).
pub router(): Router -> Router().get("/health", health).
"#;

fn capture(command: &mut Command) -> String {
    capture_with_timeout(command, Duration::from_secs(15))
}

fn capture_with_timeout(command: &mut Command, timeout: Duration) -> String {
    let output = ProcessControl::new(timeout)
        .capture_stdout(command, 1024 * 1024, |_| Ok(()))
        .unwrap_or_else(|cause| {
            panic!(
                "command exceeded its {}s budget or failed: {cause:?}",
                timeout.as_secs()
            )
        });
    String::from_utf8(output).unwrap()
}

fn build_and_relocate(root: &Path, module: &str, source: &str) -> PathBuf {
    build_and_relocate_with_legacy(root, module, source, false)
}

fn build_and_relocate_with_legacy(
    root: &Path,
    module: &str,
    source: &str,
    legacy: bool,
) -> PathBuf {
    let project = root.join("project");
    let output = root.join("build");
    fs::create_dir_all(project.join("src/app")).unwrap();
    fs::write(project.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.1\"\n[build]\nsource_roots = [\"src\"]\nartifact = \"terlan-vm\"\n").unwrap();
    fs::write(project.join(format!("src/app/{module}.terl")), source).unwrap();
    if source == COMBINED {
        fs::write(project.join("src/app/Web.terl"), SERVICE).unwrap();
    }
    if module == "Web" || source == COMBINED {
        fs::create_dir_all(project.join("assets")).unwrap();
        fs::write(project.join("assets/site.txt"), b"embedded static asset").unwrap();
        let mut manifest = fs::OpenOptions::new()
            .append(true)
            .open(project.join("terlan.toml"))
            .unwrap();
        manifest.write_all(b"\n[web.assets]\ndirectory = \"assets\"\npublic_path = \"/assets\"\ninline_limit = 0\n").unwrap();
    }
    if legacy {
        fs::create_dir_all(output.join("bin")).unwrap();
        fs::create_dir_all(output.join("vm")).unwrap();
        let executable = format!("bin/app{}", if cfg!(windows) { ".cmd" } else { "" });
        let runtime = format!("bin/terlan-vm{}", std::env::consts::EXE_SUFFIX);
        let worker = format!("bin/terlan-native-worker{}", std::env::consts::EXE_SUFFIX);
        for path in [&executable, &runtime, &worker, "vm/app_Main.tvm"] {
            fs::write(output.join(path), b"old bundle member").unwrap();
        }
        fs::write(output.join("keep.txt"), b"unrelated build notes").unwrap();
        fs::write(output.join("terlan-package-build.json"), serde_json::to_vec(&serde_json::json!({
            "schema": "terlan-package-build-v1", "target": "terlan-vm", "artifact": "terlan-vm",
            "package": {"name": "app"}, "executable": {
                "path": executable, "runtime": runtime, "native_worker": worker, "image": "vm/app_Main.tvm"
            }
        })).unwrap()).unwrap();
    }
    // Cold HTTP compilation has a larger source closure than CLI startup.
    // Keep its deadline separate from the deployed application's execution.
    capture_with_timeout(
        Command::new(env!("CARGO_BIN_EXE_terlc"))
            .arg("build")
            .arg(&project)
            .arg("--out-dir")
            .arg(&output)
            .env("TERLAN_VM_RUNNER", env!("CARGO_BIN_EXE_terlan-vm")),
        Duration::from_secs(180),
    );
    assert!(
        !output.join("vm").exists(),
        "application images belong in the compiler cache"
    );
    assert!(
        !output.join("web").exists(),
        "service resources belong in the compiler cache"
    );
    assert_eq!(fs::read_dir(output.join("bin")).unwrap().count(), 1);
    if legacy {
        assert_eq!(
            fs::read(output.join("keep.txt")).unwrap(),
            b"unrelated build notes"
        );
    }
    let name = format!("app{}", std::env::consts::EXE_SUFFIX);
    let deployed = root.join(format!(
        "renamed application{}",
        std::env::consts::EXE_SUFFIX
    ));
    fs::copy(output.join("bin").join(name), &deployed).unwrap();
    fs::remove_dir_all(project).unwrap();
    fs::remove_dir_all(output).unwrap();
    deployed
}

#[test]
fn rebuilding_a_legacy_bundle_removes_only_its_recorded_members() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate_with_legacy(root.path(), "Main", CLI, true);
    assert_eq!(
        capture(&mut Command::new(executable)),
        "single executable\n"
    );
}

#[test]
fn copied_application_runs_without_project_runtime_siblings_or_build_tree() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate(root.path(), "Main", CLI);
    for argument in ["hello 🌍", "--help", "run", "two words"] {
        let output = capture(
            Command::new(&executable)
                .arg(argument)
                .current_dir(root.path())
                .env("PATH", root.path().join("no-tools"))
                .env_remove("TERLAN_VM_RUNNER")
                .env_remove("TERLAN_NATIVE_WORKER"),
        );
        assert_eq!(output, format!("{argument}\n"));
    }
    assert_eq!(
        capture(
            Command::new(&executable)
                .env("TERLAN_INTERNAL_EXECUTABLE_ROLE", "native-worker")
                .arg("--version")
        ),
        format!("terlan-native-worker {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        fs::read_dir(root.path()).unwrap().count(),
        1,
        "startup must not unpack beside the application"
    );
}

#[cfg(target_os = "linux")]
fn sandbox(executable: &Path) -> Command {
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .args([
            "--unshare-user",
            "--unshare-pid",
            "--die-with-parent",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind",
            "/bin",
            "/bin",
            "--ro-bind",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/app",
            "--ro-bind",
        ])
        .arg(executable)
        .args([
            "/app/program",
            "--chdir",
            "/tmp",
            "--clearenv",
            "--setenv",
            "PATH",
            "/unavailable",
            "--setenv",
            "LANG",
            "C.UTF-8",
        ]);
    command
}

#[cfg(target_os = "linux")]
#[test]
fn compiled_application_executes_with_compiler_and_stdlib_hidden() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate(root.path(), "Main", CLI);
    assert_eq!(
        capture(sandbox(&executable).args(["--unshare-net", "/app/program", "no build inputs"])),
        "no build inputs\n"
    );
}

#[test]
fn combined_executable_keeps_command_status_separate_from_stdout_and_serves_by_default() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate(root.path(), "Main", COMBINED);
    for (argument, code) in [("probe", 17), ("missing", 2)] {
        let output = Command::new(&executable)
            .arg(argument)
            .current_dir(root.path())
            .env_clear()
            .env("PATH", root.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(output.stdout, b"42\n");
    }
    assert_deployed_service(root.path(), &executable);
}

#[cfg(unix)]
#[test]
fn development_supervisor_owns_dependencies_across_runtime_handoff() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let web = root.join("web");
    fs::create_dir(&web).unwrap();
    fs::write(web.join("index.html"), "ready").unwrap();
    fs::write(
        web.join("manifest.json"),
        r#"{
        "schema":"terlan-web-build-v1", "target_profile":"js.browser",
        "source_js_manifest":"../js/manifest.json", "index":"index.html",
        "handlers":[], "assets":[]
    }"#,
    )
    .unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"serve_demo\"\nversion = \"0.0.1\"\n",
    )
    .unwrap();
    fs::write(
        root.join("docker-compose.yml"),
        r#"services:
  postgres:
    image: postgres:16-alpine
    environment:
      POSTGRES_USER: terlan
      POSTGRES_PASSWORD: terlan
      POSTGRES_DB: terlan_dev
    ports: ["127.0.0.1:5432:5432"]
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U terlan -d terlan_dev"]
      interval: 1s
      timeout: 5s
      retries: 30
"#,
    )
    .unwrap();

    let events = root.join("events");
    let script = |name: &str, body: &str| {
        let path = root.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    script(
        "docker",
        r#"echo "$4" >> "$EVENTS"
if [ "$4" = ps ] && [ "$EXTERNAL" = yes ]; then echo existing; fi"#,
    );
    let runner = script("runner", r#"echo runtime >> "$EVENTS""#);
    for (external, check, expected) in [
        ("no", true, "runtime\n"),
        ("no", false, "ps\nup\nruntime\nrm\n"),
        ("yes", false, "ps\nup\nruntime\n"),
    ] {
        fs::write(&events, "").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_terlc"));
        command
            .arg("serve")
            .arg(&web)
            .current_dir(root)
            .env_remove("TERLAN_SERVE_COMPILER_DAEMON")
            .env_remove("TERLAN_SERVE_RUNTIME_ONLY")
            .env("TERLAN_SERVE_RUNTIME_BIN", &runner)
            .env("EVENTS", &events)
            .env("EXTERNAL", external)
            .env("PATH", root);
        if check {
            command.arg("--check");
        }
        capture(&mut command);
        assert_eq!(fs::read_to_string(&events).unwrap(), expected);
    }
}

/// The VM is also the prefix of every deployed executable. Exercise the
/// actual linked runner even when Cargo enabled compiler features for tests.
#[test]
fn application_runtime_excludes_development_dependency_management() {
    let runtime = fs::read(env!("CARGO_BIN_EXE_terlan-vm")).unwrap();
    let prefix = b"dev_dependency.";
    assert!(
        !runtime.windows(prefix.len()).any(|window| window == prefix),
        "development dependency diagnostics linked into the application runtime"
    );
}

#[test]
fn compiled_service_serves_after_only_its_executable_is_deployed() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate(root.path(), "Web", SERVICE);
    assert_deployed_service(root.path(), &executable);
}

fn assert_deployed_service(root: &Path, executable: &Path) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let log_path = root.join("server.log");
    let log = fs::File::create(&log_path).unwrap();
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = sandbox(executable);
        command.args([
            "--setenv",
            "TERLAN_SERVE_COMPILER_DAEMON",
            "1",
            "--setenv",
            "PORT",
            &address.port().to_string(),
            "/app/program",
        ]);
        command
    };
    #[cfg(not(target_os = "linux"))]
    let mut command = {
        let mut command = Command::new(executable);
        command
            .env("TERLAN_SERVE_COMPILER_DAEMON", "1")
            .env("PORT", address.port().to_string())
            .env_remove("TERLAN_SERVE_PORT");
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    let mut server = OwnedChild::spawn(command).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut stream = loop {
        assert!(
            server.try_wait().unwrap().is_none(),
            "service exited: {}",
            fs::read_to_string(&log_path).unwrap()
        );
        if let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(100)) {
            break stream;
        }
        assert!(
            Instant::now() < deadline,
            "service failed to start: {}",
            fs::read_to_string(&log_path).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.ends_with("single executable service"),
        "{response}"
    );
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(b"GET /assets/site.txt HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut asset = String::new();
    stream.read_to_string(&mut asset).unwrap();
    assert!(asset.starts_with("HTTP/1.1 200"), "{asset}");
    assert!(asset.contains("embedded static asset"), "{asset}");
}

/// A successful numeric return is data. Only a tagged status controls the shell.
#[test]
fn cli_prints_nested_arguments_without_using_integer_results_as_status() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate(
        root.path(),
        "Main",
        r#"module app.Main.
import std.core.Option.{Some}.
import std.system.Arguments.
import std.io.Console.{println}.
pub main(): Int ->
    let _line = println(Arguments.count().to_string());
    let _arg = println(case Arguments.get(0) { Some(value) -> value; _ -> "none" });
    case {Arguments.count(), Arguments.get(0)} {
        {1, Some("valid")} -> 0;
        {0, _} -> 2;
        _ -> 3
    }.
"#,
    );
    for (arguments, expected) in [
        (vec![], "0\nnone\n"),
        (vec!["valid"], "1\nvalid\n"),
        (vec!["other"], "1\nother\n"),
    ] {
        let output = ProcessControl::new(Duration::from_secs(15))
            .capture_output_result(Command::new(&executable).args(arguments), 4096, |_| Ok(()))
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(output.stdout, expected.as_bytes());
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

#[test]
fn cli_honors_explicit_status_without_printing_it_or_truncating_it() {
    let root = tempfile::tempdir().unwrap();
    let executable = build_and_relocate(
        root.path(),
        "Main",
        r#"module app.Main.
import std.core.Option.{Some}.
import std.system.Arguments.
import std.io.Console.{println}.
pub type ExitStatus = {Atom["exit_status"], code: Int}.
pub main(): ExitStatus ->
    let _line = println("42");
    case Arguments.get(0) {
        Some("zero") -> ExitStatus(0);
        Some("last") -> ExitStatus(255);
        Some("negative") -> ExitStatus(-1);
        Some("large") -> ExitStatus(256);
        _ -> ExitStatus(17)
    }.
"#,
    );
    for (arg, expected) in [
        ("zero", Some(0)),
        ("other", Some(17)),
        ("last", Some(255)),
        ("negative", None),
        ("large", None),
    ] {
        let output = ProcessControl::new(Duration::from_secs(15))
            .capture_output_result(Command::new(&executable).arg(arg), 4096, |_| Ok(()))
            .unwrap();
        if let Some(code) = expected {
            assert_eq!(output.status.code(), Some(code), "{output:?}");
            assert_eq!(output.stdout, b"42\n");
            assert!(output.stderr.is_empty(), "{output:?}");
        } else {
            assert!(!output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("application exit status outside 0..255"),
                "{output:?}"
            );
        }
    }
}
