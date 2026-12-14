//! The supervisor stays single-threaded and has no unrelated children.

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::io::Errno;
use rustix::process::{
    kill_process, pidfd_open, set_child_subreaper, setsid, wait, Pid, PidfdFlags, Signal,
    WaitOptions,
};
use std::fs;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "publication.rs"]
mod publication;
use publication::Destination;

/// Wait for the script's cancellation pipe or the death of its caller.
fn cancelled(caller: &OwnedFd, delay: Duration) -> io::Result<bool> {
    let pipe = io::stdin();
    let mut fds = [
        PollFd::new(&pipe, PollFlags::IN),
        PollFd::new(caller, PollFlags::IN),
    ];
    let timeout = Timespec::try_from(delay).map_err(io::Error::other)?;
    Ok(poll(&mut fds, Some(&timeout))? != 0)
}

/// A child stays ours until this thread waits for it. Kill only direct
/// children, then repeat as the kernel reparents the next generation to us.
/// A process-group scan would miss workers that called setsid().
fn drain() -> io::Result<bool> {
    let mut strays = false;
    loop {
        match wait(WaitOptions::NOHANG) {
            Err(Errno::CHILD) => return Ok(strays),
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(Some(_)) => {
                strays = true;
                continue;
            }
            Ok(None) => strays = true,
        }
        for id in fs::read_to_string("/proc/thread-self/children")?.split_whitespace() {
            let pid = parse_pid(id)?;
            match kill_process(pid, Signal::KILL) {
                Ok(()) | Err(Errno::SRCH) => (),
                Err(error) => return Err(error.into()),
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn parse_pid(text: &str) -> io::Result<Pid> {
    text.parse::<i32>()
        .ok()
        .filter(|id| *id > 0)
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("invalid process identity"))
}

fn monitor(child: &mut Child, caller: &OwnedFd, interval: Duration) -> io::Result<u8> {
    let started = Instant::now();
    let mut last = started;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1) as u8);
        }
        if cancelled(caller, Duration::from_millis(25))? {
            return Ok(143);
        }
        if last.elapsed() >= interval {
            writeln!(
                io::stderr(),
                "self-host stage: elapsed={}s pid={}",
                started.elapsed().as_secs(),
                child.id()
            )?;
            last = Instant::now();
        }
    }
}

/// Publish only after the stage and every descendant have been reaped.
pub(super) fn run() -> io::Result<u8> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [parent, heartbeat, worker, destination, cache_root] = args.as_slice() else {
        return Err(io::Error::other(
            "expected caller, heartbeat, worker, output and unit cache",
        ));
    };
    setsid()?;
    set_child_subreaper(Some(Pid::INIT))?;
    fs::read_to_string("/proc/thread-self/children")?;
    let caller = pidfd_open(parse_pid(&parent.to_string_lossy())?, PidfdFlags::empty())?;
    let interval = heartbeat
        .to_string_lossy()
        .parse::<u64>()
        .map_err(io::Error::other)?;
    let stage = Destination::new(Path::new(destination), "stage")?;
    let cache = Destination::new(Path::new(cache_root), "units")?;
    stage.check_separate(&cache)?;
    if cancelled(&caller, Duration::ZERO)? {
        return Ok(143);
    }
    // The VM materializes executable images under TMPDIR. A killed process
    // cannot run its own drop guards, so keep those files inside the stage.
    let scratch = stage.pending.join(".worker-tmp");
    fs::create_dir(&scratch)?;
    let mut child = Command::new("bash")
        .env("TMPDIR", &scratch)
        .arg(worker)
        .arg(&stage.pending)
        .arg(&cache.pending)
        .stdin(Stdio::null())
        .spawn()?;
    let status = monitor(&mut child, &caller, Duration::from_secs(interval));
    let strays = drain()?;
    let code = status?;
    if code != 0 {
        return Ok(code);
    }
    if strays {
        return Err(io::Error::other("stage returned with unjoined workers"));
    }
    fs::remove_dir_all(scratch)?;
    if cancelled(&caller, Duration::ZERO)? {
        return Ok(143);
    }
    stage.publish_with(&cache)?;
    Ok(0)
}
