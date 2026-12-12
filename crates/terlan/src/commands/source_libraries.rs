//! Locates source implementations and standard-library modules.
use std::path::{Path, PathBuf};

pub(crate) fn imported_std_source_path(module: &str, active_path: &Path) -> Option<PathBuf> {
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
            {
                let manifest_path = root.join("terlan.toml");
                if manifest_path.is_file() {
                    if let Ok(manifest) =
                        crate::commands::build::project_manifest::read_project_manifest(
                            &manifest_path,
                        )
                    {
                        for source in &manifest.source_roots {
                            let candidate = root.join(source).join(&relative);
                            if candidate.is_file() {
                                return Some(candidate);
                            }
                        }
                        let project_root = if root.as_os_str().is_empty() {
                            Path::new(".")
                        } else {
                            root
                        };
                        if let Ok(sources) = crate::commands::build::project_check_source_roots(
                            project_root,
                            &manifest,
                        ) {
                            for source in sources {
                                let candidate = source.join(&relative);
                                if candidate.is_file() {
                                    return Some(candidate);
                                }
                            }
                        }
                    }
                }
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

#[cfg(test)]
#[path = "source_libraries_inline_test.rs"]
mod tests;

#[cfg(test)]
#[path = "source_libraries_test.rs"]
mod lookup_regression_tests;
