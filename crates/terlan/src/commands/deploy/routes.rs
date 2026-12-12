//! Collect HTTP handler identities for the semantic deployment plan.
use std::path::Path;

use crate::commands::source_router::{callable_label, with_router_file};
use terlan_http_native::source_descriptor::RouteTarget;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct HandlerRoute {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) handler: String,
}

pub(super) fn handler_routes(source: &Path, workspace: &Path) -> Result<Vec<HandlerRoute>, String> {
    with_router_file(source, workspace, |module, router, exports| {
        router
            .clone()
            .into_routing_table()
            .map_err(|error| error.to_string())?;
        let mut routes = Vec::with_capacity(router.routes.len());
        for route in router.routes {
            let RouteTarget::Handler(handler) = route.target else {
                return Err(format!(
                    "error[deploy.route_target]: expected an HTTP handler for {} {}",
                    route.method, route.path
                ));
            };
            routes.push(HandlerRoute {
                method: route.method,
                path: route.path,
                handler: callable_label(&handler, module, exports)?,
            });
        }
        if let Some(fallback) = router.fallback {
            let handler = callable_label(&fallback.handler, module, exports)?;
            for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"] {
                // A concrete wildcard route takes precedence over the fallback.
                if !routes
                    .iter()
                    .any(|route| route.method == method && route.path == "/*")
                {
                    routes.push(HandlerRoute {
                        method: method.into(),
                        path: "/*".into(),
                        handler: handler.clone(),
                    });
                }
            }
        }
        Ok(routes)
    })
}

#[cfg(test)]
#[path = "routes_test.rs"]
mod tests;
