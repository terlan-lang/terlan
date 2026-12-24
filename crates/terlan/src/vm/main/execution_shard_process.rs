//! OS-process ownership and bounded ingress for native execution shards.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::runtime::vm::{VmRuntimeError, VmRuntimeResult};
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

#[path = "execution_shard_process/owner.rs"]
mod owner;
#[cfg(not(test))]
pub(crate) use owner::enter_interactive_command_owner;
pub(crate) use owner::{enter_stdio_image_owner, supervise_runtime_owner};

#[path = "execution_shard_process/test_suite.rs"]
mod test_suite;
pub(crate) use test_suite::{ShardTestEntry, ShardTestSuiteReport, ShardTestSuiteRequest};

#[path = "execution_shard_process/protocol.rs"]
mod protocol;
use protocol::{
    decode_request, decode_response, encode_request, encode_response, read_frame, split_response,
    write_frame, write_response, Reply,
};

const CHILD_ARGUMENT: &str = "--execution-shard-child";
const CRASH_PROBE_ARGUMENT: &str = "--execution-shard-crash-probe";
const MEMORY_FAULT_PROBE_ARGUMENT: &str = "--execution-shard-memory-fault-probe";
const RESTART_PROBE_ARGUMENT: &str = "--execution-shard-restart-probe";
const RESTART_PROBE_CHILD_ENV: &str = "TERLAN_EXECUTION_SHARD_RESTART_PROBE_CHILD";

// Both envelope markers change together. Mismatched binaries must reject the
// request before executing user code with an incompatible reply format.
const REQUEST_MAGIC: &[u8; 8] = b"TVMSHRQ2";
const RESPONSE_MAGIC: &[u8; 8] = b"TVMSHRS2";
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_FIELD_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIST_ITEMS: usize = 65_536;
const POLL_INTERVAL: Duration = Duration::from_millis(2);

const OPERATION_RUN: u8 = 1;
const OPERATION_LOAD: u8 = 2;
const OPERATION_SUPPORT_BUNDLE: u8 = 3;
const OPERATION_TEST_SUITE: u8 = 4;
// Leave ordinary requests byte-identical. An older child must reject
// a timed request before reading its additional command timestamp.
const OPERATION_TIMED_TEST_SUITE: u8 = 5;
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
        Err(error) => super::report_failure(error),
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
) -> VmRuntimeResult<()> {
    exchange_with_output(
        Request::Run {
            image: path.to_path_buf(),
            entry: entry.to_string(),
            result_mode,
            program_arguments: program_arguments.to_vec(),
            storage_bindings: storage_bindings.to_vec(),
        },
        output,
    )
    .map(|_| ())
}

/// Run a packaged main. Only the validated result field can select an exit status.
pub(super) fn run_application(
    path: &Path,
    entry: &str,
    arguments: &[String],
) -> VmRuntimeResult<ExitCode> {
    let fields = exchange_with_output(
        Request::Run {
            image: path.to_path_buf(),
            entry: entry.to_owned(),
            result_mode: RunResultMode::Application,
            program_arguments: arguments.to_vec(),
            storage_bindings: Vec::new(),
        },
        &mut |line| println!("{line}"),
    )?;
    match fields.as_slice() {
        [status] => status
            .parse::<u8>()
            .map(ExitCode::from)
            .map_err(|_| "invalid application exit status".into()),
        _ => Err("missing application exit status".into()),
    }
}

/// Admits and unloads an image in a fresh supervised OS process.
pub(super) fn load_image(path: &Path) -> VmRuntimeResult<()> {
    exchange(Request::Load {
        image: path.to_path_buf(),
    })
    .map(|_| ())
}

/// Renders a support bundle without mapping application code into the parent.
pub(super) fn support_bundle(path: &Path) -> VmRuntimeResult<String> {
    let mut output = exchange(Request::SupportBundle {
        image: path.to_path_buf(),
    })?;
    match output.len() {
        1 => Ok(output.remove(0)),
        actual => Err(format!(
            "error[execution_shard.protocol]: support-bundle response has {actual} fields"
        )
        .into()),
    }
}

/// Executes all selected test entries in one child-owned image generation.
pub(crate) fn run_test_suite(
    request: ShardTestSuiteRequest,
) -> VmRuntimeResult<ShardTestSuiteReport> {
    let mut output = exchange(Request::TestSuite(request))?;
    match output.len() {
        1 => test_suite::deserialize(&output.remove(0)),
        actual => Err(format!(
            "error[execution_shard.protocol]: test-suite response has {actual} fields"
        )
        .into()),
    }
}

