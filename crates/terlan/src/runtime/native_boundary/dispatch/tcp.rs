//! TCP operations stay with their owning shard. A suspended request owns
//! any connecting descriptor until it is transferred to the resource store.
mod resolve;

use super::args::dispatch_resource_error;
use super::io::{failure, success, timeout};
use super::{DispatchError, NativeBoundaryBridgeValue as Bridge};
use crate::runtime::native_image::control::process::Operation;
use crate::terlan_native_boundary::resource::{ResourceStore, ResourceValue, Socket};
use mio::net::{TcpListener, TcpStream};
use mio::{Interest, Registry, Token};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::task::Waker;
use std::time::{Duration, Instant};

type Completion = Result<Option<Bridge>, DispatchError>;

#[derive(Default)]
pub(crate) struct Progress {
    deadline: Option<(Instant, Duration)>,
    resolving: Option<mpsc::Receiver<io::Result<Vec<SocketAddr>>>>,
    addresses: std::vec::IntoIter<SocketAddr>,
    connecting: Option<TcpStream>,
    written: usize,
}

fn invalid() -> DispatchError {
    DispatchError::new("tcp.arguments", "Invalid TCP operation or handle kind", 0)
}

fn failed(error: io::Error) -> Bridge {
    failure("tcp_io_failed", error.to_string())
}

fn invalid_address() -> Bridge {
    failure("invalid_tcp_address", "Invalid TCP address or port".into())
}

fn lock<T>(socket: &Socket<T>) -> Result<MutexGuard<'_, T>, DispatchError> {
    socket
        .0
        .lock()
        .map_err(|_| DispatchError::new("tcp.lock", "Socket lock failed", 0))
}

fn socket<T>(socket: T) -> Socket<T> {
    Socket(Arc::new(Mutex::new(socket)))
}

fn insert(store: &mut ResourceStore, owner: u64, value: ResourceValue) -> Completion {
    let handle = store
        .insert_for_owner(owner, value)
        .map_err(dispatch_resource_error)?;
    Ok(Some(success(Bridge::Handle(handle))))
}

fn listen(store: &mut ResourceStore, owner: u64, address: &str, backlog: i64) -> Completion {
    let Ok(backlog @ 1..) = i32::try_from(backlog) else {
        return Ok(Some(failure(
            "invalid_tcp_backlog",
            "Expected a positive TCP backlog".into(),
        )));
    };
    let Ok(address) = address.parse::<SocketAddr>() else {
        return Ok(Some(invalid_address()));
    };
    let bind = || -> io::Result<TcpListener> {
        let listener = socket2::Socket::new(
            socket2::Domain::for_address(address),
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )?;
        listener.set_nonblocking(true)?;
        listener.bind(&address.into())?;
        listener.listen(backlog)?;
        Ok(TcpListener::from_std(listener.into()))
    };
    match bind() {
        Ok(listener) => insert(store, owner, ResourceValue::TcpListener(socket(listener))),
        Err(e) => Ok(Some(failed(e))),
    }
}

