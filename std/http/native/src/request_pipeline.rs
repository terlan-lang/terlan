//! HTTP admission and dispatch policy over host-supplied application execution.

use std::future::Future;
use std::path::Path;
use std::pin::{pin, Pin};
use std::task::Poll;

use bytes::Bytes;
use http::{Request, Response, StatusCode};
use hyper::body::Body;

use crate::request_ingress::{prepare_request, validate_declared_length, BodyStorage};
use crate::response_body::ResponseBody;
use crate::sse_callbacks::SseCancellation;
use crate::websocket::connection::Callbacks;
use crate::websocket::upgrade::{self, UpgradeSlot};

/// Host-only request extension. Ingress preserves it while collecting the body.
#[derive(Debug, Clone, Copy)]
pub struct RequestDeadline(pub i64);

/// An admitted source session whose transport must accept or cancel ownership.
#[derive(Debug)]
pub enum Channel<W, S> {
    WebSocket(W),
    Sse(S),
}

/// The host resolves and executes compiled application code. HTTP admission,
/// body lifetime, protocol handoff, and failure responses stay in this package.
pub trait Application {
    type WebSocket: Callbacks;
    type Sse: SseCancellation;

    fn admission(
        &self,
        _method: &str,
        _path: &str,
    ) -> Result<Option<crate::routing::Admission>, String> {
        Ok(None)
    }

    fn requires_file_body(&self, method: &str, path: &str) -> Result<bool, String>;
    /// Admits source channels through the host's async executor when available.
    /// Returning None leaves the request to ordinary or synchronous dispatch.
    fn handle_channel(
        &self,
        _request: &Request<String>,
        _channel: &mut Option<Channel<Self::WebSocket, Self::Sse>>,
    ) -> impl Future<Output = Result<Option<Response<Bytes>>, String>> {
        std::future::ready(Ok(None))
    }
    fn handle_suspendable(
        &self,
        request: &Request<String>,
    ) -> impl Future<Output = Result<Option<Response<Bytes>>, String>>;
    fn handle(
        &self,
        request: Request<String>,
        channel: &mut Option<Channel<Self::WebSocket, Self::Sse>>,
    ) -> Result<Response<Bytes>, String>;
}

pub async fn handle<A, B>(
    application: &A,
    request: Request<B>,
    max_body_bytes: u64,
    upload_root: Option<&Path>,
    upgrade_slot: Option<&UpgradeSlot<A::WebSocket>>,
) -> Response<ResponseBody>
where
    A: Application,
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    handle_until(
        application,
        request,
        max_body_bytes,
        upload_root,
        upgrade_slot,
        std::future::pending(),
    )
    .await
}

