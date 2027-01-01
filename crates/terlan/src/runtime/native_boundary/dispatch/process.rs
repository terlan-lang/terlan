//! Bounded child-process execution for trusted VM tooling capabilities.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::terlan_native_boundary::cancellation::NativeBoundaryCancellationToken;

use super::{DispatchError, NativeBoundaryValue};

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod command_capture;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use command_capture::{
    capture_optional_tool_command, capture_tool_command, capture_tool_command_with_launch,
    ToolCommandError,
};
mod pipe_scope;
mod request_owner;
use request_owner::spawn_request;
mod response;
use pipe_scope::PipeScope;
use response::{process_error, process_output};
use terlan_process_owner::OwnedChild;

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod owned_child_test;

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod pipe_scope_test;

// Trusted build and publication tools may enclose multi-hour validation stages.
const MAX_TIMEOUT_MS: u64 = 6 * 60 * 60 * 1000;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_STDIN_BYTES: usize = 1024 * 1024;

pub(super) fn run_process(
    args: &[NativeBoundaryValue],
    cancellation: Option<&NativeBoundaryCancellationToken>,
) -> Result<NativeBoundaryValue, DispatchError> {
    let request = match parse_request(args) {
        Ok(request) => request,
        Err((message, program)) => return Ok(process_error("invalid_request", message, program)),
    };
    execute(request, cancellation)
}

struct ProcessRequest {
    program: String,
    arguments: Vec<String>,
    working_directory: Option<String>,
    environment: Vec<(String, String)>,
    removed_environment: Vec<String>,
    stdin: Vec<u8>,
    timeout: Duration,
    output_limit: usize,
}

