//! Cargo resolution and rustdoc JSON extraction for generic Rust bindings.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::RustBindingRequest;

#[derive(Debug)]
pub(super) struct ResolvedRustCrate {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) rustdoc: Value,
}

impl ResolvedRustCrate {
    pub(super) fn resolve(request: &RustBindingRequest) -> Result<Self, String> {
        let workspace = TemporaryWorkspace::create()?;
        workspace.write_probe_manifest(request)?;
        let metadata = run_json(
            Command::new("cargo")
                .arg("metadata")
                .arg("--format-version")
                .arg("1")
                .arg("--manifest-path")
                .arg(workspace.manifest_path()),
            "error[native_bindgen.rust_cargo_metadata]",
        )?;
        let package = resolved_dependency_package(&metadata, request)?;
        let version = required_string(package, "version")?.to_string();
        let manifest_path = PathBuf::from(required_string(package, "manifest_path")?);
        let library_name = library_target_name(package)?;
        let rustdoc_target = workspace.path.join("rustdoc-target");
        let status = Command::new("cargo")
            .env("RUSTC_BOOTSTRAP", "1")
            .arg("-Z")
            .arg("unstable-options")
            .arg("rustdoc")
            .arg("--manifest-path")
            .arg(&manifest_path)
            .arg("--lib")
            .arg("--output-format")
            .arg("json")
            .arg("--target-dir")
            .arg(&rustdoc_target)
            .status()
            .map_err(|error| {
                format!("error[native_bindgen.rustdoc]: failed to start Cargo: {error}")
            })?;
        if !status.success() {
            return Err(format!(
                "error[native_bindgen.rustdoc]: Cargo could not extract public API metadata for `{}@{version}`",
                request.crate_name
            ));
        }
        let rustdoc_path = rustdoc_target
            .join("doc")
            .join(format!("{}.json", library_name.replace('-', "_")));
        let rustdoc = serde_json::from_slice(&fs::read(&rustdoc_path).map_err(|error| {
            format!(
                "error[native_bindgen.rustdoc]: missing `{}`: {error}",
                rustdoc_path.display()
            )
        })?)
        .map_err(|error| format!("error[native_bindgen.rustdoc]: invalid JSON: {error}"))?;
        Ok(Self {
            name: request.crate_name.clone(),
            version,
            rustdoc,
        })
    }
}

struct TemporaryWorkspace {
    path: PathBuf,
}

impl TemporaryWorkspace {
    fn create() -> Result<Self, String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("error[native_bindgen.clock]: {error}"))?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "terlan-rust-bindgen-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(path.join("src")).map_err(|error| {
            format!(
                "error[native_bindgen.workspace]: {}: {error}",
                path.display()
            )
        })?;
        fs::write(path.join("src/lib.rs"), "// Cargo resolution probe.\n")
            .map_err(|error| format!("error[native_bindgen.workspace]: {error}"))?;
        Ok(Self { path })
    }

    fn manifest_path(&self) -> PathBuf {
        self.path.join("Cargo.toml")
    }

    fn write_probe_manifest(&self, request: &RustBindingRequest) -> Result<(), String> {
        let manifest = format!(
            "[package]\nname = \"terlan-rust-bindgen-probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\ntarget_crate = {{ package = {:?}, version = {:?} }}\n\n[workspace]\n",
            request.crate_name, request.version_requirement
        );
        fs::write(self.manifest_path(), manifest)
            .map_err(|error| format!("error[native_bindgen.workspace]: {error}"))
    }
}

impl Drop for TemporaryWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_json(command: &mut Command, family: &str) -> Result<Value, String> {
    let output = command
        .output()
        .map_err(|error| format!("{family}: failed to start Cargo: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{family}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| format!("{family}: {error}"))
}

fn resolved_dependency_package<'a>(
    metadata: &'a Value,
    request: &RustBindingRequest,
) -> Result<&'a Value, String> {
    let root_id = metadata["resolve"]["root"].as_str().ok_or_else(|| {
        "error[native_bindgen.rust_cargo_metadata]: root package is absent".to_string()
    })?;
    let package_id = metadata["resolve"]["nodes"]
        .as_array()
        .and_then(|nodes| {
            nodes
                .iter()
                .find(|node| node["id"].as_str() == Some(root_id))
        })
        .and_then(|node| node["deps"].as_array())
        .and_then(|dependencies| {
            dependencies
                .iter()
                .find(|dependency| dependency["name"].as_str() == Some("target_crate"))
        })
        .and_then(|dependency| dependency["pkg"].as_str())
        .ok_or_else(|| {
            format!(
                "error[native_bindgen.rust_crate_missing]: Cargo did not resolve `{}`",
                request.crate_name
            )
        })?;
    let packages = metadata["packages"].as_array().ok_or_else(|| {
        "error[native_bindgen.rust_cargo_metadata]: packages are absent".to_string()
    })?;
    packages
        .iter()
        .find(|package| package["id"].as_str() == Some(package_id))
        .ok_or_else(|| {
            format!(
                "error[native_bindgen.rust_crate_missing]: Cargo did not resolve `{}`",
                request.crate_name
            )
        })
}

fn required_string<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value[field]
        .as_str()
        .ok_or_else(|| format!("error[native_bindgen.rust_cargo_metadata]: `{field}` is absent"))
}

fn library_target_name(package: &Value) -> Result<&str, String> {
    package["targets"]
        .as_array()
        .and_then(|targets| {
            targets.iter().find(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "lib" || kind == "rlib"))
            })
        })
        .and_then(|target| target["name"].as_str())
        .ok_or_else(|| {
            "error[native_bindgen.rust_library_missing]: crate has no library target".to_string()
        })
}
