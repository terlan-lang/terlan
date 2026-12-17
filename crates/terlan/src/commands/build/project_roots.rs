use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::metadata::{
    ProjectBuildRoots, ProjectDependencyOrigin, ProjectNativeArtifact, ProjectNativeRustDependency,
    ProjectSourceRoot,
};
use super::package_git::GitDependencyCache;
use super::package_layout::source_package_path;
use super::{project_manifest, project_manifest_path, TERLAN_PROJECT_MANIFEST_FILE};

/// Resolves project, local path, and locked Git dependency source roots.
///
/// Inputs:
/// - `project_dir`: root package directory.
/// - `manifest`: parsed root package manifest.
///
/// Output:
/// - Ordered project source roots, including local dependency roots first.
/// - `Err(String)` when a local dependency path is invalid, lacks
///   `terlan.toml`, has a missing source root, or participates in a cycle.
///
/// Transformation:
/// - Recursively walks local `path` dependencies and immutable Git revisions
///   already verified by `terlc package fetch`; normal builds never access the
///   network.
pub(super) fn resolve_project_build_roots(
    project_dir: &Path,
    manifest: &project_manifest::ProjectManifest,
) -> Result<ProjectBuildRoots, String> {
    reject_unsupported_external_dependencies(manifest)?;
    resolve_project_source_roots(project_dir, manifest)
}

/// Tooling evaluates Terlan sources without producing target packages.
/// Keep local and locked dependencies, leaving npm and Cargo to their targets.
pub(super) fn resolve_project_source_roots(
    project_dir: &Path,
    manifest: &project_manifest::ProjectManifest,
) -> Result<ProjectBuildRoots, String> {
    let root_dir = canonical_project_dir(project_dir)?;
    let git_cache = GitDependencyCache::load_if_present(&root_dir)?;
    let mut resolver = LocalDependencyResolver::new(git_cache, root_dir.clone());
    resolver.resolve_package(&root_dir, manifest, None)?;
    let accelerator_closure = if resolver.accelerator_packages.is_empty() {
        None
    } else {
        Some(
            crate::compiler::accelerator::AcceleratorDependencyClosure::resolve(
                resolver.accelerator_packages,
                &project_manifest_path(&root_dir),
            )?,
        )
    };
    Ok(ProjectBuildRoots {
        source_roots: resolver.source_roots,
        native_rust_dependencies: resolver.native_rust_dependencies,
        native_artifacts: resolver.native_artifacts,
        accelerator_closure,
    })
}

impl ProjectBuildRoots {
    pub(super) fn has_native_dependencies(&self) -> bool {
        !self.native_rust_dependencies.is_empty() || !self.native_artifacts.is_empty()
    }

    /// Use the same source ownership as interface preparation. A namespace
    /// prefix or a shared helper variable cannot identify a package reliably.
    pub(super) fn retain_native_providers(&mut self, files: &[PathBuf]) {
        if !self.has_native_dependencies() {
            return;
        }
        let owners = files
            .iter()
            .filter_map(|file| {
                self.source_roots
                    .iter()
                    .find(|root| file.starts_with(&root.path))
                    .map(|root| &root.package_dir)
            })
            .collect::<BTreeSet<_>>();
        self.native_rust_dependencies
            .retain(|dep| owners.contains(&dep.package_dir));
        self.native_artifacts
            .retain(|artifact| owners.contains(&artifact.package_dir));
    }

    pub(super) fn native_artifact_environment(&self) -> Vec<(String, PathBuf)> {
        self.native_artifacts
            .iter()
            .flat_map(|artifact| artifact.environment.iter().cloned())
            .collect()
    }
}

/// Rejects target-scoped external dependency metadata for the current build.
///
/// Inputs:
/// - `manifest`: parsed root project manifest.
///
/// Output:
/// - `Ok(())` when no unsupported external dependency metadata is present.
/// - `Err(String)` with a stable diagnostic for the first unsupported external
///   dependency.
///
/// Transformation:
/// - Allows local path dependencies to continue into closure validation and
///   stops `hex`, `npm`, and `cargo` dependencies before backend emission until
///   target package-manager adapters land. Git dependencies are accepted as
///   Terlan package-source metadata but are not fetched by this resolver yet.
pub(super) fn reject_unsupported_external_dependencies(
    manifest: &project_manifest::ProjectManifest,
) -> Result<(), String> {
    for dependency in &manifest.dependencies {
        if let Some((target, source, package, version)) = external_dependency_metadata(dependency) {
            return Err(format!(
                "terlc build package `{}` declares unsupported {} dependency `{}` from {} package `{}` version `{}`; package-manager integration is not available in A0.42.4",
                manifest.package.name,
                target,
                dependency.alias,
                source,
                package,
                version
            ));
        }
    }
    Ok(())
}

