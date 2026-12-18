#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::{fs, path::Path};

pub(crate) use terlan_project_manifest::{
    ProjectArtifactKind, ProjectDependency, ProjectDependencyScope, ProjectDependencySource,
    ProjectPackage, ProjectServerTls, ProjectServerTlsMode, ProjectServerTlsProvider,
    ProjectTarget,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use terlan_project_manifest::{ProjectDeployment, ProjectRollbackCompatibility};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use terlan_project_manifest::{ProjectNativeRust, ProjectWebAssets};

pub(crate) type ProjectManifest =
    terlan_project_manifest::ProjectManifest<crate::compiler::accelerator::AcceleratorDescriptor>;

#[cfg(test)]
mod vm_tls;
#[cfg(test)]
pub(crate) use vm_tls::vm_tls_plan_from_project_tls;
#[cfg(test)]
#[path = "project_manifest/vm_tls_test.rs"]
mod vm_tls_test;

#[cfg(test)]
#[path = "project_manifest_test.rs"]
mod project_manifest_test;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn parse_project_manifest(source: &str, path: &Path) -> Result<ProjectManifest, String> {
    terlan_project_manifest::parse_project_manifest(source, path).map_err(|error| error.to_string())
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
/// Reads and parses a Terlan project manifest file.
///
/// Inputs:
/// - `path`: filesystem path to `terlan.toml`.
///
/// Output:
/// - `Ok(ProjectManifest)` when the file matches the A0.42.2 package and
///   dependency metadata shape.
/// - `Err(String)` when the file cannot be read or has unsupported manifest
///   syntax.
///
/// Transformation:
/// - Reads UTF-8 text from disk, then delegates to the manifest parser with the
///   path included in diagnostics.
pub(crate) fn read_project_manifest(path: &Path) -> Result<ProjectManifest, String> {
    let source = fs::read_to_string(path)
        .map_err(|err| format!("cannot read project manifest {}: {err}", path.display()))?;
    let mut manifest = parse_project_manifest(&source, path)?;
    if let Some(accelerator) = manifest.accelerator.as_mut() {
        let package_root = path.parent().unwrap_or_else(|| Path::new("."));
        let contract = crate::compiler::accelerator::AcceleratorDescriptor::read(
            package_root,
            Path::new(&accelerator.descriptor),
        )?;
        if contract.schema != accelerator.schema {
            return Err(format!(
                "{}: [accelerator] schema `{}` does not match descriptor schema `{}`",
                path.display(),
                accelerator.schema,
                contract.schema
            ));
        }
        accelerator.contract = Some(contract);
    }
    Ok(manifest)
}
