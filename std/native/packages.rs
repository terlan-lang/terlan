//! Built-in package composition, separate from compiler and VM semantics.

pub static VALUE_BINDINGS: &[terlan_runtime_abi::NativeBinding] = &[
    terlan_net_native::PARSE,
    terlan_net_native::QUERY_PAIRS,
    terlan_http_native::ENCODE_COOKIE,
    terlan_http_native::DECODE_COOKIE,
    terlan_http_native::ENCODE_EVENT,
    terlan_encoding_native::ENCODE,
    terlan_encoding_native::ENCODE_URL,
    terlan_encoding_native::ENCODE_BYTES,
    terlan_encoding_native::ENCODE_URL_BYTES,
    terlan_encoding_native::ENCODE_URL_UNPADDED_BYTES,
    terlan_encoding_native::DECODE_TEXT,
    terlan_encoding_native::DECODE_URL_TEXT,
    terlan_encoding_native::DECODE_BYTES,
    terlan_encoding_native::DECODE_URL_BYTES,
    terlan_encoding_native::MD5,
    terlan_crypto_native::VERIFY_ED25519,
    terlan_crypto_native::ENTROPY_BYTES,
    terlan_crypto_native::AEAD_VALID_KEY,
    terlan_crypto_native::AEAD_SEAL,
    terlan_crypto_native::AEAD_OPEN,
    terlan_crypto_native::PASSWORD_HASH,
    terlan_crypto_native::PASSWORD_VERIFY,
    terlan_crypto_native::SHA256,
    terlan_crypto_native::SHA256_BYTES,
    terlan_crypto_native::HMAC_SHA256,
    terlan_crypto_native::VERIFY_HMAC_SHA256,
    terlan_crypto_native::SHA256_FRAMED,
    terlan_crypto_native::SHA256_DOMAIN_FRAMED,
    terlan_crypto_native::SHA256_NUL_SEPARATED,
    terlan_time_native::UNIX_TIME_NS,
    terlan_time_native::MONOTONIC_TIME_NS,
    terlan_time_native::SLEEP_MS,
];

/// Looks up an exact registered operation, without interpreting its namespace.
pub fn value_binding(operation: &str) -> Option<&'static terlan_runtime_abi::NativeBinding> {
    VALUE_BINDINGS
        .iter()
        .find(|binding| binding.operation == operation)
}

/// Copied-value operations that may block and must not execute on an actor owner.
pub const WORKER_VALUE_OPERATIONS: &[&str] = &[
    terlan_crypto_native::ENTROPY_BYTES.operation,
    terlan_crypto_native::AEAD_VALID_KEY.operation,
    terlan_crypto_native::AEAD_SEAL.operation,
    terlan_crypto_native::AEAD_OPEN.operation,
    terlan_crypto_native::PASSWORD_HASH.operation,
    terlan_crypto_native::PASSWORD_VERIFY.operation,
    terlan_time_native::SLEEP_MS.operation,
];

/// Scheduling requirement, independent of a caller's trusted-host authority.
pub fn value_operation_requires_worker(operation: &str) -> bool {
    WORKER_VALUE_OPERATIONS.contains(&operation)
}

/// Clock observations must share the host's deadline origin. These exact,
/// nonblocking bindings need no filesystem, network, or environment authority.
pub fn value_operation_requires_host_clock(operation: &str) -> bool {
    operation == terlan_time_native::MONOTONIC_TIME_NS.operation
        || operation == terlan_time_native::UNIX_TIME_NS.operation
}

/// Package contracts requiring resource-aware execution, not value transport.
pub static RESOURCE_OPERATIONS: &[&[terlan_runtime_abi::NativeResourceOperation]] =
    &[terlan_data_native::RESOURCE_OPERATIONS];

/// Looks up a resource contract without granting any execution capability.
pub fn resource_operation(
    operation: &str,
) -> Option<&'static terlan_runtime_abi::NativeResourceOperation> {
    RESOURCE_OPERATIONS
        .iter()
        .flat_map(|operations| operations.iter())
        .find(|contract| contract.operation == operation)
}

/// Declared context-call arity, not an execution grant. The package's callable
/// catalog is the authority; no storage is created or consulted by this lookup.
pub fn context_operation_arity(operation: &str) -> Option<usize> {
    if let Some(binding) = actor_context_binding(operation) {
        return Some(binding.arity());
    }
    terlan_http_native::session_bindings::bindings::<
        dyn terlan_http_native::session_bindings::SessionStorage,
    >()
    .iter()
    .find(|binding| binding.operation == operation)
    .map(|binding| binding.arity())
}

/// Exact nonblocking metadata reads supplied by the calling VM actor itself.
pub fn actor_context_binding(
    operation: &str,
) -> Option<&'static terlan_service_native::ActorContextBinding> {
    [
        &terlan_service_native::CURRENT,
        &terlan_service_native::CANCELLED,
    ]
    .into_iter()
    .find(|binding| operation == binding.operation)
}

#[cfg(test)]
#[path = "packages_test.rs"]
mod tests;
