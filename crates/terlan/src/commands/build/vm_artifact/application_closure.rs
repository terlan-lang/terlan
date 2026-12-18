//! Native source evaluation follows resolved imports, not every project target.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::CliState;

use super::super::BuildOneError;
use super::compile::CompiledVmModule;

/// Compiles the selected application entry and its project-local import closure.
///
/// Interfaces for all project roots must already be prepared. Dependencies come
/// from checked CoreIR, including resolved grouped imports and type providers. Other
/// backends' modules may coexist in the project without entering this image.
pub(super) fn compile_application_closure(
    paths: &[PathBuf],
    entry: &str,
    state: &CliState,
) -> Result<Vec<CompiledVmModule>, BuildOneError> {
    let mut sources = BTreeMap::new();
    let mut snapshot = crate::formal_pipeline::FrontierInputs::default();
    snapshot.set_provider_cache(super::super::source_roots::incremental_source_cache(state));
    if let Some(dir) = state.cache_dir.as_deref() {
        snapshot.load_bundle(dir);
    }
    for path in paths {
        let path_text = path.to_string_lossy();
        let text = crate::support::read_file(&path_text)
            .map_err(|error| BuildOneError::Message(error.to_string()))?;
        let syntax = crate::formal_pipeline::parse_source_as_syntax_output(&path_text, &text)
            .map_err(|error| {
                BuildOneError::Message(crate::formal_pipeline::render_source_parse_error(
                    &path_text,
                    &error,
                    state.diagnostic_format,
                ))
            })?;
        snapshot.capture(path, text);
        if sources.insert(syntax.module_name.clone(), path).is_some() {
            return Err(BuildOneError::Message(format!(
                "duplicate application module `{}`",
                syntax.module_name
            )));
        }
    }
    if !sources.contains_key(entry) {
        return Err(BuildOneError::Message(format!(
            "application entry module `{entry}` was not found"
        )));
    }
    let snapshot = std::sync::Arc::new(snapshot);
    let mut pending = vec![entry.to_owned()];
    let mut seen = BTreeSet::new();
    let mut modules = Vec::new();
    let mut workers = Vec::new();
    while !pending.is_empty() {
        // Only checked imports extend the closure. In particular, unrelated
        // browser modules must never be admitted to the native frontend.
        let paths = pending
            .drain(..)
            .filter(|name| seen.insert(name.clone()))
            .filter_map(|name| sources.get(&name).map(|path| (*path).clone()))
            .collect::<Vec<_>>();
        if paths.is_empty() {
            break;
        }
        for module in
            super::parallel_compile::compile_frontier(&paths, state, &snapshot, &mut workers)?
        {
            pending.extend(
                module
                    .compiled
                    .core
                    .imports
                    .iter()
                    .map(|import| import.module.clone()),
            );
            modules.push(module);
        }
    }
    snapshot
        .validate()
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    if crate::compiler_timings::native_enabled() {
        eprintln!(
            "terlc native-aot: service.closure: entry={entry} modules={} sources={}",
            modules.len(),
            sources.len()
        );
        snapshot.report();
    }
    modules.sort_by(|left, right| left.compiled.core.module.cmp(&right.compiled.core.module));
    Ok(modules)
}

#[cfg(test)]
#[path = "application_closure_test.rs"]
mod tests;
