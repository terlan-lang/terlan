//! Verified compiler-private checked implementation cache.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::commands::artifacts::{
    collect_syntax_dependency_hashes, fingerprint, DependencyManifest,
};
use crate::formal_pipeline::CheckedSyntaxModuleArtifacts;
use crate::terlan_hir::syntax_module_output_to_interface;
use crate::terlan_hir::ModuleInterface;
use crate::terlan_syntax::{syntax_contract_identity_matches_current, SyntaxModuleOutput};
use crate::terlan_typeck::CoreModule;
use crate::validation::target_profile::{
    target_profile_checks_with_options, TargetProfileCheckOptions,
};
use crate::CliState;

use super::super::BuildOneError;
use super::artifact_cache_retention::{Budget, CacheFamily, RetainedCache};
use super::native_cache;

const CHECKED_CACHE_SCHEMA: &str = "terlan-checked-implementation-v2";
const CHECKED_CACHE_BACKEND: &str = "terlan-frontend-v1";
const CHECKED_CACHE_FILE: &str = "checked.json";
const CHECKED_CACHE_TARGET: &str = "terlan-vm";
const MAX_CHECKED_CACHE_BYTES: u64 = 64 * 1024 * 1024;

/// Sixteen independently locked buckets bound total storage to 4 GiB/4096
/// generations without scanning every checked implementation for each module.
fn retention_budget() -> Budget {
    Budget {
        bytes: 256 * 1024 * 1024,
        entries: 256,
        ..Budget::default()
    }
}

fn retention_root(cache_dir: &Path, source_path: &Path, identity: &str) -> PathBuf {
    shared_checked_cache_root(cache_dir, source_path)
        .join("checked-v2")
        .join(&identity[..1])
}

/// Stores immutable checked payloads with the workspace that owns the source.
///
/// A path dependency is an independently compiled package even when a
/// consumer resolves its implementation sources locally. Selecting the cache
/// from the source path lets that package publish its checked CoreIR once and
/// lets every consumer reuse it. Interface generations remain in the
/// consumer's cache because they describe the consumer's resolved graph.
pub(super) fn shared_checked_cache_root(cache_dir: &Path, source_path: &Path) -> PathBuf {
    let repository = source_path
        .parent()
        .unwrap_or(source_path)
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists());
    let Some(repository) = repository else {
        return cache_dir.to_path_buf();
    };
    if let Some(package_cache) = repository.ancestors().find(|ancestor| {
        ancestor.file_name().is_some_and(|name| name == ".terlan")
            && repository
                .strip_prefix(ancestor)
                .is_ok_and(|relative| relative.starts_with("packages"))
    }) {
        return package_cache.join("compiler-cache");
    }
    repository.join(".terlan/compiler-cache")
}

/// Lossless compiler-private implementation payload retained between builds.
#[derive(Debug, Serialize, Deserialize)]
struct CheckedImplementationCache {
    /// Cache schema used to reject incompatible compiler payloads.
    schema: String,
    /// Exact compiler identity that produced the checked representation.
    compiler: String,
    /// Native policy used by target-profile validation.
    native_policy: String,
    /// Cryptographic identity of the implementation source bytes.
    source_sha256: String,
    /// Deterministic interface and dependency manifest for this implementation.
    dependency_manifest: String,
    /// Complete checked syntax contract used by debug and backend stages.
    syntax_output: crate::terlan_syntax::SyntaxModuleOutput,
    /// Complete backend-neutral implementation CoreIR.
    core: crate::terlan_typeck::CoreModule,
}

