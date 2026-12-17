//! Compiler type conversion around the shared transactional interface store.

use std::path::Path;

use crate::commands::artifacts::DependencyManifest;
use crate::terlan_syntax::syntax_contract_identity_from_fingerprint;

pub(crate) use terlan_storage::interface_cache::FILE_NAME as CACHE_FILE_NAME;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterfacePublication {
    pub(crate) module: String,
    pub(crate) interface: String,
    pub(crate) manifest: Option<DependencyManifest>,
}

pub(crate) fn read_interface(cache_dir: &Path, module: &str) -> Option<String> {
    terlan_storage::interface_cache::read_interface(cache_dir, module)
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

// Store the frontend identity together with the syntax fingerprint so old
// readers also reject evidence from a different checker. The public syntax
// contract and source hash remain independent of the compiler build.
const CHECK_PREFIX: &str = concat!(
    "checked-v1:",
    env!("CARGO_PKG_VERSION"),
    ":",
    env!("TERLAN_CHECKED_FRONTEND_REVISION_SHA256"),
    ":",
    env!("TERLAN_NATIVE_BUILD_POLICY_SHA256"),
    ":",
);

pub(crate) fn read_manifest(cache_dir: &Path, module: &str) -> Option<DependencyManifest> {
    let stored = terlan_storage::interface_cache::read_manifest(cache_dir, module)?;
    decode_manifest(module, stored)
}

pub(crate) fn decode_manifest(
    module: &str,
    stored: terlan_storage::interface_cache::Manifest,
) -> Option<DependencyManifest> {
    let mut syntax_contract_identity = syntax_contract_identity_from_fingerprint(
        stored
            .syntax_fingerprint
            .strip_prefix(CHECK_PREFIX)?
            .to_owned(),
    );
    syntax_contract_identity.schema = stored.syntax_schema;
    syntax_contract_identity.fingerprint_algorithm = stored.syntax_algorithm;
    Some(DependencyManifest {
        module: module.to_string(),
        syntax_contract_identity,
        source_hash: stored.source_hash,
        interface_hash: stored.interface_hash,
        interface_doc_hash: stored.interface_doc_hash,
        dependencies: stored.dependencies,
    })
}

pub(crate) fn read_all_interfaces(cache_dir: &Path) -> Vec<(String, String)> {
    terlan_storage::interface_cache::read_all_interfaces(cache_dir)
        .into_iter()
        .filter_map(|(module, bytes)| String::from_utf8(bytes).ok().map(|text| (module, text)))
        .collect()
}

pub(crate) fn publish(cache_dir: &Path, entries: &[InterfacePublication]) -> Result<(), String> {
    terlan_storage::interface_cache::publish(cache_dir, &stored_entries(entries))
}

/// Replace only declarations owned by a complete scan of this source root.
pub(crate) fn publish_directory(
    cache_dir: &Path,
    root: &Path,
    entries: &[InterfacePublication],
) -> Result<(), String> {
    terlan_storage::interface_cache::publish_directory(cache_dir, root, &stored_entries(entries))
}

fn stored_entries(
    entries: &[InterfacePublication],
) -> Vec<terlan_storage::interface_cache::Publication> {
    entries.iter().map(stored_entry).collect()
}

/// Complete a checked source while retaining its source directory association.
pub(crate) fn publish_checked_source(
    cache_dir: &Path,
    source: &Path,
    entry: &InterfacePublication,
) -> Result<(), String> {
    terlan_storage::interface_cache::publish_checked_source(cache_dir, source, &stored_entry(entry))
}

fn stored_entry(entry: &InterfacePublication) -> terlan_storage::interface_cache::Publication {
    terlan_storage::interface_cache::Publication {
        module: entry.module.clone(),
        interface: entry.interface.as_bytes().to_vec(),
        manifest: entry.manifest.as_ref().map(|manifest| {
            terlan_storage::interface_cache::Manifest {
                syntax_schema: manifest.syntax_contract_identity.schema.clone(),
                syntax_algorithm: manifest
                    .syntax_contract_identity
                    .fingerprint_algorithm
                    .clone(),
                syntax_fingerprint: format!(
                    "{CHECK_PREFIX}{}",
                    manifest.syntax_contract_identity.fingerprint
                ),
                source_hash: manifest.source_hash,
                interface_hash: manifest.interface_hash,
                interface_doc_hash: manifest.interface_doc_hash,
                dependencies: manifest.dependencies.clone(),
            }
        }),
    }
}

#[cfg(test)]
#[path = "interface_cache_test.rs"]
mod tests;

/// Publishes a test interface through the production store and retains its text
/// document for editor navigation. Text files alone are not loadable summaries.
#[cfg(test)]
pub(crate) fn publish_fixture(
    document: impl AsRef<Path>,
    source: impl AsRef<str>,
) -> std::io::Result<()> {
    let document = document.as_ref();
    let source = source.as_ref();
    let header = crate::terlan_syntax::lalrpop_boundary::parse_lalrpop_module_header(source)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let directory = document
        .parent()
        .ok_or_else(|| std::io::Error::other("missing fixture directory"))?;
    publish(
        directory,
        &[InterfacePublication {
            module: header.module_name,
            interface: source.to_owned(),
            manifest: None,
        }],
    )
    .map_err(std::io::Error::other)?;
    std::fs::write(document, source)
}
