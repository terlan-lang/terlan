//! Supervisor handle for one fixed-scheduler protocol service.

#[cfg(test)]
use std::net::SocketAddr;
use std::sync::Arc;
use std::thread;

use super::{VmProtocolControl, VmProtocolControlPort};

/// One ready protocol listener and all fixed scheduler threads that own it.
pub(crate) struct VmProtocolTaskServer {
    #[cfg(test)]
    pub(super) address: Option<SocketAddr>,
    controls: Vec<Arc<VmProtocolControlPort>>,
    threads: Vec<thread::JoinHandle<Result<(), String>>>,
    pub(super) ingresses: Vec<Arc<super::VmProtocolShardIngress>>,
    stopped: bool,
}

impl VmProtocolTaskServer {
    /// Sample reserved protocol slots, capacity and saturated scheduler count.
    /// Connections in transit and owner-local work both reserve slots. Clamp
    /// the brief overage while a failed reservation is being rolled back.
    #[cfg(unix)]
    pub(crate) fn pressure(&self) -> (usize, usize, usize) {
        let limit = super::MAX_TASKS_PER_SHARD;
        let mut reserved = 0;
        let mut full = 0;
        for owner in &self.ingresses {
            let load = owner.load().min(limit);
            reserved += load;
            full += usize::from(load == limit);
        }
        (reserved, self.ingresses.len() * limit, full)
    }

    /// Creates a ready supervisor handle after every owner reports readiness.
    pub(super) fn new(
        controls: Vec<Arc<VmProtocolControlPort>>,
        threads: Vec<thread::JoinHandle<Result<(), String>>>,
    ) -> Self {
        Self {
            #[cfg(test)]
            address: None,
            controls,
            threads,
            ingresses: Vec::new(),
            stopped: false,
        }
    }

    /// Returns the exact bound listener address advertised by this service.
    #[cfg(test)]
    pub(crate) const fn local_addr(&self) -> SocketAddr {
        self.address
            .expect("TCP test helper supplied listener address")
    }

    /// Wake every owner to close the listener and repoll active protocols.
    pub(crate) fn begin_drain(&self) {
        use std::sync::atomic::Ordering;
        self.ingresses[0]
            .capacity
            .draining
            .store(true, Ordering::Release);
        for control in &self.controls {
            let _ = control.poll_waker.wake();
        }
    }

    /// The acceptor acknowledges closure after publishing its last admissions.
    /// Reservations include connections still queued for another owner.
    pub(crate) fn drained(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.ingresses[0]
            .capacity
            .listener_closed
            .load(Ordering::Acquire)
            && self.ingresses.iter().all(|owner| owner.load() == 0)
    }

    /// Detect owner termination while the supervisor is waiting for a signal.
    pub(crate) fn owner_exited(&self) -> bool {
        self.threads.iter().any(thread::JoinHandle::is_finished)
    }

    /// Stops admission, drops connection futures, and joins every scheduler.
    pub(crate) fn stop(&mut self) -> Result<(), String> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        if let Some(owner) = self.ingresses.first() {
            owner
                .capacity
                .stopping
                .store(true, std::sync::atomic::Ordering::Release);
        }
        stop_protocol_threads(&self.controls);
        join_protocol_threads(&mut self.threads)
    }

    /// Waits until every protocol scheduler exits or one reports failure.
    #[cfg(any(
        not(unix),
        test,
        not(feature = "serve-runtime-bin"),
        feature = "native-codegen"
    ))]
    pub(crate) fn join(mut self) -> Result<(), String> {
        let result = join_protocol_threads(&mut self.threads);
        self.stopped = true;
        result
    }
}

impl Drop for VmProtocolTaskServer {
    /// Prevents a dropped supervisor from leaving detached protocol owners.
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Publishes one shutdown command to every fixed protocol owner.
pub(super) fn stop_protocol_threads(controls: &[Arc<VmProtocolControlPort>]) {
    for control in controls {
        let _ = control.messages.push(VmProtocolControl::Shutdown);
        let _ = control.poll_waker.wake();
    }
}

/// Joins every protocol owner and returns the first deterministic failure.
pub(super) fn join_protocol_threads(
    threads: &mut Vec<thread::JoinHandle<Result<(), String>>>,
) -> Result<(), String> {
    let mut first_error = None;
    for thread in threads.drain(..) {
        let result = thread.join().map_err(|_| {
            "error[vm.protocol_scheduler]: fixed protocol scheduler panicked".to_string()
        });
        let result = result.and_then(|result| result);
        if first_error.is_none() {
            first_error = result.err();
        }
    }
    first_error.map_or(Ok(()), Err)
}