enum ProcessCompletion {
    Status(std::process::ExitStatus),
    Failure(&'static str, String),
}

fn parse_request(args: &[NativeBoundaryValue]) -> Result<ProcessRequest, (String, String)> {
    let Some(NativeBoundaryValue::Record { fields, .. }) = args.first() else {
        return Err(("process request must be Command".to_string(), String::new()));
    };
    let program = text_field(fields, "program")?.to_string();
    if program.is_empty() {
        return Err(("program must not be empty".to_string(), program));
    }
    let arguments = text_list_field(fields, "arguments", &program)?;
    let working_directory = optional_text_field(fields, "working_directory", &program)?;
    let environment = environment_field(fields, &program)?;
    let removed_environment = text_list_field(fields, "removed_environment", &program)?;
    let stdin = text_field(fields, "stdin")?.as_bytes().to_vec();
    if stdin.len() > MAX_STDIN_BYTES {
        return Err((format!("stdin exceeds {MAX_STDIN_BYTES} bytes"), program));
    }
    let timeout_ms = positive_usize_field(fields, "timeout_ms", MAX_TIMEOUT_MS as usize)?;
    let output_limit = positive_usize_field(fields, "output_limit_bytes", MAX_OUTPUT_BYTES)?;
    Ok(ProcessRequest {
        program,
        arguments,
        working_directory,
        environment,
        removed_environment,
        stdin,
        timeout: Duration::from_millis(timeout_ms as u64),
        output_limit,
    })
}

fn execute(
    request: ProcessRequest,
    cancellation: Option<&NativeBoundaryCancellationToken>,
) -> Result<NativeBoundaryValue, DispatchError> {
    let program = request.program.clone();
    match capture(request, cancellation) {
        Ok(output) => Ok(process_output(
            output.status.code().map(i64::from).unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )),
        Err(CaptureFailure::Process(code, message)) => Ok(process_error(code, message, program)),
        Err(CaptureFailure::MissingProgram(message)) => {
            Ok(process_error("spawn_failed", message, program))
        }
        Err(CaptureFailure::Pipe(error)) => Err(error),
    }
}

#[derive(Debug)]
enum CaptureFailure {
    Process(&'static str, String),
    MissingProgram(String),
    Pipe(DispatchError),
}

impl From<DispatchError> for CaptureFailure {
    fn from(error: DispatchError) -> Self {
        Self::Pipe(error)
    }
}

fn capture(
    request: ProcessRequest,
    cancellation: Option<&NativeBoundaryCancellationToken>,
) -> Result<std::process::Output, CaptureFailure> {
    capture_command(
        &mut configured_command(&request),
        request.stdin,
        request.timeout,
        request.output_limit,
        cancellation,
        |command| spawn_request(command, true).map(Some),
        |_| Ok(()),
    )
}

fn capture_command(
    command: &mut Command,
    input_bytes: Vec<u8>,
    timeout: Duration,
    output_limit: usize,
    cancellation: Option<&NativeBoundaryCancellationToken>,
    spawn: impl FnOnce(&mut Command) -> std::io::Result<Option<OwnedChild>>,
    launched: impl FnOnce(u32) -> Result<(), String>,
) -> Result<std::process::Output, CaptureFailure> {
    let started = Instant::now();
    let pipes = PipeScope::new(started, timeout, cancellation);
    if let Some((code, message)) = pipes.failure() {
        return Err(CaptureFailure::Process(code, message));
    }
    let mut child = spawn(command)
        .map_err(|error| {
            CaptureFailure::Process("spawn_failed", format!("cannot spawn child: {error}"))
        })?
        .ok_or_else(|| {
            CaptureFailure::MissingProgram(format!(
                "cannot spawn child: program `{}` was not found",
                command.get_program().to_string_lossy()
            ))
        })?;
    launched(child.id())
        .map_err(|message| CaptureFailure::Process("launch_observation_failed", message))?;
    let input = child
        .take_stdin()
        .map(|pipe| pipes.wrap(pipe))
        .transpose()
        .map_err(pipe_setup_error)?;
    let stdout = child
        .take_stdout()
        .ok_or_else(|| DispatchError::new("process.pipe", "child stdout pipe is unavailable", 0))?;
    let stderr = child
        .take_stderr()
        .ok_or_else(|| DispatchError::new("process.pipe", "child stderr pipe is unavailable", 0))?;
    let stdout = pipes.wrap(stdout).map_err(pipe_setup_error)?;
    let stderr = pipes.wrap(stderr).map_err(pipe_setup_error)?;
    let input_thread = std::thread::spawn(move || {
        if let Some(mut input) = input {
            let _ = input.write_all(&input_bytes);
        }
    });
    let total = Arc::new(AtomicUsize::new(0));
    let overflow = Arc::new(AtomicBool::new(false));
    let stdout_thread = read_bounded(stdout, output_limit, &total, &overflow);
    let stderr_thread = read_bounded(stderr, output_limit, &total, &overflow);
    let completion = wait_for_child(&mut child, started, timeout, &overflow, cancellation);
    let status = match completion {
        ProcessCompletion::Failure(code, message) => {
            pipes.stop();
            child.finish().map_err(|error| {
                DispatchError::new(
                    "process.cleanup",
                    format!("cannot terminate child: {error}"),
                    0,
                )
            })?;
            join_input(input_thread);
            let _ = join_output(stdout_thread);
            let _ = join_output(stderr_thread);
            return Err(CaptureFailure::Process(code, message));
        }
        ProcessCompletion::Status(status) => status,
    };
    let drain_failure = pipes.drain(&overflow, || {
        input_thread.is_finished() && stdout_thread.is_finished() && stderr_thread.is_finished()
    });
    join_input(input_thread);
    let stdout = join_output(stdout_thread);
    let stderr = join_output(stderr_thread);
    if let Some((code, message)) = drain_failure.or_else(|| pipes.failure()) {
        return Err(CaptureFailure::Process(code, message));
    }
    let stdout = stdout?;
    let stderr = stderr?;
    // A short-lived child can exit before the owner observes reader overflow.
    if overflow.load(Ordering::Acquire) {
        return Err(CaptureFailure::Process(
            "output_limit_exceeded",
            "child output exceeded its byte limit".to_string(),
        ));
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn pipe_setup_error(error: std::io::Error) -> DispatchError {
    DispatchError::new(
        "process.pipe",
        format!("cannot configure child pipe: {error}"),
        0,
    )
}

fn configured_command(request: &ProcessRequest) -> Command {
    let mut command = Command::new(&request.program);
    command
        .args(&request.arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(directory) = &request.working_directory {
        command.current_dir(directory);
    }
    for key in &request.removed_environment {
        command.env_remove(key);
    }
    for (key, value) in &request.environment {
        command.env(key, value);
    }
    command
}

fn wait_for_child(
    child: &mut OwnedChild,
    started: Instant,
    timeout: Duration,
    overflow: &AtomicBool,
    cancellation: Option<&NativeBoundaryCancellationToken>,
) -> ProcessCompletion {
    loop {
        if cancellation.is_some_and(NativeBoundaryCancellationToken::is_cancelled) {
            return ProcessCompletion::Failure(
                "cancelled",
                "child process was cancelled".to_string(),
            );
        }
        if overflow.load(Ordering::Acquire) {
            return ProcessCompletion::Failure(
                "output_limit_exceeded",
                "child output exceeded its byte limit".to_string(),
            );
        }
        if started.elapsed() >= timeout {
            return ProcessCompletion::Failure(
                "timed_out",
                "child process exceeded its wall-clock timeout".to_string(),
            );
        }
        match child.try_wait() {
            Ok(Some(status)) => return ProcessCompletion::Status(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            Err(error) => {
                return ProcessCompletion::Failure(
                    "spawn_failed",
                    format!("cannot wait for child: {error}"),
                )
            }
        }
    }
}

fn read_bounded(
    mut reader: impl Read + Send + 'static,
    limit: usize,
    total: &Arc<AtomicUsize>,
    overflow: &Arc<AtomicBool>,
) -> std::thread::JoinHandle<std::io::Result<Vec<u8>>> {
    let total = Arc::clone(total);
    let overflow = Arc::clone(overflow);
    std::thread::spawn(move || {
        let mut captured = Vec::new();
        let mut buffer = [0_u8; 8192];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                return Ok(captured);
            }
            let previous = total.fetch_add(count, Ordering::AcqRel);
            if previous.saturating_add(count) > limit {
                overflow.store(true, Ordering::Release);
            }
            let remaining = limit.saturating_sub(previous);
            captured.extend_from_slice(&buffer[..count.min(remaining)]);
        }
    })
}

fn join_input(thread: std::thread::JoinHandle<()>) {
    let _ = thread.join();
}

fn join_output(
    thread: std::thread::JoinHandle<std::io::Result<Vec<u8>>>,
) -> Result<Vec<u8>, DispatchError> {
    thread
        .join()
        .map_err(|_| DispatchError::new("process.pipe", "child pipe reader panicked", 0))?
        .map_err(|error| {
            DispatchError::new(
                "process.pipe",
                format!("cannot read child output: {error}"),
                0,
            )
        })
}

fn field<'a>(
    fields: &'a [(String, NativeBoundaryValue)],
    name: &str,
) -> Result<&'a NativeBoundaryValue, (String, String)> {
    fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value)
        .ok_or_else(|| (format!("Command is missing `{name}`"), String::new()))
}

fn text_field<'a>(
    fields: &'a [(String, NativeBoundaryValue)],
    name: &str,
) -> Result<&'a str, (String, String)> {
    match field(fields, name)? {
        NativeBoundaryValue::Text(value) => Ok(value),
        _ => Err((format!("Command `{name}` must be String"), String::new())),
    }
}

