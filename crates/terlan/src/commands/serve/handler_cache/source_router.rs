//! Admit executed package descriptors; never interpret router builder syntax.
use super::AotHandlerRuntime;
use crate::runtime::native_image::control::TvmTransitionOperation;
use crate::runtime::vm::pure_native::PureNativeExecution;
use crate::runtime::vm::ReplValue;
use terlan_http_native::source_descriptor;
use terlan_runtime_abi::NativeAdapterError;

#[cfg(test)]
#[path = "source_router_test.rs"]
mod tests;

#[derive(Debug)]
pub(super) struct RouterStartup {
    declared: (Vec<(String, String, u8)>, bool),
    admitted: std::sync::OnceLock<Result<terlan_http_native::routing::Router<ReplValue>, String>>,
}

impl AotHandlerRuntime {
    /// Sample the actual configured gate, never the offline declaration it replaced.
    #[cfg(unix)]
    pub(super) fn admission_snapshot(
        &self,
    ) -> Option<terlan_http_native::routing::AdmissionSnapshot> {
        Some(self.active_router()?.admission()?.snapshot())
    }

    /// Reading a listener's policies must never run offline declarations
    /// or initialize a generation on behalf of the signal handler.
    pub(super) fn active_router(&self) -> Option<&terlan_http_native::routing::Router<ReplValue>> {
        match &self.router_startup {
            Some(startup) => startup.admitted.get()?.as_ref().ok(),
            None => self.router.as_ref(),
        }
    }

    pub(super) fn admit_source_router(mut self) -> Result<Self, String> {
        let configure = self
            .generation
            .has_export(&format!("{}.configure_router", self.module), 1);
        if !self
            .generation
            .has_export(&format!("{}.router", self.module), 0)
        {
            if configure {
                return Err("error[serve.aot.startup_router]: configure_router/1 requires public router/0 declarations".into());
            }
            return Ok(self);
        }
        let declared = self.evaluate_router("router", &[])?;
        if configure {
            self.router_startup = Some(RouterStartup {
                declared: route_shape(&declared),
                admitted: std::sync::OnceLock::new(),
            });
        }
        self.router = Some(declared.into_routing_table()?);
        Ok(self)
    }

    /// Arm cleanup only for the actual serving table. Offline evaluation and
    /// rejected configuration must never release resources for a live server.
    pub(in crate::commands::serve) fn initialize_router(
        &self,
    ) -> Result<Option<&terlan_http_native::routing::Router<ReplValue>>, String> {
        let router = self.serving_router()?;
        if let Some(callback) = router.and_then(|table| table.shutdown_callback()) {
            self.arm_shutdown(callback)?;
        }
        Ok(router)
    }

    fn serving_router(
        &self,
    ) -> Result<Option<&terlan_http_native::routing::Router<ReplValue>>, String> {
        let Some(startup) = &self.router_startup else {
            return Ok(self.router.as_ref());
        };
        startup.admitted.get_or_init(|| {
            if std::env::var("TERLAN_SERVE_TRUSTED_HOST_CAPABILITIES").as_deref() != Ok("1") {
                return Err("error[serve.aot.startup_environment]: configure_router/1 requires the trusted host capability profile".into());
            }
            let environment = ReplValue::Map(std::env::vars_os().filter_map(|(key, value)| {
                Some((ReplValue::String(key.into_string().ok()?), ReplValue::String(value.into_string().ok()?)))
            }).collect());
            self.configured_router(startup, environment)
        }).as_ref().map(Some).map_err(Clone::clone)
    }

    fn configured_router(
        &self,
        startup: &RouterStartup,
        environment: ReplValue,
    ) -> Result<terlan_http_native::routing::Router<ReplValue>, String> {
        let configured = self.evaluate_router("configure_router", &[environment])?;
        if startup.declared != route_shape(&configured) {
            return Err("error[serve.aot.startup_routes]: configured router differs from offline route declarations".into());
        }
        configured.into_routing_table().map_err(Into::into)
    }

    #[cfg(test)]
    fn admit_router_with_environment(self, environment: Option<ReplValue>) -> Result<Self, String> {
        let admitted = self.admit_source_router()?;
        if let Some(environment) = environment {
            let startup = admitted
                .router_startup
                .as_ref()
                .expect("configured test router");
            startup
                .admitted
                .get_or_init(|| admitted.configured_router(startup, environment))
                .as_ref()
                .map_err(Clone::clone)?;
        }
        Ok(admitted)
    }

    /// Startup accepts explicit immutable values, not actor-owned resources or external waits.
    fn evaluate_router(
        &self,
        function: &str,
        args: &[ReplValue],
    ) -> Result<source_descriptor::Router<ReplValue>, String> {
        let export = format!("{}.{function}", self.module);
        let mut shard = self.generation.image.spawn_shard()?;
        let (owner, mut execution) = shard.begin_call(&export, args)?;
        let mut remaining = 1024;
        let value = loop {
            execution = match execution {
                PureNativeExecution::Complete(value) => {
                    shard.finish_completed_call(owner)?;
                    break value;
                }
                PureNativeExecution::Suspended(suspension) => {
                    if matches!(
                        suspension.operation(),
                        TvmTransitionOperation::Capability
                            | TvmTransitionOperation::Receive
                            | TvmTransitionOperation::Timer
                    ) || remaining == 0
                    {
                        let error = "error[serve.aot.startup_effect]: router startup requires finite local computation using its supplied configuration".to_string();
                        shard.cancel_call(owner, error.clone())?;
                        return Err(error);
                    }
                    remaining -= 1;
                    shard.resume_call(owner, *suspension)?
                }
            };
        };
        let plan = source_descriptor::router(&value, |callback, arity| {
            self.validate_callable(&self.module, callback, arity)
                .map_err(|error| NativeAdapterError::new("http.callback", error.to_string(), 0))?;
            Ok(callback.clone())
        })
        .map_err(|error| format!("error[{}]: {}", error.code(), error.message()))?;
        // Validate duplicate routes and channel policies before comparing declarations.
        plan.clone().into_routing_table()?;
        Ok(plan)
    }
}

fn route_shape(router: &source_descriptor::Router<ReplValue>) -> (Vec<(String, String, u8)>, bool) {
    use source_descriptor::RouteTarget;
    (
        router
            .routes
            .iter()
            .map(|route| {
                let kind = match &route.target {
                    RouteTarget::Handler(_) => 0,
                    RouteTarget::Sse(_) | RouteTarget::SseFactory(_) => 1,
                    RouteTarget::WebSocket(_) | RouteTarget::WebSocketFactory(_) => 2,
                };
                (route.method.clone(), route.path.clone(), kind)
            })
            .collect(),
        router.fallback.is_some(),
    )
}