/// Proves an abnormal shard exit is attributed without terminating the parent.
pub(super) fn run_crash_probe() -> VmRuntimeResult<()> {
    match exchange(Request::AbortProbe) {
        Ok(_) => Err("error[execution_shard.probe]: abort probe unexpectedly completed".into()),
        Err(error) if error.code() == "execution_shard.crash" => Err(error),
        Err(error) => Err(format!(
            "error[execution_shard.probe]: expected crash attribution, received: {error}"
        )
        .into()),
    }
}

/// Proves an invalid-memory signal kills only the shard process.
pub(super) fn run_memory_fault_probe() -> VmRuntimeResult<()> {
    match exchange(Request::MemoryFaultProbe) {
        Ok(_) => {
            Err("error[execution_shard.probe]: memory-fault probe unexpectedly completed".into())
        }
        Err(error) if error.code() == "execution_shard.crash" => Err(error),
        Err(error) => Err(format!(
            "error[execution_shard.probe]: expected memory-fault attribution, received: {error}"
        )
        .into()),
    }
}

/// Repeatedly launches an aborting child until shared policy quarantines it.
pub(super) fn run_restart_probe() -> VmRuntimeResult<()> {
    if std::env::var_os(RESTART_PROBE_CHILD_ENV).is_some() {
        std::process::abort();
    }
    let executable = std::env::current_exe().map_err(|error| {
        VmRuntimeError::sourced("execution_shard.launch", "current executable", error)
    })?;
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
        )
        .into()),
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ApplicationOutputPolicy {
    Reject,
    Discard,
    Return,
}

fn application_output_policy(request: &Request) -> ApplicationOutputPolicy {
    match request {
        Request::Run { .. } => ApplicationOutputPolicy::Return,
        Request::TestSuite(_) => ApplicationOutputPolicy::Discard,
        Request::Load { .. }
        | Request::SupportBundle { .. }
        | Request::MemoryFaultProbe
        | Request::AbortProbe => ApplicationOutputPolicy::Reject,
    }
}

/// Parent-owned lifecycle state for one OS-process generation.
struct ProcessShardLifecycle {
    supervisor: VmExecutionShardSupervisor,
    observed_tick: u64,
}

