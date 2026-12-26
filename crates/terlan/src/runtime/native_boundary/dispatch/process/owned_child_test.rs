//! Behavioral coverage of request-owned processes and inherited pipes.

use super::*;

fn request(script: &str) -> ProcessRequest {
    ProcessRequest {
        program: "/bin/sh".to_string(),
        arguments: vec!["-c".to_string(), script.to_string()],
        working_directory: None,
        environment: vec![],
        removed_environment: vec![],
        stdin: vec![],
        timeout: Duration::from_millis(150),
        output_limit: 4096,
    }
}

fn code(value: &NativeBoundaryValue) -> &str {
    let NativeBoundaryValue::Record { name, fields } = value else {
        panic!("result")
    };
    if name == "Ok" {
        return "ok";
    }
    let NativeBoundaryValue::Record { fields, .. } = &fields[0].1 else {
        panic!("error")
    };
    let NativeBoundaryValue::Atom(code) = field(fields, "code").unwrap() else {
        panic!("code")
    };
    code
}

#[test]
fn exited_leader_cannot_leave_descendants_holding_output_pipes() {
    let started = Instant::now();
    let result = execute(request("sleep 4 & printf complete; exit 7"), None).unwrap();
    assert_eq!(code(&result), "ok");
    assert!(started.elapsed() < Duration::from_secs(2));
    let NativeBoundaryValue::Record { fields, .. } = result else {
        panic!("result")
    };
    let NativeBoundaryValue::Record { fields, .. } = &fields[0].1 else {
        panic!("output")
    };
    assert_eq!(
        field(fields, "status").unwrap(),
        &NativeBoundaryValue::Int(7)
    );
    assert_eq!(
        field(fields, "stdout").unwrap(),
        &NativeBoundaryValue::Text("complete".into())
    );
}

