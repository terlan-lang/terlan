//! Incremental actor-owned process output. One queued chunk plus one in flight.
use super::response::{process_error, result_record};
use super::*;
use crate::terlan_native_boundary::handle::NativeBoundaryHandle;
use crate::terlan_native_boundary::resource::{ResourceStore, ResourceValue};
use std::thread::JoinHandle;
use NativeBoundaryValue as Value;

type Failure = (&'static str, String);
type Completion = Result<i64, Failure>;
type Piece = (&'static str, Vec<u8>);

/// Actor-owned stream resource. Last release stops and reaps the child.
#[derive(Clone)]
pub struct ProcessStream(Arc<Mutex<Reader>>);

impl PartialEq for ProcessStream {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for ProcessStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProcessStream")
    }
}

struct Reader {
    program: String,
    stop: Arc<AtomicBool>,
    output: mpsc::Receiver<Piece>,
    worker: Option<JoinHandle<Completion>>,
    deadline: Instant,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

impl Reader {
    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn failed(error: impl std::fmt::Display) -> Failure {
    ("spawn_failed", error.to_string())
}

fn expired() -> Failure {
    ("timed_out", "stream exceeded process timeout".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn start(request: ProcessRequest, size: usize) -> Result<ProcessStream, Failure> {
    let deadline = Instant::now() + request.timeout;
    let mut child = spawn_request(&mut configured_command(&request), true).map_err(failed)?;
    let input = child.take_stdin().ok_or_else(|| failed("missing stdin"))?;
    let mut stdout = child
        .take_stdout()
        .ok_or_else(|| failed("missing stdout"))?;
    let mut stderr = child
        .take_stderr()
        .ok_or_else(|| failed("missing stderr"))?;
    use terlan_process_owner::pipe::set_nonblocking;
    set_nonblocking(&input).map_err(failed)?;
    set_nonblocking(&stdout).map_err(failed)?;
    set_nonblocking(&stderr).map_err(failed)?;
    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = stop.clone();
    let (tx, output) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("terlan-child-stream".into())
        .spawn(move || {
            let mut stdin = Some(input);
            let mut written = 0;
            let mut left = request.output_limit;
            let mut readers: [(&str, &mut dyn Read, bool); 2] =
                [("stdout", &mut stdout, true), ("stderr", &mut stderr, true)];
            let mut index = 0;
            let mut pending = None;
            let mut status = None;
            let mut buf = vec![0; size];
            loop {
                if cancelled.load(Ordering::Acquire) {
                    return Err(("cancelled", "stream closed".into()));
                }
                if Instant::now() >= deadline {
                    return Err(expired());
                }
                if status.is_none() {
                    status = child.try_wait().map_err(failed)?;
                }
                let mut progress = false;
                if let Some(pipe) = stdin.as_mut() {
                    if written == request.stdin.len() {
                        stdin = None;
                    } else {
                        match pipe.write(&request.stdin[written..]) {
                            Ok(n) => {
                                written += n;
                                progress = n > 0;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => stdin = None,
                            Err(e) if retry_io(&e) => (),
                            Err(e) => return Err(failed(e)),
                        }
                    }
                }
                if pending.is_none() {
                    for _ in 0..2 {
                        index ^= 1;
                        let (source, pipe, open) = &mut readers[index];
                        if !*open {
                            continue;
                        }
                        match pipe.read(&mut buf) {
                            Ok(0) => *open = false,
                            Ok(n) if n > left => {
                                return Err((
                                    "output_limit_exceeded",
                                    "combined output limit exceeded".into(),
                                ))
                            }
                            Ok(n) => {
                                left -= n;
                                pending = Some((*source, buf[..n].to_vec()));
                                break;
                            }
                            Err(e) if retry_io(&e) => (),
                            Err(e) => return Err(failed(e)),
                        }
                    }
                }
                if let Some(piece) = pending.take() {
                    match tx.try_send(piece) {
                        Ok(()) => progress = true,
                        Err(mpsc::TrySendError::Full(piece)) => pending = Some(piece),
                        Err(mpsc::TrySendError::Disconnected(_)) => {
                            return Err(("cancelled", "reader gone".into()))
                        }
                    }
                } else if let Some(exit) = status {
                    if readers.iter().all(|(_, _, open)| !open) {
                        return Ok(i64::from(exit.code().unwrap_or(-1)));
                    }
                }
                if !progress {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        })
        .map_err(failed)?;
    Ok(ProcessStream(Arc::new(Mutex::new(Reader {
        program: request.program,
        stop,
        output,
        worker: Some(worker),
        deadline,
    }))))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn retry_io(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn start(_: ProcessRequest, _: usize) -> Result<ProcessStream, Failure> {
    Err((
        "invalid_request",
        "nonblocking process pipes unavailable".into(),
    ))
}

fn ok(name: &str, fields: Vec<(String, Value)>) -> Value {
    result_record(
        "Ok",
        "value",
        Value::Record {
            name: name.into(),
            fields,
        },
    )
}

fn chunk(source: &str, data: Vec<u8>, status: i64) -> Value {
    ok(
        "Chunk",
        vec![
            ("source".into(), Value::Text(source.into())),
            ("data".into(), Value::Bytes(data)),
            ("status".into(), Value::Int(status)),
        ],
    )
}

impl Reader {
    fn next(&mut self) -> Result<Value, Failure> {
        if Instant::now() >= self.deadline {
            self.stop_and_join();
            return Err(expired());
        }
        match self.output.recv_timeout(Duration::from_millis(10)) {
            Ok((source, bytes)) => Ok(chunk(source, bytes, 0)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(chunk("pending", vec![], 0)),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let worker = self.worker.take().ok_or_else(|| failed("closed stream"))?;
                let status = worker
                    .join()
                    .map_err(|_| failed("stream thread failed"))??;
                Ok(chunk("exit", vec![], status))
            }
        }
    }
}

fn invalid(message: &str) -> Value {
    process_error("invalid_request", message, "")
}

pub(in super::super) fn dispatch(
    store: &mut ResourceStore,
    owner: u64,
    operation: &str,
    args: &[Value],
    cancellation: Option<&NativeBoundaryCancellationToken>,
) -> Result<Value, DispatchError> {
    let [Value::Record { fields, .. }] = args else {
        return Ok(invalid("invalid stream request"));
    };
    if operation == "std.system.process.open_stream" {
        let Ok(size) = positive_usize_field(fields, "chunk_bytes", 65536) else {
            return Ok(invalid("invalid chunk size"));
        };
        let Ok(command) = field(fields, "command") else {
            return Ok(invalid("missing command"));
        };
        let request = match parse_request(std::slice::from_ref(command)) {
            Ok(request) => request,
            Err((message, program)) => {
                return Ok(process_error("invalid_request", message, program))
            }
        };
        let program = request.program.clone();
        let stream = match start(request, size) {
            Ok(resource) => resource,
            Err((code, message)) => return Ok(process_error(code, message, program)),
        };
        let handle = store
            .insert_for_owner(owner, ResourceValue::ProcessStream(stream))
            .map_err(|e| DispatchError::new(e.code(), e.message(), 0))?;
        return Ok(ok(
            "Stream",
            vec![
                ("id".into(), Value::Int(handle.id as i64)),
                ("generation".into(), Value::Int(handle.generation as i64)),
            ],
        ));
    }
    let (Ok(Value::Int(id)), Ok(Value::Int(generation)), Ok(Value::Bool(close))) = (
        field(fields, "id"),
        field(fields, "generation"),
        field(fields, "close"),
    ) else {
        return Ok(invalid("invalid stream action"));
    };
    let handle = NativeBoundaryHandle {
        id: *id as u64,
        generation: *generation as u64,
    };
    let Ok(ResourceValue::ProcessStream(stream)) = store.get_for_owner(handle, owner) else {
        return Ok(invalid("closed or foreign process stream"));
    };
    if !close && !cancellation.is_some_and(NativeBoundaryCancellationToken::is_cancelled) {
        let mut reader = stream
            .0
            .lock()
            .map_err(|_| DispatchError::new("process.stream", "stream lock failed", 0))?;
        return Ok(match reader.next() {
            Ok(piece) => piece,
            Err((code, message)) => process_error(code, message, reader.program.clone()),
        });
    }
    store
        .dispose_for_owner(handle, owner)
        .map_err(|e| DispatchError::new(e.code(), e.message(), 0))?;
    Ok(chunk("closed", vec![], 0))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn expired_reader_waits_for_cleanup_before_reporting_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let command = super::owned_child_test::detached::start(dir.path(), "wait");
    let stream = start(command, 1).unwrap();
    let pid = super::owned_child_test::detached::worker(dir.path());
    let mut reader = stream.0.lock().unwrap();
    reader.deadline = Instant::now();
    assert_eq!(reader.next().unwrap_err().0, "timed_out");
    super::owned_child_test::detached::reaped(pid);
}
