//! Source-scoped loading for adjacent, cached, and embedded interfaces.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;

use terlan_source_cache::DiskSourceCache;

use crate::terlan_hir::{
    load_interfaces_from_dir, syntax_module_output_to_interface, ModuleInterface,
};
use crate::terlan_syntax::SyntaxModuleOutput;
use crate::terlan_typeck::has_struct_includes as has_includes;

use super::interface_graph::evidence;
use super::EMBEDDED_STD_INTERFACES;
#[path = "interface_loading/linked.rs"]
mod linked;
use linked::ProviderScan;
pub(crate) use linked::{FrontierInputs, LinkInterfaces};

/// Loads the complete inventory for release-interface regression fixtures.
#[cfg(test)]
pub(crate) fn load_external_interfaces(
    path: &str,
    cache_dir: Option<&Path>,
) -> HashMap<String, ModuleInterface> {
    let mut interfaces = load_adjacent_and_cached_interfaces(path, cache_dir, None);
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
    mut linked: Option<&mut LinkInterfaces>,
) -> HashMap<String, ModuleInterface> {
    let mut timing = super::phase_timings::FormalPipelineTimings::new(path);
    let mut interfaces = load_adjacent_and_cached_interfaces(path, cache_dir, linked.as_deref());
    timing.mark("interface-bundles");
    let mut required = source_dependency_modules(module);
    required.extend(
        EMBEDDED_STD_INTERFACES
            .iter()
            .filter(|entry| entry.module == "std.core" || entry.module.starts_with("std.core."))
            .map(|entry| entry.module.to_string()),
    );
    let store = cache_dir.and_then(|dir| match linked.as_deref_mut() {
        Some(session) => session.provider_store(dir),
        None => super::source_artifacts::open(dir).map(std::sync::Arc::new),
    });
    load_reachable_interfaces(
        path,
        required,
        &mut interfaces,
        store.as_deref(),
        linked,
        None,
    );
    timing.mark("interface-providers");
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
    let started = crate::compiler_timings::frontend_enabled().then(std::time::Instant::now);
    let sources = load_reachable_sources(
        path,
        required,
        interfaces,
        cache,
        linked,
        BTreeSet::new(),
        inputs,
    );
    let traversal = started.map(|start| start.elapsed());
    expand_source_interface_includes(&sources, interfaces);
    if let (Some(start), Some(traversal)) = (started, traversal) {
        eprintln!(
            "terlc timing: frontend.provider-graph: {path}: traversal_us={} include_us={} included_modules={} interfaces={}",
            traversal.as_micros(), (start.elapsed() - traversal).as_micros(), sources.len(), interfaces.len()
        );
    }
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
    let mut scan = ProviderScan::new(cache);
    if let Some(session) = linked.as_deref_mut() {
        required.extend(session.capabilities(&mut scan).iter().cloned());
    } else {
        required.extend(receiver_capability_modules(&mut scan));
    }
    let mut lookup = crate::commands::source_libraries::SourceLookup::new(Path::new(path));
    let mut source_modules = BTreeMap::new();
    while let Some(module_name) = required.pop_first() {
        if !visited.insert(module_name.clone()) {
            continue;
        }
        // Resolve per consumer even when another root supplied the same module.
        let source = lookup.resolve(&module_name).and_then(|path| {
            let text = linked
                .as_deref()
                .and_then(|session| session.source(&path))
                .map(str::to_owned)
                .or_else(|| std::fs::read_to_string(&path).ok())?;
            Some((path, text))
        });
        let mut load = |path: &str, source: &str| {
            if let Some(summary) = linked
                .as_deref_mut()
                .and_then(|session| session.lookup(&module_name, path, source))
            {
                return Some(summary);
            }
            if let Some(provider) = linked
                .as_deref()
                .and_then(|session| session.raw_provider(path, source))
            {
                if provider.interface.module != module_name {
                    return None;
                }
                if let Some(syntax) = &provider.includes {
                    source_modules.insert(module_name.clone(), syntax.clone());
                }
                return Some(provider.interface.clone());
            }
            let linked::RawProvider {
                interface,
                includes,
            } = scan.load(path, source)?;
            if interface.module != module_name {
                return None;
            }
            if let Some(syntax) = includes {
                // Expansion depends on the current graph, even if this file is unchanged.
                source_modules.insert(module_name.clone(), syntax);
            } else if let Some(session) = linked.as_deref_mut() {
                session.remember(path, source, &interface);
            }
            Some(interface)
        };
        let shipped = source
            .as_ref()
            .and_then(|(path, text)| load(&path.to_string_lossy(), text));
        let from_disk = shipped.is_some();
        let parsed = shipped.or_else(|| {
            let entry = EMBEDDED_STD_INTERFACES
                .iter()
                .find(|entry| entry.module == module_name && !entry.namespace)?;
            load(&format!("{}.terl", entry.module), entry.source)
        });
        if let Some(inputs) = inputs.as_deref_mut() {
            inputs.observe(&module_name, source.as_ref());
            if from_disk && !source_modules.contains_key(&module_name) {
                if let (Some((path, _)), Some(interface)) = (&source, &parsed) {
                    inputs.observe_summary(path, interface);
                }
            }
        }
        if let Some(interface) = parsed {
            required.extend(interface.dependency_modules.iter().cloned());
            interfaces.insert(module_name, interface);
        } else if let Some(interface) = interfaces.get(&module_name) {
            // A reachable cached project provider can reference shipped atom
            // aliases even when the importing source never imports their owner.
            required.extend(interface.dependency_modules.iter().cloned());
        }
    }
    scan.finish(path);
    // A shared bundle is a lookup index. Only the current source inventory
    // and its provider closure may participate in type and trait resolution.
    interfaces.retain(|name, _| {
        visited.contains(name)
            || linked
                .as_ref()
                .is_some_and(|session| session.is_local(name))
    });
    source_modules
}

/// Finds shipped modules that export public trait conformances. Receiver
/// methods are type capabilities, so their provider interfaces must be
/// available even when source does not import the trait name.
fn receiver_capability_modules(scan: &mut ProviderScan<'_>) -> BTreeSet<String> {
    EMBEDDED_STD_INTERFACES
        .iter()
        .filter(|entry| !entry.namespace && entry.source.contains("pub impl "))
        .filter_map(|entry| {
            let (module, interface) = cached_embedded_std_interface(entry, scan)?;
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
    linked: Option<&LinkInterfaces>,
) -> HashMap<String, ModuleInterface> {
    let current = Path::new(path);
    let mut interfaces = match cache_dir {
        Some(dir) => linked
            .and_then(|session| session.bundle(dir))
            .unwrap_or_else(|| {
                let mut interfaces = HashMap::new();
                load_interfaces_from_dir(dir, &mut interfaces);
                interfaces
            }),
        None => HashMap::new(),
    };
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
pub(super) fn expand_source_interface_includes(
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
            let (expanded, diagnostics) =
                crate::terlan_typeck::expand_interface_includes((*syntax).clone(), interfaces);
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
    scan: &mut ProviderScan<'_>,
) -> Option<(String, ModuleInterface)> {
    let interface = scan
        .load(&format!("{}.terl", entry.module), entry.source)?
        .interface;
    Some((interface.module.clone(), interface))
}

#[cfg(test)]
#[path = "interface_loading_test.rs"]
mod tests;
