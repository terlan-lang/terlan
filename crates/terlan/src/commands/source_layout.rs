#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::path::Path;

/// Collects every possible project-source provider for module imports.
pub(crate) fn syntax_module_source_provider_identities(
    module: &crate::terlan_syntax::SyntaxModuleOutput,
) -> Vec<String> {
    let mut providers = module
        .declarations
        .iter()
        .flat_map(|declaration| {
            let crate::terlan_syntax::SyntaxDeclarationPayload::Import {
                import_kind: crate::terlan_syntax::SyntaxImportKind::Module,
                module_name,
                items,
                is_selected,
                ..
            } = &declaration.payload
            else {
                return Vec::new();
            };
            let mut identities = vec![crate::terlan_syntax::syntax_module_import_identity(
                module_name,
                items,
                *is_selected,
            )];
            if *is_selected {
                identities.extend(
                    items
                        .iter()
                        .map(|item| format!("{module_name}.{}", item.name)),
                );
            }
            identities
        })
        .collect::<Vec<_>>();
    providers.sort_unstable();
    providers.dedup();
    providers
}

/// Computes the module name implied by a source-root-relative file path.
///
/// Inputs:
/// - `root`: source root used for directory compilation.
/// - `file`: implementation source path.
///
/// Output:
/// - Dotted module name implied by the relative `.terl` path.
/// - `Err(message)` when the path cannot be represented as canonical source
///   layout input.
///
/// Transformation:
/// - Removes the source root prefix, drops the `.terl` extension from the final
///   path segment, validates UTF-8 path segments, and joins all relative
///   segments with dots.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn expected_module_name_for_source_path(
    root: &Path,
    file: &Path,
) -> Result<String, String> {
    let relative = file.strip_prefix(root).map_err(|_| {
        format!(
            "source file `{}` is not under source root `{}`",
            file.display(),
            root.display()
        )
    })?;
    let mut segments = Vec::new();
    for component in relative.components() {
        let value = component.as_os_str().to_str().ok_or_else(|| {
            format!(
                "source path `{}` contains a non-UTF-8 module segment",
                file.display()
            )
        })?;
        segments.push(value.to_string());
    }
    let last = segments
        .last_mut()
        .ok_or_else(|| format!("source path `{}` has no module file name", file.display()))?;
    let extension = ".terl";
    if !last.ends_with(extension) {
        return Err(format!(
            "source path `{}` is not a Terlan implementation source",
            file.display()
        ));
    }
    last.truncate(last.len() - extension.len());
    if segments.iter().any(|segment| segment.is_empty()) {
        return Err(format!(
            "source path `{}` contains an empty module segment",
            file.display()
        ));
    }
    Ok(segments.join("."))
}

/// Validates that a module declaration matches its source-root-relative path.
///
/// Inputs:
/// - `root`: source root used for directory compilation.
/// - `file`: implementation source path.
/// - `module_name`: module declared by the source file.
///
/// Output:
/// - Success for a matching declaration or a stable layout diagnostic.
///
/// Transformation:
/// - Derives one canonical module identity from the source path and applies the
///   same policy to check and build commands without backend-specific bypasses.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn validate_module_layout(
    root: &Path,
    file: &Path,
    module_name: &str,
) -> Result<(), String> {
    let expected = expected_module_name_for_source_path(root, file)?;
    if expected == module_name {
        return Ok(());
    }
    Err(format!(
        "module declaration `{module_name}` does not match source path `{}`; expected `module {expected}.`",
        file.display()
    ))
}

#[cfg(test)]
#[path = "source_layout_test.rs"]
mod tests;