/// Extracts target-scoped external dependency metadata.
///
/// Inputs:
/// - `dependency`: parsed project dependency.
///
/// Output:
/// - Target name, source kind, package name, and version for external
///   dependencies.
/// - `None` for local path or Git dependencies.
///
/// Transformation:
/// - Converts dependency enum variants into diagnostic strings without
///   changing dependency resolution state.
fn external_dependency_metadata(
    dependency: &project_manifest::ProjectDependency,
) -> Option<(&'static str, &'static str, &str, &str)> {
    match (&dependency.scope, &dependency.source) {
        (
            project_manifest::ProjectDependencyScope::Target(project_manifest::ProjectTarget::Js),
            project_manifest::ProjectDependencySource::Npm {
                package, version, ..
            },
        ) => Some(("js", "npm", package.as_str(), version.as_str())),
        (
            project_manifest::ProjectDependencyScope::Target(project_manifest::ProjectTarget::Rust),
            project_manifest::ProjectDependencySource::Cargo {
                package, version, ..
            },
        ) => Some(("rust", "cargo", package.as_str(), version.as_str())),
        _ => None,
    }
}

/// Resolver state for local path dependency closure.
///
/// Inputs:
/// - Created per project build.
///
/// Output:
/// - Accumulates ordered source roots and cycle/duplicate tracking state.
///
/// Transformation:
/// - Tracks packages currently being visited separately from packages already
///   resolved, so dependency cycles can be rejected before backend emission.
struct LocalDependencyResolver {
    visiting: BTreeSet<PathBuf>,
    visited: BTreeSet<PathBuf>,
    source_roots: Vec<ProjectSourceRoot>,
    native_rust_dependencies: Vec<ProjectNativeRustDependency>,
    native_artifacts: Vec<ProjectNativeArtifact>,
    accelerator_packages: Vec<crate::compiler::accelerator::AcceleratorPackageDescriptor>,
    git_cache: GitDependencyCache,
    lock_root: PathBuf,
}

impl LocalDependencyResolver {
    fn new(git_cache: GitDependencyCache, lock_root: PathBuf) -> Self {
        Self {
            visiting: BTreeSet::new(),
            visited: BTreeSet::new(),
            source_roots: Vec::new(),
            native_rust_dependencies: Vec::new(),
            native_artifacts: Vec::new(),
            accelerator_packages: Vec::new(),
            git_cache,
            lock_root,
        }
    }

