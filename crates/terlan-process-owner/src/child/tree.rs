//! A single-job Linux subreaper. The parent owns a private socket until
//! cancellation or exit. The supervisor never shares waiters with the VM.

use super::{pipes, Inventory, OwnedChild};
use rustix::event::{poll, PollFd, PollFlags};
use rustix::io::Errno;
use rustix::process::{getppid, pidfd_open, Pid, PidfdFlags};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};

pub(super) struct Tree {
    pub(super) pid: u32,
    control: UnixStream,
    status: Option<ExitStatus>,
}

// OsString preserves non-UTF-8 command arguments. Only the requested program
// sees cwd and environment overrides, including dynamic loader settings.
type Launch = (
    OsString,
    Vec<OsString>,
    Option<OsString>,
    Vec<(OsString, Option<OsString>)>,
);

fn read_int(mut control: &UnixStream) -> io::Result<i32> {
    let mut bytes = [0; 4];
    control.read_exact(&mut bytes)?;
    Ok(i32::from_ne_bytes(bytes))
}

impl Tree {
    pub(super) fn launch(
        command: &mut Command,
        mut helper: Command,
        capture_stderr: bool,
    ) -> io::Result<OwnedChild> {
        let mut inventory = Inventory::begin(command)?;
        let (mut control, channel) = UnixStream::pair()?;
        let mut child = helper
            .stdin(Stdio::from(OwnedFd::from(channel)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        drop(helper);
        let launch = (
            command.get_program(),
            command.get_args().collect::<Vec<_>>(),
            command.get_current_dir().map(|dir| dir.as_os_str()),
            command.get_envs().collect::<Vec<_>>(),
        );
        let reply = (|| {
            pipes::send(&control, &mut child, capture_stderr)?;
            control.write_all(&serde_json::to_vec(&launch)?)?;
            let pid = read_int(&control)?;
            if pid <= 0 {
                return Err(io::Error::from_raw_os_error(-pid));
            }
            Ok(pid as u32)
        })();
        let pid = match reply {
            Ok(pid) => pid,
            Err(error) => {
                drop(control);
                child.wait()?;
                inventory.spawn_failed(&error)?;
                return Err(error);
            }
        };
        let mut owner = OwnedChild {
            child,
            inventory,
            finished: false,
            owns_group: false,
            tree: Some(Self {
                pid,
                control,
                status: None,
            }),
        };
        owner.inventory.spawned(pid)?;
        Ok(owner)
    }

    pub(super) fn wait(
        &mut self,
        child: &mut Child,
        cancel: bool,
    ) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status {
            return Ok(Some(status));
        }
        let exit = if cancel {
            let _ = self.control.shutdown(Shutdown::Write);
            child.wait()?
        } else if let Some(exit) = child.try_wait()? {
            exit
        } else {
            return Ok(None);
        };
        if !exit.success() {
            return Err(io::Error::other("command supervisor failed during cleanup"));
        }
        self.status = Some(ExitStatus::from_raw(read_int(&self.control)?));
        Ok(self.status)
    }
}

fn monitor(child: &mut Child, control: &UnixStream) -> io::Result<ExitStatus> {
    let pid =
        Pid::from_raw(child.id() as i32).ok_or_else(|| io::Error::other("invalid command PID"))?;
    let exit = pidfd_open(pid, PidfdFlags::empty())?;
    let mut fds = [
        PollFd::new(control, PollFlags::IN),
        PollFd::new(&exit, PollFlags::IN),
    ];
    loop {
        match poll(&mut fds, None) {
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => break,
        }
    }
    if !fds[0].revents().is_empty() {
        child.kill()?;
    }
    child.wait()
}

/// Run only in a freshly exec'd copy of the calling binary. Verify the
/// socket's kernel credentials before accepting any command or descriptors.
pub fn serve_command_tree() -> io::Result<()> {
    let mut control = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let parent = rustix::net::sockopt::socket_peercred(&control)?.pid;
    let caller = std::fs::metadata(format!("/proc/{}/exe", parent.as_raw_pid()))?;
    let current = std::fs::metadata("/proc/self/exe")?;
    if Some(parent) != getppid() || (caller.dev(), caller.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::other("invalid command supervisor caller"));
    }
    let owner = crate::Subreaper::establish()?;
    let [input, output, error] = pipes::receive(&control)?;
    let (program, args, dir, env) =
        serde_json::Deserializer::from_reader(io::BufReader::new(&control))
            .into_iter::<Launch>()
            .next()
            .ok_or_else(|| io::Error::other("missing launch"))??;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(input)
        .stdout(output)
        .stderr(error)
        .process_group(0);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    for (name, value) in env {
        if let Some(value) = value {
            command.env(name, value);
        } else {
            command.env_remove(name);
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return control.write_all(&(-error.raw_os_error().unwrap_or(22)).to_ne_bytes())
        }
    };
    drop(command);
    let status = control
        .write_all(&child.id().to_ne_bytes())
        .and_then(|()| monitor(&mut child, &control));
    owner.drain()?;
    control.write_all(&status?.into_raw().to_ne_bytes())
}
