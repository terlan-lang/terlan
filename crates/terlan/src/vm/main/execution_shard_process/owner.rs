//! Child ownership and admission for long-running services and streaming commands.

use super::*;

const PERSISTENT_OWNER_ENV: &str = "TERLAN_EXECUTION_SHARD_OWNER";

#[derive(Clone, Copy, Eq, PartialEq)]
enum OwnerMode {
    Service,
    #[cfg(not(test))]
    Interactive,
    StdioImage,
}

/// Owns and restarts a long-running runtime process without mapping its image.
pub(crate) fn supervise_runtime_owner(
    command: &mut Command,
    label: &str,
) -> VmRuntimeResult<ExitCode> {
    supervise_process_owner(command, label, OwnerMode::Service)
}

/// Re-enters an interactive command under terminal supervision.
#[cfg(not(test))]
pub(crate) fn enter_interactive_command_owner(label: &str) -> VmRuntimeResult<Option<ExitCode>> {
    enter_command_owner(label, OwnerMode::Interactive)
}

/// Image admission travels over the private channel. Both standard streams
/// remain available to the application for the lifetime of the command.
pub(crate) fn enter_stdio_image_owner() -> VmRuntimeResult<Option<ExitCode>> {
    enter_command_owner("stdio-image", OwnerMode::StdioImage)
}

fn enter_command_owner(label: &str, mode: OwnerMode) -> VmRuntimeResult<Option<ExitCode>> {
    if std::env::var(PERSISTENT_OWNER_ENV).as_deref() == Ok(label)
        && std::env::var_os(crate::runtime::vm::persistent_shard_control::CONTROL_DIRECTORY_ENV)
            .is_some()
    {
        std::env::remove_var(PERSISTENT_OWNER_ENV);
        crate::runtime::vm::persistent_shard_control::mark_current_process_owner()?;
        return Ok(None);
    }
    let executable = std::env::current_exe().map_err(|error| {
        VmRuntimeError::sourced("execution_shard.launch", "current executable", error)
    })?;
    let mut command = Command::new(executable);
    command
        .args(std::env::args_os().skip(1))
        .env(PERSISTENT_OWNER_ENV, label);
    supervise_process_owner(&mut command, label, mode).map(Some)
}

fn supervise_process_owner(
    command: &mut Command,
    label: &str,
    mode: OwnerMode,
) -> VmRuntimeResult<ExitCode> {
    let termination = Arc::new(AtomicUsize::new(0));
    let _interrupt_registration = signal_hook::flag::register_usize(
        signal_hook::consts::SIGINT,
        Arc::clone(&termination),
        130,
    )
    .map_err(|error| {
        VmRuntimeError::sourced("execution_shard.signal", "register interrupt", error)
    })?;
    let _terminate_registration = signal_hook::flag::register_usize(
        signal_hook::consts::SIGTERM,
        Arc::clone(&termination),
        143,
    )
    .map_err(|error| {
        VmRuntimeError::sourced("execution_shard.signal", "register termination", error)
    })?;
    let mut lifecycle = ProcessShardLifecycle::new(label)?;
    loop {
        let control = PersistentShardControl::attach(command)?;
        let mut child =
            spawn_owned_process(command, mode != OwnerMode::Service).map_err(|error| {
                VmRuntimeError::sourced("execution_shard.launch", "spawn child", error)
            })?;
        let child_id = child.id();
        let status = loop {
            let requested_exit = termination.swap(0, Ordering::Relaxed);
            if requested_exit != 0 {
                child.finish().map_err(|error| {
                    format!(
                        "error[execution_shard.terminate]: stop shard {child_id} after host signal: {error}"
                    )
                })?;
                lifecycle.stop_persistent()?;
                return Ok(ExitCode::from(u8::try_from(requested_exit).unwrap_or(1)));
            }
            for admission in control
                .drain(child_id)
                .map_err(|error| lifecycle.crash(error))?
            {
                lifecycle.admit_persistent(admission)?;
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(POLL_INTERVAL),
                Err(error) => {
                    return Err(lifecycle.crash(format!(
                        "error[execution_shard.wait]: shard {child_id}: {error}"
                    )));
                }
            }
        };
        for admission in control
            .drain(child_id)
            .map_err(|error| lifecycle.crash(error))?
        {
            lifecycle.admit_persistent(admission)?;
        }
        if status.success() {
            if mode == OwnerMode::StdioImage && lifecycle.supervisor.phase() != VmShardPhase::Ready
            {
                return Err(lifecycle.crash("stdio image exited without admission"));
            }
            lifecycle.stop_persistent()?;
            return Ok(ExitCode::SUCCESS);
        }
        let requested_exit = termination.swap(0, Ordering::Relaxed);
        if requested_exit != 0 {
            lifecycle.stop_persistent()?;
            return Ok(ExitCode::from(u8::try_from(requested_exit).unwrap_or(1)));
        }
        if !is_process_crash(status) {
            lifecycle.stop_persistent()?;
            return Ok(status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .map_or_else(|| ExitCode::from(1), ExitCode::from));
        }
        let crash = lifecycle.crash(render_crash(child_id, status, &[]));
        // A stream may already have consumed input or produced side effects.
        // Replaying it after a crash would violate one-shot execution.
        if mode == OwnerMode::StdioImage {
            return Err(crash);
        }
        eprintln!("{crash}");
        match lifecycle.supervisor.phase() {
            VmShardPhase::RestartBackoff => lifecycle.restart_after_backoff()?,
            VmShardPhase::Quarantined => return Err(crash),
            phase => {
                return Err(format!(
                    "{crash}; error[execution_shard.lifecycle]: unexpected crash phase {phase:?}"
                )
                .into());
            }
        }
    }
}

fn spawn_owned_process(command: &mut Command, interactive: bool) -> std::io::Result<OwnedChild> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if interactive {
        let group = rustix::process::getpgrp().as_raw_pid() as u32;
        return OwnedChild::spawn_in_enclosing_group(command, group);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = interactive;
    OwnedChild::spawn_command(command)
}

fn is_process_crash(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal().is_some()
    }
    #[cfg(not(unix))]
    {
        !status.success()
    }
}
