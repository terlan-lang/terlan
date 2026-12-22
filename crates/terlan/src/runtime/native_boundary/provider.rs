//! Route native operations and helper discovery through one wire namespace.
//! A Terlan module path need not start with the worker's namespace.

use terlan_runtime_abi::{BoundaryError, ErrorDomain};

fn invalid(message: String) -> BoundaryError {
    BoundaryError::message(
        ErrorDomain::NativeBoundary,
        "resolve native helper",
        format!("error[native_helper_namespace]: {message}"),
    )
}

fn canonical(namespace: &str) -> bool {
    let mut chars = namespace.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Select the helper that receives this wire operation.
pub(crate) fn package_operation_namespace(operation: &str) -> Result<&str, BoundaryError> {
    let Some((namespace, path)) = operation.split_once('.') else {
        return Err(invalid(format!(
            "package-native operation `{operation}` has no namespace"
        )));
    };
    if !canonical(namespace) {
        return Err(invalid(format!(
            "package-native operation `{operation}` has noncanonical namespace `{namespace}`"
        )));
    }
    if path.split('.').any(str::is_empty) {
        return Err(invalid(format!(
            "package-native operation `{operation}` has an empty path component"
        )));
    }
    Ok(namespace)
}

/// Encode the canonical worker name used by generated manifests and the VM.
pub(crate) fn package_helper_environment(namespace: &str) -> Result<String, BoundaryError> {
    if !canonical(namespace) {
        return Err(invalid(format!(
            "package namespace `{namespace}` is not canonical"
        )));
    }
    Ok(format!(
        "TERLAN_{}_NATIVE_BOUNDARY_HELPER_PATH",
        namespace.to_ascii_uppercase()
    ))
}

/// Decode only environment keys that round-trip through the worker name.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn helper_environment_namespace(environment: &str) -> Result<String, BoundaryError> {
    let namespace = environment
        .strip_prefix("TERLAN_")
        .and_then(|value| value.strip_suffix("_NATIVE_BOUNDARY_HELPER_PATH"))
        .ok_or_else(|| {
            invalid(format!(
                "helper environment `{environment}` is not namespaced"
            ))
        })?
        .to_ascii_lowercase();
    if !canonical(&namespace) || package_helper_environment(&namespace)? != environment {
        return Err(invalid(format!(
            "helper environment `{environment}` is not canonical"
        )));
    }
    Ok(namespace)
}
