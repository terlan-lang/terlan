//! Maintained Hyper HTTP/1 protocol ownership over VM socket tasks.

use std::cell::RefCell;
use std::net as std_net;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use hyper::{Request, Response};
use terlan_http_native::request_pipeline::{self, Application};
use terlan_http_native::websocket::upgrade::UpgradeSlot;

use super::handle_vm_stream_request;
use super::handler::VmHttpChannelTransport;
use super::handler_cache::lifecycle::{Connection, Request as LifecycleRequest};
use super::server_lifecycle::{handle_suspendable_vm_stream_request, request_requires_file_body};
#[cfg(test)]
use super::{channel_transport, handle_vm_stream_http1_exchange};
use crate::runtime::vm::protocol_task_executor::{
    protocol_sleep_until, serve_protocol_tasks, VmProtocolTaskFactory, VmReadyStream,
};

mod channels;
mod connection_tasks;
mod tls_io;
use terlan_http_native::response_body::ResponseBody;
use terlan_http_native::websocket::hub::WebSocketHub;

thread_local! {
    /// Immutable route root copied once onto each permanent protocol owner.
    static LOCAL_WEB_ROOT: RefCell<Option<Rc<PathBuf>>> = const { RefCell::new(None) };
}

/// One listener's shared HTTP state and its fixed VM owners.
pub(super) struct RunningServer {
    pub(super) owners: crate::runtime::vm::protocol_task_executor::VmProtocolTaskServer,
    pub(super) hub: Arc<WebSocketHub>,
}

/// Runs Hyper connection futures on the protocol-agnostic VM task executor.
pub(super) fn serve(
    listener: std_net::TcpListener,
    web_root: PathBuf,
    max_body_bytes: u64,
    request_timeout_ms: u64,
) -> Result<RunningServer, String> {
    let maintenance =
        super::handler_cache::http_session_maintenance_for(&web_root).map_err(String::from)?;
    let web_root = Arc::new(web_root);
    let websocket_hub = Arc::new(WebSocketHub::default());
    let hub = Arc::clone(&websocket_hub);
    let factory: VmProtocolTaskFactory = Arc::new(move |stream, route| {
        let web_root = owner_local_web_root(&web_root);
        let websocket_hub = Arc::clone(&websocket_hub);
        Box::pin(async move {
            let connection = Connection::open(&web_root, route.process.as_u64())?;
            let result = serve_http1(
                HyperVmIo::new(stream),
                Rc::clone(&connection),
                web_root,
                max_body_bytes,
                request_timeout_ms,
                websocket_hub,
                |error| {
                    format!(
                        "process {} scheduler {}: Hyper HTTP/1 connection failed: {error}",
                        route.process.as_u64(),
                        route.scheduler.index()
                    )
                },
            )
            .await;
            connection.finish(&result);
            result
        })
    });
    let incoming = terlan_net_native::tcp::TcpIncoming::new(listener)
        .map_err(|error| format!("error[serve.tcp]: {error}"))?;
    let owners = serve_protocol_tasks(Box::new(incoming), factory, maintenance)?;
    Ok(RunningServer { owners, hub })
}

/// Runs rustls and ALPN-selected Hyper protocol futures on VM protocol owners.
pub(super) fn serve_tls(
    listener: std_net::TcpListener,
    web_root: PathBuf,
    server_config: Arc<rustls::ServerConfig>,
    max_body_bytes: u64,
    request_timeout_ms: u64,
) -> Result<RunningServer, String> {
    let maintenance =
        super::handler_cache::http_session_maintenance_for(&web_root).map_err(String::from)?;
    let websocket_hub = Arc::new(WebSocketHub::default());
    let incoming = terlan_net_native::tcp::TcpIncoming::new(listener)
        .map_err(|error| format!("error[serve.tcp]: {error}"))?;
    let hub = Arc::clone(&websocket_hub);
    let owners = serve_protocol_tasks(
        Box::new(incoming),
        tls_factory_with_timeout(
            web_root,
            server_config,
            max_body_bytes,
            websocket_hub,
            request_timeout_ms,
        ),
        maintenance,
    )?;
    Ok(RunningServer { owners, hub })
}

