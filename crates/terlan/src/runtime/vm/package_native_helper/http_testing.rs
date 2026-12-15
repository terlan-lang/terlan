//! Script-local HTTP callback admission using the ordinary VM call driver.
use super::{execution::execute_target_call, PureNativeExecutionShard, VmPackageNativeHelpers};
use crate::runtime::vm::{
    native_value::{from_native, to_native},
    pure_native::NativeCallTarget,
    ReplValue, VmRuntimeResult,
};
use crate::service_foundation::{RequestContextScope, RequestWorkScope};
use std::{
    borrow::Cow,
    cell::RefCell,
    future::Future,
    task::{Context, Poll, Waker},
};
use terlan_http_native as http;
use terlan_runtime_abi::{NativeAdapterError, NativeValue};

pub(super) const OPERATION: &str = "std.http.testing.dispatch";

#[cfg(test)]
#[path = "http_testing_test.rs"]
mod tests;

struct Host<'a> {
    runtime: RefCell<(
        &'a mut PureNativeExecutionShard,
        &'a mut VmPackageNativeHelpers,
    )>,
    request: http::RequestParts,
    callbacks: RefCell<Vec<RequestWorkScope>>,
}

impl Drop for Host<'_> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl Host<'_> {
    fn close(&mut self) -> Result<(), String> {
        let scopes = self.callbacks.get_mut();
        for scope in scopes.iter() {
            scope.cancel();
        }
        let (shard, helpers) = self.runtime.get_mut();
        let mut failure = None;
        for scope in scopes.drain(..) {
            if let Err(error) = shard
                .cancel_work_scope_with_cleanup(&scope, |owner| helpers.close_owner(owner.as_u64()))
            {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl http::router_execution::AsyncHost for Host<'_> {
    type Value = ReplValue;
    type Response = ReplValue;

    async fn invoke(&self, callable: ReplValue, args: Vec<ReplValue>) -> Result<ReplValue, String> {
        let work = RequestWorkScope::default();
        self.callbacks.borrow_mut().push(work.clone());
        let _scope = RequestContextScope::enter_with_work(self.request.context.clone(), Some(work));
        let mut runtime = self.runtime.borrow_mut();
        let (shard, helpers) = &mut *runtime;
        execute_target_call(
            shard,
            helpers,
            &NativeCallTarget::Closure(Cow::Owned(callable)),
            &args,
        )
        .map_err(|error| error.to_string())
    }
    fn arity(&self, callable: &ReplValue) -> Option<usize> {
        match callable {
            ReplValue::Closure(value) => Some(value.descriptor.parameters().len()),
            _ => None,
        }
    }
    fn request(&self, params: &[(String, String)]) -> ReplValue {
        let mut request = self.request.clone();
        request.params = params.to_vec();
        from_native(http::request_descriptor(
            request,
            http::RequestFieldProjection::Complete,
        ))
    }
    fn scalar(value: NativeValue) -> ReplValue {
        from_native(value)
    }
    fn admit(&self, value: ReplValue) -> Result<ReplValue, String> {
        let response = http::source_descriptor::response(value.clone())
            .map_err(|error| error.message().to_owned())?;
        if self.request.method == "HEAD" {
            return Ok(from_native(http::source_descriptor::cached_response(
                response.status,
                response.content_type,
                String::new(),
                response.headers,
                vec![],
            )));
        }
        Ok(value)
    }
}

pub(super) fn dispatch(
    shard: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    arguments: &[ReplValue],
) -> VmRuntimeResult<ReplValue> {
    let [router, request] = arguments else {
        return Err("error[http.testing.arguments]: expected Router and Request".into());
    };
    let mut request =
        http::request_from_descriptor(to_native(request)?, "turlo-test").map_err(diagnostic)?;
    let method = http::routing::RouteMethod::from_name(&request.method)
        .ok_or("error[http.testing.method]: unsupported request method")?;
    if request.context.is_none() {
        request.context = Some(crate::service_foundation::next_request_context(
            crate::service_foundation::RequestContextDescriptor {
                service: "turlo-test",
                route: &request.path,
                module: "std.http.Testing",
                function: "dispatch",
                release_id: "",
                source_file: "",
                source_line: 0,
            },
            None,
        ));
    }
    let router = http::source_descriptor::router(router, |value, arity| {
        let ReplValue::Closure(closure) = value else {
            return Err(NativeAdapterError::new(
                "http.testing.callback",
                "expected a managed callback",
                0,
            ));
        };
        if closure.descriptor.parameters().len() != arity {
            return Err(NativeAdapterError::new(
                "http.testing.callback",
                "callback arity mismatch",
                0,
            ));
        }
        Ok(value.clone())
    })
    .map_err(diagnostic)?
    .into_routing_table()
    .map_err(String::from)?;
    let mut host = Host {
        runtime: RefCell::new((shard, helpers)),
        request,
        callbacks: RefCell::new(vec![]),
    };
    // The existing script driver runs each callback, including its capability
    // waits, to completion. No socket, helper VM, or secondary executor is created.
    let mut future = Box::pin(http::router_execution::execute_request_suspendable(
        &router,
        method,
        &host.request.path,
        &host,
    ));
    let result = match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(result) => result.map_err(String::from),
        Poll::Pending => {
            Err("error[http.testing.driver]: unexpected asynchronous script callback".into())
        }
    };
    drop(future);
    let cleanup = host.close();
    let result = match (result, cleanup) {
        (Ok(response), Ok(())) => Ok(response),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}; cleanup failed: {cleanup}")),
    };
    result
        .map(|response| match response {
            Some(value) => ReplValue::Record {
                name: "Some".into(),
                fields: vec![("value".into(), value)],
            },
            None => ReplValue::Record {
                name: "None".into(),
                fields: vec![],
            },
        })
        .map_err(Into::into)
}

fn diagnostic(error: NativeAdapterError) -> String {
    format!("error[{}]: {}", error.code(), error.message())
}
