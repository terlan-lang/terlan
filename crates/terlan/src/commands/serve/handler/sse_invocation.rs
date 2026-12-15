//! VM construction adapter; callback protocol policy belongs to std.http.

use std::sync::Arc;
#[cfg(test)]
use terlan_http_native::channel_plan::SseEndpointPlan;
use terlan_http_native::channel_plan::SseEvent as AotSseCallbackEvent;
use terlan_http_native::sse_callbacks::SseCallbacks;
use terlan_http_native::sse_session::SseSession;

use crate::commands::serve::handler_cache::AotHandlerRuntime;
use crate::runtime::vm::ReplValue;

#[cfg(test)]
use super::channel_invocation::AotChannelCallbackState;
use super::channel_invocation::AotChannelInvocation;

#[cfg(test)]
type AotSseCallbackState = AotChannelCallbackState;

pub(in crate::commands::serve) type AotSseCallbackSession =
    SseCallbacks<AotChannelInvocation<AotSseCallbackEvent>>;

#[cfg(test)]
pub(in crate::commands::serve) fn open(
    runtime: Arc<AotHandlerRuntime>,
    module: String,
    live: SseSession<ReplValue>,
) -> Result<AotSseCallbackSession, String> {
    open_with_context(runtime, module, live, None)
}

pub(in crate::commands::serve) fn open_with_context(
    runtime: Arc<AotHandlerRuntime>,
    module: String,
    live: SseSession<ReplValue>,
    context: Option<terlan_service_foundation::RequestContext>,
) -> Result<AotSseCallbackSession, String> {
    let invocation = AotChannelInvocation::new("sse", runtime, module).with_context(context);
    if live.plan().supports_pull_transport() {
        AotSseCallbackSession::prepare_pull(invocation, live)
    } else {
        AotSseCallbackSession::open(invocation, live)
    }
    .map_err(String::from)
}

#[cfg(test)]
#[path = "sse_invocation_test.rs"]
mod sse_invocation_test;
