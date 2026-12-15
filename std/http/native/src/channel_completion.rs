//! HTTP terminal callbacks must release their continuation before transport exit.

use std::fmt::Debug;

use crate::ServiceError;
use terlan_runtime_abi::{CallbackInvocation, CallbackState};

/// Releases terminal callback children even when its future is abandoned.
pub(crate) struct TerminalWork<'a, E, I: CallbackInvocation<E>> {
    pub(crate) invocation: &'a mut I,
    pub(crate) active: bool,
    event: std::marker::PhantomData<E>,
}

impl<'a, E, I: CallbackInvocation<E>> TerminalWork<'a, E, I> {
    pub(crate) fn new(invocation: &'a mut I) -> Self {
        Self {
            invocation,
            active: true,
            event: std::marker::PhantomData,
        }
    }

    pub(crate) fn finish<T>(mut self, result: Result<T, ServiceError>) -> Result<T, ServiceError> {
        self.active = false;
        finish_work(self.invocation, result)
    }
}

impl<E, I: CallbackInvocation<E>> Drop for TerminalWork<'_, E, I> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.invocation.finish_work();
        }
    }
}

pub(crate) fn finish_work<E, I: CallbackInvocation<E>, T>(
    invocation: &mut I,
    result: Result<T, ServiceError>,
) -> Result<T, ServiceError> {
    match (result, invocation.finish_work()) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}; work cleanup failed: {cleanup}").into())
        }
    }
}

pub(crate) fn begin_terminal<E, I: CallbackInvocation<E>>(
    invocation: &mut I,
    reason: String,
) -> Result<(), ServiceError> {
    let result = invocation
        .cancel_pending(reason)
        .map_err(ServiceError::from);
    finish_work(invocation, result)
}

pub(crate) fn finish_terminal<E: Debug, I: CallbackInvocation<E>>(
    invocation: &mut I,
    event: E,
    state: CallbackState<I::Value, I::Wait>,
    channel: &str,
) -> Result<CallbackState<I::Value, I::Wait>, ServiceError> {
    let result = require_complete(invocation, event, state, channel);
    finish_work(invocation, result)
}

/// Validates a callback without ending its enclosing channel lifetime.
pub(crate) fn require_complete<E: Debug, I: CallbackInvocation<E>>(
    invocation: &mut I,
    event: E,
    state: CallbackState<I::Value, I::Wait>,
    channel: &str,
) -> Result<CallbackState<I::Value, I::Wait>, ServiceError> {
    if matches!(state, CallbackState::Waiting(_)) {
        let reason = format!("terminal {event:?} callback cannot suspend");
        let error = format!("error[serve.{channel}.terminal_wait]: {reason}");
        Err(match invocation.cancel_pending(reason) {
            Ok(()) => error,
            Err(cleanup) => format!("{error}; cancellation failed: {cleanup}"),
        }
        .into())
    } else {
        Ok(state)
    }
}

pub(crate) fn finish_terminal_result<E: Debug, I: CallbackInvocation<E>>(
    invocation: &mut I,
    event: E,
    result: Result<CallbackState<I::Value, I::Wait>, ServiceError>,
    channel: &str,
) -> Result<CallbackState<I::Value, I::Wait>, ServiceError> {
    match result {
        Ok(state) => finish_terminal(invocation, event, state, channel),
        Err(error) => finish_work(invocation, Err(error)),
    }
}

#[cfg(test)]
#[path = "channel_completion_test.rs"]
mod tests;
