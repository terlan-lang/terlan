//! Fixed callback and value types crossing the generated-code ABI.

use std::ffi::c_void;

use super::super::TvmRef;

/// Generated aggregate allocation callback ABI.
pub(super) type ManagedAllocator =
    unsafe extern "C" fn(*mut c_void, *const u8, u64, *const i64, u64, *mut u64) -> i32;

/// Generated owned-closure resolution callback ABI.
pub(super) type ManagedClosureResolver = unsafe extern "C" fn(
    *mut c_void,
    i64,
    *const i64,
    u64,
    *const i64,
    *const i64,
    u64,
    *mut u64,
    *mut i64,
    u64,
    *mut u64,
) -> i32;

/// Call-scoped source-coverage recorder invoked by generated function entries.
pub(super) type ManagedCallableRecorder = unsafe extern "C" fn(*mut c_void, u64);

/// Encodes one runtime-private reference as the fixed native word representation.
pub(super) fn reference_word<T>(reference: TvmRef<T>) -> i64 {
    i64::from_ne_bytes(reference.encoded_abi_word().to_ne_bytes())
}
