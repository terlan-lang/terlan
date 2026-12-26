//! The supervisor stays single-threaded and has no unrelated children.

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::process::{pidfd_open, setsid, PidfdFlags};
use std::fs;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use terlan_process_owner::Subreaper;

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
    let owner = Subreaper::establish()?;
    let parent = parent
        .to_string_lossy()
        .parse::<i32>()
        .ok()
        .filter(|id| *id > 0)
        .and_then(rustix::process::Pid::from_raw)
        .ok_or_else(|| io::Error::other("invalid stage caller"))?;
    let caller = pidfd_open(parent, PidfdFlags::empty())?;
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
    let strays = owner.drain()?;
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
