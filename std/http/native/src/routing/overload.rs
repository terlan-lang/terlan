//! HTTP admission policy descriptors; scheduling is supplied by the host.

use crate::route_pattern::WebRouteError;
/// Policy applied when the VM HTTP worker queue reaches its bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverloadPolicy {
    Queue,
    Reject,
    Spill,
}

/// Validated source-level overload configuration owned by the HTTP package.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverloadConfig {
    pub policy: OverloadPolicy,
    pub max_pending: usize,
}

impl OverloadConfig {
    /// Validates one bounded pending-work configuration.
    pub fn new(policy: OverloadPolicy, max_pending: usize) -> Result<Self, WebRouteError> {
        if max_pending == 0 {
            return Err("max_pending must be greater than 0".into());
        }
        Ok(Self {
            policy,
            max_pending,
        })
    }
}

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

/// One generation's shared request budget. Cloning a router shares its budget.
#[derive(Clone, Debug)]
pub struct Admission {
    pub(super) config: OverloadConfig,
    state: Arc<Mutex<State>>,
}

impl PartialEq for Admission {
    fn eq(&self, other: &Self) -> bool {
        self.config == other.config
    }
}

#[derive(Default, Debug)]
struct State {
    active: usize,
    waiting: VecDeque<(Arc<()>, Waker)>,
    totals: Totals,
}

/// Cumulative decisions since this router generation was installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    admitted: u64,
    queued: u64,
    rejected: u64,
    abandoned: u64,
    peak_active: usize,
    peak_waiting: usize,
}

/// One consistent, payload-free observation of a shared request gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionSnapshot {
    policy: &'static str,
    active_limit: usize,
    waiting_limit: usize,
    active: usize,
    waiting: usize,
    #[serde(flatten)]
    totals: Totals,
}

pub(crate) struct Permit(Admission);

struct Waiting {
    gate: Admission,
    ticket: Option<Arc<()>>,
}

impl Admission {
    /// Sample occupancy and decisions together. Repeated polls of a waiting
    /// future count once. Abandoned waits include timeouts and client drops.
    pub fn snapshot(&self) -> AdmissionSnapshot {
        let state = self.state.lock().expect("HTTP admission lock");
        AdmissionSnapshot {
            policy: match self.config.policy {
                OverloadPolicy::Queue => "queue",
                OverloadPolicy::Reject => "reject",
                OverloadPolicy::Spill => "spill",
            },
            active_limit: self.config.max_pending,
            waiting_limit: if self.config.policy == OverloadPolicy::Queue {
                self.config.max_pending
            } else {
                0
            },
            active: state.active,
            waiting: state.waiting.len(),
            totals: state.totals,
        }
    }

    pub(super) fn new(config: OverloadConfig) -> Self {
        Self {
            config,
            state: Default::default(),
        }
    }