    /// Resolves one package and its local path dependencies.
    ///
    /// Inputs:
    /// - `project_dir`: canonical package directory.
    /// - `manifest`: parsed package manifest.
    ///
    /// Output:
    /// - `Ok(())` after dependency roots and package roots are appended.
    /// - `Err(String)` for cycles, invalid dependency manifests, or missing
    ///   source roots.
    ///
    /// Transformation:
    /// - Performs depth-first dependency traversal so dependencies are emitted
    ///   before dependents.
    fn resolve_package(
        &mut self,
        project_dir: &Path,
        manifest: &project_manifest::ProjectManifest,
        dependency_origin: Option<ProjectDependencyOrigin>,
    ) -> Result<(), String> {
        if self.visited.contains(project_dir) {
            return Ok(());
        }
        if !self.visiting.insert(project_dir.to_path_buf()) {
            return Err(format!(
                "terlc build local path dependency cycle includes package `{}` at {}",
                manifest.package.name,
                project_dir.display()
            ));
        }

        for dependency in &manifest.dependencies {
            let (dependency_dir, origin) = match &dependency.source {
                project_manifest::ProjectDependencySource::Path { path } => (
                    canonical_dependency_dir(project_dir, &dependency.alias, path)?,
                    ProjectDependencyOrigin::Path,
                ),
                project_manifest::ProjectDependencySource::Git { url, rev } => {
                    let resolved = self.git_cache.resolve(&dependency.alias, url, rev)?;
                    if !resolved.artifact_environment.is_empty() {
                        self.native_artifacts.push(ProjectNativeArtifact {
                            package_dir: resolved.package_dir.clone(),
                            environment: resolved.artifact_environment,
                        });
                    }
                    (resolved.package_dir, ProjectDependencyOrigin::Git)
                }
                project_manifest::ProjectDependencySource::Registry { registry, version } => (
                    super::package_registry_resolver::resolve_locked_dependency(
                        &self.lock_root,
                        &dependency.alias,
                        registry,
                        version,
                    )?,
                    ProjectDependencyOrigin::Registry,
                ),
                project_manifest::ProjectDependencySource::Npm { .. }
                | project_manifest::ProjectDependencySource::Cargo { .. } => continue,
            };
            let dependency_manifest_path = project_manifest_path(&dependency_dir);
            if !dependency_manifest_path.is_file() {
                return Err(format!(
                    "terlc build {} `{}` does not contain {}: {}",
                    origin.diagnostic_name(),
                    dependency.alias,
                    TERLAN_PROJECT_MANIFEST_FILE,
                    dependency_manifest_path.display()
                ));
            }
            let dependency_manifest =
                project_manifest::read_project_manifest(&dependency_manifest_path)?;
            self.resolve_package(&dependency_dir, &dependency_manifest, Some(origin))?;
        }

        if let Some(origin) = dependency_origin {
            if let Some(native) = &manifest.native_rust {
                self.native_rust_dependencies
                    .push(ProjectNativeRustDependency {
                        package: manifest.package.clone(),
                        package_dir: project_dir.to_path_buf(),
                        native: native.clone(),
                        origin,
                    });
            }
        }

        for root in &manifest.source_roots {
            let source_root = project_dir.join(root);
            if !source_root.is_dir() {
                return Err(format!(
                    "terlc build package `{}` source root does not exist: {}",
                    manifest.package.name,
                    source_root.display()
                ));
            }
            self.source_roots.push(ProjectSourceRoot {
                package_dir: project_dir.to_owned(),
                path: source_root,
                package_path: source_package_path(&manifest.package),
            });
        }

        if let Some(accelerator) = &manifest.accelerator {
            let contract = accelerator.contract.clone().ok_or_else(|| {
                format!(
                    "{}: accelerator descriptor was not loaded during package resolution",
                    project_manifest_path(project_dir).display()
                )
            })?;
            self.accelerator_packages.push(
                crate::compiler::accelerator::AcceleratorPackageDescriptor {
                    package: manifest.package.name.clone(),
                    version: manifest.package.version.clone(),
                    source: format!("{}/{}", manifest.package.name, accelerator.descriptor),
                    descriptor: contract,
                },
            );
        }

        self.visiting.remove(project_dir);
        self.visited.insert(project_dir.to_path_buf());
        Ok(())
    }
}

/// Canonicalizes a project directory for closure tracking.
///
/// Inputs:
/// - `project_dir`: package directory path.
///
/// Output:
/// - Canonical absolute package directory.
///
/// Transformation:
/// - Uses filesystem canonicalization so equivalent relative paths are treated
///   as the same package during duplicate and cycle detection.
fn canonical_project_dir(project_dir: &Path) -> Result<PathBuf, String> {
    project_dir.canonicalize().map_err(|err| {
        format!(
            "terlc build cannot canonicalize project directory {}: {err}",
            project_dir.display()
        )
    })
}

/// Canonicalizes a local path dependency directory.
///
/// Inputs:
/// - `project_dir`: canonical depending package directory.
/// - `alias`: dependency alias used in diagnostics.
/// - `path`: manifest path dependency value.
///
/// Output:
/// - Canonical dependency package directory.
///
/// Transformation:
/// - Resolves the dependency path relative to the depending package directory
///   and canonicalizes it before closure traversal.
fn canonical_dependency_dir(
    project_dir: &Path,
    alias: &str,
    path: &str,
) -> Result<PathBuf, String> {
    let dependency_dir = project_dir.join(path);
    dependency_dir.canonicalize().map_err(|err| {
        format!(
            "terlc build local path dependency `{}` cannot be resolved: {} ({err})",
            alias,
            dependency_dir.display()
        )
    })
}
