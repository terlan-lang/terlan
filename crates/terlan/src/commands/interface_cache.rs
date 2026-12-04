//! Compiler type conversion around the shared transactional interface store.

use std::fs;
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
        .or_else(|| fs::read_to_string(cache_dir.join(format!("{module}.typi"))).ok())
}

pub(crate) fn read_manifest(cache_dir: &Path, module: &str) -> Option<DependencyManifest> {
    let Some(stored) = terlan_storage::interface_cache::read_manifest(cache_dir, module) else {
        return fs::read_to_string(cache_dir.join(format!("{module}.typi.deps")))
            .ok()
            .and_then(|text| DependencyManifest::decode(&text));
    };
    let mut syntax_contract_identity =
        syntax_contract_identity_from_fingerprint(stored.syntax_fingerprint);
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
    let stored = entries
        .iter()
        .map(|entry| terlan_storage::interface_cache::Publication {
            module: entry.module.clone(),
            interface: entry.interface.as_bytes().to_vec(),
            manifest: entry.manifest.as_ref().map(|manifest| {
                terlan_storage::interface_cache::Manifest {
                    syntax_schema: manifest.syntax_contract_identity.schema.clone(),
                    syntax_algorithm: manifest
                        .syntax_contract_identity
                        .fingerprint_algorithm
                        .clone(),
                    syntax_fingerprint: manifest.syntax_contract_identity.fingerprint.clone(),
                    source_hash: manifest.source_hash,
                    interface_hash: manifest.interface_hash,
                    interface_doc_hash: manifest.interface_doc_hash,
                    dependencies: manifest.dependencies.clone(),
                }
            }),
        })
        .collect::<Vec<_>>();
    terlan_storage::interface_cache::publish(cache_dir, &stored)
}

#[cfg(test)]
#[path = "interface_cache_test.rs"]
mod tests;