#[cfg(test)]
fn tls_factory(
    web_root: PathBuf,
    server_config: Arc<rustls::ServerConfig>,
    max_body_bytes: u64,
    websocket_hub: Arc<WebSocketHub>,
) -> VmProtocolTaskFactory {
    tls_factory_with_timeout(
        web_root,
        server_config,
        max_body_bytes,
        websocket_hub,
        terlan_http_native::server_config::DEFAULT_REQUEST_TIMEOUT_MS,
    )
}

fn tls_factory_with_timeout(
    web_root: PathBuf,
    server_config: Arc<rustls::ServerConfig>,
    max_body_bytes: u64,
    websocket_hub: Arc<WebSocketHub>,
    request_timeout_ms: u64,
) -> VmProtocolTaskFactory {
    let web_root = Arc::new(web_root);
    Arc::new(move |stream, route| {
        let web_root = owner_local_web_root(&web_root);
        let server_config = Arc::clone(&server_config);
        let websocket_hub = Arc::clone(&websocket_hub);
        Box::pin(async move {
            let connection = Connection::open(&web_root, route.process.as_u64())?;
            let lease = Rc::clone(&connection);
            let result = async move {
                let io = tls_io::handshake(stream, server_config)
                    .await
                    .map_err(|error| {
                        format!(
                            "process {} scheduler {}: rustls handshake failed: {error}",
                            route.process.as_u64(),
                            route.scheduler.index()
                        )
                    })?;
                let capacity = std::num::NonZeroUsize::new(
                    terlan_http_native::http2::CONNECTION_TASK_CAPACITY,
                )
                .expect("HTTP package declares a positive connection capacity");
                connection_tasks::drive_connection(capacity, move |spawner| async move {
                    terlan_http_native::server_connection::serve_tls(
                        io,
                        move |request, slot| {
                            let web_root = Rc::clone(&web_root);
                            let lease = Rc::clone(&lease);
                            async move {
                                handle_request_with_timeout(
                                    request,
                                    Some(&lease),
                                    web_root.as_path(),
                                    max_body_bytes,
                                    slot.as_deref(),
                                    request_timeout_ms,
                                )
                                .await
                            }
                        },
                        &websocket_hub,
                        websocket_transport_wait,
                        move |task| {
                            // Admission loss poisons the owner; it cancels the root
                            // and every child in the same poll.
                            let _ = spawner.spawn(task);
                        },
                    )
                    .await
                })
                .await
            }
            .await;
            connection.finish(&result);
            result
        })
    })
}

async fn serve_http1<I>(
    io: I,
    connection: Rc<Connection>,
    web_root: Rc<PathBuf>,
    max_body_bytes: u64,
    request_timeout_ms: u64,
    websocket_hub: Arc<WebSocketHub>,
    failure_context: impl FnOnce(hyper::Error) -> String,
) -> Result<(), String>
where
    I: hyper::rt::Read + hyper::rt::Write + std::io::Read + std::io::Write + Unpin + Send + 'static,
{
    terlan_http_native::server_connection::serve_http1(
        io,
        move |request, pending_upgrade| {
            let web_root = Rc::clone(&web_root);
            let connection = Rc::clone(&connection);
            async move {
                handle_request_with_timeout(
                    request,
                    Some(&connection),
                    web_root.as_path(),
                    max_body_bytes,
                    Some(&pending_upgrade),
                    request_timeout_ms,
                )
                .await
            }
        },
        &websocket_hub,
        websocket_transport_wait,
        failure_context,
    )
    .await
    .map_err(String::from)
}