fn text_list_field(
    fields: &[(String, NativeBoundaryValue)],
    name: &str,
    program: &str,
) -> Result<Vec<String>, (String, String)> {
    let NativeBoundaryValue::List(values) = field(fields, name)? else {
        return Err((
            format!("Command `{name}` must be List[String]"),
            program.into(),
        ));
    };
    values
        .iter()
        .map(|value| match value {
            NativeBoundaryValue::Text(value) => Ok(value.clone()),
            _ => Err((
                format!("Command `{name}` must contain only String values"),
                program.into(),
            )),
        })
        .collect()
}

fn optional_text_field(
    fields: &[(String, NativeBoundaryValue)],
    name: &str,
    program: &str,
) -> Result<Option<String>, (String, String)> {
    match field(fields, name)? {
        NativeBoundaryValue::OptionalText(value) => Ok(value.clone()),
        NativeBoundaryValue::Record { name, fields } if name == "None" && fields.is_empty() => {
            Ok(None)
        }
        NativeBoundaryValue::Record { name, fields } if name == "Some" => {
            let value = text_field(fields, "value")?;
            Ok(Some(value.to_string()))
        }
        _ => Err((
            format!("Command `{name}` must be Option[String]"),
            program.into(),
        )),
    }
}

fn environment_field(
    fields: &[(String, NativeBoundaryValue)],
    program: &str,
) -> Result<Vec<(String, String)>, (String, String)> {
    let NativeBoundaryValue::List(entries) = field(fields, "environment")? else {
        return Err((
            "Command `environment` must be List[EnvironmentEntry]".to_string(),
            program.into(),
        ));
    };
    entries
        .iter()
        .map(|entry| {
            let NativeBoundaryValue::Record { fields, .. } = entry else {
                return Err((
                    "Command environment must contain EnvironmentEntry values".to_string(),
                    program.into(),
                ));
            };
            Ok((
                text_field(fields, "key")?.to_string(),
                text_field(fields, "value")?.to_string(),
            ))
        })
        .collect()
}

fn positive_usize_field(
    fields: &[(String, NativeBoundaryValue)],
    name: &str,
    maximum: usize,
) -> Result<usize, (String, String)> {
    let NativeBoundaryValue::Int(value) = field(fields, name)? else {
        return Err((format!("Command `{name}` must be Int"), String::new()));
    };
    let value = usize::try_from(*value)
        .ok()
        .filter(|value| *value > 0 && *value <= maximum)
        .ok_or_else(|| {
            (
                format!("Command `{name}` must be between 1 and {maximum}"),
                String::new(),
            )
        })?;
    Ok(value)
}
