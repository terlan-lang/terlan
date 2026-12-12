//! Source-scoped loading for adjacent, cached, and embedded interfaces.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;

use terlan_source_cache::DiskSourceCache;

use crate::terlan_hir::{
    load_interfaces_from_dir, syntax_module_output_to_interface, ModuleInterface,
};
use crate::terlan_syntax::SyntaxModuleOutput;

use super::EMBEDDED_STD_INTERFACES;

/// Loads the complete inventory for release-interface regression fixtures.
#[cfg(test)]
pub(crate) fn load_external_interfaces(
    path: &str,
    cache_dir: Option<&Path>,
) -> HashMap<String, ModuleInterface> {
    let mut interfaces = load_adjacent_and_cached_interfaces(path, cache_dir);
    let cache = cache_dir.and_then(super::source_artifacts::open);
    load_embedded_std_interfaces(&mut interfaces, cache.as_ref());
    interfaces
}

/// Loads imported embedded modules and their transitive interface dependencies.
pub(crate) fn load_external_interfaces_for_module(
    path: &str,
    cache_dir: Option<&Path>,
    module: &SyntaxModuleOutput,
) -> HashMap<String, ModuleInterface> {
    let mut interfaces = load_adjacent_and_cached_interfaces(path, cache_dir);
    let mut required = source_dependency_modules(module);
    required.extend(
        EMBEDDED_STD_INTERFACES
            .iter()
            .filter(|entry| entry.module == "std.core" || entry.module.starts_with("std.core."))
            .map(|entry| entry.module.to_string()),
    );
    let cache = cache_dir.and_then(super::source_artifacts::open);
    load_required_standard_interfaces(path, required, &mut interfaces, cache.as_ref());
    interfaces
}

/// Loads reachable shipped summaries before batch declarations are expanded.
/// This includes generated library modules that are shipped on disk rather
/// than embedded in the compiler's fixed core-interface inventory.
pub(crate) fn load_required_standard_interfaces(
    path: &str,
    mut required: BTreeSet<String>,
    interfaces: &mut HashMap<String, ModuleInterface>,
    cache: Option<&DiskSourceCache>,
) {
    required.extend(receiver_capability_modules(cache));
    let mut visited = BTreeSet::new();
    let mut source_modules = BTreeMap::new();
    while let Some(module_name) = required.pop_first() {
        if !visited.insert(module_name.clone()) {
            continue;
        }
        let shipped = crate::commands::source_libraries::imported_std_source_path(
            &module_name,
            Path::new(path),
        )
        .and_then(|source_path| {
            let source = std::fs::read_to_string(&source_path).ok()?;
            let syntax =
                super::source_artifacts::parse(cache, &source_path.to_string_lossy(), &source)
                    .ok()?;
            (syntax.module_name == module_name).then(|| (syntax.module_name.clone(), syntax))
        });
        let parsed = shipped.or_else(|| {
            let entry = EMBEDDED_STD_INTERFACES
                .iter()
                .find(|entry| entry.module == module_name && !entry.namespace)?;
            let syntax = super::source_artifacts::parse(
                cache,
                &format!("{}.terl", entry.module),
                entry.source,
            )
            .ok()?;
            Some((syntax.module_name.clone(), syntax))
        });
        if let Some((name, syntax)) = parsed {
            let interface = syntax_module_output_to_interface(&syntax);
            required.extend(interface.dependency_modules.iter().cloned());
            interfaces.insert(name, interface);
            source_modules.insert(module_name, syntax);
        } else if let Some(interface) = interfaces.get(&module_name) {
            // A reachable cached project provider can reference shipped atom
            // aliases even when the importing source never imports their owner.
            required.extend(interface.dependency_modules.iter().cloned());
        }
    }
    expand_source_interface_includes(&source_modules, interfaces);
}

/// Finds shipped modules that export public trait conformances. Receiver
/// methods are type capabilities, so their provider interfaces must be
/// available even when source does not import the trait name.
fn receiver_capability_modules(cache: Option<&DiskSourceCache>) -> BTreeSet<String> {
    EMBEDDED_STD_INTERFACES
        .iter()
        .filter(|entry| !entry.namespace && entry.source.contains("pub impl "))
        .filter_map(|entry| {
            let (module, interface) = cached_embedded_std_interface(entry, cache)?;
            interface
                .trait_conformances
                .iter()
                .any(|conformance| conformance.public && !conformance.is_negative)
                .then_some(module)
        })
        .collect()
}

