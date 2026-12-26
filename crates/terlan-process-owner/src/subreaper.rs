//! Only for a dedicated Linux supervisor with no other jobs or waiters.

use rustix::io::Errno;
use rustix::process::{kill_process, set_child_subreaper, wait, Pid, Signal, WaitOptions};
use std::fs;
use std::io;
use std::time::Duration;

/// Lifetime boundary for a private supervisor process with one job.
/// No other thread may spawn or reap children during this scope.
pub struct Subreaper {
    leader: Pid,
}

impl Subreaper {
    /// Establish before launch. Refuse to adopt existing unrelated work.
    pub fn establish() -> io::Result<Self> {
        use rustix::process::{getpid, waitid, WaitId, WaitIdOptions};
        match waitid(
            WaitId::All,
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        ) {
            Err(Errno::CHILD) => (),
            Err(error) => return Err(error.into()),
            Ok(_) => return Err(io::Error::other("supervisor already has children")),
        }
        let owner = Self { leader: getpid() };
        owner.children()?;
        set_child_subreaper(Some(Pid::INIT))?;
        Ok(owner)
    }

    fn children(&self) -> io::Result<String> {
        // Linux may reparent an orphan to the thread-group leader even
        // when a different thread launched the original child.
        let mut children = fs::read_to_string("/proc/thread-self/children")?;
        if rustix::thread::gettid() != self.leader {
            children.push(' ');
            children.push_str(&fs::read_to_string(format!(
                "/proc/self/task/{}/children",
                self.leader.as_raw_pid()
            ))?);
        }
        Ok(children)
    }

    /// A child stays ours until this thread waits for it. Kill only direct
    /// children, then repeat as the kernel reparents the next generation to us.
    /// A process-group scan would miss workers that called setsid().
    pub fn drain(self) -> io::Result<bool> {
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
            for id in self.children()?.split_whitespace() {
                let pid = parse_pid(id)?;
                match kill_process(pid, Signal::KILL) {
                    Ok(()) | Err(Errno::SRCH) => (),
                    Err(error) => return Err(error.into()),
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

fn parse_pid(text: &str) -> io::Result<Pid> {
    text.parse::<i32>()
        .ok()
        .filter(|id| *id > 0)
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("invalid process identity"))
}
