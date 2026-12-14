//! Source-scoped loading for adjacent, cached, and embedded interfaces.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;

use terlan_source_cache::DiskSourceCache;

use crate::terlan_hir::{
    load_interfaces_from_dir, syntax_module_output_to_interface, ModuleInterface,
};
use crate::terlan_syntax::SyntaxModuleOutput;

use super::interface_graph::evidence;
use super::EMBEDDED_STD_INTERFACES;
#[path = "interface_loading/linked.rs"]
mod linked;
pub(crate) use linked::LinkInterfaces;

/// Loads the complete inventory for release-interface regression fixtures.
#[cfg(test)]
pub(crate) fn load_external_interfaces(
    path: &str,
    cache_dir: Option<&Path>,
) -> HashMap<String, ModuleInterface> {
    let mut interfaces = load_adjacent_and_cached_interfaces(path, cache_dir);
    load_embedded_std_interfaces(&mut interfaces, None);
    interfaces
}

/// Loads imported embedded modules and their transitive interface dependencies.
pub(crate) fn load_external_interfaces_for_module(
    path: &str,
    cache_dir: Option<&Path>,
    module: &SyntaxModuleOutput,
) -> HashMap<String, ModuleInterface> {
    load_module_interfaces(path, cache_dir, module, None)
}

pub(super) fn load_module_interfaces(
    path: &str,
    cache_dir: Option<&Path>,
    module: &SyntaxModuleOutput,
    linked: Option<&mut LinkInterfaces>,
) -> HashMap<String, ModuleInterface> {
    let mut interfaces = load_adjacent_and_cached_interfaces(path, cache_dir);
    let mut required = source_dependency_modules(module);
    required.extend(
        EMBEDDED_STD_INTERFACES
            .iter()
            .filter(|entry| entry.module == "std.core" || entry.module.starts_with("std.core."))
            .map(|entry| entry.module.to_string()),
    );
    load_reachable_interfaces(path, required, &mut interfaces, None, linked, None);
    interfaces
}

/// Loads reachable shipped summaries before batch declarations are expanded.
/// This includes generated library modules that are shipped on disk rather
/// than embedded in the compiler's fixed core-interface inventory.
pub(crate) fn load_required_standard_interfaces(
    path: &str,
    required: BTreeSet<String>,
    interfaces: &mut HashMap<String, ModuleInterface>,
    cache: Option<&DiskSourceCache>,
) {
    load_reachable_interfaces(path, required, interfaces, cache, None, None)
}

pub(super) fn load_reachable_interfaces(
    path: &str,
    required: BTreeSet<String>,
    interfaces: &mut HashMap<String, ModuleInterface>,
    cache: Option<&DiskSourceCache>,
    linked: Option<&mut LinkInterfaces>,
    inputs: Option<&mut evidence::Inputs>,
) {
    let sources = load_reachable_sources(
        path,
        required,
        interfaces,
        cache,
        linked,
        BTreeSet::new(),
        inputs,
    );
    expand_source_interface_includes(&sources, interfaces);
}

/// Load providers outside the supplied inventory. The caller seeds `visited`
/// only with declarations whose direct dependencies are already in `required`.
/// Return inherited declarations for expansion with the caller's complete graph.
pub(super) fn load_reachable_sources(
    path: &str,
    mut required: BTreeSet<String>,
    interfaces: &mut HashMap<String, ModuleInterface>,
    cache: Option<&DiskSourceCache>,
    mut linked: Option<&mut LinkInterfaces>,
    mut visited: BTreeSet<String>,
    mut inputs: Option<&mut evidence::Inputs>,
) -> BTreeMap<String, SyntaxModuleOutput> {
    if let Some(session) = linked.as_deref_mut() {
        required.extend(session.capabilities().iter().cloned());
    } else {
        required.extend(receiver_capability_modules(cache));
    }
    let mut source_modules = BTreeMap::new();
    while let Some(module_name) = required.pop_first() {
        if !visited.insert(module_name.clone()) {
            continue;
        }
        let mut load = |path: &str, source: &str| {
            if let Some(summary) = linked
                .as_deref_mut()
                .and_then(|session| session.lookup(&module_name, path, source))
            {
                return Some(summary);
            }
            let syntax = super::source_artifacts::parse(cache, path, source).ok()?;
            if syntax.module_name != module_name {
                return None;
            }
            let interface = syntax_module_output_to_interface(&syntax);
            if has_includes(&syntax) {
                // Expansion depends on the current graph, even if this file is unchanged.
                source_modules.insert(module_name.clone(), syntax);
            } else if let Some(session) = linked.as_deref_mut() {
                session.remember(path, source, &interface);
            }
            Some(interface)
        };
        let source = evidence::provider(&module_name, Path::new(path));
        if let Some(inputs) = inputs.as_deref_mut() {
            inputs.observe(&module_name, source.as_ref());
        }
        let shipped = source.and_then(|(path, text)| load(&path.to_string_lossy(), &text));
        let parsed = shipped.or_else(|| {
            let entry = EMBEDDED_STD_INTERFACES
                .iter()
                .find(|entry| entry.module == module_name && !entry.namespace)?;
            load(&format!("{}.terl", entry.module), entry.source)
        });
        if let Some(interface) = parsed {
            required.extend(interface.dependency_modules.iter().cloned());
            interfaces.insert(module_name, interface);
        } else if let Some(interface) = interfaces.get(&module_name) {
            // A reachable cached project provider can reference shipped atom
            // aliases even when the importing source never imports their owner.
            required.extend(interface.dependency_modules.iter().cloned());
        }
    }
    source_modules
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

fn has_includes(syntax: &SyntaxModuleOutput) -> bool {
    syntax.declarations.iter().any(|declaration| {
        matches!(
            &declaration.payload,
            crate::terlan_syntax::SyntaxDeclarationPayload::Struct { includes, .. }
                if !includes.is_empty()
        )
    })
}

/// Expands inherited public struct fields after every source interface in the
/// reachable closure is available.
fn expand_source_interface_includes(
    sources: &BTreeMap<String, SyntaxModuleOutput>,
    interfaces: &mut HashMap<String, ModuleInterface>,
) {
    let included = sources
        .iter()
        .filter(|(_, syntax)| has_includes(syntax))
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