fn pending(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

impl Progress {
    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|(start, limit)| limit.saturating_sub(start.elapsed()))
    }

    pub(crate) fn attempt(
        &mut self,
        store: &mut ResourceStore,
        owner: u64,
        operation: Operation,
        args: &[Bridge],
        wake: &Waker,
    ) -> Completion {
        let limit = match (operation, args) {
            (Operation::TcpConnect, [_, _, limit])
            | (Operation::TcpReceive, [_, _, limit])
            | (Operation::TcpAccept, [_, limit]) => timeout(limit)?,
            _ => None,
        };
        if let Some(duration) = limit {
            if self.remaining() == Some(Duration::ZERO) {
                // A stale or foreign handle must never produce a normal timeout.
                if let [Bridge::Handle(handle), ..] = args {
                    store
                        .get_for_owner(*handle, owner)
                        .map_err(dispatch_resource_error)?;
                }
                return Ok(Some(expired()));
            }
            self.deadline
                .get_or_insert_with(|| (Instant::now(), duration));
        }
        let result = match (operation, args) {
            (Operation::TcpListen, [Bridge::Text(address)]) => listen(store, owner, address, 128),
            (Operation::TcpListenWithBacklog, [Bridge::Text(address), Bridge::Int(backlog)]) => {
                listen(store, owner, address, *backlog)
            }
            (Operation::TcpConnect, [Bridge::Text(host), Bridge::Int(port), _]) => {
                self.connect(store, owner, host, *port, wake)
            }
            (_, [Bridge::Handle(handle), rest @ ..]) => {
                let value = store
                    .get_for_owner(*handle, owner)
                    .map_err(dispatch_resource_error)?;
                match (operation, value, rest) {
                    (Operation::TcpClose, ResourceValue::TcpSocket(_), [])
                    | (Operation::TcpCloseListener, ResourceValue::TcpListener(_), []) => {
                        store
                            .dispose_for_owner(*handle, owner)
                            .map_err(dispatch_resource_error)?;
                        Ok(Some(Bridge::Unit))
                    }
                    (Operation::TcpLocalPort, ResourceValue::TcpListener(listener), []) => {
                        Ok(Some(match lock(listener)?.local_addr() {
                            Ok(addr) => success(Bridge::Int(addr.port().into())),
                            Err(e) => failed(e),
                        }))
                    }
                    (Operation::TcpAccept, ResourceValue::TcpListener(listener), [_]) => {
                        let accepted = lock(listener)?.accept();
                        match accepted {
                            Ok((stream, _)) => {
                                insert(store, owner, ResourceValue::TcpSocket(socket(stream)))
                            }
                            Err(e) if pending(&e) => Ok(None),
                            Err(e) => Ok(Some(failed(e))),
                        }
                    }
                    (
                        Operation::TcpSend,
                        ResourceValue::TcpSocket(stream),
                        [Bridge::Bytes(bytes)],
                    ) => {
                        let Some(bytes) = bytes.get(self.written..) else {
                            return Err(invalid());
                        };
                        if bytes.is_empty() {
                            return Ok(Some(success(Bridge::Unit)));
                        }
                        match lock(stream)?.write(bytes) {
                            Ok(0) => Ok(Some(failed(io::ErrorKind::WriteZero.into()))),
                            Ok(n) => {
                                self.written += n;
                                Ok((n == bytes.len()).then(|| success(Bridge::Unit)))
                            }
                            Err(e) if pending(&e) => Ok(None),
                            Err(e) => Ok(Some(failed(e))),
                        }
                    }
                    (
                        Operation::TcpReceive,
                        ResourceValue::TcpSocket(stream),
                        [Bridge::Int(max), _],
                    ) => {
                        if *max <= 0 {
                            return Ok(Some(failure(
                                "invalid_tcp_read_size",
                                "Expected a positive byte count".into(),
                            )));
                        }
                        let mut bytes = vec![0; (*max).min(65536) as usize];
                        match lock(stream)?.read(&mut bytes) {
                            Ok(0) => Ok(Some(failure(
                                "tcp_end_of_stream",
                                "Peer closed output".into(),
                            ))),
                            Ok(n) => {
                                bytes.truncate(n);
                                Ok(Some(success(Bridge::Bytes(bytes))))
                            }
                            Err(e) if pending(&e) => Ok(None),
                            Err(e) => Ok(Some(failed(e))),
                        }
                    }
                    _ => Err(invalid()),
                }
            }
            _ => Err(invalid()),
        }?;
        Ok(result.or_else(|| (self.remaining() == Some(Duration::ZERO)).then(expired)))
    }

    fn connect(
        &mut self,
        store: &mut ResourceStore,
        owner: u64,
        host: &str,
        port: i64,
        wake: &Waker,
    ) -> Completion {
        let Ok(port @ 1..) = u16::try_from(port) else {
            return Ok(Some(invalid_address()));
        };
        if host.is_empty() || host.contains('\0') {
            return Ok(Some(invalid_address()));
        }
        if let Some(stream) = self.connecting.take() {
            let error = match stream.take_error() {
                Ok(None) => match stream.peer_addr() {
                    Ok(_) => return insert(store, owner, ResourceValue::TcpSocket(socket(stream))),
                    Err(e) if pending(&e) || e.kind() == io::ErrorKind::NotConnected => {
                        self.connecting = Some(stream);
                        return Ok(None);
                    }
                    Err(e) => e,
                },
                Ok(Some(e)) | Err(e) => e,
            };
            if self.addresses.len() == 0 {
                return Ok(Some(failed(error)));
            }
        } else if let Some(receiver) = &self.resolving {
            match receiver.try_recv() {
                Ok(Ok(addrs)) => {
                    self.addresses = addrs.into_iter();
                    self.resolving = None;
                }
                Ok(Err(e)) => return Ok(Some(failed(e))),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Ok(Some(failed(io::Error::other("TCP resolver unavailable"))))
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(None),
            }
        } else if let Ok(ip) = host.parse() {
            self.addresses = vec![SocketAddr::new(ip, port)].into_iter();
        } else {
            match resolve::query(host, port, wake) {
                Ok(query) => {
                    self.resolving = Some(query);
                    return Ok(None);
                }
                Err(e) => return Ok(Some(failed(e))),
            }
        }
        while let Some(address) = self.addresses.next() {
            match TcpStream::connect(address) {
                Ok(stream) => {
                    self.connecting = Some(stream);
                    return Ok(None);
                }
                Err(e) if self.addresses.len() == 0 => return Ok(Some(failed(e))),
                Err(_) => continue,
            }
        }
        Ok(Some(invalid_address()))
    }

    pub(crate) fn watch(
        &mut self,
        store: &ResourceStore,
        owner: u64,
        operation: Operation,
        args: &[Bridge],
        registry: &Registry,
        token: Option<Token>,
    ) -> Result<(), DispatchError> {
        let watch = |source: &mut dyn mio::event::Source, interest| {
            match token {
                Some(id) => registry.register(source, id, interest),
                None => registry.deregister(source),
            }
            .map_err(|e| DispatchError::new("tcp.readiness", e.to_string(), 0))
        };
        if let Some(stream) = &mut self.connecting {
            return watch(stream, Interest::WRITABLE);
        }
        if self.resolving.is_some() {
            return Ok(());
        }
        let [Bridge::Handle(handle), ..] = args else {
            return Err(invalid());
        };
        match store
            .get_for_owner(*handle, owner)
            .map_err(dispatch_resource_error)?
        {
            ResourceValue::TcpListener(listener) => {
                watch(&mut *lock(listener)?, Interest::READABLE)
            }
            ResourceValue::TcpSocket(stream) => watch(
                &mut *lock(stream)?,
                if matches!(operation, Operation::TcpSend) {
                    Interest::WRITABLE
                } else {
                    Interest::READABLE
                },
            ),
            _ => Err(invalid()),
        }
    }
}

fn expired() -> Bridge {
    failure("tcp_timeout", "TCP operation timed out".into())
}

#[cfg(test)]
#[path = "tcp_test.rs"]
mod tests;
