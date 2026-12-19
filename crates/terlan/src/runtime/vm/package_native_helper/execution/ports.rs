//! Actor-owned nonblocking port I/O. Readiness is a hint, never a completion.
//! Only the original shard can validate a parked call and resume it once.

use super::*;
use crate::terlan_native_boundary::dispatch::{NativeBoundaryBridgeValue, PortProgress};
use std::collections::VecDeque;
use std::time::Duration;

struct Pending {
    owner: VmProcessId,
    suspension: PureNativeSuspension,
    wait: PureNativeCapabilityWait,
    args: Vec<NativeBoundaryBridgeValue>,
    progress: PortProgress,
}

#[derive(Default)]
pub(in super::super) struct Ports {
    pending: VecDeque<Pending>,
}

pub(super) fn handles(wait: &PureNativeCapabilityWait) -> bool {
    matches!(
        wait.request().operation.as_str(),
        "std.vm.port.read" | "std.vm.port.write"
    )
}

fn poll_error(error: std::io::Error) -> String {
    format!("error[port.readiness]: {error}")
}

impl Ports {
    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(in super::super) fn close(&mut self, owner: u64) {
        self.pending
            .retain(|pending| pending.owner.as_u64() != owner);
    }

    pub(super) fn submit(
        &mut self,
        owner: VmProcessId,
        suspension: PureNativeSuspension,
        wait: PureNativeCapabilityWait,
    ) -> VmRuntimeResult<()> {
        let args = direct_std::port_arguments(owner.as_u64(), wait.request())?;
        self.pending.push_back(Pending {
            owner,
            suspension,
            wait,
            args,
            progress: PortProgress::default(),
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
        for _ in 0..helpers.ports.pending.len() {
            let Some(mut pending) = helpers.ports.pending.pop_front() else {
                break;
            };
            let owner = pending.owner;
            if !shard.register_capability_waker(owner, &pending.suspension, &pending.wait, waker)? {
                helpers.close_owner(owner.as_u64());
                if owner == root {
                    return Err("error[port.cancelled]: root actor exited".into());
                }
                continue;
            }
            let store = &helpers.direct_std_resources;
            let Some(reply) = pending
                .progress
                .attempt(store, owner.as_u64(), &pending.args)
                .map_err(direct_std::dispatch_error)?
            else {
                helpers.ports.pending.push_back(pending);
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
        &self,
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
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = store;
        for (_index, pending) in self.pending.iter().enumerate() {
            if let Some(remaining) = pending
                .progress
                .remaining(&pending.args)
                .map_err(direct_std::dispatch_error)?
            {
                limit = limit.min(remaining);
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            PortProgress::watch(
                store,
                pending.owner.as_u64(),
                &pending.args,
                poll.registry(),
                Some(mio::Token(_index + 1)),
            )
            .map_err(direct_std::dispatch_error)?;
        }
        let mut events = mio::Events::with_capacity(16);
        let result = poll.poll(&mut events, Some(limit));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        for pending in &self.pending {
            PortProgress::watch(
                store,
                pending.owner.as_u64(),
                &pending.args,
                poll.registry(),
                None,
            )
            .map_err(direct_std::dispatch_error)?;
        }
        match result {
            Err(error) if error.kind() != std::io::ErrorKind::Interrupted => {
                Err(poll_error(error).into())
            }
            _ => Ok(()),
        }
    }
}
