//! Metadata-driven Rust crate binding generation.
#![forbid(unsafe_code)]

mod generics;
mod helper;
mod inventory;
mod resolution;
mod visibility;

use std::path::Path;

use inventory::{render_package, RustApiInventory};
use resolution::ResolvedRustCrate;

/// A registry crate and optional Cargo version requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RustBindingRequest {
    pub(super) crate_name: String,
    pub(super) version_requirement: String,
}

impl RustBindingRequest {
    /// Parses `name` or `name@version` without allowing Cargo argument injection.
    pub(super) fn parse(spec: &str) -> Result<Self, String> {
        let (crate_name, version_requirement) = spec
            .split_once('@')
            .map_or((spec, "*"), |(name, version)| (name, version));
        if !valid_crate_name(crate_name) {
            return Err(format!(
                "error[native_bindgen.rust_crate_name]: invalid Rust crate name `{crate_name}`"
            ));
        }
        if version_requirement.is_empty()
            || !version_requirement.chars().all(|character| {
                character.is_ascii_alphanumeric() || "._<>=^~*,-+".contains(character)
            })
        {
            return Err(format!(
                "error[native_bindgen.rust_crate_version]: invalid Cargo version requirement `{version_requirement}`"
            ));
        }
        Ok(Self {
            crate_name: crate_name.to_string(),
            version_requirement: version_requirement.to_string(),
        })
    }
}

/// Summary printed by the CLI after deterministic package generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RustBindingSummary {
    pub(super) crate_name: String,
    pub(super) crate_version: String,
    pub(super) binding_count: usize,
    pub(super) unsupported_count: usize,
}

/// Resolves one crate, extracts its public rustdoc graph, and renders a package.
pub(super) fn generate_rust_crate_bindings(
    request: &RustBindingRequest,
    out_dir: &Path,
) -> Result<RustBindingSummary, String> {
    let resolved = ResolvedRustCrate::resolve(request)?;
    let inventory = RustApiInventory::from_rustdoc(&resolved)?;
    render_package(&resolved, &inventory, out_dir)?;
    Ok(RustBindingSummary {
        crate_name: resolved.name,
        crate_version: resolved.version,
        binding_count: inventory.bindings.len(),
        unsupported_count: inventory.unsupported.len(),
    })
}

fn valid_crate_name(value: &str) -> bool {
    !value.is_empty()
        && value.chars().enumerate().all(|(index, character)| {
            character.is_ascii_alphanumeric() || character == '_' || (character == '-' && index > 0)
        })
}

#[cfg(test)]
#[path = "rust_binding_generator_test.rs"]
mod test;
