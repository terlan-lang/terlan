//! Shared source and dependency inventory for project and batch compilation.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::terlan_hir::{
    load_interfaces_from_dir, syntax_module_output_to_interface, ModuleInterface,
};
use crate::terlan_syntax::SyntaxModuleOutput;

/// The complete visible graph and the source identities its caller validates.
/// External declarations remain subject to reachable dependency validation.
pub(crate) struct SourceInterfaceGraph {
    pub(crate) interfaces: HashMap<String, ModuleInterface>,
}

impl SourceInterfaceGraph {
    /// Collect every source directory before expanding declarations. Sorting
    /// inventories and expanding the complete graph makes batch order irrelevant.
    /// Interface lookup paths are read-only; syntax writes require an explicit cache.
    pub(crate) fn collect<'a>(
        sources: impl IntoIterator<Item = (&'a Path, &'a SyntaxModuleOutput)>,
        cache_dir: Option<&Path>,
        syntax_cache: Option<&terlan_source_cache::DiskSourceCache>,
    ) -> Self {
        let mut timings = super::phase_timings::FormalPipelineTimings::new("source-interfaces");
        let mut directories = BTreeSet::new();
        let mut active_path = None;
        let mut declarations = BTreeMap::new();
        for (path, syntax) in sources {
            active_path.get_or_insert_with(|| path.to_path_buf());
            directories.insert(
                path.parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(Path::new("."))
                    .to_path_buf(),
            );
            declarations.insert(syntax.module_name.as_str(), syntax);
        }
        let mut interfaces = HashMap::new();
        timings.mark("inventory");
        for directory in cache_dir
            .into_iter()
            .chain(directories.iter().map(PathBuf::as_path))
        {
            load_interfaces_from_dir(directory, &mut interfaces);
        }
        timings.mark("sidecars");
        let mut required = BTreeSet::new();
        for (&name, syntax) in &declarations {
            let interface = syntax_module_output_to_interface(syntax);
            required.extend(interface.dependency_modules.iter().cloned());
            interfaces.insert(name.to_owned(), interface);
        }
        timings.mark("source-declarations");
        // Every supplied source is already accounted for, including providers
        // reached transitively from an external interface. Never reopen a
        // second copy from disk in place of the caller's snapshot.
        let inherited = if let Some(path) = active_path {
            super::interface_loading::load_reachable_sources(
                &path.to_string_lossy(),
                required,
                &mut interfaces,
                syntax_cache,
                None,
                declarations.keys().map(|name| (*name).to_owned()).collect(),
            )
        } else {
            BTreeMap::new()
        };
        timings.mark("required-standard");
        super::interface_loading::load_embedded_std_interfaces(&mut interfaces, syntax_cache);
        timings.mark("embedded-standard");
        let modules = declarations.into_values().chain(inherited.values());
        super::interface_contract::expand_interface_graph(modules, &mut interfaces);
        timings.mark("expanded-contracts");
        Self { interfaces }
    }
}

#[cfg(test)]
#[path = "interface_graph_test.rs"]
mod tests;
