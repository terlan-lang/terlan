//! Actor-owned nonblocking pipe and TCP I/O. Readiness is a hint, never a completion.
//! Only the original shard can validate a parked call and resume it once.

use super::*;
use crate::runtime::native_image::control::process::Operation;
use crate::terlan_native_boundary::dispatch::{
    NativeBoundaryBridgeValue, PortProgress, TcpProgress,
};
use std::collections::VecDeque;
use std::time::Duration;

struct Pending {
    owner: VmProcessId,
    suspension: PureNativeSuspension,
    wait: PureNativeCapabilityWait,
    args: Vec<NativeBoundaryBridgeValue>,
    progress: Progress,
}

enum Progress {
    Pipe(PortProgress),
    Tcp(Operation, TcpProgress),
}

impl Pending {
    fn remaining(&self) -> VmRuntimeResult<Option<Duration>> {
        match &self.progress {
            Progress::Pipe(pipe) => Ok(pipe
                .remaining(&self.args)
                .map_err(direct_std::dispatch_error)?),
            Progress::Tcp(_, tcp) => Ok(tcp.remaining()),
        }
    }

    fn watch(
        &mut self,
        store: &ResourceStore,
        registry: &mio::Registry,
        token: Option<mio::Token>,
    ) -> VmRuntimeResult<()> {
        match &mut self.progress {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Progress::Pipe(_) => {
                PortProgress::watch(store, self.owner.as_u64(), &self.args, registry, token)
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Progress::Pipe(_) => Ok(()),
            Progress::Tcp(operation, tcp) => tcp.watch(
                store,
                self.owner.as_u64(),
                *operation,
                &self.args,
                registry,
                token,
            ),
        }
        .map_err(direct_std::dispatch_error)?;
        Ok(())
    }
}

#[derive(Default)]
pub(in super::super) struct PendingIo {
    pending: VecDeque<Pending>,
}

/// Keep the validated transition tag through resumption. Package operation
/// names alone never grant access to native descriptors.
pub(super) fn operation(suspension: &PureNativeSuspension) -> Option<Operation> {
    Operation::parked(*suspension.arguments().first()?)
}

fn poll_error(error: std::io::Error) -> String {
    format!("error[io.readiness]: {error}")
}

impl PendingIo {
    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(in super::super) fn close(&mut self, owner: u64) {
        self.pending
            .retain(|pending| pending.owner.as_u64() != owner);
    }

    pub(super) fn submit(
        &mut self,
        operation: Operation,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
    ) -> VmRuntimeResult<()> {
        let args = direct_std::io_arguments(operation, owner.as_u64(), wait.request())?;
        let progress = if operation.capability() == "network" {
            Progress::Tcp(operation, TcpProgress::default())
        } else {
            Progress::Pipe(PortProgress::default())
        };
        self.pending.push_back(Pending {
            owner,
            suspension,
            wait,
            args,
            progress,
        });
        Ok(())
    }

    /// Check each pending call at most once per turn, then let other actors run.
    pub(super) fn advance(
        shard: &mut PureNativeExecutionShard,
        helpers: &mut VmPackageNativeHelpers,
        root: VmProcessId,
        execution: &mut Option<PureNativeExecution>,
        waker: &Waker,
    ) -> VmRuntimeResult<bool> {
        let mut completed = false;
        for _ in 0..helpers.pending_io.pending.len() {
            let Some(mut pending) = helpers.pending_io.pending.pop_front() else {
                break;
            };
            let owner = pending.owner;
            if !shard.register_capability_waker(owner, &pending.suspension, &pending.wait, waker)? {
                helpers.close_owner(owner.as_u64());
                if owner == root {
                    return Err("error[io.cancelled]: root actor exited".into());
                }
                continue;
            }
            let store = &mut helpers.direct_std_resources;
            let Some(reply) = (match &mut pending.progress {
                Progress::Pipe(pipe) => pipe.attempt(store, owner.as_u64(), &pending.args),
                Progress::Tcp(operation, tcp) => {
                    tcp.attempt(store, owner.as_u64(), *operation, &pending.args, waker)
                }
            })
            .map_err(direct_std::dispatch_error)?
            else {
                helpers.pending_io.pending.push_back(pending);
                continue;
            };
            shard.clear_mailbox_waker(owner);
            let value = direct_std::bridge_to_repl(store, owner.as_u64(), reply)?;
            completed = true;
            if owner == root {
                *execution = Some(shard.resume_capability_value_call(
                    owner,
                    pending.suspension,
                    pending.wait,
                    value,
                )?);
            } else if shard
                .resume_resident_capability_value_call(
                    owner,
                    pending.suspension,
                    pending.wait,
                    value,
                )
                .map_err(|error| fail_resident_capability(shard, helpers, owner, error))?
            {
                helpers.close_owner(owner.as_u64());
            }
        }
        Ok(completed)
    }

    /// Register only live descriptors for the duration of this park. No event
    /// token can resume an actor, including one whose descriptor was reused.
    pub(super) fn park(
        &mut self,
        store: &ResourceStore,
        mut limit: Duration,
        reactor: &mut Option<mio::Poll>,
        wake: &OwnerWake,
    ) -> VmRuntimeResult<()> {
        if self.pending.is_empty() && reactor.is_none() {
            std::thread::park_timeout(limit);
            return Ok(());
        };
        let Some(poll) = reactor else {
            let poll = mio::Poll::new().map_err(poll_error)?;
            let notify = mio::Waker::new(poll.registry(), mio::Token(0)).map_err(poll_error)?;
            wake.notify.set(notify).map_err(|_| "duplicate I/O waker")?;
            *reactor = Some(poll);
            // Recheck completions after switching away from thread::park.
            return Ok(());
        };
        for (index, pending) in self.pending.iter_mut().enumerate() {
            if let Some(remaining) = pending.remaining()? {
                limit = limit.min(remaining);
            }
            pending.watch(store, poll.registry(), Some(mio::Token(index + 1)))?;
        }
        let mut events = mio::Events::with_capacity(16);
        let result = poll.poll(&mut events, Some(limit));
        for pending in &mut self.pending {
            pending.watch(store, poll.registry(), None)?;
        }
        match result {
            Err(error) if error.kind() != std::io::ErrorKind::Interrupted => {
                Err(poll_error(error).into())
            }
            _ => Ok(()),
        }
    }
}