    /// Queue at most one additional window of work. Never retain a body here.
    pub(crate) async fn acquire(self) -> Option<Permit> {
        let mut waiting = Waiting {
            gate: self,
            ticket: None,
        };
        std::future::poll_fn(|cx| {
            let gate = &waiting.gate;
            let limit = gate.config.max_pending;
            let mut state = gate.state.lock().expect("HTTP admission lock");
            let first = match (state.waiting.front(), &waiting.ticket) {
                (Some((id, _)), Some(ticket)) => Arc::ptr_eq(id, ticket),
                (None, None) => true,
                _ => false,
            };
            if first && state.active < limit {
                if waiting.ticket.take().is_some() {
                    state.waiting.pop_front();
                }
                state.active += 1;
                state.totals.admitted = state.totals.admitted.saturating_add(1);
                state.totals.peak_active = state.totals.peak_active.max(state.active);
                gate.notify_next(state);
                return Poll::Ready(Some(Permit(gate.clone())));
            }
            if let Some(ticket) = &waiting.ticket {
                if let Some((_, waker)) = state
                    .waiting
                    .iter_mut()
                    .find(|(id, _)| Arc::ptr_eq(id, ticket))
                {
                    waker.clone_from(cx.waker());
                }
            } else if gate.config.policy == OverloadPolicy::Queue && state.waiting.len() < limit {
                let ticket = Arc::new(());
                state
                    .waiting
                    .push_back((ticket.clone(), cx.waker().clone()));
                waiting.ticket = Some(ticket);
                state.totals.queued = state.totals.queued.saturating_add(1);
                state.totals.peak_waiting = state.totals.peak_waiting.max(state.waiting.len());
            } else {
                state.totals.rejected = state.totals.rejected.saturating_add(1);
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
    }

    fn notify_next(&self, state: std::sync::MutexGuard<'_, State>) {
        let next = if state.active < self.config.max_pending {
            state.waiting.front().map(|(_, waker)| waker.clone())
        } else {
            None
        };
        drop(state);
        if let Some(waker) = next {
            waker.wake();
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            let mut state = self.gate.state.lock().expect("HTTP admission lock");
            state.waiting.retain(|(id, _)| !Arc::ptr_eq(id, &ticket));
            state.totals.abandoned = state.totals.abandoned.saturating_add(1);
            self.gate.notify_next(state);
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().expect("HTTP admission lock");
        state.active -= 1;
        self.0.notify_next(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::Context;

    fn gate(policy: OverloadPolicy, limit: usize) -> Admission {
        Admission::new(OverloadConfig::new(policy, limit).unwrap())
    }

    #[test]
    fn router_clones_share_rejection_budget_and_release_permits() {
        let gate = gate(OverloadPolicy::Reject, 1);
        let mut cx = Context::from_waker(Waker::noop());
        let Poll::Ready(Some(held)) = Box::pin(gate.clone().acquire()).as_mut().poll(&mut cx)
        else {
            panic!()
        };
        assert!(matches!(
            Box::pin(gate.clone().acquire()).as_mut().poll(&mut cx),
            Poll::Ready(None)
        ));
        drop(held);
        assert!(matches!(
            Box::pin(gate.acquire()).as_mut().poll(&mut cx),
            Poll::Ready(Some(_))
        ));
    }

    #[test]
    fn bounded_fifo_skips_cancelled_head_and_never_lets_newcomers_bypass_waiters() {
        let gate = gate(OverloadPolicy::Queue, 2);
        let mut cx = Context::from_waker(Waker::noop());
        let mut acquire = || Box::pin(gate.clone().acquire()).as_mut().poll(&mut cx);
        let a = acquire();
        let b = acquire();
        assert!(matches!(
            (&a, &b),
            (Poll::Ready(Some(_)), Poll::Ready(Some(_)))
        ));
        let mut first = Box::pin(gate.clone().acquire());
        let mut second = Box::pin(gate.clone().acquire());
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        let full = gate.snapshot();
        assert_eq!((full.active, full.waiting), (2, 2));
        assert_eq!(full.totals.queued, 2);
        assert!(matches!(
            Box::pin(gate.clone().acquire()).as_mut().poll(&mut cx),
            Poll::Ready(None)
        ));
        drop(a);
        assert!(second.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(
            Box::pin(gate.clone().acquire()).as_mut().poll(&mut cx),
            Poll::Ready(None)
        ));
        drop(first);
        assert!(matches!(
            second.as_mut().poll(&mut cx),
            Poll::Ready(Some(_))
        ));
        drop(b);
        let idle = gate.snapshot();
        assert_eq!((idle.active, idle.waiting), (0, 0));
        assert_eq!(
            idle.totals,
            Totals {
                admitted: 3,
                queued: 2,
                rejected: 2,
                abandoned: 1,
                peak_active: 2,
                peak_waiting: 2,
            }
        );
        let state = gate.state.lock().unwrap();
        assert_eq!(state.active, 0);
        assert!(state.waiting.is_empty());
    }
}
