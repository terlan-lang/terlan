#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::fs;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::path::{Path, PathBuf};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::process::{Command, ExitCode};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::time::Instant;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use crate::commands::artifacts::fingerprint;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use crate::validation::target_profile::{
    infer_target_profile_from_typed_evidence, TargetInferenceInput, TargetProfile,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use crate::{CliCommand, CliState};

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use args::{parse_build_args, BuildArgs, BuildTarget};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use metadata::{
    build_package_metadata_with_artifacts, BuildPackageExecutable, ProjectNativeRustDependency,
    ProjectSourceRoot,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use package_layout::{source_package_path, validate_project_source_package_root};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use project_roots::{reject_unsupported_external_dependencies, resolve_project_build_roots};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use target_gate::reject_unsupported_target_std_source;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use vm_launcher::{terlan_vm_runner_name, vm_image_has_main_entrypoint};

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod args;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod build_orchestration;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod css;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod js;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod js_assets;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod js_browser;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod js_model;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod js_source_classification;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod metadata;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_artifact;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_git;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use package_git::sql_verifier_bytes;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_layout;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_publish;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_publish_live;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_audit;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_commands;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_error;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_mirror;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_resolver;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_solver;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_transport;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_trust;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod package_registry_yank;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod project_roots;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod release_bundle;
mod single_executable;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod source_roots;
#[cfg(test)]
#[path = "source_roots_test.rs"]
#[cfg(test)]
mod source_roots_test;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod target_gate;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) mod vm_artifact;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod vm_launcher;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) mod wasm_artifact;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod wasm_model;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) mod web_toolchain;

pub(crate) mod project_manifest;

#[cfg(test)]
mod build_test;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use build_orchestration::*;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use build_orchestration::{
    build_reachable_test_native_helpers, owning_project_dir_for_source,
    resolve_project_test_dependencies, run, run_package_command, TestNativeHelperCandidate,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use source_roots::{prepare_frontier_sources, prepare_source_root_interfaces};

#[cfg(test)]
pub(crate) use source_roots::prepare_source_interfaces;

/// Lists the exact source files used for build and run target inference.
pub(crate) fn target_inference_sources(path: &Path) -> Result<Vec<PathBuf>, String> {
    build_target_inference_sources(path)
}

/// Resolves source dependencies for checks without building native helpers.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn project_check_source_roots(
    project_dir: &Path,
    manifest: &project_manifest::ProjectManifest,
) -> Result<Vec<PathBuf>, String> {
    Ok(resolve_project_build_roots(project_dir, manifest)?
        .source_roots
        .into_iter()
        .map(|root| root.path)
        .collect())
}
