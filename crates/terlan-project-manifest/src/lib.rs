//! Parse and validate terlan.toml without opening project files.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use accelerator::ProjectAcceleratorBuilder;
use deployment::{
    parse_rollback_compatibility, ProjectDeployHealthBuilder, ProjectDeployResourcesBuilder,
    ProjectDeploymentBuilder,
};

use config::{
    parse_bool, parse_non_negative_u64, parse_server_profile, parse_server_tls_mode,
    parse_server_tls_provider, ProjectServerTlsBuilder, ProjectWebAssetsBuilder,
};
use dependencies::*;
use inline_table::{
    expect_inline_string_array_field, expect_inline_string_field, parse_inline_table,
    ProjectManifestInlineValue,
};
pub use model::*;
use native_rust::finish_native_rust;
pub use parser::{parse_project_manifest, ManifestError};
use strings::{parse_string, parse_string_array};
use targets::{
    finish_wasi_target, finish_wasm_target, parse_wasi_profile, parse_wasm_profile,
    ParsedWasmTarget,
};
use validation::{
    validate_dependency_alias, validate_package_name, validate_package_namespace,
    validate_package_version,
};

mod accelerator;
mod config;
mod dependencies;
mod deployment;
mod inline_table;
mod model;
mod native_rust;
mod parser;
mod strings;
mod targets;
mod validation;

#[cfg(test)]
mod dependencies_test;
#[cfg(test)]
mod project_manifest_test;
