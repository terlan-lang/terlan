//! Compiler-owned Rspack, Rsbuild, and Lightning CSS toolchain discovery.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use crate::runtime::native_boundary::dispatch::{capture_tool_command, ToolCommandError};

use serde_json::Value;

pub(crate) const RSBUILD_PACKAGE: &str = "@rsbuild/core";
pub(crate) const RSBUILD_VERSION: &str = "2.1.13";
pub(crate) const RSPACK_PACKAGE: &str = "@rspack/core";
pub(crate) const RSPACK_VERSION: &str = "2.1.10";
pub(crate) const LIGHTNING_CSS_PACKAGE: &str = "lightningcss";
pub(crate) const LIGHTNING_CSS_VERSION: &str = "1.33.0";

/// Adds browser-build context without losing the process failure as an error source.
#[derive(Debug)]
pub(super) struct ManagedBundlerError(ToolCommandError);

impl std::fmt::Display for ManagedBundlerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "error[web_rsbuild]: failed to run Rsbuild: {}",
            self.0
        )
    }
}

impl std::error::Error for ManagedBundlerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Runs either managed browser bundler through one noninteractive resource policy.
pub(super) fn run_managed_bundler(command: &mut Command) -> Result<Output, ManagedBundlerError> {
    capture_tool_command(
        command,
        "managed browser bundler",
        Duration::from_secs(300),
        16 * 1024 * 1024,
    )
    .map_err(ManagedBundlerError)
}

/// Resolved immutable browser toolchain selected by the compiler.
#[derive(Debug)]
pub(crate) struct ManagedWebToolchain {
    pub(crate) root: PathBuf,
    pub(crate) rsbuild: PathBuf,
}

/// Resolves and verifies the compiler-owned browser toolchain.
pub(crate) fn resolve_managed_web_toolchain() -> Result<ManagedWebToolchain, String> {
    let mut candidates = Vec::new();
    if let Some(root) = std::env::var_os("TERLAN_WEB_TOOLCHAIN_ROOT") {
        candidates.push(PathBuf::from(root));
    }
    if let Ok(executable) = std::env::current_exe() {
        for ancestor in executable.ancestors() {
            candidates.push(ancestor.join("tools/web-toolchain"));
        }
        if let Some(bin_dir) = executable.parent() {
            candidates.push(bin_dir.join("../lib/terlan/web-toolchain"));
        }
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tools/web-toolchain"),
    );

    let mut seen = BTreeSet::new();
    let mut diagnostics = Vec::new();
    for candidate in candidates {
        let normalized = candidate
            .canonicalize()
            .unwrap_or_else(|_| candidate.clone());
        if !seen.insert(normalized.clone()) {
            continue;
        }
        if !normalized.join("package.json").is_file() {
            continue;
        }
        match validate_managed_web_toolchain(&normalized) {
            Ok(toolchain) => return Ok(toolchain),
            Err(message) => diagnostics.push(message),
        }
    }
    let detail = if diagnostics.is_empty() {
        String::new()
    } else {
        format!("; {}", diagnostics.join("; "))
    };
    Err(format!(
        "error[web_toolchain_missing]: Terlan's managed web toolchain is unavailable{detail}; provision the compiler-owned lockfile with `npm ci --prefix tools/web-toolchain`"
    ))
}

fn validate_managed_web_toolchain(root: &Path) -> Result<ManagedWebToolchain, String> {
    validate_package_version(root, RSBUILD_PACKAGE, RSBUILD_VERSION)?;
    validate_package_version(root, RSPACK_PACKAGE, RSPACK_VERSION)?;
    validate_package_version(root, LIGHTNING_CSS_PACKAGE, LIGHTNING_CSS_VERSION)?;

    let rsbuild = root.join("node_modules/.bin/rsbuild");
    for required in [&rsbuild, &root.join("css-bundle.mjs")] {
        if !required.is_file() {
            return Err(format!(
                "managed web toolchain file is missing: {}",
                required.display()
            ));
        }
    }
    Ok(ManagedWebToolchain {
        root: root.to_path_buf(),
        rsbuild: rsbuild.canonicalize().map_err(|error| {
            format!(
                "cannot resolve managed Rsbuild binary {}: {error}",
                rsbuild.display()
            )
        })?,
    })
}

fn validate_package_version(root: &Path, package: &str, expected: &str) -> Result<(), String> {
    let package_json = root.join("node_modules").join(package).join("package.json");
    let text = fs::read_to_string(&package_json).map_err(|error| {
        format!(
            "managed web package `{package}` is unavailable at {}: {error}",
            package_json.display()
        )
    })?;
    let json: Value = serde_json::from_str(&text).map_err(|error| {
        format!(
            "managed web package `{package}` has invalid metadata at {}: {error}",
            package_json.display()
        )
    })?;
    let actual = json.get("version").and_then(Value::as_str).unwrap_or("");
    if actual != expected {
        return Err(format!(
            "error[web_toolchain_drift]: managed package `{package}` must be `{expected}`, found `{actual}`"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "web_toolchain_test.rs"]
mod tests;