/// Source-declared dependencies shared with interface extraction.
pub(crate) fn source_dependency_modules(module: &SyntaxModuleOutput) -> BTreeSet<String> {
    crate::terlan_syntax::syntax_dependency_modules(module)
}

/// Loads interfaces adjacent to the source and compiler-cache summaries.
fn load_adjacent_and_cached_interfaces(
    path: &str,
    cache_dir: Option<&Path>,
) -> HashMap<String, ModuleInterface> {
    let mut interfaces = HashMap::new();
    let current = Path::new(path);
    if let Some(cache_dir) = cache_dir {
        load_interfaces_from_dir(cache_dir, &mut interfaces);
    }
    load_interfaces_from_dir(
        current
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        &mut interfaces,
    );
    interfaces
}

/// Loads every compiler-embedded stdlib summary once per compiler process.
pub(crate) fn load_embedded_std_interfaces(
    interfaces: &mut HashMap<String, ModuleInterface>,
    cache: Option<&DiskSourceCache>,
) {
    static EMBEDDED_INTERFACES: OnceLock<HashMap<String, ModuleInterface>> = OnceLock::new();
    let embedded = EMBEDDED_INTERFACES.get_or_init(|| {
        let sources = EMBEDDED_STD_INTERFACES
            .iter()
            .filter(|entry| !entry.namespace)
            .filter_map(|entry| {
                let syntax = super::source_artifacts::parse(
                    cache,
                    &format!("{}.terl", entry.module),
                    entry.source,
                )
                .ok()?;
                Some((syntax.module_name.clone(), syntax))
            })
            .collect::<BTreeMap<_, _>>();
        let mut interfaces = sources
            .iter()
            .map(|(name, syntax)| (name.clone(), syntax_module_output_to_interface(syntax)))
            .collect::<HashMap<_, _>>();
        expand_source_interface_includes(&sources, &mut interfaces);
        interfaces
    });
    for (module_name, interface) in embedded {
        interfaces
            .entry(module_name.clone())
            .or_insert_with(|| interface.clone());
    }
}

/// Expands inherited public struct fields after every source interface in the
/// reachable closure is available.
fn expand_source_interface_includes(
    sources: &BTreeMap<String, SyntaxModuleOutput>,
    interfaces: &mut HashMap<String, ModuleInterface>,
) {
    let included = sources
        .iter()
        .filter(|(_, syntax)| {
            syntax.declarations.iter().any(|declaration| {
                matches!(
                    &declaration.payload,
                    crate::terlan_syntax::SyntaxDeclarationPayload::Struct { includes, .. }
                        if !includes.is_empty()
                )
            })
        })
        .collect::<Vec<_>>();
    if included.is_empty() {
        return;
    }

    for _ in 0..=included.len() {
        let mut changed = false;
        for (name, syntax) in &included {
            let resolved =
                crate::terlan_hir::resolve_syntax_module_output_with_interfaces(syntax, interfaces);
            let (expanded, diagnostics) =
                crate::terlan_typeck::expand_syntax_includes((*syntax).clone(), &resolved.module);
            if !diagnostics.is_empty() {
                continue;
            }
            let interface = syntax_module_output_to_interface(&expanded);
            let fields_changed = interfaces
                .get(*name)
                .is_none_or(|existing| existing.struct_fields != interface.struct_fields);
            if fields_changed {
                interfaces.insert((*name).clone(), interface);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Uses the same content-keyed, synchronized parsing as file-backed interfaces.
fn cached_embedded_std_interface(
    entry: &'static super::embedded_interfaces::EmbeddedStdInterface,
    cache: Option<&DiskSourceCache>,
) -> Option<(String, ModuleInterface)> {
    let syntax =
        super::source_artifacts::parse(cache, &format!("{}.terl", entry.module), entry.source)
            .ok()?;
    let module = syntax.module_name.clone();
    Some((module, syntax_module_output_to_interface(&syntax)))
}

#[cfg(test)]
#[path = "interface_loading_test.rs"]
mod tests;