impl ProcessShardLifecycle {
    fn new(label: &str) -> VmRuntimeResult<Self> {
        let sequence = NEXT_PROCESS_SHARD
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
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

    fn complete(&mut self, admission: VmSealedShardImage) -> VmRuntimeResult<()> {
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

    fn admit_persistent(&mut self, admission: VmSealedShardImage) -> VmRuntimeResult<()> {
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
                ).into());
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

    fn stop_persistent(&mut self) -> VmRuntimeResult<()> {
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
            ).into()),
        }
    }

    fn crash(&mut self, reason: impl Into<VmRuntimeError>) -> VmRuntimeError {
        let reason = reason.into();
        let report = self.supervisor.report_crash_with_lifetime(
            reason.to_string(),
            self.observed_tick,
            &VmNativeGenerationReferenceSnapshot::new(),
        );
        let diagnostic = match report {
            Ok(()) => format!(
                "{reason}; lifecycle_phase={:?}; restart_count={}",
                self.supervisor.phase(),
                self.supervisor.restart_count()
            ),
            Err(error) => format!(
                "{reason}; {}",
                lifecycle_error("record process crash", error)
            ),
        };
        terlan_runtime_abi::BoundaryError::sourced(
            terlan_runtime_abi::ErrorDomain::VmRuntime,
            reason.code().to_owned(),
            "record execution shard crash",
            diagnostic,
            reason,
        )
        .into()
    }

    fn restart_after_backoff(&mut self) -> VmRuntimeResult<()> {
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

fn lifecycle_error(context: &str, error: impl std::fmt::Debug) -> VmRuntimeError {
    format!("error[execution_shard.lifecycle]: {context}: {error:?}").into()
}

fn serve_child_inner() -> VmRuntimeResult<()> {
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
    write_response(std::io::stdout().lock(), &bytes)
}

fn terminate_with_memory_fault() -> ! {
    let invalid = std::hint::black_box(1usize) as *mut u8;
    // SAFETY: This is an intentionally destructive isolation fixture. It runs
    // only in the disposable execution-shard child selected by the private
    // probe operation; the parent must observe and attribute the OS fault.
    unsafe { invalid.write_volatile(0) };
    std::process::abort()
}

fn execution_shard_executable() -> VmRuntimeResult<PathBuf> {
    let configured = std::env::var_os("TERLAN_VM_RUNNER").map(PathBuf::from);
    if configured.as_ref().is_some_and(|path| !path.is_absolute()) {
        return Err("error[execution_shard.launch]: TERLAN_VM_RUNNER must be absolute".into());
    }
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    if let Some(runner) = crate::command_tools::runner() {
        return runner.map_err(|error| {
            VmRuntimeError::sourced("execution_shard.launch", "pinned runner", error)
        });
    }
    if let Some(configured) = configured {
        return Ok(configured);
    }
    let current = std::env::current_exe().map_err(|error| {
        VmRuntimeError::sourced("execution_shard.launch", "current executable", error)
    })?;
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

fn exchange(request: Request) -> VmRuntimeResult<Vec<String>> {
    exchange_with_output(request, &mut |_| {})
}

/// Deliver application lines independently of the result of a validated run.
fn exchange_with_output(
    request: Request,
    output: &mut dyn FnMut(&str),
) -> VmRuntimeResult<Vec<String>> {
    // A standalone run owns an isolated child group. Terminal signals sent
    // to the launcher cannot reach that group without explicit cleanup.
    #[cfg(unix)]
    let mut signals = matches!(request, Request::Run { .. })
        .then(|| {
            signal_hook::iterator::Signals::new([
                signal_hook::consts::SIGTERM,
                signal_hook::consts::SIGINT,
            ])
        })
        .transpose()
        .map_err(|error| {
            VmRuntimeError::sourced("execution_shard.signal", "register signals", error)
        })?;
    let returns_status = matches!(
        request,
        Request::Run {
            result_mode: RunResultMode::Application,
            ..
        }
    );
    let timed_suite =
        matches!(&request, Request::TestSuite(suite) if suite.timing_origin_ms.is_some());
    let application_output_policy = application_output_policy(&request);
    let allows_application_output = application_output_policy != ApplicationOutputPolicy::Reject;
    let request = encode_request(&request)?;
    let executable = execution_shard_executable()?;
    let mut command = Command::new(executable);
    command
        .arg(CHILD_ARGUMENT)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = OwnedChild::spawn(command)
        .map_err(|error| VmRuntimeError::sourced("execution_shard.launch", "spawn child", error))?;
    let child_id = child.id();
    let mut lifecycle = ProcessShardLifecycle::new(&format!("process-{child_id}"))?;
    let input = child
        .take_stdin()
        .ok_or_else(|| "error[execution_shard.launch]: missing child stdin".to_string())?;
    let stdout = child
        .take_stdout()
        .ok_or_else(|| "error[execution_shard.launch]: missing child stdout".to_string())?;
    let stderr = child
        .take_stderr()
        .ok_or_else(|| "error[execution_shard.launch]: missing child stderr".to_string())?;
    let stdout_reader = thread::spawn(move || read_bounded(stdout, MAX_FRAME_BYTES + 14));
    // A run owns its diagnostic stream. Only stdout shares the response frame.
    let forward_stderr = match application_output_policy {
        ApplicationOutputPolicy::Return => true,
        ApplicationOutputPolicy::Discard => {
            timed_suite || std::env::var_os("TERLAN_NATIVE_ACTOR_TRACE").is_some()
        }
        ApplicationOutputPolicy::Reject => false,
    };
    let mut stderr_reader = Some(thread::spawn(move || {
        if forward_stderr {
            if timed_suite {
                // Keep the test capture bound even while streaming live progress.
                let mut bounded = stderr.take(MAX_FRAME_BYTES as u64 + 1);
                forward_diagnostics(&mut bounded, std::io::stderr())?;
                if bounded.limit() == 0 {
                    return Err(format!("error[execution_shard.capture]: child output exceeded {MAX_FRAME_BYTES} bytes").into());
                }
            } else {
                forward_diagnostics(stderr, std::io::stderr())?;
            }
            Ok(Vec::new())
        } else {
            read_bounded(stderr, MAX_FRAME_BYTES)
        }
    }));
    // Keep cancellation responsive even when the child stops reading
    // a request larger than the pipe buffer.
    let writer = thread::spawn(move || write_frame(input, REQUEST_MAGIC, &request));
    let status = loop {
        #[cfg(unix)]
        if let Some(signal) = signals
            .as_mut()
            .and_then(|signals| signals.pending().next())
        {
            break Err(VmRuntimeError::message(format!(
                "error[execution_shard.terminate]: stopped shard {child_id} after signal {signal}"
            )));
        }
        // A broken diagnostic sink must stop the producer, even if it
        // continues computing long after its last write. EOF alone is fine.
        if let Some(reader) = stderr_reader.take_if(|r| forward_stderr && r.is_finished()) {
            if let Err(error) = join_reader(reader, "stderr") {
                break Err(error);
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(error) => {
                break Err(lifecycle.crash(format!(
                    "error[execution_shard.wait]: shard {child_id}: {error}"
                )));
            }
        }
    };
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            child.finish().map_err(|error| {
                format!("error[execution_shard.terminate]: stop shard {child_id}: {error}")
            })?;
            let _ = writer.join();
            let _ = stdout_reader.join();
            if let Some(reader) = stderr_reader {
                let _ = reader.join();
            }
            return Err(error);
        }
    };
    let write_result = writer
        .join()
        .map_err(|_| "error[execution_shard.capture]: stdin writer panicked".to_string())?;
    let stdout = join_reader(stdout_reader, "stdout")?;
    let stderr = stderr_reader
        .map(|reader| join_reader(reader, "stderr"))
        .transpose()?
        .unwrap_or_default();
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
    if allows_application_output && !forward_stderr && !stderr.is_empty() {
        let application_stderr = std::str::from_utf8(&stderr).map_err(|error| {
            lifecycle.crash(format!(
                "error[execution_shard.protocol]: shard {child_id} wrote non-UTF-8 application stderr: {error}"
            ))
        })?;
        std::io::stderr()
            .write_all(application_stderr.as_bytes())
            .map_err(|error| {
                VmRuntimeError::sourced("execution_shard.capture", "transfer child output", error)
            })?;
    }
    let (application_stdout, response) =
        split_response(&stdout).map_err(|error| lifecycle.crash(error))?;
    if !application_stdout.is_empty() && !allows_application_output {
        return Err(lifecycle.crash(format!(
            "error[execution_shard.protocol]: shard {child_id} wrote unexpected stdout before its response frame: {}",
            bounded_diagnostic(application_stdout)
        )));
    }
    let application_stdout = std::str::from_utf8(application_stdout).map_err(|error| {
        lifecycle.crash(format!(
            "error[execution_shard.protocol]: shard {child_id} wrote non-UTF-8 application stdout: {error}"
        ))
    })?;
    let result = match decode_response(response).map_err(|error| lifecycle.crash(error))? {
        Reply::Success(response) => {
            lifecycle.complete(response.admission)?;
            Ok(response.fields)
        }
        Reply::Failure(message) => Err(VmRuntimeError::message(message)),
    };
    // Release application stdout only after validating the result frame.
    if application_output_policy == ApplicationOutputPolicy::Return {
        for line in application_stdout.lines() {
            output(line);
        }
        if let Ok(fields) = &result {
            if returns_status {
                return result;
            }
            for field in fields {
                output(field);
            }
        }
    }
    result
}

fn join_reader(
    handle: thread::JoinHandle<VmRuntimeResult<Vec<u8>>>,
    stream: &str,
) -> VmRuntimeResult<Vec<u8>> {
    handle
        .join()
        .map_err(|_| format!("error[execution_shard.capture]: {stream} reader panicked"))?
}

fn read_bounded(mut input: impl Read, maximum: usize) -> VmRuntimeResult<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    let mut total = 0usize;
    let mut overflow = false;
    loop {
        let count = input.read(&mut buffer).map_err(|error| {
            VmRuntimeError::sourced("execution_shard.capture", "transfer child output", error)
        })?;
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
        )
        .into());
    }
    Ok(output)
}

