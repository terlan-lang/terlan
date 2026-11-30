//! Content-addressed reusable native module object units.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::compiler::native_ir::{
    emit_native_module_object_with_policy, native_application_abi_fingerprint, NativeCodegenPolicy,
    NativeModule,
};

use super::super::BuildOneError;
use super::artifact_cache_retention::{Budget, CacheFamily, RetainedCache};
use super::build_activity::{Activity, Operation};
use super::native_cache;
use super::native_image::{
    DIRECT_AOT_BACKEND, DIRECT_AOT_BUILD_POLICY, DIRECT_AOT_CACHE_SCHEMA,
    DIRECT_AOT_CODEGEN_REVISION,
};
use super::parallel_compile::{bounded_worker_limit, run_indexed_bounded, ParallelTaskError};

const NATIVE_UNIT_SCHEMA: &str = "terlan-native-unit-v7";

/// One verified object path for each NativeIR module in canonical order.
pub(super) struct NativeObjectUnits {
    /// Content-addressed relocatable object paths consumed by the final link.
    pub(super) paths: Vec<PathBuf>,
    /// Prevents retirement until the linker has finished consuming every path.
    _cache: RetainedCache,
}

struct NativeObjectUnitContext<'a> {
    cache: &'a RetainedCache,
    identities: &'a [String],
    application: &'a str,
    natives: &'a [NativeModule],
    target: &'a str,
    policy: NativeCodegenPolicy,
}

struct PreparedNativeObjectUnit {
    path: PathBuf,
    cache_hit: bool,
}

/// Loads or builds independently reusable module objects with bounded workers.
///
/// Inputs:
/// - `cache_root`: compiler-private application native cache.
/// - `application`: stable application identity used in object metadata.
/// - `natives`: canonical application NativeIR closure.
/// - `target`: exact target triple used for backend emission.
///
/// Output:
/// - Verified module object paths in NativeIR module order.
///
/// Transformation:
/// - Keys each unit by its implementation and the complete direct-call ABI,
///   verifies atomic cache publications, and compiles misses under the shared
///   host-bound worker ceiling.
pub(super) fn prepare_native_object_units(
    cache_root: &Path,
    application: &str,
    natives: &[NativeModule],
    target: &str,
    policy: NativeCodegenPolicy,
) -> Result<NativeObjectUnits, BuildOneError> {
    let abi = native_application_abi_fingerprint(natives)
        .map_err(|error| BuildOneError::Message(error.into()))?;
    // Unit emission can inline bodies from application-wide mutual-tail
    // components and embeds the closed atom/layout inventory. Every unit is
    // therefore dependent on the complete NativeIR implementation closure,
    // even though only the selected module's symbols are exported.
    let implementation = application_implementation_fingerprint(natives);
    let identities = natives
        .iter()
        .map(|native| unit_identity(application, native, target, &abi, &implementation, policy))
        .collect::<Vec<_>>();
    let cache = RetainedCache::open(
        &cache_root.join("units-v2"),
        CacheFamily::NativeObjects,
        identities.iter().cloned().collect(),
        Budget::default(),
    )?;
    let indexes = (0..natives.len()).collect::<Vec<_>>();
    let context = NativeObjectUnitContext {
        cache: &cache,
        identities: &identities,
        application,
        natives,
        target,
        policy,
    };
    let result = run_indexed_bounded(&indexes, bounded_worker_limit(), |index| {
        prepare_native_object_unit(&context, *index)
    });
    match result {
        Ok(units) => {
            let cache_hits = units.iter().filter(|unit| unit.cache_hit).count();
            if crate::compiler_timings::native_enabled() {
                eprintln!("{}", native_object_unit_event(units.len(), cache_hits));
            }
            Ok(NativeObjectUnits {
                paths: units.into_iter().map(|unit| unit.path).collect(),
                _cache: cache,
            })
        }
        Err(ParallelTaskError::Task(error)) => Err(error),
        Err(ParallelTaskError::WorkerPanicked) => Err(BuildOneError::Message(
            "error[tvm.native_unit.worker_panic]: native object worker panicked".to_string(),
        )),
    }
}