fn owner_local_web_root(shared: &Arc<PathBuf>) -> Rc<PathBuf> {
    LOCAL_WEB_ROOT.with(|local| {
        let mut local = local.borrow_mut();
        if local
            .as_ref()
            .is_none_or(|root| root.as_path() != shared.as_path())
        {
            *local = Some(Rc::new(shared.as_ref().clone()));
        }
        Rc::clone(
            local
                .as_ref()
                .expect("owner-local web root is initialized before cloning"),
        )
    })
}

/// Package-owned Hyper adaptation; the VM supplies only registered streams.
type HyperVmIo = terlan_http_native::plain_io::PlainIo<VmReadyStream>;

struct CompiledApplication<'a> {
    root: &'a Path,
    connection: Option<&'a Connection>,
    request: RefCell<Option<LifecycleRequest>>,
}

impl<'a> CompiledApplication<'a> {
    fn new(root: &'a Path, connection: Option<&'a Connection>) -> Self {
        Self {
            root,
            connection,
            request: RefCell::new(None),
        }
    }
}

impl Application for CompiledApplication<'_> {
    type WebSocket = super::handler::AotWebSocketCallbackSession;
    type Sse = super::handler::AotSseCallbackSession;

    fn admission(
        &self,
        method: &str,
        path: &str,
    ) -> Result<Option<terlan_http_native::routing::Admission>, String> {
        use super::handler::{self, MatchedWebPackageRoute as Route};
        if path == super::RELOAD_ENDPOINT {
            return Ok(None);
        }
        let lookup = |owner: &handler::WebPackageHandler| {
            let runtime =
                super::handler_cache::cached_vm_handler_runtime_for_request(self.root, owner)?;
            let Some(router) = runtime.vm().initialize_router()? else {
                return Ok(None);
            };
            let gate = router.admission();
            if let Some(connection) = self
                .connection
                .filter(|_| router.lifecycle_callback().is_some())
            {
                self.request.replace(Some(connection.start(
                    runtime.into_runtime(),
                    method,
                    path,
                )?));
            }
            Ok(gate)
        };
        let owner = match handler::manifest_route_for_request(self.root, method, path) {
            Some(Route::Handler(matched)) => return lookup(&matched.handler),
            Some(Route::StaticResponse(response)) => {
                handler::static_response_router_handler(&response)
            }
            Some(Route::Sse(endpoint)) => Some(handler::sse_router_handler(&endpoint)),
            Some(Route::WebSocket(endpoint)) => handler::websocket_router_handler(&endpoint),
            _ => None,
        };
        owner.as_ref().map_or(Ok(None), lookup)
    }

    fn requires_file_body(&self, method: &str, path: &str) -> Result<bool, String> {
        request_requires_file_body(self.root, method, path)
    }

    async fn handle_channel(
        &self,
        request: &Request<String>,
        channel: &mut Option<VmHttpChannelTransport>,
    ) -> Result<Option<Response<Bytes>>, String> {
        channels::handle(self.root, request, channel).await
    }

    async fn handle_suspendable(
        &self,
        request: &Request<String>,
    ) -> Result<Option<Response<Bytes>>, String> {
        handle_suspendable_vm_stream_request(request, self.root).await
    }

    fn handle(
        &self,
        request: Request<String>,
        channel: &mut Option<VmHttpChannelTransport>,
    ) -> Result<Response<Bytes>, String> {
        handle_vm_stream_request(request, self.root, channel, false)
    }
}

#[cfg(test)]
pub(super) async fn handle_request<B>(
    request: Request<B>,
    web_root: &Path,
    max_body_bytes: u64,
    upgrade_slot: Option<&PendingHyperUpgradeSlot>,
) -> Response<ResponseBody>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    handle_request_with_timeout(
        request,
        None,
        web_root,
        max_body_bytes,
        upgrade_slot,
        terlan_http_native::server_config::DEFAULT_REQUEST_TIMEOUT_MS,
    )
    .await
}