/// Loads one checked implementation only when every semantic input is current.
///
/// Inputs:
/// - `path`: current source path.
/// - `source`: current implementation bytes as UTF-8 text.
/// - `state`: compiler cache and native-policy configuration.
///
/// Output:
/// - Reconstructed checked artifacts for a verified cache hit.
/// - `None` for a miss, malformed entry, stale dependency, or poisoned file.
/// - An error for retention, ownership, or filesystem policy failure.
///
/// Transformation:
/// - Verifies the content-addressed cache publication, compiler/schema/policy,
///   source SHA-256, syntax contract, adjacent dependency manifest, current
///   imported interface hashes, and module identities before reconstructing
///   the intentionally omitted HIR interface from checked syntax output.
pub(super) fn load_checked_implementation(
    path: &str,
    source: &str,
    state: &CliState,
    target_profile_options: TargetProfileCheckOptions,
    source_graph: Option<&crate::formal_pipeline::interface_graph::SourceInterfaceGraph>,
) -> Result<Option<CheckedSyntaxModuleArtifacts>, BuildOneError> {
    let Some(cache_dir) = state.cache_dir.as_deref() else {
        return Ok(None);
    };
    let source_sha256 = native_cache::sha256_hex(source.as_bytes());
    let source_path = Path::new(path);
    let (identity, directory) =
        checked_cache_location(cache_dir, source_path, &source_sha256, state);
    let cache = RetainedCache::open(
        &retention_root(cache_dir, source_path, &identity),
        CacheFamily::CheckedImplementations,
        BTreeSet::from([identity.clone()]),
        retention_budget(),
    )?;
    let bytes = load_checked_bytes(&directory, &identity);
    if bytes.is_some() {
        cache.touch(&identity)?;
    }
    // Verified bytes are owned now. Parsing and dependency discovery must not
    // serialize unrelated readers or hold a retention lease across frontend work.
    drop(cache);
    Ok(bytes.and_then(|bytes| {
        decode_checked_entry(
            path,
            source,
            state,
            target_profile_options,
            source_graph,
            &source_sha256,
            &bytes,
        )
    }))
}

/// Copies verified payload bytes while a bucket lease prevents retirement.
fn load_checked_bytes(directory: &Path, identity: &str) -> Option<Vec<u8>> {
    let metadata = fs::metadata(directory.join(CHECKED_CACHE_FILE)).ok()?;
    if metadata.len() > MAX_CHECKED_CACHE_BYTES {
        return None;
    }
    native_cache::load_verified_entry(
        directory,
        identity,
        CHECKED_CACHE_TARGET,
        CHECKED_CACHE_BACKEND,
        &[CHECKED_CACHE_FILE],
        CHECKED_CACHE_FILE,
    )
}

