//! Source router policies for one protocol process per accepted transport.
//! The host owns the executable generation. This package owns the source
//! value contract and pairs admitted transitions even on future cancellation.
use super::ShutdownMode;
use crate::request_pipeline::RequestFailure;
use crate::ServiceError;
use std::rc::Rc;
use std::sync::Arc;
use terlan_runtime_abi::{DescriptorValue, DescriptorView, NativeValue as Value};

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Reject(String),
}

/// Decode the singleton and tagged union without admitting arbitrary truthy values.
pub fn decision<V: DescriptorValue>(value: &V) -> Result<Decision, ServiceError> {
    match value.descriptor_view() {
        DescriptorView::Record("Lifecycle_allow", []) | DescriptorView::Atom("lifecycle_allow") => {
            return Ok(Decision::Allow)
        }
        DescriptorView::Record("Reject", [(field, reason)]) if field == "reason" => {
            if let DescriptorView::String(message) = reason.descriptor_view() {
                return Ok(Decision::Reject(message.to_owned()));
            }
        }
        _ => {}
    }
    Err("error[serve.lifecycle]: expected LifecycleAllow or {reject, String}".into())
}

/// Executes a typed source callback in the generation that owns its captures.
pub trait Observer {
    fn invoke(&self, event: Value) -> Result<Decision, ServiceError>;
}

// At the managed boundary a tagged source tuple is a constructor with
// ordered named fields. Its discriminant is not an extra payload slot.
fn variant<const N: usize>(name: &str, fields: [(&str, Value); N]) -> Value {
    Value::Record {
        name: name.into(),
        fields: fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    }
}

fn failure(message: impl Into<Value>) -> Value {
    variant("Err", [("message", message.into())])
}

fn atom(name: &str) -> Value {
    Value::Atom(name.into())
}

fn authorize(observer: &impl Observer, event: Value) -> Result<(), ServiceError> {
    match observer.invoke(event)? {
        Decision::Allow => Ok(()),
        Decision::Reject(reason) => {
            Err(format!("error[serve.lifecycle.rejected]: {reason}").into())
        }
    }
}

// Terminal transitions have already consumed the resource. Do not retry
// the request or suppress an earlier failure on an observation error.
fn observe(observer: &impl Observer, event: Value) {
    if let Err(error) = authorize(observer, event) {
        eprintln!("error[serve.lifecycle.observation]: {error}");
    }
}

/// Report the handoff while connections may still be active. Generation
/// cleanup is a separate callback after the last lease has been released.
pub fn handoff(observer: &impl Observer, mode: ShutdownMode, active: usize) {
    let mode = match mode {
        ShutdownMode::Drain => "drain",
        ShutdownMode::Immediate => "immediate",
    };
    observe(
        observer,
        variant(
            "Shutdown_handoff",
            [
                ("mode", atom(mode)),
                ("active_handlers", Value::Int(active as i64)),
            ],
        ),
    );
}

pub struct Channel<O: Observer> {
    pub owner: Arc<O>,
    process: i64,
    stream: i64,
    reason: std::cell::Cell<Option<Value>>,
}

impl<O: Observer> Channel<O> {
    pub fn bind(owner: Arc<O>, process: i64, stream: i64) -> Result<Rc<Self>, ServiceError> {
        authorize(
            &*owner,
            variant("Worker_start", [("process", process.into())]),
        )?;
        authorize(
            &*owner,
            variant(
                "Channel_bind",
                [("process", process.into()), ("stream", stream.into())],
            ),
        )?;
        Ok(Rc::new(Self {
            owner,
            process,
            stream,
            reason: std::cell::Cell::new(None),
        }))
    }

    /// The last in-flight request releases the binding, including on HTTP/2.
    pub fn finish(&self, result: &Result<(), String>) {
        self.reason.set(Some(match result {
            Ok(()) => atom("normal"),
            Err(message) => failure(message.as_str()),
        }));
    }

    pub fn start(self: &Rc<Self>, method: &str, path: &str) -> Result<Request<O>, ServiceError> {
        authorize(
            &*self.owner,
            variant(
                "Request_start",
                [
                    ("process", self.process.into()),
                    ("method", method.into()),
                    ("path", path.into()),
                ],
            ),
        )?;
        Ok(Request {
            channel: Rc::clone(self),
            details: Some((method.to_owned(), path.to_owned())),
        })
    }
}

impl<O: Observer> Drop for Channel<O> {
    fn drop(&mut self) {
        let reason = self.reason.take().unwrap_or_else(|| atom("killed"));
        observe(
            &*self.owner,
            variant(
                "Channel_unbind",
                [
                    ("process", self.process.into()),
                    ("stream", self.stream.into()),
                    ("reason", reason),
                ],
            ),
        );
    }
}

pub struct Request<O: Observer> {
    channel: Rc<Channel<O>>,
    details: Option<(String, String)>,
}

impl<O: Observer> Request<O> {
    pub fn finish<B>(mut self, response: &http::Response<B>) {
        let outcome = match response.extensions().get::<RequestFailure>() {
            Some(error) => failure(String::from_utf8_lossy(&error.0).into_owned()),
            None => variant(
                "Response",
                [("status", i64::from(response.status().as_u16()).into())],
            ),
        };
        self.end(outcome);
    }

    fn end(&mut self, outcome: Value) {
        if let Some((method, path)) = self.details.take() {
            observe(
                &*self.channel.owner,
                variant(
                    "Request_end",
                    [
                        ("process", self.channel.process.into()),
                        ("method", method.into()),
                        ("path", path.into()),
                        ("outcome", outcome),
                    ],
                ),
            );
        }
    }
}

impl<O: Observer> Drop for Request<O> {
    fn drop(&mut self) {
        if self.details.is_some() {
            self.end(failure("request cancelled"));
        }
    }
}

#[cfg(test)]
#[path = "source_test.rs"]
mod tests;
