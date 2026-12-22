#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod application_closure;
mod artifact_cache_retention;
#[cfg(test)]
#[path = "vm_artifact/artifact_cache_retention_test.rs"]
mod artifact_cache_retention_test;
mod build_activity;
mod checked_cache;
#[cfg(test)]
#[path = "vm_artifact/checked_cache_test.rs"]
#[cfg(test)]
mod checked_cache_test;
mod compile;
mod core_reuse;
mod linker_identity;
mod low_memory;
pub(in crate::commands) use low_memory::release_unused_memory;
mod native_cache;
#[cfg(test)]
#[path = "vm_artifact/native_cache_test.rs"]
#[cfg(test)]
mod native_cache_test;
pub(crate) mod native_debug;
mod native_descriptor;
#[cfg(test)]
#[path = "vm_artifact/native_descriptor_test.rs"]
#[cfg(test)]
mod native_descriptor_test;
pub(crate) mod native_image;
mod native_reuse;
mod native_units;
mod orchestration;
mod output_cleanup;
pub(crate) mod parallel_compile;
#[cfg(test)]
#[path = "vm_artifact/parallel_compile_test.rs"]
#[cfg(test)]
mod parallel_compile_test;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) mod source_exports;
mod std_source;
pub(crate) use std_source::compile_source_providers;
#[cfg(test)]
pub(crate) use std_source::remove_compiler_intrinsic_functions;

pub(crate) use compile::{
    compile_checked_vm_artifacts, compile_checked_vm_artifacts_with_interfaces,
    publish_checked_vm_artifacts,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use orchestration::compile_serve_application;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use orchestration::compile_source_application;
pub(super) use orchestration::{
    build_one_vm_artifact, build_vm_application_artifacts,
    build_vm_application_artifacts_with_entry,
};