/// Forward authorized diagnostics as they arrive. Keep only a partial
/// UTF-8 scalar across reads. Protocol frames and captured output remain bounded.
fn forward_diagnostics(mut input: impl Read, mut output: impl Write) -> VmRuntimeResult<()> {
    let transfer =
        |error| VmRuntimeError::sourced("execution_shard.capture", "transfer child output", error);
    let mut buffer = [0_u8; 8 * 1024];
    let mut pending = 0;
    loop {
        let count = match input.read(&mut buffer[pending..]) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result.map_err(transfer)?,
        };
        if count == 0 {
            break;
        }
        let length = pending + count;
        let end = match std::str::from_utf8(&buffer[..length]) {
            Ok(_) => length,
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(error) => {
                return Err(format!(
                    "error[execution_shard.protocol]: non-UTF-8 application stderr: {error}"
                )
                .into())
            }
        };
        if end > 0 {
            output.write_all(&buffer[..end]).map_err(transfer)?;
            output.flush().map_err(transfer)?;
        }
        buffer.copy_within(end..length, 0);
        pending = length - end;
    }
    if pending != 0 {
        return Err("error[execution_shard.protocol]: incomplete UTF-8 application stderr".into());
    }
    Ok(())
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

#[cfg(test)]
#[path = "execution_shard_process_test.rs"]
mod tests;