/// One host deadline covers body ingestion and application admission. A host
/// supplies its own timer; accepted streaming bodies have a separate lifetime.
pub async fn handle_until<A, B, D>(
    application: &A,
    mut request: Request<B>,
    max_body_bytes: u64,
    upload_root: Option<&Path>,
    upgrade_slot: Option<&UpgradeSlot<A::WebSocket>>,
    deadline: D,
) -> Response<ResponseBody>
where
    A: Application,
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
    D: Future<Output = ()>,
{
    let mut deadline = pin!(deadline);
    if let Err(error) = validate_declared_length(request.headers(), max_body_bytes) {
        return error_response(error.status, error.message);
    }
    // Drop the permit on cancellation, deadline, early return or transport handoff.
    let _permit = match application.admission(request.method().as_str(), request.uri().path()) {
        Ok(None) => None,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        Ok(Some(gate)) => match before_deadline(gate.acquire(), deadline.as_mut()).await {
            Some(Some(permit)) => Some(permit),
            Some(None) => {
                return error_response(StatusCode::SERVICE_UNAVAILABLE, "Server overloaded".into())
            }
            None => {
                return error_response(
                    StatusCode::GATEWAY_TIMEOUT,
                    "Request admission deadline exceeded".into(),
                )
            }
        },
    };
    let file_backed =
        match application.requires_file_body(request.method().as_str(), request.uri().path()) {
            Ok(file_backed) => file_backed,
            Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
        };
    // A configured upload root also admits multipart bodies on source routers.
    // Their complete request projections include both body fields, so the
    // handler-only file proof cannot select binary storage for these routes.
    let multipart = upload_root.is_some()
        && request
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|media| media.trim().eq_ignore_ascii_case("multipart/form-data"));
    let storage = if file_backed || multipart {
        match upload_root {
            Some(root) => BodyStorage::File(root),
            None => {
                return error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "TERLAN_SERVE_UPLOAD_ROOT is required for file-backed request bodies".into(),
                )
            }
        }
    } else {
        BodyStorage::Text
    };
    let topics = request
        .extensions_mut()
        .remove::<crate::broadcast::Registry>();
    let on_upgrade = upgrade_slot.map(|_| hyper::upgrade::on(&mut request));
    let request = match before_deadline(
        prepare_request(request, max_body_bytes, storage),
        deadline.as_mut(),
    )
    .await
    {
        Some(Ok(request)) => request,
        Some(Err(error)) => return error_response(error.status, error.message),
        None => {
            return error_response(
                StatusCode::REQUEST_TIMEOUT,
                "Request body deadline exceeded".into(),
            )
        }
    };
    let route = request.uri().path().to_string();
    let target = request
        .uri()
        .path_and_query()
        .map(|target| target.as_str().to_string())
        .unwrap_or_else(|| route.clone());
    let mut channel = None;
    let execution = async {
        match application.handle_channel(&request, &mut channel).await {
            Ok(Some(response)) => Ok(response),
            Ok(None) => match application.handle_suspendable(&request).await {
                Ok(Some(response)) => Ok(response),
                Ok(None) => application.handle(request, &mut channel),
                Err(error) => Err(error),
            }
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error)),
            Err(error) => Err((StatusCode::BAD_GATEWAY, error)),
        }
    };
    let result = before_deadline(execution, deadline.as_mut())
        .await
        .unwrap_or_else(|| {
            Err((
                StatusCode::GATEWAY_TIMEOUT,
                "Request execution deadline exceeded".into(),
            ))
        });
    let mut response = match result {
        Ok(response) => response,
        Err((status, error)) => {
            let error = match channel {
                Some(mut channel) => cancel(&mut channel, error),
                None => error,
            };
            return error_response(status, error);
        }
    };
    match channel {
        Some(Channel::WebSocket(session)) => {
            if let Err(error) = upgrade::admit_on_server(
                upgrade_slot,
                on_upgrade,
                session,
                route,
                target,
                topics.as_ref(),
            ) {
                let status = StatusCode::from_u16(error.status() as u16)
                    .expect("package upgrade errors carry valid HTTP status codes");
                return error_response(
                    status,
                    format!("error[{}]: {}", error.code(), error.message()),
                );
            }
        }
        Some(Channel::Sse(session)) => {
            return match session.into_server_body(topics) {
                Ok(body) => {
                    // The body is live, not the finite admission handshake.
                    // Hyper owns HTTP/1 framing and HTTP/2 stream termination.
                    for name in [
                        http::header::CONTENT_LENGTH,
                        http::header::TRANSFER_ENCODING,
                        http::header::CONNECTION,
                    ] {
                        response.headers_mut().remove(name);
                    }
                    response.map(|_| body)
                }
                Err(error) if error.code() == "serve.broadcast.full" => {
                    error_response(StatusCode::SERVICE_UNAVAILABLE, "Topic unavailable".into())
                }
                Err(error) => error_response(StatusCode::NOT_IMPLEMENTED, error.to_string()),
            };
        }
        None => {}
    }
    ResponseBody::from_response(response)
}

/// Expiration wins ties, including work that finishes after spending its budget
/// inside one poll. Dropping this future releases any parked invocation before
/// the caller cancels an admitted channel or commits an upgrade.
async fn before_deadline<F: Future, D: Future<Output = ()>>(
    work: F,
    mut deadline: Pin<&mut D>,
) -> Option<F::Output> {
    let mut work = pin!(work);
    std::future::poll_fn(|cx| {
        if deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        match work.as_mut().poll(cx) {
            Poll::Ready(value) if deadline.as_mut().poll(cx).is_pending() => {
                Poll::Ready(Some(value))
            }
            Poll::Ready(_) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

fn cancel<W: Callbacks, S: SseCancellation>(channel: &mut Channel<W, S>, reason: String) -> String {
    let result = match channel {
        Channel::WebSocket(session) => session.cancel(reason.clone()),
        Channel::Sse(session) => session.cancel(reason.clone()),
    };
    match result {
        Ok(()) => reason,
        Err(cleanup) => format!("{reason}; cancellation failed: {cleanup}"),
    }
}

/// Retains a failed dispatch separately from a handler returning the same status.
#[derive(Clone, Debug)]
pub struct RequestFailure(pub Bytes);

/// Builds the finite plain-text response used for host and admission failures.
pub fn error_response(status: StatusCode, message: String) -> Response<ResponseBody> {
    let message = Bytes::from(message);
    let mut response = Response::new(ResponseBody::Buffered(http_body_util::Full::new(
        message.clone(),
    )));
    response.extensions_mut().insert(RequestFailure(message));
    *response.status_mut() = status;
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

#[cfg(test)]
#[path = "request_pipeline_test.rs"]
mod tests;
