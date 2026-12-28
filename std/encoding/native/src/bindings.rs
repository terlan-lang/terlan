//! Copied-value contract for the legacy digest.

use terlan_runtime_abi::{BoundaryError, ErrorDomain, NativeBinding, NativeValue};

pub const MD5: NativeBinding = NativeBinding {
    operation: "std.encoding.md5.digest",
    arity: 1,
    invoke: |args| {
        let [NativeValue::String(value)] = args else {
            return Err(BoundaryError::message(
                ErrorDomain::NativeBoundary,
                "encoding arguments",
                "error[dispatch.type]: std.encoding.md5.digest expects one String",
            ));
        };
        Ok(crate::md5::digest(value).into())
    },
};

#[cfg(test)]
#[path = "bindings_test.rs"]
mod tests;