/// Reconstructs checked state from owned bytes after releasing the disk lease.
fn decode_checked_entry(
    path: &str,
    source: &str,
    state: &CliState,
    target_profile_options: TargetProfileCheckOptions,
    source_graph: Option<&crate::formal_pipeline::interface_graph::SourceInterfaceGraph>,
    source_sha256: &str,
    bytes: &[u8],
) -> Option<CheckedSyntaxModuleArtifacts> {
    let cache_dir = state.cache_dir.as_deref()?;
    let mut cached =
        crate::support::deserialize_json_with_depth_limit::<CheckedImplementationCache>(bytes)
            .ok()?;
    if cached.schema != CHECKED_CACHE_SCHEMA
        || cached.compiler != compiler_identity()
        || cached.native_policy != compilation_policy_identity(state)
        || cached.source_sha256 != source_sha256
    {
        return None;
    }
    if !syntax_contract_identity_matches_current(&cached.syntax_output.syntax_contract).ok()? {
        return None;
    }
    let manifest = DependencyManifest::decode(&cached.dependency_manifest)?;
    if script_identity(Path::new(path)).is_some_and(|name| name != manifest.module)
        || manifest.module != cached.syntax_output.module_name
        || manifest.module != cached.core.module
        || manifest.source_hash != fingerprint(source.as_bytes())
    {
        return None;
    }
    if std::env::var_os("TERLAN_BUILD_LOW_MEMORY").is_some() {
        if !low_memory_dependencies_are_current(&manifest, cache_dir, Path::new(path)) {
            return None;
        }
        cached.core.interface =
            load_low_memory_interface(&manifest, &cached.syntax_output, cache_dir)?;
        cached.core.source.source_path = Some(path.to_string());
        if !target_profile_checks_with_options(
            &cached.core,
            state.target_profile,
            target_profile_options,
        )
        .is_empty()
        {
            return None;
        }
        return Some(CheckedSyntaxModuleArtifacts {
            syntax_output: cached.syntax_output,
            interfaces: Default::default(),
            core: cached.core,
        });
    }
    let interface = syntax_module_output_to_interface(&cached.syntax_output);
    let mut interfaces = source_graph.map_or_else(
        || {
            crate::formal_pipeline::load_external_interfaces_for_module(
                path,
                Some(cache_dir),
                &cached.syntax_output,
            )
        },
        |graph| graph.interfaces.clone(),
    );
    if crate::formal_pipeline::interface_dependencies::check_interface_dependencies(
        Path::new(path),
        &cached.syntax_output,
        Some(cache_dir),
        &mut interfaces,
        source_graph,
    )
    .iter()
    .any(|diagnostic| {
        matches!(
            diagnostic.severity,
            crate::terlan_typeck::DiagSeverity::Error
        )
    }) {
        return None;
    }
    cached.core.interface = interface;
    if manifest.interface_hash
        != fingerprint(
            cached
                .core
                .interface
                .to_terlan_interface_type_text()
                .as_bytes(),
        )
        || manifest.interface_doc_hash
            != fingerprint(
                cached
                    .core
                    .interface
                    .to_terlan_interface_doc_text()
                    .as_bytes(),
            )
    {
        return None;
    }
    let dependencies = collect_syntax_dependency_hashes(
        &cached.syntax_output,
        &interfaces,
        Some(Path::new(path)),
        None,
    );
    if dependencies != manifest.dependencies {
        return None;
    }
    cached.core.source.source_path = Some(path.to_string());
    if !target_profile_checks_with_options(
        &cached.core,
        state.target_profile,
        target_profile_options,
    )
    .is_empty()
    {
        return None;
    }
    Some(CheckedSyntaxModuleArtifacts {
        syntax_output: cached.syntax_output,
        interfaces,
        core: cached.core,
    })
}

/// Validates a prepared build dependency set without expanding every interface.
fn low_memory_dependencies_are_current(
    manifest: &DependencyManifest,
    cache_dir: &Path,
    source: &Path,
) -> bool {
    use crate::validation::sql_verifier::{dependency_identity, CACHE_KEY};
    let verifier = dependency_identity(source).map(|identity| fingerprint(identity.as_bytes()));
    let cached = manifest
        .dependencies
        .iter()
        .find(|(key, _)| key == CACHE_KEY)
        .map(|(_, hash)| *hash);
    if verifier != cached {
        return false;
    }
    manifest
        .dependencies
        .iter()
        .filter(|(key, _)| key != CACHE_KEY)
        .all(|(dependency, expected)| {
            if let Some(path) = dependency
                .strip_prefix("file:")
                .or_else(|| dependency.strip_prefix("template:"))
            {
                return fs::read(path)
                    .ok()
                    .is_some_and(|bytes| fingerprint(&bytes) == *expected);
            }
            crate::commands::interface_cache::read_manifest(cache_dir, dependency).is_some_and(
                |current| {
                    current.module == *dependency
                        && current.interface_hash == *expected
                        && syntax_contract_identity_matches_current(
                            &current.syntax_contract_identity,
                        )
                        .unwrap_or(false)
                },
            )
        })
}

/// Reconstructs the checked local interface without loading dependency graphs.
fn load_low_memory_interface(
    manifest: &DependencyManifest,
    syntax: &crate::terlan_syntax::SyntaxModuleOutput,
    cache_dir: &Path,
) -> Option<crate::terlan_hir::ModuleInterface> {
    let interface = syntax_module_output_to_interface(syntax);
    if interface_matches_manifest(&interface, manifest) {
        return Some(interface);
    }

    // Explicit interface declarations can restrict an implementation surface.
    // The prepared artifact is the authoritative fallback for those modules.
    let source = crate::commands::interface_cache::read_interface(cache_dir, &manifest.module)?;
    let prepared = crate::terlan_syntax::parse_interface_module_as_syntax_output(&source).ok()?;
    if prepared.module_name != manifest.module {
        return None;
    }
    let interface = syntax_module_output_to_interface(&prepared);
    interface_matches_manifest(&interface, manifest).then_some(interface)
}