async fn handle_request_with_timeout<B>(
    mut request: Request<B>,
    connection: Option<&Connection>,
    web_root: &Path,
    max_body_bytes: u64,
    upgrade_slot: Option<&PendingHyperUpgradeSlot>,
    request_timeout_ms: u64,
) -> Response<ResponseBody>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    let Ok((deadline, monotonic_ns)) =
        terlan_std_native::time::deadline_after(Duration::from_millis(request_timeout_ms))
    else {
        return terlan_http_native::request_pipeline::error_response(
            http::StatusCode::INTERNAL_SERVER_ERROR,
            "Request deadline overflow".into(),
        );
    };
    request
        .extensions_mut()
        .insert(request_pipeline::RequestDeadline(monotonic_ns));
    let upload_root = std::env::var("TERLAN_SERVE_UPLOAD_ROOT")
        .ok()
        .map(PathBuf::from);
    let application = CompiledApplication::new(web_root, connection);
    let response = request_pipeline::handle_until(
        &application,
        request,
        max_body_bytes,
        upload_root.as_deref(),
        upgrade_slot,
        protocol_sleep_until(deadline),
    )
    .await;
    if let Some(request) = application.request.into_inner() {
        request.finish(&response);
    }
    response
}

type PendingHyperUpgradeSlot = UpgradeSlot<super::handler::AotWebSocketCallbackSession>;

async fn websocket_transport_wait() {
    protocol_sleep_until(Instant::now() + Duration::from_millis(2)).await;
}

#[cfg(test)]
#[path = "hyper_server_test.rs"]
#[cfg(test)]
pub(super) mod hyper_server_test;

/// Serves one blocking stream through the VM HTTP/1 adapter.
/// Inputs:
/// - `stream`: readable and writable byte stream.
/// - `web_root`: generated browser package root.
///
/// Output:
/// - Success after one HTTP response is written.
///
/// Transformation:
/// - Reads exactly one HTTP/1 request with `httparse` header validation, routes
///   it through the VM stream adapter, and writes the serialized response.
#[cfg(test)]
pub(in crate::commands::serve) fn serve_vm_plain_http1_connection<S>(
    stream: &mut S,
    web_root: &Path,
) -> Result<(), String>
where
    S: std::io::Read + std::io::Write,
{
    let request = read_vm_plain_http1_request(stream)?;
    let exchange = handle_vm_stream_http1_exchange(web_root, &request)?;
    channel_transport::serve_vm_stream_http1_exchange(stream, exchange)
}

/// Reads one complete HTTP/1 request from a blocking stream.
/// Inputs:
/// - `stream`: readable byte stream.
///
/// Output:
/// - Raw request bytes containing headers and the declared body.
///
/// Transformation:
/// - Uses `httparse` to detect header completion and content-length, keeping
///   protocol parsing in a maintained crate before VM HTTP validation runs.
#[cfg(test)]
pub(in crate::commands::serve) fn read_vm_plain_http1_request<S>(
    stream: &mut S,
) -> Result<Vec<u8>, String>
where
    S: std::io::Read,
{
    let mut request = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let read = std::io::Read::read(stream, &mut chunk)
            .map_err(|err| format!("failed to read VM plain HTTP request: {err}"))?;
        if read == 0 {
            if request.is_empty() {
                return Err("empty VM plain HTTP request".to_string());
            }
            return Ok(request);
        }
        request.extend_from_slice(&chunk[..read]);
        if request.len() > 1024 * 1024 {
            return Err("VM plain HTTP request exceeds 1 MiB".to_string());
        }
        if vm_plain_http1_request_complete(&request).map_err(|error| error.to_string())? {
            return Ok(request);
        }
    }
}

/// Returns whether buffered bytes contain one validated HTTP/1 request.
#[cfg(test)]
pub(in crate::commands::serve) fn vm_plain_http1_request_complete(
    bytes: &[u8],
) -> Result<bool, terlan_http_native::http1::RequestReadFailure> {
    terlan_http_native::http1::try_parse_http1_request_buffer(bytes)
        .map(|request| request.is_some())
}
