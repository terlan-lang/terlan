//! Graceful source cleanup remains owned by the closing connection task.

use super::*;

impl<I: CallbackInvocation<WebSocketEvent>> WebSocketCallbacks<I> {
    /// Ends admission and cancels prior work before awaiting graceful cleanup.
    /// A failed or dropped close never reopens the session or sends cancellation
    /// after the terminal callback has begun. Repeated close is a no-op.
    pub async fn close_suspendable(&mut self) -> Result<(), ServiceError> {
        if !self.is_open() {
            return Ok(());
        }
        self.live.close();
        crate::channel_completion::begin_terminal(
            &mut self.invocation,
            "websocket transport closed".into(),
        )?;
        let mut work = crate::channel_completion::TerminalWork::new(&mut self.invocation);
        if let Some(callback) = self.live.plan().callback(WebSocketEvent::Close) {
            let result = work
                .invocation
                .invoke_suspendable(WebSocketEvent::Close, callback, vec![])
                .await
                .map(|_| ())
                .map_err(ServiceError::from);
            work.finish(result)
        } else {
            let state = work
                .invocation
                .invoke(WebSocketEvent::Close, None, vec![])
                .map_err(ServiceError::from);
            let result = crate::channel_completion::finish_terminal_result(
                work.invocation,
                WebSocketEvent::Close,
                state,
                "websocket",
            )
            .map(|_| ());
            work.active = false;
            result
        }
    }
}

#[cfg(test)]
#[path = "terminal_test.rs"]
mod tests;