fn interface_matches_manifest(
    interface: &crate::terlan_hir::ModuleInterface,
    manifest: &DependencyManifest,
) -> bool {
    manifest.interface_hash == fingerprint(interface.to_terlan_interface_type_text().as_bytes())
        && manifest.interface_doc_hash
            == fingerprint(interface.to_terlan_interface_doc_text().as_bytes())
}

/// Publishes one complete checked implementation and dependency manifest.
pub(super) fn publish_checked_implementation(
    path: &str,
    source: &str,
    syntax_output: &SyntaxModuleOutput,
    interfaces: &std::collections::HashMap<String, ModuleInterface>,
    core: &CoreModule,
    state: &CliState,
) -> Result<(), BuildOneError> {
    let dependency_manifest =
        publish_checked_dependency_manifest(path, source, syntax_output, interfaces, core, state)?;
    let Some(cache_dir) = state.cache_dir.as_deref() else {
        return Ok(());
    };

    let source_sha256 = native_cache::sha256_hex(source.as_bytes());
    let source_path = Path::new(path);
    let (identity, _) = checked_cache_location(cache_dir, source_path, &source_sha256, state);
    let cached = CheckedImplementationCache {
        schema: CHECKED_CACHE_SCHEMA.to_string(),
        compiler: compiler_identity(),
        native_policy: compilation_policy_identity(state),
        source_sha256,
        dependency_manifest: dependency_manifest.encode(),
        syntax_output: syntax_output.clone(),
        core: core.clone(),
    };
    let bytes = serde_json::to_vec(&cached).map_err(|error| {
        BuildOneError::Message(format!(
            "error[build.checked_cache_encode]: cannot encode checked implementation: {error}"
        ))
    })?;
    if bytes.len() as u64 > MAX_CHECKED_CACHE_BYTES {
        return Err(BuildOneError::Message(
            "error[build.checked_cache_size]: checked implementation exceeds its 64 MiB limit"
                .into(),
        ));
    }
    let cache = RetainedCache::open(
        &retention_root(cache_dir, source_path, &identity),
        CacheFamily::CheckedImplementations,
        BTreeSet::from([identity.clone()]),
        retention_budget(),
    )?;
    let manifest = native_cache::cache_manifest_bytes(
        &identity,
        CHECKED_CACHE_TARGET,
        CHECKED_CACHE_BACKEND,
        &[(CHECKED_CACHE_FILE, bytes.as_slice())],
    );
    cache.publish(&identity, CHECKED_CACHE_FILE, &bytes, &manifest)?;
    Ok(())
}

