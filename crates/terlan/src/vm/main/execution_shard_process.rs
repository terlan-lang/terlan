//! OS-process ownership and bounded ingress for native execution shards.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use terlan_process_owner::OwnedChild;

use crate::runtime::vm::execution_shard_protocol::{
    VmExecutionShardId, VmSealedShardImage, VM_EXECUTION_SHARD_PROTOCOL_VERSION as PROTOCOL_VERSION,
};
use crate::runtime::vm::execution_shard_supervisor::{
    VmExecutionShardSupervisor, VmShardPhase, VmShardProtocolVersion, VmShardSupervisorPolicy,
};
use crate::runtime::vm::native_image_diagnostics::VmNativeGenerationReferenceSnapshot;
use crate::runtime::vm::package_native_helper::VmStorageBinding;
use crate::runtime::vm::persistent_shard_control::PersistentShardControl;
use crate::runtime::vm::restart_backoff::VmRestartBackoffSchedule;

use super::{
    load_tvm_image_in_shard, render_tvm_support_bundle_in_shard, run_tvm_image_in_shard,
    RunResultMode,
};

#[path = "execution_shard_process/test_suite.rs"]
mod test_suite;
pub(crate) use test_suite::{ShardTestEntry, ShardTestSuiteReport, ShardTestSuiteRequest};

const CHILD_ARGUMENT: &str = "--execution-shard-child";
const CRASH_PROBE_ARGUMENT: &str = "--execution-shard-crash-probe";
const MEMORY_FAULT_PROBE_ARGUMENT: &str = "--execution-shard-memory-fault-probe";
const RESTART_PROBE_ARGUMENT: &str = "--execution-shard-restart-probe";
const RESTART_PROBE_CHILD_ENV: &str = "TERLAN_EXECUTION_SHARD_RESTART_PROBE_CHILD";
const PERSISTENT_OWNER_ENV: &str = "TERLAN_EXECUTION_SHARD_OWNER";
const REQUEST_MAGIC: &[u8; 8] = b"TVMSHRQ1";
const RESPONSE_MAGIC: &[u8; 8] = b"TVMSHRS1";
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_FIELD_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIST_ITEMS: usize = 65_536;
const POLL_INTERVAL: Duration = Duration::from_millis(2);

const OPERATION_RUN: u8 = 1;
const OPERATION_LOAD: u8 = 2;
const OPERATION_SUPPORT_BUNDLE: u8 = 3;
const OPERATION_TEST_SUITE: u8 = 4;
const OPERATION_MEMORY_FAULT_PROBE: u8 = 254;
const OPERATION_ABORT_PROBE: u8 = 255;

const RESPONSE_SUCCESS: u8 = 0;
const RESPONSE_FAILURE: u8 = 1;

const PROCESS_RESTART_BUDGET: u32 = 3;
const PROCESS_RESTART_INITIAL_TICKS: u64 = 10;
const PROCESS_RESTART_MAX_TICKS: u64 = 1_000;
static NEXT_PROCESS_SHARD: AtomicU64 = AtomicU64::new(1);

/// Returns whether this process was spawned as an execution-shard child.
pub(super) fn is_child_invocation() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(OsStr::new(CHILD_ARGUMENT))
}

/// Returns whether the internal crash-containment probe was requested.
pub(super) fn is_crash_probe_invocation() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(OsStr::new(CRASH_PROBE_ARGUMENT))
}

/// Returns whether the destructive invalid-memory isolation probe was requested.
pub(super) fn is_memory_fault_probe_invocation() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(OsStr::new(MEMORY_FAULT_PROBE_ARGUMENT))
}

/// Returns whether restart-budget and quarantine evidence was requested.
pub(super) fn is_restart_probe_invocation() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(OsStr::new(RESTART_PROBE_ARGUMENT))
}