#[test]
fn timeout_closes_descendant_pipes_and_blocked_input() {
    let mut command = request("sleep 4 & wait");
    command.stdin = vec![b'x'; MAX_STDIN_BYTES];
    let started = Instant::now();
    assert_eq!(code(&execute(command, None).unwrap()), "timed_out");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn internal_capture_preserves_non_utf8_and_nul_bytes() {
    let output = capture(
        request("printf '\\377\\000a'; printf '\\376\\000b' >&2"),
        None,
    )
    .unwrap();
    assert_eq!(output.stdout, vec![255, 0, b'a']);
    assert_eq!(output.stderr, vec![254, 0, b'b']);
}

#[test]
fn output_limit_terminates_the_group() {
    let mut command = request("sleep 4 & while :; do printf output; done");
    command.timeout = Duration::from_secs(3);
    let started = Instant::now();
    assert_eq!(
        code(&execute(command, None).unwrap()),
        "output_limit_exceeded"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn framed_exited_leader_cannot_leave_descendant_pipes() {
    let request = framed::FramedProcessRequest {
        command: request("sleep 4 & printf 'Content-Length: 2\\r\\n\\r\\nok'"),
        exchanges: vec![],
        length_header: "Content-Length".to_string(),
    };
    let started = Instant::now();
    let result = framed_execution::execute_length_framed(request, None).unwrap();
    assert_eq!(code(&result), "ok");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[cfg(target_os = "linux")]
#[test]
fn cleanup_terminates_a_live_descendant_not_just_its_pipes() {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "sleep 4 & echo $!; wait"])
        .stdout(Stdio::piped());
    let mut child = OwnedChild::spawn(command).unwrap();
    let mut reader = BufReader::new(child.take_stdout().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let pid: u32 = line.trim().parse().unwrap();
    child.finish().unwrap();
    let started = Instant::now();
    loop {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            // Linux can remove the task between opening and reading procfs.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) =>
            {
                break
            }
            Ok(stat)
                if stat
                    .rsplit_once(')')
                    .unwrap()
                    .1
                    .trim_start()
                    .starts_with('Z') =>
            {
                break
            }
            Ok(_) => {}
            Err(error) => panic!("inspect descendant: {error}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "descendant still running"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn cancellation_closes_descendant_pipes() {
    let cancellation = NativeBoundaryCancellationToken::new();
    let signal = cancellation.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        signal.cancel();
    });
    let started = Instant::now();
    let mut command = request("sleep 4 & wait");
    command.timeout = Duration::from_secs(3);
    let result = execute(command, Some(&cancellation)).unwrap();
    canceller.join().unwrap();
    assert_eq!(code(&result), "cancelled");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn framed_input_that_is_never_read_still_times_out() {
    let command = request("sleep 4 & wait");
    let request = framed::FramedProcessRequest {
        command,
        exchanges: vec![framed::FramedExchangeRequest {
            input: vec![b'x'; MAX_STDIN_BYTES],
            expected_frames: 1,
        }],
        length_header: "Content-Length".to_string(),
    };
    let started = Instant::now();
    let result = framed_execution::execute_length_framed(request, None).unwrap();
    assert_eq!(code(&result), "timed_out");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn unwinding_owner_reaps_child_without_killing_another_owner() {
    let mut other_command = Command::new("/bin/sh");
    other_command.args(["-c", "sleep 4"]);
    let mut other = OwnedChild::spawn(other_command).unwrap();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "sleep 4"]);
    let child = OwnedChild::spawn(command).unwrap();
    let pid = rustix::process::Pid::from_raw(child.id() as i32).unwrap();
    let result = std::panic::catch_unwind(move || {
        let _owner = child;
        panic!("injected owner panic");
    });
    assert!(result.is_err());
    assert_eq!(
        rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG).unwrap_err(),
        rustix::io::Errno::CHILD
    );
    assert!(other.try_wait().unwrap().is_none());
    other.finish().unwrap();
}

#[cfg(target_os = "linux")]
pub(super) mod detached {
    use super::*;
    use std::path::Path;

    pub(in super::super) fn start(dir: &Path, script: &str) -> ProcessRequest {
        let mut job = request(&format!(
            "setsid /bin/sh -c 'echo $$ > worker; exec sleep 8' & while [ ! -s worker ]; do sleep 0.01; done; {script}"
        ));
        job.working_directory = Some(dir.to_string_lossy().into_owned());
        job.timeout = Duration::from_secs(5);
        job
    }

    pub(in super::super) fn worker(dir: &Path) -> u32 {
        let started = Instant::now();
        loop {
            if let Some(pid) = std::fs::read_to_string(dir.join("worker"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
            {
                return pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "worker never started"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(in super::super) fn reaped(pid: u32) {
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "unreaped worker {pid}"
        );
    }

    #[test]
    fn cancellation_reaps_a_new_session_before_returning_and_preserves_a_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut sibling =
            spawn_request(&mut configured_command(&start(other.path(), "wait")), true).unwrap();
        let active = worker(other.path());
        let cancellation = NativeBoundaryCancellationToken::new();
        std::thread::scope(|scope| {
            let job =
                scope.spawn(|| execute(start(dir.path(), "wait"), Some(&cancellation)).unwrap());
            let pid = worker(dir.path());
            cancellation.cancel();
            assert_eq!(code(&job.join().unwrap()), "cancelled");
            reaped(pid);
        });
        assert!(sibling.try_wait().unwrap().is_none());
        assert!(Path::new(&format!("/proc/{active}")).exists());
        sibling.finish().unwrap();
        reaped(active);
    }

    #[test]
    fn exit_and_output_limit_drain_detached_workers_and_inherited_pipes() {
        for (script, expected) in [
            ("exit 7", "ok"),
            ("while :; do echo overflow; done", "output_limit_exceeded"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let result = execute(start(dir.path(), script), None).unwrap();
            assert_eq!(code(&result), expected);
            reaped(worker(dir.path()));
        }
    }

    #[test]
    fn stream_close_and_actor_exit_wait_for_detached_workers() {
        use crate::terlan_native_boundary::resource::{ResourceStore, ResourceValue};
        for actor_exit in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let stream =
                stream::start(start(dir.path(), "while :; do echo data; done"), 1).unwrap();
            let mut store = ResourceStore::new();
            let handle = store
                .insert_for_owner(7, ResourceValue::ProcessStream(stream))
                .unwrap();
            let pid = worker(dir.path());
            assert_eq!(store.dispose_owner(8), 0);
            if actor_exit {
                assert_eq!(store.dispose_owner(7), 1);
            } else {
                let close = NativeBoundaryValue::Record {
                    name: "StreamAction".into(),
                    fields: vec![
                        ("id".into(), NativeBoundaryValue::Int(handle.id as i64)),
                        (
                            "generation".into(),
                            NativeBoundaryValue::Int(handle.generation as i64),
                        ),
                        ("close".into(), NativeBoundaryValue::Bool(true)),
                    ],
                };
                let result = stream::dispatch(
                    &mut store,
                    7,
                    "std.system.process.read_stream",
                    &[close],
                    None,
                )
                .unwrap();
                assert_eq!(code(&result), "ok");
            }
            reaped(pid);
        }
    }
}