/// Publishes the workspace-local dependency index for a verified cache hit.
pub(super) fn publish_checked_dependency_manifest(
    path: &str,
    source: &str,
    syntax_output: &SyntaxModuleOutput,
    interfaces: &std::collections::HashMap<String, ModuleInterface>,
    core: &CoreModule,
    state: &CliState,
) -> Result<DependencyManifest, BuildOneError> {
    let Some(cache_dir) = state.cache_dir.as_deref() else {
        return Ok(DependencyManifest {
            module: syntax_output.module_name.clone(),
            syntax_contract_identity: syntax_output.syntax_contract.clone(),
            source_hash: fingerprint(source.as_bytes()),
            interface_hash: fingerprint(core.interface.to_terlan_interface_type_text().as_bytes()),
            interface_doc_hash: fingerprint(
                core.interface.to_terlan_interface_doc_text().as_bytes(),
            ),
            dependencies: collect_syntax_dependency_hashes(
                syntax_output,
                interfaces,
                Some(Path::new(path)),
                None,
            ),
        });
    };
    fs::create_dir_all(cache_dir).map_err(|error| {
        BuildOneError::Message(format!(
            "error[build.checked_cache_directory]: cannot create `{}`: {error}",
            cache_dir.display()
        ))
    })?;
    let dependency_manifest = DependencyManifest {
        module: syntax_output.module_name.clone(),
        syntax_contract_identity: syntax_output.syntax_contract.clone(),
        source_hash: fingerprint(source.as_bytes()),
        interface_hash: fingerprint(core.interface.to_terlan_interface_type_text().as_bytes()),
        interface_doc_hash: fingerprint(core.interface.to_terlan_interface_doc_text().as_bytes()),
        dependencies: collect_syntax_dependency_hashes(
            syntax_output,
            interfaces,
            Some(Path::new(path)),
            None,
        ),
    };
    crate::commands::interface_cache::publish_checked_source(
        cache_dir,
        Path::new(path),
        &crate::commands::interface_cache::InterfacePublication {
            module: dependency_manifest.module.clone(),
            interface: core.interface.to_terlan_interface_text(),
            manifest: Some(dependency_manifest.clone()),
        },
    )
    .map_err(BuildOneError::Message)?;
    Ok(dependency_manifest)
}

/// A script gets its entry module from its logical path. Ordinary modules
/// declare their identity in the source and remain reusable across checkouts.
fn script_identity(path: &Path) -> Option<String> {
    path.to_str()
        .is_some_and(|path| path.ends_with(".terls"))
        .then(|| crate::formal_pipeline::script_module_name(path))
}

/// Returns the content identity and directory for one checked source profile.
fn checked_cache_location(
    cache_dir: &Path,
    source_path: &Path,
    source_sha256: &str,
    state: &CliState,
) -> (String, PathBuf) {
    let mut inputs = format!(
        "{CHECKED_CACHE_SCHEMA}\0{}\0{}\0{source_sha256}",
        compiler_identity(),
        compilation_policy_identity(state)
    );
    if let Some(name) = script_identity(source_path) {
        inputs.push_str("\0script=");
        inputs.push_str(&name);
    }
    let identity = native_cache::sha256_hex(inputs.as_bytes());
    let directory = retention_root(cache_dir, source_path, &identity)
        .join("entries")
        .join(&identity);
    (identity, directory)
}

/// Returns the frontend identity embedded into checked cache entries.
///
/// Checked syntax and CoreIR depend on the frontend revision, while native
/// build features, target details, and code generation revisions belong to the
/// downstream native cache. Keeping those identities separate lets an
/// independently compiled dependency retain its checked artifact across
/// backend-only compiler builds.
fn compiler_identity() -> String {
    format!(
        "terlc-{}-{}-{CHECKED_CACHE_SCHEMA}",
        env!("CARGO_PKG_VERSION"),
        env!("TERLAN_CHECKED_FRONTEND_REVISION_SHA256")
    )
}

/// Returns the target validation policy identity used by checked CoreIR.
fn compilation_policy_identity(state: &CliState) -> String {
    format!("{:?}:{:?}", state.native_policy, state.target_profile)
}

/// Returns the checked payload path for a source under the current test state.
///
/// Inputs:
/// - `source`: implementation source whose cache entry is inspected.
/// - `state`: test compiler state containing the cache directory and policy.
///
/// Output:
/// - Exact checked payload path, or `None` without a configured cache.
///
/// Transformation:
/// - Reuses production content-addressing so corruption tests target the same
///   entry that normal compilation would load.
#[cfg(test)]
pub(super) fn checked_cache_file_for_test(
    path: &Path,
    source: &str,
    state: &CliState,
) -> Option<PathBuf> {
    let cache_dir = state.cache_dir.as_deref()?;
    let source_sha256 = native_cache::sha256_hex(source.as_bytes());
    let (_, directory) = checked_cache_location(cache_dir, path, &source_sha256, state);
    Some(directory.join(CHECKED_CACHE_FILE))
}