/// Serves exactly one bounded request inside the execution-shard process.
pub(super) fn serve_child() -> ExitCode {
    match serve_child_inner() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs a native image in a fresh supervised OS process.
pub(super) fn run_image(
    path: &Path,
    entry: &str,
    result_mode: RunResultMode,
    program_arguments: &[String],
    storage_bindings: &[VmStorageBinding],
    output: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let response = exchange(Request::Run {
        image: path.to_path_buf(),
        entry: entry.to_string(),
        result_mode,
        program_arguments: program_arguments.to_vec(),
        storage_bindings: storage_bindings.to_vec(),
    })?;
    for line in response {
        output(&line);
    }
    Ok(())
}

/// Admits and unloads an image in a fresh supervised OS process.
pub(super) fn load_image(path: &Path) -> Result<(), String> {
    exchange(Request::Load {
        image: path.to_path_buf(),
    })
    .map(|_| ())
}

/// Renders a support bundle without mapping application code into the parent.
pub(super) fn support_bundle(path: &Path) -> Result<String, String> {
    let mut output = exchange(Request::SupportBundle {
        image: path.to_path_buf(),
    })?;
    match output.len() {
        1 => Ok(output.remove(0)),
        actual => Err(format!(
            "error[execution_shard.protocol]: support-bundle response has {actual} fields"
        )),
    }
}

/// Executes all selected test entries in one child-owned image generation.
pub(crate) fn run_test_suite(
    request: ShardTestSuiteRequest,
) -> Result<ShardTestSuiteReport, String> {
    let mut output = exchange(Request::TestSuite(request))?;
    match output.len() {
        1 => test_suite::deserialize(&output.remove(0)),
        actual => Err(format!(
            "error[execution_shard.protocol]: test-suite response has {actual} fields"
        )),
    }
}

/// Proves an abnormal shard exit is attributed without terminating the parent.
pub(super) fn run_crash_probe() -> Result<(), String> {
    match exchange(Request::AbortProbe) {
        Ok(_) => {
            Err("error[execution_shard.probe]: abort probe unexpectedly completed".to_string())
        }
        Err(error) if error.starts_with("error[execution_shard.crash]") => Err(error),
        Err(error) => Err(format!(
            "error[execution_shard.probe]: expected crash attribution, received: {error}"
        )),
    }
}

/// Proves an invalid-memory signal kills only the shard process.
pub(super) fn run_memory_fault_probe() -> Result<(), String> {
    match exchange(Request::MemoryFaultProbe) {
        Ok(_) => Err(
            "error[execution_shard.probe]: memory-fault probe unexpectedly completed".to_string(),
        ),
        Err(error) if error.starts_with("error[execution_shard.crash]") => Err(error),
        Err(error) => Err(format!(
            "error[execution_shard.probe]: expected memory-fault attribution, received: {error}"
        )),
    }
}

/// Repeatedly launches an aborting child until shared policy quarantines it.
pub(super) fn run_restart_probe() -> Result<(), String> {
    if std::env::var_os(RESTART_PROBE_CHILD_ENV).is_some() {
        std::process::abort();
    }
    let executable = std::env::current_exe()
        .map_err(|error| format!("error[execution_shard.launch]: current executable: {error}"))?;
    let mut command = Command::new(executable);
    command
        .arg(RESTART_PROBE_ARGUMENT)
        .env(RESTART_PROBE_CHILD_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match supervise_runtime_owner(&mut command, "restart-probe") {
        Err(error) if error.contains("lifecycle_phase=Quarantined") => Err(error),
        Err(error) => Err(format!(
            "error[execution_shard.probe]: expected quarantine, received: {error}"
        )),
        Ok(_) => Err("error[execution_shard.probe]: restart probe unexpectedly completed".into()),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Request {
    Run {
        image: PathBuf,
        entry: String,
        result_mode: RunResultMode,
        program_arguments: Vec<String>,
        storage_bindings: Vec<VmStorageBinding>,
    },
    Load {
        image: PathBuf,
    },
    SupportBundle {
        image: PathBuf,
    },
    TestSuite(ShardTestSuiteRequest),
    MemoryFaultProbe,
    AbortProbe,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct OperationResponse {
    admission: VmSealedShardImage,
    fields: Vec<String>,
}

/// Parent-owned lifecycle state for one OS-process generation.
struct ProcessShardLifecycle {
    supervisor: VmExecutionShardSupervisor,
    observed_tick: u64,
}

impl ProcessShardLifecycle {
    fn new(label: &str) -> Result<Self, String> {
        let sequence = NEXT_PROCESS_SHARD
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| {
                "error[execution_shard.lifecycle]: process shard identity exhausted".to_string()
            })?;
        let shard_id = VmExecutionShardId::new(format!("{label}-{sequence}"))
            .map_err(|error| lifecycle_error("create process shard identity", error))?;
        let protocol = VmShardProtocolVersion::new(PROTOCOL_VERSION)
            .map_err(|error| lifecycle_error("create process protocol", error))?;
        let policy = VmShardSupervisorPolicy::new(
            protocol,
            PROCESS_RESTART_BUDGET,
            VmRestartBackoffSchedule::exponential(
                PROCESS_RESTART_INITIAL_TICKS,
                PROCESS_RESTART_MAX_TICKS,
            ),
        );
        let mut supervisor = VmExecutionShardSupervisor::new(shard_id, policy);
        supervisor
            .begin_negotiation()
            .map_err(|error| lifecycle_error("begin process negotiation", error))?;
        supervisor
            .negotiate(protocol)
            .map_err(|error| lifecycle_error("negotiate process protocol", error))?;
        Ok(Self {
            supervisor,
            observed_tick: 1,
        })
    }

    fn complete(&mut self, admission: VmSealedShardImage) -> Result<(), String> {
        let epoch = self
            .supervisor
            .admit_image(admission)
            .map_err(|error| lifecycle_error("admit child-verified image", error))?;
        self.supervisor
            .acknowledge_ready(epoch)
            .map_err(|error| lifecycle_error("acknowledge process readiness", error))?;
        self.supervisor
            .signal_health(epoch, 1)
            .map_err(|error| lifecycle_error("record process health", error))?;
        self.supervisor
            .signal_progress(epoch, 1)
            .map_err(|error| lifecycle_error("record process progress", error))?;
        self.supervisor
            .begin_drain(epoch)
            .map_err(|error| lifecycle_error("begin process drain", error))?;
        self.supervisor
            .request_graceful_stop(epoch)
            .map_err(|error| lifecycle_error("request process stop", error))?;
        self.supervisor
            .acknowledge_stopped(epoch)
            .map_err(|error| lifecycle_error("acknowledge process stop", error))
    }

    fn admit_persistent(&mut self, admission: VmSealedShardImage) -> Result<(), String> {
        let epoch = match self.supervisor.phase() {
            VmShardPhase::Admitting => self
                .supervisor
                .admit_image(admission)
                .map_err(|error| lifecycle_error("admit persistent child image", error))?,
            VmShardPhase::Ready => {
                let current_epoch = self.supervisor.epoch().ok_or_else(|| {
                    "error[execution_shard.lifecycle]: ready process has no epoch".to_string()
                })?;
                self.supervisor
                    .begin_drain(current_epoch)
                    .map_err(|error| lifecycle_error("drain replaced child image", error))?;
                self.supervisor
                    .replace_drained_image(current_epoch, admission)
                    .map_err(|error| lifecycle_error("replace persistent child image", error))?
            }
            phase => {
                return Err(format!(
                    "error[execution_shard.lifecycle]: cannot admit persistent image in phase {phase:?}"
                ));
            }
        };
        self.supervisor
            .acknowledge_ready(epoch)
            .map_err(|error| lifecycle_error("acknowledge persistent process readiness", error))?;
        self.supervisor
            .signal_health(epoch, 1)
            .map_err(|error| lifecycle_error("record persistent process health", error))?;
        self.supervisor
            .signal_progress(epoch, 1)
            .map_err(|error| lifecycle_error("record persistent process progress", error))
    }

    fn stop_persistent(&mut self) -> Result<(), String> {
        match self.supervisor.phase() {
            VmShardPhase::Admitting => self
                .supervisor
                .acknowledge_unadmitted_stop()
                .map_err(|error| lifecycle_error("stop process before admission", error)),
            VmShardPhase::Ready => {
                let epoch = self.supervisor.epoch().ok_or_else(|| {
                    "error[execution_shard.lifecycle]: ready process has no epoch".to_string()
                })?;
                self.supervisor
                    .begin_drain(epoch)
                    .map_err(|error| lifecycle_error("begin persistent process drain", error))?;
                self.supervisor
                    .request_graceful_stop(epoch)
                    .map_err(|error| lifecycle_error("request persistent process stop", error))?;
                self.supervisor
                    .acknowledge_stopped(epoch)
                    .map_err(|error| lifecycle_error("acknowledge persistent process stop", error))
            }
            VmShardPhase::Stopped => Ok(()),
            phase => Err(format!(
                "error[execution_shard.lifecycle]: cannot stop persistent process in phase {phase:?}"
            )),
        }
    }

    fn crash(&mut self, reason: String) -> String {
        let report = self.supervisor.report_crash_with_lifetime(
            reason.clone(),
            self.observed_tick,
            &VmNativeGenerationReferenceSnapshot::new(),
        );
        match report {
            Ok(()) => format!(
                "{reason}; lifecycle_phase={:?}; restart_count={}",
                self.supervisor.phase(),
                self.supervisor.restart_count()
            ),
            Err(error) => format!(
                "{reason}; {}",
                lifecycle_error("record process crash", error)
            ),
        }
    }

    fn restart_after_backoff(&mut self) -> Result<(), String> {
        let deadline = self.supervisor.restart_deadline_tick().ok_or_else(|| {
            "error[execution_shard.lifecycle]: restart backoff has no deadline".to_string()
        })?;
        let delay = deadline.saturating_sub(self.observed_tick);
        if delay != 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        self.observed_tick = deadline;
        self.supervisor
            .restart_when_due(deadline)
            .map_err(|error| lifecycle_error("restart process generation", error))?;
        let protocol = VmShardProtocolVersion::new(PROTOCOL_VERSION)
            .map_err(|error| lifecycle_error("create restart protocol", error))?;
        self.supervisor
            .negotiate(protocol)
            .map_err(|error| lifecycle_error("renegotiate process protocol", error))
    }
}

fn lifecycle_error(context: &str, error: impl std::fmt::Debug) -> String {
    format!("error[execution_shard.lifecycle]: {context}: {error:?}")
}

/// Owns and restarts a long-running runtime process without mapping its image.
pub(crate) fn supervise_runtime_owner(
    command: &mut Command,
    label: &str,
) -> Result<ExitCode, String> {
    supervise_process_owner(command, label, false)
}

/// Keeps terminal I/O attached while supervising an interactive shard child.
pub(crate) fn supervise_interactive_owner(
    command: &mut Command,
    label: &str,
) -> Result<ExitCode, String> {
    supervise_process_owner(command, label, true)
}

/// Re-enters the current command in a child exactly once.
pub(crate) fn enter_interactive_command_owner(label: &str) -> Result<Option<ExitCode>, String> {
    if std::env::var(PERSISTENT_OWNER_ENV).as_deref() == Ok(label) {
        crate::runtime::vm::persistent_shard_control::mark_current_process_owner()?;
        return Ok(None);
    }
    let executable = std::env::current_exe()
        .map_err(|error| format!("error[execution_shard.launch]: current executable: {error}"))?;
    let mut command = Command::new(executable);
    command
        .args(std::env::args_os().skip(1))
        .env(PERSISTENT_OWNER_ENV, label);
    supervise_interactive_owner(&mut command, label).map(Some)
}

fn supervise_process_owner(
    command: &mut Command,
    label: &str,
    interactive: bool,
) -> Result<ExitCode, String> {
    let termination = Arc::new(AtomicUsize::new(0));
    let _interrupt_registration = signal_hook::flag::register_usize(
        signal_hook::consts::SIGINT,
        Arc::clone(&termination),
        130,
    )
    .map_err(|error| format!("error[execution_shard.signal]: register interrupt: {error}"))?;
    let _terminate_registration = signal_hook::flag::register_usize(
        signal_hook::consts::SIGTERM,
        Arc::clone(&termination),
        143,
    )
    .map_err(|error| format!("error[execution_shard.signal]: register termination: {error}"))?;
    let mut lifecycle = ProcessShardLifecycle::new(label)?;
    loop {
        let control = PersistentShardControl::attach(command)?;
        let mut child = spawn_owned_process(command, interactive)
            .map_err(|error| format!("error[execution_shard.launch]: {error}"))?;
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
        eprintln!("{crash}");
        match lifecycle.supervisor.phase() {
            VmShardPhase::RestartBackoff => lifecycle.restart_after_backoff()?,
            VmShardPhase::Quarantined => return Err(crash),
            phase => {
                return Err(format!(
                    "{crash}; error[execution_shard.lifecycle]: unexpected crash phase {phase:?}"
                ));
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

fn serve_child_inner() -> Result<(), String> {
    let request = read_frame(std::io::stdin().lock(), REQUEST_MAGIC)?;
    let request = decode_request(&request)?;
    match request {
        Request::AbortProbe => std::process::abort(),
        Request::MemoryFaultProbe => terminate_with_memory_fault(),
        _ => {}
    }
    let response = match request {
        Request::Run {
            image,
            entry,
            result_mode,
            program_arguments,
            storage_bindings,
        } => {
            let mut output = Vec::new();
            run_tvm_image_in_shard(
                &image,
                &entry,
                result_mode,
                &program_arguments,
                &storage_bindings,
                &mut |line| output.push(line.to_string()),
            )
            .map(|admission| OperationResponse {
                admission,
                fields: output,
            })
        }
        Request::Load { image } => {
            load_tvm_image_in_shard(&image).map(|admission| OperationResponse {
                admission,
                fields: Vec::new(),
            })
        }
        Request::SupportBundle { image } => {
            render_tvm_support_bundle_in_shard(&image).map(|(admission, bundle)| {
                OperationResponse {
                    admission,
                    fields: vec![bundle],
                }
            })
        }
        Request::TestSuite(request) => {
            test_suite::execute(request).and_then(|(admission, report)| {
                test_suite::serialize(&report).map(|report| OperationResponse {
                    admission,
                    fields: vec![report],
                })
            })
        }
        Request::MemoryFaultProbe | Request::AbortProbe => {
            unreachable!("destructive probes exit before dispatch")
        }
    };
    let bytes = encode_response(response)?;
    write_frame(std::io::stdout().lock(), RESPONSE_MAGIC, &bytes)
}

fn terminate_with_memory_fault() -> ! {
    let invalid = std::hint::black_box(1usize) as *mut u8;
    // SAFETY: This is an intentionally destructive isolation fixture. It runs
    // only in the disposable execution-shard child selected by the private
    // probe operation; the parent must observe and attribute the OS fault.
    unsafe { invalid.write_volatile(0) };
    std::process::abort()
}

fn execution_shard_executable() -> Result<PathBuf, String> {
    if let Some(configured) = std::env::var_os("TERLAN_VM_RUNNER") {
        let configured = PathBuf::from(configured);
        if !configured.is_absolute() {
            return Err(
                "error[execution_shard.launch]: TERLAN_VM_RUNNER must be absolute".to_string(),
            );
        }
        return Ok(configured);
    }
    let current = std::env::current_exe()
        .map_err(|error| format!("error[execution_shard.launch]: current executable: {error}"))?;
    let file_stem = current.file_stem().and_then(OsStr::to_str);
    if file_stem == Some("terlc") {
        let file_name = if cfg!(windows) {
            "terlan-vm.exe"
        } else {
            "terlan-vm"
        };
        return Ok(current.with_file_name(file_name));
    }
    // Cargo places unit and integration test harnesses in `target/*/deps`.
    // Those harnesses do not dispatch the VM's hidden child role themselves,
    // so use the sibling binary when it is available.
    if current
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "deps")
    {
        let file_name = if cfg!(windows) {
            "terlan-vm.exe"
        } else {
            "terlan-vm"
        };
        if let Some(candidate) = current
            .parent()
            .and_then(Path::parent)
            .map(|directory| directory.join(file_name))
            .filter(|candidate| candidate.is_file())
        {
            return Ok(candidate);
        }
    }
    Ok(current)
}

fn exchange(request: Request) -> Result<Vec<String>, String> {
    let allows_application_output = matches!(request, Request::Run { .. });
    let request = encode_request(&request)?;
    let executable = execution_shard_executable()?;
    let mut command = Command::new(executable);
    command
        .arg(CHILD_ARGUMENT)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = OwnedChild::spawn(command)
        .map_err(|error| format!("error[execution_shard.launch]: {error}"))?;
    let child_id = child.id();
    let mut lifecycle = ProcessShardLifecycle::new(&format!("process-{child_id}"))?;
    let mut input = child
        .take_stdin()
        .ok_or_else(|| "error[execution_shard.launch]: missing child stdin".to_string())?;
    let stdout = child
        .take_stdout()
        .ok_or_else(|| "error[execution_shard.launch]: missing child stdout".to_string())?;
    let stderr = child
        .take_stderr()
        .ok_or_else(|| "error[execution_shard.launch]: missing child stderr".to_string())?;
    let stdout_reader = thread::spawn(move || read_bounded(stdout, MAX_FRAME_BYTES + 14));
    let stderr_reader = thread::spawn(move || read_bounded(stderr, MAX_FRAME_BYTES));
    let write_result = write_frame(&mut input, REQUEST_MAGIC, &request);
    drop(input);
    let status = loop {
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
    let stdout = join_reader(stdout_reader, "stdout")?;
    let stderr = join_reader(stderr_reader, "stderr")?;
    if !status.success() {
        return Err(lifecycle.crash(render_crash(child_id, status, &stderr)));
    }
    write_result.map_err(|error| lifecycle.crash(error))?;
    if !stderr.is_empty() && !allows_application_output {
        return Err(lifecycle.crash(format!(
            "error[execution_shard.protocol]: shard {child_id} wrote unexpected stderr: {}",
            bounded_diagnostic(&stderr)
        )));
    }
    if allows_application_output && !stderr.is_empty() {
        let application_stderr = std::str::from_utf8(&stderr).map_err(|error| {
            lifecycle.crash(format!(
                "error[execution_shard.protocol]: shard {child_id} wrote non-UTF-8 application stderr: {error}"
            ))
        })?;
        eprint!("{application_stderr}");
    }
    let frame_offset = stdout
        .windows(RESPONSE_MAGIC.len())
        .rposition(|window| window == RESPONSE_MAGIC)
        .ok_or_else(|| {
            lifecycle.crash(format!(
                "error[execution_shard.protocol]: missing response frame magic; stdout={}",
                bounded_diagnostic(&stdout)
            ))
        })?;
    let application_stdout = &stdout[..frame_offset];
    if !application_stdout.is_empty() && !allows_application_output {
        return Err(lifecycle.crash(format!(
            "error[execution_shard.protocol]: shard {child_id} wrote unexpected stdout before its response frame: {}",
            bounded_diagnostic(application_stdout)
        )));
    }
    let application_stdout = if application_stdout.is_empty() {
        Vec::new()
    } else {
        std::str::from_utf8(application_stdout)
            .map_err(|error| {
                lifecycle.crash(format!(
                    "error[execution_shard.protocol]: shard {child_id} wrote non-UTF-8 application stdout: {error}"
                ))
            })?
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let response = read_frame(&stdout[frame_offset..], RESPONSE_MAGIC).map_err(|error| {
        lifecycle.crash(format!(
            "{error}; stdout={}",
            bounded_diagnostic(&stdout[frame_offset..])
        ))
    })?;
    match decode_response(&response) {
        Ok(mut response) => {
            lifecycle.complete(response.admission)?;
            if !application_stdout.is_empty() {
                let mut fields = application_stdout;
                fields.append(&mut response.fields);
                return Ok(fields);
            }
            Ok(response.fields)
        }
        Err(error) if error.starts_with("error[execution_shard.protocol]") => {
            Err(lifecycle.crash(error))
        }
        Err(error) => Err(error),
    }
}

fn join_reader(
    handle: thread::JoinHandle<Result<Vec<u8>, String>>,
    stream: &str,
) -> Result<Vec<u8>, String> {
    handle
        .join()
        .map_err(|_| format!("error[execution_shard.capture]: {stream} reader panicked"))?
}

fn read_bounded(mut input: impl Read, maximum: usize) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    let mut total = 0usize;
    let mut overflow = false;
    loop {
        let count = input
            .read(&mut buffer)
            .map_err(|error| format!("error[execution_shard.capture]: {error}"))?;
        if count == 0 {
            break;
        }
        total = total.saturating_add(count);
        if total <= maximum {
            output.extend_from_slice(&buffer[..count]);
        } else {
            overflow = true;
        }
    }
    if overflow {
        return Err(format!(
            "error[execution_shard.capture]: child output exceeded {maximum} bytes"
        ));
    }
    Ok(output)
}

fn render_crash(child_id: u32, status: ExitStatus, stderr: &[u8]) -> String {
    #[cfg(unix)]
    let termination = {
        use std::os::unix::process::ExitStatusExt;
        status.signal().map_or_else(
            || format!("exit status {}", status.code().unwrap_or(-1)),
            |signal| format!("signal {signal}"),
        )
    };
    #[cfg(not(unix))]
    let termination = format!("exit status {}", status.code().unwrap_or(-1));
    let diagnostic = if stderr.is_empty() {
        String::new()
    } else {
        format!("; stderr={}", bounded_diagnostic(stderr))
    };
    format!(
        "error[execution_shard.crash]: shard {child_id} terminated by {termination}{diagnostic}"
    )
}

fn bounded_diagnostic(bytes: &[u8]) -> String {
    const LIMIT: usize = 4_096;
    let end = bytes.len().min(LIMIT);
    let mut text = String::from_utf8_lossy(&bytes[..end]).replace(['\r', '\n'], " ");
    if bytes.len() > LIMIT {
        text.push_str("...");
    }
    text
}

fn encode_request(request: &Request) -> Result<Vec<u8>, String> {
    let mut output = Encoder::new();
    output.u16(PROTOCOL_VERSION);
    match request {
        Request::Run {
            image,
            entry,
            result_mode,
            program_arguments,
            storage_bindings,
        } => {
            output.u8(OPERATION_RUN);
            output.path(image)?;
            output.string(entry)?;
            output.u8(match result_mode {
                RunResultMode::Discard => 0,
                RunResultMode::Test => 1,
                RunResultMode::Script => 2,
            });
            output.strings(program_arguments)?;
            output.count(storage_bindings.len())?;
            for binding in storage_bindings {
                output.string(binding.name())?;
                match binding.expected_identity() {
                    Some(identity) => {
                        output.u8(1);
                        output.bytes.extend_from_slice(&identity);
                    }
                    None => output.u8(0),
                }
                output.path(binding.directory())?;
            }
        }
        Request::Load { image } => {
            output.u8(OPERATION_LOAD);
            output.path(image)?;
        }
        Request::SupportBundle { image } => {
            output.u8(OPERATION_SUPPORT_BUNDLE);
            output.path(image)?;
        }
        Request::TestSuite(request) => {
            output.u8(OPERATION_TEST_SUITE);
            output.path(&request.image)?;
            output.count(request.entries.len())?;
            for entry in &request.entries {
                output.string(&entry.assertion_entry)?;
                output.string(&entry.fallback_entry)?;
            }
            output.count(request.helper_environment.len())?;
            for (name, path) in &request.helper_environment {
                output.string(name)?;
                output.path(path)?;
            }
            match request.benchmark {
                Some((warmup, samples)) => {
                    output.u8(1);
                    output.usize(warmup)?;
                    output.usize(samples)?;
                }
                None => output.u8(0),
            }
            output.u8(u8::from(request.capture_case_entries));
        }
        Request::MemoryFaultProbe => output.u8(OPERATION_MEMORY_FAULT_PROBE),
        Request::AbortProbe => output.u8(OPERATION_ABORT_PROBE),
    }
    output.finish()
}

fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    let mut input = Decoder::new(bytes);
    input.version()?;
    let request = match input.u8()? {
        OPERATION_RUN => {
            let image = input.path()?;
            let entry = input.string()?;
            let result_mode = match input.u8()? {
                0 => RunResultMode::Discard,
                1 => RunResultMode::Test,
                2 => RunResultMode::Script,
                value => {
                    return Err(format!(
                        "error[execution_shard.protocol]: invalid result mode {value}"
                    ));
                }
            };
            let program_arguments = input.strings()?;
            let storage_count = input.count()?;
            let mut storage_bindings = Vec::with_capacity(storage_count);
            for _ in 0..storage_count {
                let name = input.string()?;
                let expected_identity = match input.u8()? {
                    0 => None,
                    1 => Some(input.array_32()?),
                    value => {
                        return Err(format!(
                            "error[execution_shard.protocol]: invalid storage identity flag {value}"
                        ));
                    }
                };
                storage_bindings.push(
                    VmStorageBinding::from_parts(name, expected_identity, input.path()?)
                        .map_err(String::from)?,
                );
            }
            Request::Run {
                image,
                entry,
                result_mode,
                program_arguments,
                storage_bindings,
            }
        }
        OPERATION_LOAD => Request::Load {
            image: input.path()?,
        },
        OPERATION_SUPPORT_BUNDLE => Request::SupportBundle {
            image: input.path()?,
        },
        OPERATION_TEST_SUITE => {
            let image = input.path()?;
            let entry_count = input.count()?;
            let mut entries = Vec::with_capacity(entry_count);
            for _ in 0..entry_count {
                entries.push(ShardTestEntry {
                    assertion_entry: input.string()?,
                    fallback_entry: input.string()?,
                });
            }
            let helper_count = input.count()?;
            let mut helper_environment = Vec::with_capacity(helper_count);
            for _ in 0..helper_count {
                helper_environment.push((input.string()?, input.path()?));
            }
            let benchmark = match input.u8()? {
                0 => None,
                1 => Some((input.usize()?, input.usize()?)),
                value => {
                    return Err(format!(
                        "error[execution_shard.protocol]: invalid benchmark flag {value}"
                    ));
                }
            };
            let capture_case_entries = match input.u8()? {
                0 => false,
                1 => true,
                value => {
                    return Err(format!(
                        "error[execution_shard.protocol]: invalid coverage flag {value}"
                    ));
                }
            };
            Request::TestSuite(ShardTestSuiteRequest {
                image,
                entries,
                helper_environment,
                benchmark,
                capture_case_entries,
            })
        }
        OPERATION_MEMORY_FAULT_PROBE => Request::MemoryFaultProbe,
        OPERATION_ABORT_PROBE => Request::AbortProbe,
        operation => {
            return Err(format!(
                "error[execution_shard.protocol]: unknown operation {operation}"
            ));
        }
    };
    input.finish()?;
    Ok(request)
}

fn encode_response(response: Result<OperationResponse, String>) -> Result<Vec<u8>, String> {
    let mut output = Encoder::new();
    output.u16(PROTOCOL_VERSION);
    match response {
        Ok(response) => {
            output.u8(RESPONSE_SUCCESS);
            output.string(response.admission.identity())?;
            output
                .bytes
                .extend_from_slice(response.admission.descriptor_digest());
            output.count(response.admission.continuation_ids().len())?;
            for continuation in response.admission.continuation_ids() {
                output.u64(*continuation);
            }
            output.strings(&response.fields)?;
        }
        Err(error) => {
            output.u8(RESPONSE_FAILURE);
            output.string(&error)?;
        }
    }
    output.finish()
}

fn decode_response(bytes: &[u8]) -> Result<OperationResponse, String> {
    let mut input = Decoder::new(bytes);
    input.version()?;
    let response = match input.u8()? {
        RESPONSE_SUCCESS => {
            let identity = input.string()?;
            let descriptor_digest = input.array_32()?;
            let continuation_count = input.count()?;
            let mut continuations = Vec::with_capacity(continuation_count);
            for _ in 0..continuation_count {
                continuations.push(input.u64()?);
            }
            let admission = VmSealedShardImage::new(identity, descriptor_digest)
                .map(|image| image.with_continuations(continuations))
                .map_err(|error| {
                    format!(
                        "error[execution_shard.protocol]: invalid admission evidence: {error:?}"
                    )
                })?;
            Ok(OperationResponse {
                admission,
                fields: input.strings()?,
            })
        }
        RESPONSE_FAILURE => Err(input.string()?),
        status => Err(format!(
            "error[execution_shard.protocol]: unknown response status {status}"
        )),
    };
    input.finish()?;
    response
}

fn write_frame(mut output: impl Write, magic: &[u8; 8], body: &[u8]) -> Result<(), String> {
    if body.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "error[execution_shard.protocol]: frame exceeds {MAX_FRAME_BYTES} bytes"
        ));
    }
    output
        .write_all(magic)
        .and_then(|()| output.write_all(&(body.len() as u32).to_le_bytes()))
        .and_then(|()| output.write_all(body))
        .and_then(|()| output.flush())
        .map_err(|error| format!("error[execution_shard.protocol]: write frame: {error}"))
}

fn read_frame(mut input: impl Read, magic: &[u8; 8]) -> Result<Vec<u8>, String> {
    let mut header = [0_u8; 12];
    input
        .read_exact(&mut header)
        .map_err(|error| format!("error[execution_shard.protocol]: read frame header: {error}"))?;
    if &header[..8] != magic {
        return Err("error[execution_shard.protocol]: invalid frame magic".to_string());
    }
    let length = u32::from_le_bytes(header[8..12].try_into().expect("four-byte length")) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(format!(
            "error[execution_shard.protocol]: frame length {length} exceeds {MAX_FRAME_BYTES}"
        ));
    }
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .map_err(|error| format!("error[execution_shard.protocol]: read frame body: {error}"))?;
    let mut trailing = [0_u8; 1];
    match input.read(&mut trailing) {
        Ok(0) => Ok(body),
        Ok(_) => Err("error[execution_shard.protocol]: trailing frame bytes".to_string()),
        Err(error) => Err(format!(
            "error[execution_shard.protocol]: read frame trailer: {error}"
        )),
    }
}

struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn count(&mut self, count: usize) -> Result<(), String> {
        if count > MAX_LIST_ITEMS {
            return Err(format!(
                "error[execution_shard.protocol]: list has {count} items; maximum is {MAX_LIST_ITEMS}"
            ));
        }
        self.bytes.extend_from_slice(&(count as u32).to_le_bytes());
        Ok(())
    }

    fn usize(&mut self, value: usize) -> Result<(), String> {
        let value = u64::try_from(value).map_err(|_| {
            "error[execution_shard.protocol]: usize does not fit protocol u64".to_string()
        })?;
        self.bytes.extend_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn field(&mut self, value: &[u8]) -> Result<(), String> {
        if value.len() > MAX_FIELD_BYTES {
            return Err(format!(
                "error[execution_shard.protocol]: field has {} bytes; maximum is {MAX_FIELD_BYTES}",
                value.len()
            ));
        }
        self.bytes
            .extend_from_slice(&(value.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(value);
        Ok(())
    }

    fn string(&mut self, value: &str) -> Result<(), String> {
        self.field(value.as_bytes())
    }

    fn strings(&mut self, values: &[String]) -> Result<(), String> {
        self.count(values.len())?;
        for value in values {
            self.string(value)?;
        }
        Ok(())
    }

    fn path(&mut self, value: &Path) -> Result<(), String> {
        self.field(&encode_os_string(value.as_os_str()))
    }

    fn finish(self) -> Result<Vec<u8>, String> {
        if self.bytes.len() > MAX_FRAME_BYTES {
            return Err(format!(
                "error[execution_shard.protocol]: payload has {} bytes; maximum is {MAX_FRAME_BYTES}",
                self.bytes.len()
            ));
        }
        Ok(self.bytes)
    }
}

struct Decoder<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Decoder<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn version(&mut self) -> Result<(), String> {
        let actual = self.u16()?;
        if actual != PROTOCOL_VERSION {
            return Err(format!(
                "error[execution_shard.protocol]: version {actual} does not match {PROTOCOL_VERSION}"
            ));
        }
        Ok(())
    }

    fn u8(&mut self) -> Result<u8, String> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        self.take(2)
            .map(|bytes| u16::from_le_bytes(bytes.try_into().expect("two bytes")))
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("four bytes")))
    }

    fn u64(&mut self) -> Result<u64, String> {
        self.take(8)
            .map(|bytes| u64::from_le_bytes(bytes.try_into().expect("eight bytes")))
    }

    fn usize(&mut self) -> Result<usize, String> {
        usize::try_from(self.u64()?).map_err(|_| {
            "error[execution_shard.protocol]: protocol u64 does not fit usize".to_string()
        })
    }

    fn count(&mut self) -> Result<usize, String> {
        let count = self.u32()? as usize;
        if count > MAX_LIST_ITEMS {
            return Err(format!(
                "error[execution_shard.protocol]: list has {count} items; maximum is {MAX_LIST_ITEMS}"
            ));
        }
        Ok(count)
    }

    fn field(&mut self) -> Result<&'a [u8], String> {
        let length = self.u32()? as usize;
        if length > MAX_FIELD_BYTES {
            return Err(format!(
                "error[execution_shard.protocol]: field has {length} bytes; maximum is {MAX_FIELD_BYTES}"
            ));
        }
        self.take(length)
    }

    fn string(&mut self) -> Result<String, String> {
        String::from_utf8(self.field()?.to_vec())
            .map_err(|_| "error[execution_shard.protocol]: field is not UTF-8".to_string())
    }

    fn strings(&mut self) -> Result<Vec<String>, String> {
        let count = self.count()?;
        (0..count).map(|_| self.string()).collect()
    }

    fn path(&mut self) -> Result<PathBuf, String> {
        decode_os_string(self.field()?).map(PathBuf::from)
    }

    fn array_32(&mut self) -> Result<[u8; 32], String> {
        self.take(32)
            .map(|bytes| bytes.try_into().expect("32-byte array"))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| "error[execution_shard.protocol]: field length overflow".to_string())?;
        let value = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| "error[execution_shard.protocol]: truncated payload".to_string())?;
        self.position = end;
        Ok(value)
    }

    fn finish(&self) -> Result<(), String> {
        if self.position != self.bytes.len() {
            return Err("error[execution_shard.protocol]: trailing payload bytes".to_string());
        }
        Ok(())
    }
}

#[cfg(unix)]
fn encode_os_string(value: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(unix)]
fn decode_os_string(value: &[u8]) -> Result<OsString, String> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(value.to_vec()))
}

#[cfg(windows)]
fn encode_os_string(value: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    value
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>()
}

#[cfg(windows)]
fn decode_os_string(value: &[u8]) -> Result<OsString, String> {
    use std::os::windows::ffi::OsStringExt;
    if value.len() % 2 != 0 {
        return Err("error[execution_shard.protocol]: odd Windows path byte length".to_string());
    }
    let wide = value
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect::<Vec<_>>();
    Ok(OsString::from_wide(&wide))
}

#[cfg(not(any(unix, windows)))]
fn encode_os_string(value: &OsStr) -> Vec<u8> {
    value.to_string_lossy().as_bytes().to_vec()
}

#[cfg(not(any(unix, windows)))]
fn decode_os_string(value: &[u8]) -> Result<OsString, String> {
    String::from_utf8(value.to_vec())
        .map(OsString::from)
        .map_err(|_| "error[execution_shard.protocol]: path is not UTF-8".to_string())
}

#[cfg(test)]
#[path = "execution_shard_process_test.rs"]
mod tests;
