//! Native package composition shared by runtime consumers without compiler dependencies.

#![forbid(unsafe_code)]

#[path = "native/packages.rs"]
mod packages;
#[path = "db/native_operations.rs"]
pub mod postgres;

pub use packages::{
    actor_context_binding, context_operation_arity, resource_operation, value_binding,
    value_operation_requires_host_clock, value_operation_requires_worker, RESOURCE_OPERATIONS,
    VALUE_BINDINGS, WORKER_VALUE_OPERATIONS,
};

/// Cryptographic operations shared with host package tooling.
pub use terlan_crypto_native as crypto;
pub use terlan_service_native as service;
pub use terlan_time_native as time;
