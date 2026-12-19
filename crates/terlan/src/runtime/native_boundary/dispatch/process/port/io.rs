//! Nonblocking child pipes. Only a live, owner-checked handle can make progress.
use super::{
    dispatch_resource_error, failure, Bridge, DispatchError, ResourceStore, ResourceValue,
};
use crate::terlan_native_boundary::cancellation::NativeBoundaryCancellationToken;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// A read may return fewer bytes than requested, as for any byte stream.
const READ_CHUNK: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct Progress {
    written: usize,
    started: Option<Instant>,
}

fn pipes<'a>(
    store: &'a ResourceStore,
    owner: u64,
    args: &[Bridge],
) -> Result<std::sync::MutexGuard<'a, super::ChildPipes>, DispatchError> {
    let [Bridge::Handle(handle), ..] = args else {
        return Err(invalid());
    };
    let ResourceValue::ProcessPort(port) = store
        .get_for_owner(*handle, owner)
        .map_err(dispatch_resource_error)?
    else {
        return Err(DispatchError::new("port.kind", "Expected a port handle", 0));
    };
    port.0
        .lock()
        .map_err(|_| DispatchError::new("port.lock", "Port lock failed", 0))
}

fn invalid() -> DispatchError {
    DispatchError::new("port.arguments", "Invalid port I/O arguments", 0)
}

fn success(value: Bridge) -> Bridge {
    Bridge::Record {
        name: "Ok".into(),
        fields: vec![("value".into(), value)],
    }
}

fn timeout(value: &Bridge) -> Result<Option<Duration>, DispatchError> {
    let Bridge::Record { fields, .. } = value else {
        return Err(invalid());
    };
    let [(key, option)] = fields.as_slice() else {
        return Err(invalid());
    };
    if key.trim_start_matches('#') != "milliseconds" {
        return Err(invalid());
    }
    match option {
        Bridge::Record { name, fields } if name == "None" && fields.is_empty() => Ok(None),
        Bridge::Record { name, fields } if name == "Some" => {
            let [(_, Bridge::Int(ms))] = fields.as_slice() else {
                return Err(invalid());
            };
            Ok(Some(Duration::from_millis(
                (*ms).try_into().map_err(|_| invalid())?,
            )))
        }
        _ => Err(invalid()),
    }
}

impl Progress {
    /// The registry borrows a descriptor while its owner and generation are live.
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn watch(
        store: &ResourceStore,
        owner: u64,
        args: &[Bridge],
        registry: &mio::Registry,
        token: Option<mio::Token>,
    ) -> Result<(), DispatchError> {
        use std::os::fd::AsRawFd;
        let pipes = pipes(store, owner, args)?;
        let (fd, interest) = if args.len() == 2 {
            (pipes.input.as_raw_fd(), mio::Interest::WRITABLE)
        } else {
            (pipes.output.as_raw_fd(), mio::Interest::READABLE)
        };
        let mut source = mio::unix::SourceFd(&fd);
        match token {
            Some(id) => registry.register(&mut source, id, interest),
            None => registry.deregister(&mut source),
        }
        .map_err(|e| DispatchError::new("port.readiness", e.to_string(), 0))
    }

    /// Returns a typed completion or leaves the same offset and deadline parked.
    pub(crate) fn attempt(
        &mut self,
        store: &ResourceStore,
        owner: u64,
        args: &[Bridge],
    ) -> Result<Option<Bridge>, DispatchError> {
        let mut pipes = pipes(store, owner, args)?;
        // Other targets still support process lifetime operations. Never run
        // a blocking read or write on the actor scheduler.
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Ok(Some(failure(
                "port_io_failed",
                "Nonblocking child pipes are unavailable on this target".into(),
            )));
        }
        let rest = &args[1..];
        let error = match rest {
            [Bridge::Bytes(bytes)] => {
                let pending = bytes.get(self.written..).ok_or_else(invalid)?;
                if pending.is_empty() {
                    return Ok(Some(success(Bridge::Unit)));
                }
                match pipes.input.write(pending) {
                    Ok(0) => io::Error::from(io::ErrorKind::WriteZero),
                    Ok(n) => {
                        self.written += n;
                        return Ok((self.written == bytes.len()).then(|| success(Bridge::Unit)));
                    }
                    Err(e) => e,
                }
            }
            [Bridge::Int(max), limit] => {
                if *max <= 0 {
                    return Ok(Some(failure(
                        "invalid_port_read_size",
                        "Expected a positive byte count".into(),
                    )));
                }
                let limit = timeout(limit)?;
                if let (Some(start), Some(duration)) = (self.started, limit) {
                    if start.elapsed() >= duration {
                        return Ok(Some(expired()));
                    }
                }
                self.started.get_or_insert_with(Instant::now);
                let mut buffer =
                    vec![0; usize::try_from(*max).unwrap_or(READ_CHUNK).min(READ_CHUNK)];
                match pipes.output.read(&mut buffer) {
                    Ok(0) => {
                        return Ok(Some(failure(
                            "port_end_of_stream",
                            "Child closed stdout".into(),
                        )))
                    }
                    Ok(n) => {
                        buffer.truncate(n);
                        return Ok(Some(success(Bridge::Bytes(buffer))));
                    }
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            && limit == Some(Duration::ZERO) =>
                    {
                        return Ok(Some(expired()))
                    }
                    Err(e) => e,
                }
            }
            _ => return Err(invalid()),
        };
        if matches!(
            error.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        ) {
            Ok(None)
        } else {
            Ok(Some(failure("port_io_failed", error.to_string())))
        }
    }

    pub(crate) fn remaining(&self, args: &[Bridge]) -> Result<Option<Duration>, DispatchError> {
        let ([_, _, limit], Some(start)) = (args, self.started) else {
            return Ok(None);
        };
        Ok(timeout(limit)?.map(|limit| limit.saturating_sub(start.elapsed())))
    }
}

fn expired() -> Bridge {
    failure("port_timeout", "Port read timed out".into())
}

/// Worker callers wait outside the VM scheduler, checking cancellation between waits.
pub(in super::super::super) fn run(
    store: &ResourceStore,
    owner: u64,
    args: &[Bridge],
    cancellation: Option<&NativeBoundaryCancellationToken>,
) -> Result<Bridge, DispatchError> {
    let mut progress = Progress::default();
    loop {
        super::super::super::resources::reject_cancelled(cancellation)?;
        if let Some(result) = progress.attempt(store, owner, args)? {
            return Ok(result);
        }
        let interval = Duration::from_millis(20);
        let wait = progress
            .remaining(args)?
            .map_or(interval, |limit| limit.min(interval));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let pipes = pipes(store, owner, args)?;
            use terlan_process_owner::pipe::wait as ready;
            let result = if args.len() == 2 {
                ready(&pipes.input, true, wait)
            } else {
                ready(&pipes.output, false, wait)
            };
            if let Err(e) = result {
                return Ok(failure("port_io_failed", e.to_string()));
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        std::thread::sleep(wait);
    }
}