fn unit_identity(
    application: &str,
    native: &NativeModule,
    target: &str,
    abi: &str,
    implementation: &str,
    policy: NativeCodegenPolicy,
) -> String {
    let input = format!(
        "{}\0{DIRECT_AOT_BACKEND}\0{DIRECT_AOT_CACHE_SCHEMA}\0{DIRECT_AOT_CODEGEN_REVISION}\0{DIRECT_AOT_BUILD_POLICY}\0{NATIVE_UNIT_SCHEMA}\0{}\0{target}\0{application}\0{abi}\0{implementation}\0{}",
        env!("CARGO_PKG_VERSION"),
        policy.cache_identity(),
        native.fingerprint_sha256()
    );
    native_cache::sha256_hex(input.as_bytes())
}

fn prepare_native_object_unit(
    context: &NativeObjectUnitContext<'_>,
    module_index: usize,
) -> Result<PreparedNativeObjectUnit, BuildOneError> {
    let NativeObjectUnitContext {
        cache,
        identities,
        application,
        natives,
        target,
        policy,
    } = context;
    let identity = &identities[module_index];
    let directory = cache.path(identity)?;
    fs::create_dir_all(&directory).map_err(|error| {
        BuildOneError::Message(format!(
            "error[tvm.native_unit.directory]: cannot create `{}`: {error}",
            directory.display()
        ))
    })?;
    let object_name = if cfg!(target_os = "windows") {
        "module.obj"
    } else {
        "module.o"
    };
    let object_path = directory.join(object_name);
    let load = || {
        native_cache::load_verified_entry(
            &directory,
            identity,
            target,
            DIRECT_AOT_BACKEND,
            &[object_name],
            object_name,
        )
    };
    if load().is_some() {
        cache.touch(identity)?;
        return Ok(PreparedNativeObjectUnit {
            path: object_path,
            cache_hit: true,
        });
    }
    let started = Instant::now();
    if crate::compiler_timings::native_enabled() {
        eprintln!(
            "terlc native-aot: module-unit.begin.{} functions={} continuations={} {}",
            natives[module_index].name,
            natives[module_index].functions.len(),
            natives[module_index].continuations.len(),
            crate::compiler_timings::memory_fields(),
        );
    }
    // The object-set root lease already excludes every cooperating publisher.
    // A second per-entry lock and repeated miss verification add no ownership.
    let activity = Activity::begin(Operation::ModuleObject, identity)?;
    let object = emit_native_module_object_with_policy(application, natives, module_index, *policy)
        .map_err(|error| BuildOneError::Message(error.into()));
    activity.finish(
        object.is_ok(),
        object.as_ref().ok().map(|bytes| bytes.len() as u64),
    )?;
    let object = object?;
    if crate::compiler_timings::native_enabled() {
        eprintln!(
            "terlc native-aot: module-unit.{}: {}ms bytes={} {}",
            natives[module_index].name,
            started.elapsed().as_millis(),
            object.len(),
            crate::compiler_timings::memory_fields(),
        );
    }
    let manifest = native_cache::cache_manifest_bytes(
        identity,
        target,
        DIRECT_AOT_BACKEND,
        &[(object_name, object.as_slice())],
    );
    cache.publish(identity, object_name, &object, &manifest)?;
    Ok(PreparedNativeObjectUnit {
        path: object_path,
        cache_hit: false,
    })
}

fn native_object_unit_event(total: usize, cache_hits: usize) -> String {
    let generated = total.saturating_sub(cache_hits);
    format!(
        "terlc native-aot: module-units: total={total} generated={generated} cache-hits={cache_hits}"
    )
}

/// Hashes the complete implementation closure consumed by every object unit.
fn application_implementation_fingerprint(natives: &[NativeModule]) -> String {
    let fingerprints = natives
        .iter()
        .map(NativeModule::fingerprint_sha256)
        .collect::<Vec<_>>()
        .join("\0");
    native_cache::sha256_hex(fingerprints.as_bytes())
}

#[cfg(test)]
#[path = "native_units_test.rs"]
mod test;
