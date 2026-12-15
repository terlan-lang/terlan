//! Immediate channel admission through the same host contract as HTTP handlers.
use super::*;
use crate::router_execution::{finish, Host};
use crate::routing::MiddlewareResult;

pub fn sse_with_host<H: Host>(
    router: &Router<H::Value>,
    declared: &str,
    path: &str,
    host: &mut H,
) -> Result<SourceAdmission<SseEndpointPlan<H::Value>, H::Response>, WebRouteError> {
    match admit(
        router,
        declared,
        path,
        host,
        "SSE",
        "an SSE",
        factories::sse,
    )? {
        SourceAdmission::Respond(response) => Ok(SourceAdmission::Respond(response)),
        SourceAdmission::Open((factories::Endpoint::Ready(plan), _)) => {
            Ok(SourceAdmission::Open(plan))
        }
        SourceAdmission::Open((factories::Endpoint::Factory(factory), request)) => {
            let value = host.invoke(&factory, vec![request])?;
            let plan = crate::source_descriptor::sse_endpoint(&value, |value, arity| {
                factories::callback(value, host.validate_callback(value, arity))
            })
            .map_err(factories::diagnostic)?;
            Ok(SourceAdmission::Open(plan))
        }
    }
}

pub fn websocket_with_host<H: Host>(
    router: &Router<H::Value>,
    declared: &str,
    path: &str,
    host: &mut H,
) -> Result<SourceAdmission<WebSocketEndpointPlan<H::Value>, H::Response>, WebRouteError> {
    match admit(
        router,
        declared,
        path,
        host,
        "websocket",
        "a WebSocket",
        factories::websocket,
    )? {
        SourceAdmission::Respond(response) => Ok(SourceAdmission::Respond(response)),
        SourceAdmission::Open((factories::Endpoint::Ready(plan), _)) => {
            Ok(SourceAdmission::Open(plan))
        }
        SourceAdmission::Open((factories::Endpoint::Factory(factory), request)) => {
            let value = host.invoke(&factory, vec![request])?;
            let plan = crate::source_descriptor::websocket_endpoint(&value, |value, arity| {
                factories::callback(value, host.validate_callback(value, arity))
            })
            .map_err(factories::diagnostic)?;
            Ok(SourceAdmission::Open(plan))
        }
    }
}

type AdmissionResult<P, R> = Result<SourceAdmission<P, R>, WebRouteError>;

fn admit<H: Host, P>(
    router: &Router<H::Value>,
    declared: &str,
    path: &str,
    host: &mut H,
    label: &str,
    description: &str,
    extract: impl FnOnce(RouteTarget<H::Value>) -> Option<P>,
) -> AdmissionResult<(P, H::Value), H::Response> {
    let RouterOutcome::Matched(dispatch) = router.dispatch(RouteMethod::Get, path)? else {
        return Err(format!(
            "error[serve_router]: materialized router did not match {label} GET {path}"
        )
        .into());
    };
    let request = host.request(&dispatch.route_params);
    for callback in &dispatch.middleware {
        let value = host.invoke(callback, vec![request.clone()])?;
        if let MiddlewareResult::Respond(response) = MiddlewareResult::from_value(value)? {
            return finish(
                response,
                &dispatch.route_params,
                &dispatch.response_middleware,
                host,
            )
            .map(SourceAdmission::Respond);
        }
    }
    validate_endpoint(*dispatch, declared, label, description, extract)
        .map(|plan| SourceAdmission::Open((plan, request)))
}
