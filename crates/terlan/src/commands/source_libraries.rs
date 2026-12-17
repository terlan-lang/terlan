//! Locates source implementations and standard-library modules.
use std::path::{Path, PathBuf};

pub(crate) fn imported_std_source_path(module: &str, active_path: &Path) -> Option<PathBuf> {
    SourceLookup::new(active_path).resolve(module)
}

/// Resolve one import closure. Only manifest metadata and its ordered roots
/// are shared. Each lookup still checks for adjacent and shadowing files.
pub(crate) struct SourceLookup<'a> {
    active_path: &'a Path,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    projects: std::collections::HashMap<&'a Path, Option<ProjectSources>>,
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
struct ProjectSources {
    manifest: crate::commands::build::project_manifest::ProjectManifest,
    dependencies: Option<Vec<PathBuf>>,
}

impl<'a> SourceLookup<'a> {
    pub(crate) fn new(active_path: &'a Path) -> Self {
        Self {
            active_path,
            #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
            projects: Default::default(),
        }
    }

    pub(crate) fn resolve(&mut self, module: &str) -> Option<PathBuf> {
        let active_path = self.active_path;
        if let Some(source) = crate::support::js_binding_registry::source_path(module) {
            return Some(source);
        }
        let mut segments = module.split('.').collect::<Vec<_>>();
        let name = segments.pop()?;
        let directory = segments
            .into_iter()
            .map(crate::terlan_hir::source_name_to_terlan_identifier)
            .collect::<Vec<_>>()
            .join("/");
        let relative = PathBuf::from(directory).join(format!("{name}.terl"));
        if !module.starts_with("std.") {
            for root in active_path.ancestors().skip(1) {
                let adjacent = root.join(&relative);
                if adjacent.is_file() {
                    return Some(adjacent);
                }
                #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
                if let Some(path) = self.project_source(root, &relative) {
                    return Some(path);
                }
            }
            return None;
        }
        // Canonical std directories may use contextual keywords such as `css`.
        // External-name normalization appends an underscore to those names, while
        // the checked-in library keeps the canonical module spelling on disk.
        let canonical = PathBuf::from(module.replace('.', "/")).with_extension("terl");
        crate::support::library_paths::shipped_std_path(&canonical, active_path)
            .or_else(|| crate::support::library_paths::shipped_std_path(&relative, active_path))
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    fn project_source(&mut self, root: &'a Path, relative: &Path) -> Option<PathBuf> {
        let project = self
            .projects
            .entry(root)
            .or_insert_with(|| {
                let path = root.join("terlan.toml");
                if !path.is_file() {
                    return None;
                }
                let manifest =
                    crate::commands::build::project_manifest::read_project_manifest(&path).ok()?;
                Some(ProjectSources {
                    manifest,
                    dependencies: None,
                })
            })
            .as_mut()?;
        for source in &project.manifest.source_roots {
            let candidate = root.join(source).join(relative);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let roots = project.dependencies.get_or_insert_with(|| {
            let base = if root.as_os_str().is_empty() {
                Path::new(".")
            } else {
                root
            };
            crate::commands::build::project_check_source_roots(base, &project.manifest)
                .unwrap_or_default()
        });
        roots
            .iter()
            .map(|source| source.join(relative))
            .find(|path| path.is_file())
    }
}

#[cfg(test)]
#[path = "source_libraries_inline_test.rs"]
mod tests;

#[cfg(test)]
#[path = "source_libraries_test.rs"]
mod lookup_regression_tests;
