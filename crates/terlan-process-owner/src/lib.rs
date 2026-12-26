//! Shared child lifetime ownership for VM capabilities and build tools.
//!
//! Linux/macOS own a process group and retain the leader until group cleanup.
//! Nested owners can explicitly remain in an enclosing owner's group; their
//! cleanup then owns only the direct child, leaving whole-group cleanup to the
//! enclosing owner. Default callers still receive isolated process groups.
//! Linux VM commands additionally own a dedicated subreaper across process
//! groups and sessions. Other platforms own only the direct child.
//!
//! Setting `TERLAN_PROCESS_ACTIVITY_LOG` opts owned launches into bounded JSONL
//! observations. The scope survives command environment clearing; log failures
//! fail the operation without releasing a running child. Arguments and environment
//! values are hashed, not disclosed. These are direct-child observations, not
//! successful build receipts or observations of uninstrumented grandchildren.
//! Nested log destinations are additive: both caller and nested owner retain the
//! same events. Up to eight scopes survive environment clearing; malformed scopes
//! fail before launch. Multi-scope paths must be UTF-8; single paths remain native.

#![forbid(unsafe_code)]

mod child;
#[cfg(target_os = "linux")]
mod subreaper;
#[cfg(target_os = "linux")]
pub use subreaper::Subreaper;
mod command;
mod inventory;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod pipe;

#[cfg(target_os = "linux")]
pub use child::tree::serve_command_tree;
pub use child::OwnedChild;
pub use command::{
    capture_stdout, capture_stdout_with_launch, run, run_with_launch, CapturedCommandOutput,
    CapturedOutput, Failure, ProcessControl,
};

/// Intercept the private supervisor invocation before starting any VM threads.
pub fn command_tree_entry() -> Option<std::process::ExitCode> {
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--terlan-process-owner")
    {
        return Some(match serve_command_tree() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(_) => std::process::ExitCode::FAILURE,
        });
    }
    None
}
