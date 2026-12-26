//! Only VM process capabilities run through this boundary. Compiler tools
//! retain their exact Command builders, including cleared environments.
use super::{Command, OwnedChild};

pub(super) fn spawn_request(
    command: &mut Command,
    capture_stderr: bool,
) -> std::io::Result<OwnedChild> {
    #[cfg(target_os = "linux")]
    {
        OwnedChild::spawn_tree(command, supervisor(), capture_stderr)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = capture_stderr;
        OwnedChild::spawn_command(command)
    }
}

#[cfg(all(not(test), target_os = "linux"))]
fn supervisor() -> Command {
    let mut helper = Command::new("/proc/self/exe");
    helper.arg("--terlan-process-owner");
    helper
}

// libtest owns main. Select only this entry in a private copy of the test
// executable so the supervisor never shares children with other tests.
#[cfg(all(test, target_os = "linux"))]
fn supervisor() -> Command {
    use std::os::unix::process::CommandExt;
    let mut helper = Command::new("/proc/self/exe");
    let (_, module) = module_path!().split_once("::").unwrap();
    helper
        .arg0("terlan-test-command-owner")
        .arg("--exact")
        .arg(format!("{module}::command_tree_entry"));
    helper
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn command_tree_entry() {
    if std::env::args_os().next().unwrap() == "terlan-test-command-owner" {
        terlan_process_owner::serve_command_tree().unwrap();
    } else {
        // An ordinary invocation with no private control socket must fail.
        let result = supervisor()
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(!result.status.success());
    }
}
