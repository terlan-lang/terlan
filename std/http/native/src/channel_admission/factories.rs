//! Request-bound endpoint construction preserves callback validation at admission.
use super::*;
use terlan_runtime_abi::NativeAdapterError;

pub(super) enum Endpoint<C, P> {
    Ready(P),
    Factory(C),
}

pub(super) fn sse<C>(target: RouteTarget<C>) -> Option<Endpoint<C, SseEndpointPlan<C>>> {
    match target {
        RouteTarget::SseEndpoint(plan) => Some(Endpoint::Ready(plan)),
        RouteTarget::SseFactory(factory) => Some(Endpoint::Factory(factory)),
        _ => None,
    }
}

pub(super) fn websocket<C>(
    target: RouteTarget<C>,
) -> Option<Endpoint<C, WebSocketEndpointPlan<C>>> {
    match target {
        RouteTarget::WebSocketEndpoint(plan) => Some(Endpoint::Ready(plan)),
        RouteTarget::WebSocketFactory(factory) => Some(Endpoint::Factory(factory)),
        _ => None,
    }
}

pub(super) fn callback<C: Clone>(
    value: &C,
    validation: Result<(), String>,
) -> Result<C, NativeAdapterError> {
    validation.map_err(|error| NativeAdapterError::new("http.callback", error, 0))?;
    Ok(value.clone())
}

pub(super) fn diagnostic(error: NativeAdapterError) -> WebRouteError {
    format!("error[{}]: {}", error.code(), error.message()).into()
}
